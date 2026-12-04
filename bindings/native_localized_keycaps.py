"""Restore unambiguous native input glyphs in indexed PRD0 locale strings."""

import argparse
from collections import Counter
import json
import mmap
import os
from pathlib import Path
import re
import shutil
import struct
import tempfile
import zlib

from native_action_archive import compress, joaat
from native_prompt_archive import action_codes, icon_art
from native_ui_archive import ATLAS, check_unchanged, chunks, resource, sha_file, stream
from original_keycap_gfx import atlas_parts


HERE = Path(__file__).resolve().parent
PRD0 = b'0DRP\x7a\0\0\0'
VIRTUAL_BASE = 0x50000000
TEXT_DATA = 0x10
TEXT_INDEX = 0xA8478889
EXPECTED_BLOCKS = {TEXT_DATA, TEXT_INDEX, 0x101, 0x99331089}
STREAM_HEADER = re.compile(rb'\x78[\x01\x5e\x9c\xda]')
TOKEN = re.compile(rb'~(INPUT(?:GROUP)?_[A-Z0-9_]+)(\|[^~\x00]*)?~')
AXIS_GROUPS = {
    'INPUTGROUP_MOVE': ('INPUT_MOVE_LR', 'INPUT_MOVE_UD', 'wasd_horizontal', 'wasd_vertical', 'wasd_all'),
    'INPUTGROUP_LOOK': ('INPUT_LOOK_LR', 'INPUT_LOOK_UD', 'mouse_move_x', 'mouse_move_y', 'mouse_move_xy'),
    'INPUTGROUP_GAME_MENU_LSTICK_ALL': ('INPUT_GAME_MENU_LEFT_AXIS_X', 'INPUT_GAME_MENU_LEFT_AXIS_Y',
                                       'wasd_horizontal', 'wasd_vertical', 'wasd_all'),
    'INPUTGROUP_GAME_MENU_RSTICK_ALL': ('INPUT_GAME_MENU_RIGHT_AXIS_X', 'INPUT_GAME_MENU_RIGHT_AXIS_Y',
                                       'mouse_move_x', 'mouse_move_y', 'mouse_move_xy'),
    'INPUTGROUP_FRONTEND_MAP_ROTATE_ALL': ('INPUT_FRONTEND_MAP_ROTATE_LR', 'INPUT_FRONTEND_MAP_ROTATE_UD',
                                          'mouse_move_x', 'mouse_move_y', 'mouse_move_xy'),
    'INPUTGROUP_MINIGAME_FISHING_RSTICK_ALL': ('INPUT_MINIGAME_FISHING_RIGHT_AXIS_X',
                                             'INPUT_MINIGAME_FISHING_RIGHT_AXIS_Y',
                                             'mouse_move_x', 'mouse_move_y', 'mouse_move_xy'),
}
PITCH_ACTIONS = {'INPUT_VEH_PLANE_PITCH_UD', 'INPUT_VEH_FLY_PITCH_UD'}
ZOOM_ACTIONS = ('INPUT_SNIPER_ZOOM_IN_SECONDARY', 'INPUT_SNIPER_ZOOM_OUT_SECONDARY')


def archive_resources(archive):
    cursor = (struct.unpack_from('<I', archive, 4)[0] + 15) & ~15
    while (match := STREAM_HEADER.search(archive, cursor)) is not None:
        offset = match.start()
        if offset % 16:
            cursor = offset + 1
            continue
        try:
            parts = chunks(archive, offset)
        except (ValueError, zlib.error):
            cursor = offset + 16
            continue
        end, length, _ = parts[-1]
        cursor = (end + length + 15) & ~15
        yield offset, parts


