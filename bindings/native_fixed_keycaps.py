"""Correct settings glyphs backed by verified native actions."""

import argparse
from contextlib import ExitStack
from copy import deepcopy
import json
import mmap
import os
from pathlib import Path
import re
import shutil
import struct
import tempfile

from native_action_archive import ActionTable, OFFSET, action_hash, joaat, u32
from native_localized_keycaps import PRD0, TEXT_INDEX, VIRTUAL_BASE, archive_resources, text_entries
from native_nitrous_keycaps import exact_streams, record_locations
from native_prompt_archive import action_codes
from native_ui_archive import ATLAS, check_unchanged, child, chunks, encode_tree, resource, sha_file
from original_keycap_gfx import atlas_parts
from rbf import parse


SETTINGS_DIAGRAM = 0x9EF2000
LABEL_PREFIX = 'SETTINGS_CONTROLS_'
CORRECTIONS = (
    ('SWIM_DIVE', {'DIVE': 0xA2}, b'~INPUT_36~', b'~INPUT_40~'),
    ('VEHICLE_DUCK', {'VEH_DUCK': 0x43}, b'~INPUT_32|PromptStyle=1~', b'~INPUT_44|PromptStyle=1~'),
)
ADDITIONS = (
    ('MAP', {'MAP': 0x4D}, b'~INPUT_39~ '),
    ('CAMERA_DISTANCE', {'NEXT_CAMERA': 0x56}, b'~INPUT_110~ '),
    ('PAUSE', {'FRONTEND_PAUSE': 0x1B}, b'~INPUT_38~ '),
    ('PHONE', {'PHONE': 0x26}, b'~INPUT_4~ '),
    ('HUD', {'REVEAL_HUD': 0x28}, b'~INPUT_5~ '),
    ('SWITCH_CHARACTER', {'SHOW_SWITCH_CHARACTER': 0x5A}, b'~INPUT_45~ '),
    ('MOVE', {'MOVE_LR': 0x2004, 'MOVE_UD': 0x2005}, b'~INPUT_17~ '),
    ('LOOK', {'LOOK_LR': 0x100A, 'LOOK_UD': 0x100B}, b'~INPUT_29~ '),
    ('VEHICLE_EXIT', {'VEH_EXIT': 0x46}, b'~INPUT_33~ '),
    ('CYCLE_DISMOUNT', {'VEH_EXIT': 0x46}, b'~INPUT_33~ '),
    ('VEHICLE_TURN', {'VEH_MOVE_LR': 0x2004}, b'~INPUT_18~ '),
    ('CYCLE_TURN', {'VEH_MOVE_LR': 0x2004}, b'~INPUT_18~ '),
    ('PARACHUTE_TURN', {'PARACHUTE_TURN_LR': 0x2004, 'PARACHUTE_PITCH_UD': 0x2005}, b'~INPUT_17~ '),
    ('AIRCRAFT_PITCH_ROLL', {'VEH_FLY_PITCH_UD': 0x2006, 'VEH_FLY_ROLL_LR': 0x2004,
                             'VEH_PLANE_PITCH_UD': 0x2006, 'VEH_PLANE_ROLL_LR': 0x2004},
     b'~INPUT_30~ ~INPUT_40~ / ~INPUT_18~ '),
    ('ENTER_INTERACT', {'ENTER': 0x46, 'CONTEXT': 0x46}, b'~INPUT_33~ '),
    ('VEHICLE_MENU', {'VEH_OPEN_VEHICLE_MENU': 0x200B}, b'~INPUT_46~ '),
    ('SCOPE_ZOOM_IN', {'SNIPER_ZOOM_IN_SECONDARY': 0x1008}, b'~INPUT_21~ '),
    ('SCOPE_ZOOM_OUT', {'SNIPER_ZOOM_OUT_SECONDARY': 0x1009}, b'~INPUT_22~ '),
    ('VEHICLE_INDICATE_LEFT', {'VEH_INDICATOR_LEFT': 0x25}, b'~INPUT_6~ '),
    ('VEHICLE_INDICATE_RIGHT', {'VEH_INDICATOR_RIGHT': 0x27}, b'~INPUT_7~ '),
)
SETTINGS = CORRECTIONS + tuple((label, actions, b'', glyph) for label, actions, glyph in ADDITIONS)
ON_FOOT_SETTINGS = (
    ('DETONATE', {'DETONATE': 0x27}, b'', b'~INPUT_7~ '),
    ('SWITCH_SHOULDER', {'SWITCH_SHOULDER': 0x25}, b'', b'~INPUT_6~ '),
    ('PHONE_SCANNER', {'PHONE_CAMERA': 0x26}, b'', b'~INPUT_4|PromptStyle=1~ '),
    ('HUD_NAVIGATE', {'INPUTHC_0x0f39b3d4': 0x28}, b'', b'~INPUT_5|PromptStyle=1~ '),
)
ARMED_MELEE_LABEL = 'MELEE_AIM'
ARMED_MELEE_TEXT = LABEL_PREFIX + ARMED_MELEE_LABEL
ARMED_MELEE_PREFIX = b'~INPUT_94~ + ~INPUT_91~ + ~INPUT_90~ '


def armed_melee_diagram(raw):
    root = parse(raw)
    if encode_tree(root) != raw:
        raise ValueError('Noncanonical controls diagram')
    layouts = child(root, 'layouts').children
    standard, = (layout for layout in layouts if child(layout, 'key').text() == 'STANDARD_LAYOUT')
    contexts = {child(context, 'key').text(): context for context in child(standard, 'contexts').children}
    for name in ('ON_FOOT', 'ON_FOOT_AIM'):
        melee_ref, = (node for node in child(contexts[name], 'inputs').walk()
                      if node.kind == 253 and node.val == b'MELEE\0')
        melee_ref.val = ARMED_MELEE_LABEL.encode('ascii') + b'\0'

    labels = child(root, 'labels').children
    melee_label, = (label for label in labels if child(label, 'key').text() == 'MELEE')
    armed_label = deepcopy(melee_label)
    child(armed_label, 'key').val = ARMED_MELEE_LABEL
    child(child(child(armed_label, 'Item'), 'text'), '#data').val = ARMED_MELEE_TEXT.encode('ascii') + b'\0'
    labels.append(armed_label)

    extra = len(encode_tree(root)) - len(raw)
    for node in root.walk():
        if extra == 0:
            break
        if node.kind != 253:
            continue
        # Existing settings replacements reserve NUL padding after their string terminator.
        value, terminator, padding = node.val.partition(b'\0')
        if not terminator or not padding or any(padding):
            continue
        reclaim = min(extra, len(padding))
        node.val = value + terminator + padding[reclaim:]
        extra -= reclaim
    if extra:
        raise ValueError('Controls diagram has insufficient string padding')
    revised = encode_tree(root)
    if len(revised) != len(raw) or ARMED_MELEE_TEXT not in active_diagram_labels(revised):
        raise ValueError('Armed melee label did not round-trip through the controls diagram')
    return revised


def armed_melee_locale(raw, strings, duplicate_index=0):
    ids, refs, text_block, text_at, text_size = record_locations(raw, strings)
    original = strings[ids[joaat(LABEL_PREFIX + 'MELEE')][1]]
    description = original.removeprefix(b'~INPUT_37~ ')
    for prefix in ('Left Mouse ', 'LMB ', '鼠标左键 '):
        description = description.removeprefix(prefix.encode('utf-8'))
    if not description or description == original:
        raise ValueError('Unknown localized melee label')
    value = ARMED_MELEE_PREFIX + description
    revised = bytearray(raw)
    occupied = bytearray(text_size)
    for address in refs:
        width = len(strings[address]) + 1
        offset = address - text_at
        occupied[offset:offset + width] = bytes([1]) * width
    text_offset = occupied.find(bytes(len(value) + 1))
    if text_offset < 0:
        revised = compact_text(raw, strings, refs, text_block, text_at, text_size, {}, 0, strings)
        compact_entries = text_entries(revised)
        text_offset = max(address - text_at + len(text) + 1 for address, text in compact_entries.items())
        if text_offset + len(value) + 1 > text_size:
            raise ValueError('No space for an additional localized melee label')
    revised[text_at + text_offset:text_at + text_offset + len(value) + 1] = value + b'\0'

    table = struct.unpack_from('<Q', raw, 56)[0] - VIRTUAL_BASE
    count = struct.unpack_from('<H', raw, 76)[0]
    blocks = list(struct.iter_unpack('<IIQ', raw[table:table + count * 16]))
    index_block, = (i for i, (kind, _, _) in enumerate(blocks, 1) if kind == TEXT_INDEX)
    _, index_size, index_pointer = blocks[index_block - 1]
    index_at = index_pointer - VIRTUAL_BASE
    _, names_size, names_pointer = next(block for block in blocks if block[0] == 0x101)
    names_at = names_pointer - VIRTUAL_BASE
    key = joaat(ARMED_MELEE_TEXT)
    if names_size != 64 * 17 * 16 or key in ids or len(ids) != index_size // 16:
        raise ValueError('Unexpected locale name table for the armed melee label')
    # Merge two text-index rows that point to the same string and carry the same
    # metadata. Keep both original names and reclaim one row for the new name.
    duplicates = [(keep, reuse) for group in refs.values() if len(group) >= 2
                  for keep, reuse in [group[:2]]
                  if raw[keep - 8:keep] == raw[reuse - 8:reuse] == bytes(8)]
    if not duplicates:
        raise ValueError('Locale has no duplicate text-index rows to merge')
    keep, reuse = duplicates[duplicate_index % len(duplicates)]
    keep_ref = ((keep - index_at - 8) << 20) | index_block
    reuse_ref = ((reuse - index_at - 8) << 20) | index_block
    for slot in range(names_at, names_at + names_size, 16):
        name, flags, ref = struct.unpack_from('<IIQ', raw, slot)
        if name and not flags and ref == reuse_ref:
            struct.pack_into('<Q', revised, slot + 8, keep_ref)
    struct.pack_into('<Q', revised, reuse, text_offset << 20 | text_block)

    # A bucket has 16 fingerprint bytes, followed by one row per fingerprint.
    bucket = names_at + ((key >> 7) & 63) * 17 * 16
    slot = revised.index(0x80, bucket, bucket + 16) - bucket
    row = bucket + (slot + 1) * 16
    if any(revised[row:row + 16]):
        raise ValueError('Locale name bucket vacancy did not match its fingerprint')
    revised[bucket + slot] = key & 127
    struct.pack_into('<IIQ', revised, row, key, 0, reuse_ref)

    updated = text_entries(revised)
    updated_ids, _, _, _, _ = record_locations(revised, updated)
    old_values = {key: strings[address] for key, (_, address) in ids.items()}
    new_values = {key: updated[address] for key, (_, address) in updated_ids.items()}
    if new_values != old_values | {key: value}:
        raise ValueError('Localized armed melee label did not round-trip')
    return bytes(revised), {hex(key): {'label': ARMED_MELEE_TEXT, 'after': value.decode('utf-8')}}