def text_entries(raw):
    """Return actual string entries through the PRD0 block-relative references."""
    if raw[16:24] != PRD0:
        return None
    descriptor_table = struct.unpack_from('<Q', raw, 56)[0] - VIRTUAL_BASE
    count = struct.unpack_from('<H', raw, 76)[0]
    if not 4 <= count <= 16:
        return None
    if not 96 <= descriptor_table <= len(raw) - count * 16:
        raise ValueError('PRD0 descriptor table outside the resource')
    blocks = {}
    for row in range(count):
        kind, size, address = struct.unpack_from('<IIQ', raw, descriptor_table + row * 16)
        offset = address - VIRTUAL_BASE
        if size and not 96 <= offset <= len(raw) - size:
            raise ValueError('PRD0 block outside the resource')
        blocks[kind] = offset, size
    if not EXPECTED_BLOCKS <= blocks.keys():
        return None
    text_at, text_size = blocks[TEXT_DATA]
    index_at, index_size = blocks[TEXT_INDEX]
    if not text_size or not index_size:
        return {}
    if index_size % 16 or max(text_at, index_at) < min(text_at + text_size, index_at + index_size):
        raise ValueError('Invalid PRD0 text index extent')

    offsets = set()
    for at in range(index_at, index_at + index_size, 16):
        relative_reference = struct.unpack_from('<Q', raw, at + 8)[0]
        block, offset = relative_reference & 0xfffff, relative_reference >> 20
        if block != 4 or offset >= text_size:
            raise ValueError('Invalid PRD0 text reference')
        offsets.add(text_at + offset)
    entries = {}
    ordered = sorted(offsets)
    for start, limit in zip(ordered, ordered[1:] + [text_at + text_size]):
        end = raw.find(b'\0', start, limit)
        if end < 0:
            raise ValueError('Unterminated indexed PRD0 string')
        entries[start] = raw[start:end]
    return entries


def prompt_arts(action, actions):
    def sources(name):
        return actions.get(joaat(name), set())

    def art_set(name):
        return {icon_art(code, '') for code in sources(name)}

    codes = sources(action)
    if action in AXIS_GROUPS:
        horizontal, vertical, x_art, y_art, combined = AXIS_GROUPS[action]
        matched = art_set(horizontal) == {x_art} and art_set(vertical) == {y_art}
        return (combined,) if matched else (), sources(horizontal) | sources(vertical)
    if action == 'INPUTGROUP_SNIPER_ZOOM_SECONDARY':
        zoom_in, zoom_out = ZOOM_ACTIONS
        matched = sources(zoom_in) == {0x1008} and sources(zoom_out) == {0x1009}
        return ('mouse_wheel_up', 'mouse_wheel_down') if matched else (), sources(zoom_in) | sources(zoom_out)
    if action in PITCH_ACTIONS and codes == {0x2006}:
        return ('SPACE', 'CTRL'), codes
    arts = art_set(action)
    return tuple(arts) if 0x2007 not in codes and len(arts) == 1 else (), codes