def active_diagram_labels(raw):
    root = parse(raw)
    used = set()
    for layout in root.find('layouts')[0].children:
        for context in layout.find('contexts')[0].children:
            for name in ('inputs', 'holdInputs'):
                for group in context.find(name):
                    for row in group.children:
                        for payload in row.find('#data'):
                            used.update(part.decode('ascii') for part in payload.val.split(b'\0') if part)
    return {
        text.text()
        for label in root.find('labels')[0].children if label.find('key')[0].text() in used
        for item in label.find('Item') for text in item.find('text')
    }


def patch_text(raw, settings, compact_padding=None, layout=None):
    strings = text_entries(raw)
    if not strings:
        return None
    ids, refs, text_block, text_at, text_size = record_locations(raw, strings)
    updates = {}
    details = {}
    for key, (label, old, new) in settings.items():
        if key not in ids:
            continue
        index, address = ids[key]
        before = strings[address]
        if before.startswith(new):
            after = before
        elif before.startswith(old):
            after = new + before[len(old):]
        else:
            raise ValueError(f'Unexpected {label} settings glyph')
        if before != after:
            updates[index] = address, after
        details[hex(key)] = {'label': label, 'before': before.decode(), 'after': after.decode()}
    if not details:
        return None
    if not updates:
        return raw, details

    if compact_padding is None:
        revised = place_settings(raw, strings, refs, text_block, text_at, text_size, updates)
    else:
        previous = text_entries(layout) if layout is not None else strings
        if previous.keys() != strings.keys() or (layout is not None and
                record_locations(layout, previous) != (ids, refs, text_block, text_at, text_size)):
            raise ValueError('Reference settings layout differs from the source index')
        revised = compact_text(raw, strings, refs, text_block, text_at, text_size, updates,
                               compact_padding, previous)
    updated_strings = text_entries(revised)
    updated_ids, updated_refs, _, _, _ = record_locations(revised, updated_strings)
    original_by_index = {index: strings[address] for address, indices in refs.items() for index in indices}
    final_by_index = {index: updated_strings[address] for address, indices in updated_refs.items()
                      for index in indices}
    if ids.keys() != updated_ids.keys() or final_by_index != (original_by_index | {
        index: value for index, (_, value) in updates.items()
    }):
        raise ValueError('Settings text did not round-trip')
    return bytes(revised), details