def localized_prompt_edits(stock, source, atlas=None):
    actions = action_codes(source)
    _, _, exports, _, _ = atlas_parts(atlas if atlas is not None else resource(source, ATLAS))
    slots = json.loads((HERE / 'native_keycap_art_slots.json').read_text(encoding='utf-8'))
    glyphs = {}
    for number, art in sorted(slots.items(), key=lambda item: int(item[0])):
        if int(number) in exports:
            glyphs.setdefault(art, int(number))

    counts = Counter()
    changed = Counter()
    unresolved = Counter()
    numeric = Counter()
    unreadable = []
    limited = []
    edits = []
    patched_resources = []
    for offset, parts in archive_resources(source):
        if parts[0][2][16:24] != PRD0:
            continue
        raw = b''.join(part for _, _, part in parts)
        counts['prd0_resources'] += 1
        if b'~INPUT' not in raw:
            continue
        try:
            entries = text_entries(raw)
        except ValueError as error:
            unreadable.append({'resource': hex(offset), 'reason': str(error)})
            continue
        if entries is None:
            unreadable.append({'resource': hex(offset), 'reason': 'Unknown PRD0 text layout'})
            continue
        counts['resources_with_indexed_prompt_text'] += 1
        revised = bytearray(raw)
        new_values = {}
        resource_changes = Counter()
        for start, value in entries.items():
            if b'~INPUT' not in value:
                continue

            def substitute(match):
                action = match[1].decode('ascii')
                number = action.removeprefix('INPUT_')
                if number.isdigit():
                    numeric[(action, slots.get(number, 'unmapped glyph'))] += 1
                    return match[0]
                arts, codes = prompt_arts(action, actions)
                if not arts or not set(arts) <= glyphs.keys():
                    unresolved[(action, tuple(sorted(hex(code) for code in codes)))] += 1
                    return match[0]
                modifiers = match[2] or b''
                replacement = b'/'.join(f'~INPUT_{glyphs[art]}'.encode('ascii') + modifiers + b'~' for art in arts)
                if len(replacement) > len(match[0]):
                    unresolved[(action, tuple(sorted(hex(code) for code in codes)))] += 1
                    return match[0]
                resource_changes[(action, '/'.join(arts))] += 1
                return replacement

            updated = TOKEN.sub(substitute, value)
            if updated != value:
                revised[start:start + len(value)] = updated.ljust(len(value), b'\0')
                new_values[start] = updated
        if not new_values:
            continue
        if text_entries(revised) != (entries | new_values):
            raise ValueError(f'PRD0 index did not round-trip at {offset:#x}')

        cursor = 0
        resource_edits = []
        for address, source_size, previous in parts:
            updated = bytes(revised[cursor:cursor + len(previous)])
            cursor += len(previous)
            if updated == previous:
                continue
            original, stock_size = stream(stock, address)
            if len(original) != len(previous) or source_size > stock_size:
                raise ValueError(f'Indexed PRD0 stream size differs at {address:#x}')
            try:
                resource_edits.append((address, compress(updated, source_size)))
            except ValueError as error:
                limited.append({'resource': hex(offset), 'stream': hex(address),
                                'reason': str(error), 'tokens': sorted({key for key, _ in resource_changes})})
                break
        else:
            changed.update(resource_changes)
            edits.extend(resource_edits)
            patched_resources.append({'resource': hex(offset), 'strings': len(new_values),
                                      'tokens': sum(resource_changes.values())})

    def rows(data, detail):
        return [{'token': token, detail: evidence, 'count': count}
                for (token, evidence), count in sorted(data.items())]

    return edits, {'counts': dict(counts), 'changed_token_count': sum(changed.values()),
                   'changed_tokens': rows(changed, 'art'), 'patched_resources': patched_resources,
                   'unresolved_named_tokens': rows(unresolved, 'physical_sources'),
                   'existing_fixed_tokens': rows(numeric, 'art'), 'size_limited_resources': limited,
                   'unreadable_prompt_resources': unreadable}


def build(stock, source, output, atlas=None):
    if output.exists() or output.resolve() in (stock.resolve(), source.resolve()):
        raise ValueError('Choose a new output archive')
    with (
        stock.open('rb') as original,
        source.open('rb') as candidate,
        mmap.mmap(original.fileno(), 0, access=mmap.ACCESS_READ) as base,
        mmap.mmap(candidate.fileno(), 0, access=mmap.ACCESS_READ) as src,
    ):
        edits, report = localized_prompt_edits(base, src, atlas)
        fd, filename = tempfile.mkstemp(dir=output.parent, suffix='.partial')
        os.close(fd)
        temporary = Path(filename)
        try:
            shutil.copyfile(source, temporary)
            with temporary.open('r+b') as handle, mmap.mmap(handle.fileno(), 0) as target:
                for address, encoded in edits:
                    target[address:address + len(encoded)] = encoded
                    assert zlib.decompress(target[address:address + len(encoded)]) == zlib.decompress(encoded)
                check_unchanged(src, target, [(address, len(encoded)) for address, encoded in edits])
            os.replace(temporary, output)
        finally:
            temporary.unlink(missing_ok=True)
    return report | {'archive_sha256': sha_file(output)}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for argument in ('stock', 'source', 'output', 'report'):
        parser.add_argument(argument, type=Path)
    parser.add_argument('--atlas', type=Path)
    args = parser.parse_args()
    result = build(args.stock, args.source, args.output, args.atlas.read_bytes() if args.atlas else None)
    args.report.write_text(json.dumps(result, indent=2, ensure_ascii=False) + '\n', encoding='utf-8')
    print(result['changed_token_count'], 'localized keycaps across', len(result['patched_resources']), 'resources')