def place_settings(raw, strings, refs, text_block, text_at, text_size, updates):
    revised = bytearray(raw)
    occupied = bytearray(text_size)
    for address, rows in refs.items():
        offset = address - text_at
        width = len(strings[address]) + 1
        occupied[offset:offset + width] = bytes([not all(row in updates for row in rows)]) * width
    placed = {}
    for index, (address, after) in sorted(updates.items(), key=lambda item: -len(item[1][1])):
        width = len(after) + 1
        offset = address - text_at
        if after in placed:
            offset = placed[after]
        elif occupied[offset:offset + width] != bytes(width):
            offset = occupied.find(bytes(width))
        if offset < 0:
            raise ValueError('No vacant extent in the settings text block')
        placed[after] = offset
        occupied[offset:offset + width] = bytes([1]) * width
        revised[text_at + offset:text_at + offset + width] = after + b'\0'
        struct.pack_into('<Q', revised, index, offset << 20 | text_block)

    for match in re.finditer(b'\0+', occupied):
        start, end = match.span()
        revised[text_at + start:text_at + end] = bytes(end - start)
    return revised


def compact_text(raw, strings, refs, text_block, text_at, text_size, updates, padding, previous):
    revised = bytearray(raw)
    pool = bytearray(padding)
    positions = {}
    indexes = {index: address for address, indices in refs.items() for index in indices}
    for index, address in sorted(indexes.items()):
        _, text = updates.get(index, (address, strings[address]))
        prior = text if index in updates else previous[address]
        slot = prior, text
        if slot not in positions:
            positions[slot] = len(pool)
            pool.extend(text.ljust(max(len(text), len(prior)) + 1, b'\0'))
        struct.pack_into('<Q', revised, index, positions[slot] << 20 | text_block)
    if len(pool) > text_size:
        raise ValueError('Compacted settings text exceeds its block')
    revised[text_at:text_at + text_size] = pool.ljust(text_size, b'\0')
    return revised


def build(source, output, atlas=None, layout_reference=None, on_foot=False, armed_melee=False):
    if output.exists() or source.resolve() == output.resolve():
        raise ValueError('Choose a new output path')
    edits = []
    updates = []
    settings_report = []
    requested = () if armed_melee else SETTINGS + ON_FOOT_SETTINGS if on_foot else SETTINGS
    with ExitStack() as stack:
        handle = stack.enter_context(source.open('rb'))
        before = stack.enter_context(mmap.mmap(handle.fileno(), 0, access=mmap.ACCESS_READ))
        reference = None
        if layout_reference is not None:
            file = stack.enter_context(layout_reference.open('rb'))
            reference = stack.enter_context(mmap.mmap(file.fileno(), 0, access=mmap.ACCESS_READ))
        actions = action_codes(before)
        visible = active_diagram_labels(resource(before, SETTINGS_DIAGRAM))
        exports = atlas_parts(atlas if atlas is not None else resource(before, ATLAS))[2]
        diagram = None
        if armed_melee:
            if on_foot:
                raise ValueError('Apply the existing on-foot settings corrections before the armed melee label')
            table = ActionTable(resource(before, OFFSET))
            logical, physical = table.dictionary(6), table.dictionary(2)
            for action in ('INPUT_MELEE_ATTACK', 'INPUT_MELEE_ATTACK_HOLD_ON'):
                standard = [row for row, layouts in table.selected_actions().items()
                            if 'standard' in layouts and u32(table.blocks[21], row) == joaat(action)]
                codes = {code for row in standard for code, _ in table.chain(
                    u32(table.blocks[21], row + 8), logical, physical)}
                if codes != {0x200f}:
                    raise ValueError(f'{action} does not use the default layout armed melee source')
            if not {90, 91, 94} <= exports.keys():
                raise ValueError('The atlas lacks one or more armed melee glyphs')
            parts = chunks(before, SETTINGS_DIAGRAM)
            diagram = armed_melee_diagram(b''.join(part for _, _, part in parts))
            edits.extend(exact_streams(parts, diagram))
            settings_report.append({'label': ARMED_MELEE_TEXT, 'record': hex(joaat(ARMED_MELEE_TEXT)),
                                    'layout': 'STANDARD_LAYOUT', 'contexts': ['ON_FOOT', 'ON_FOOT_AIM'],
                                    'glyphs': [94, 91, 90]})
        settings = {}
        for label, expected, old, new in requested:
            name = LABEL_PREFIX + label
            if name not in visible:
                raise ValueError(f'{name} is absent from the settings diagram')
            sources = {}
            for action, code in expected.items():
                action = action if action.startswith('INPUTHC_') else 'INPUT_' + action
                if actions.get(action_hash(action)) != {code}:
                    raise ValueError(f'{action} does not use native {code:#x}')
                sources[action] = hex(code)
            for glyph in re.findall(rb'~INPUT_(\d+)', new):
                if int(glyph) not in exports:
                    raise ValueError(f'{name} is missing glyph slot {glyph.decode()}')
            key = joaat(name)
            settings[key] = name, old, new
            settings_report.append({'label': name, 'record': hex(key), 'sources': sources})
        marker = struct.pack('<I', joaat(LABEL_PREFIX + 'SWIM_DIVE'))
        for offset, parts in archive_resources(before):
            if parts[0][2][16:24] != PRD0:
                continue
            raw = b''.join(part for _, _, part in parts)
            if marker not in raw:
                continue
            if armed_melee:
                strings = text_entries(raw)
                _, refs, text_block, text_at, text_size = record_locations(raw, strings)
                for duplicate_index, padding in (
                    (0, None), (2, None), (0, 4), (0, 3), (0, 1), (0, 32), (1, None), (3, None),
                ):
                    base = raw if padding is None else compact_text(
                        raw, strings, refs, text_block, text_at, text_size, {}, padding, strings)
                    revised, details = armed_melee_locale(base, text_entries(base), duplicate_index)
                    try:
                        stream_edits = exact_streams(parts, revised, try_unsplit=True)
                    except ValueError:
                        continue
                    break
                else:
                    raise ValueError(f'Armed melee locale at {offset:#x} does not fit its streams')
                edits.extend(stream_edits)
                updates.append((offset, revised, details, padding is not None))
                continue
            result = patch_text(raw, settings)
            if result is None:
                continue
            revised, details = result
            repacked = False
            try:
                stream_edits = exact_streams(parts, revised)
            except ValueError:
                reference_raw = resource(reference, offset) if reference is not None else None
                # Earlier locale stages shorten text in place. Its original slot
                # widths and the first offset can reduce the packed index size.
                layouts = (reference_raw, None) if reference_raw is not None else (None,)
                for layout in layouts:
                    for padding in (10, *range(10), *range(11, 32)):
                        try:
                            revised, details = patch_text(raw, settings, compact_padding=padding, layout=layout)
                            stream_edits = exact_streams(parts, revised)
                        except ValueError:
                            continue
                        repacked = True
                        break
                    if repacked:
                        break
                if not repacked:
                    raise ValueError(f'Settings resource does not fit its streams at {offset:#x}')
            edits.extend(stream_edits)
            updates.append((offset, revised, details, repacked))
        for key, (label, _, _) in settings.items():
            count = sum(hex(key) in details for _, _, details, _ in updates)
            if count != 13:
                raise ValueError(f'Expected 13 {label} settings locale resources, found {count}')
        if armed_melee and len(updates) != 13:
            raise ValueError(f'Expected 13 armed melee settings locales, found {len(updates)}')

        fd, name = tempfile.mkstemp(dir=output.parent, suffix='.partial')
        os.close(fd)
        partial = Path(name)
        try:
            shutil.copyfile(source, partial)
            with partial.open('r+b') as handle, mmap.mmap(handle.fileno(), 0) as after:
                for address, encoded in edits:
                    after[address:address + len(encoded)] = encoded
                for offset, revised, _, _ in updates:
                    if resource(after, offset) != revised:
                        raise ValueError(f'Settings resource did not round-trip at {offset:#x}')
                if diagram is not None and resource(after, SETTINGS_DIAGRAM) != diagram:
                    raise ValueError('Modified controls diagram did not round-trip')
                check_unchanged(before, after, [(address, len(encoded)) for address, encoded in edits])
            os.replace(partial, output)
        finally:
            partial.unlink(missing_ok=True)

    return {
        'archive_sha256': sha_file(output),
        'settings': settings_report,
        'locales': [{'offset': hex(offset), 'records': details, 'repacked_text_block': repacked}
                    for offset, _, details, repacked in updates],
    }


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    for argument in ('source', 'output', 'report'):
        cli.add_argument(argument, type=Path)
    cli.add_argument('--atlas', type=Path)
    cli.add_argument('--layout-reference', type=Path, help='Use the pre-localization archive to retain text slot widths')
    cli.add_argument('--on-foot', action='store_true', help='Include verified on-foot settings glyphs')
    cli.add_argument('--armed-melee', action='store_true', help='Add the default on-foot armed melee label')
    args = cli.parse_args()
    result = build(args.source, args.output, args.atlas.read_bytes() if args.atlas else None,
                   args.layout_reference, args.on_foot, args.armed_melee)
    args.report.write_text(json.dumps(result, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
    print(len(result['locales']), 'locale resources with verified settings keycaps')
