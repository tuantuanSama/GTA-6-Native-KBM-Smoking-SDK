"""Compare authored native keycap sites and dynamic UI sources in a data.rpf pair."""

import argparse
from collections import Counter, defaultdict
import json
import mmap
from pathlib import Path
import re
import struct

from ctrl_back_ui import glyph_tags
from native_localized_keycaps import HERE, PRD0, TOKEN as TEXT_TOKEN, archive_resources, text_entries
from native_prompt_archive import action_codes, icon_art, text_field
from native_ui_archive import ATLAS, resource, sha_file
from native_action_archive import joaat
from original_keycap_gfx import atlas_parts
from rbf import parse


INLINE = re.compile(r'~(INPUT(?:GROUP)?_[A-Z0-9_]+)(?:\|[^~\0]*)?~')
EXPLICIT = re.compile(r'~?(INPUT(?:GROUP)?_[A-Z0-9_]+)(?:\|[^~\0]*)?~?')
STYLE_STORE = 0x1C29C000
KNOWN_UNHANDLED = {0x1C264910: 'CTuningFile', 0x1C33E000: 'rage__SafeFrameConfig'}


def token_evidence(value, glyphs, actions, screen):
    match = EXPLICIT.fullmatch(value)
    if not match:
        return {'kind': 'unrecognized'}
    token = match[1]
    suffix = token.removeprefix('INPUT_')
    if suffix.isdigit():
        art = glyphs.get(int(suffix))
        return {'kind': 'fixed_glyph' if art else 'unmapped_glyph', 'art': art}
    if token.startswith('INPUTGROUP_'):
        return {'kind': 'input_group'}
    codes = actions.get(joaat(token), ())
    arts = {icon_art(code, screen) for code in codes}
    return {'kind': 'named_action', 'physical_codes': [hex(code) for code in sorted(codes)],
            'possible_art': sorted(art for art in arts if art is not None)}


def widget_paths(root):
    def walk(node, path):
        yield node, path
        ordinal = Counter()
        for child in node.children:
            if child.kind != 0:
                continue
            label = text_field(child, 'Name') or text_field(child, 'type') or child.name
            ordinal[label] += 1
            segment = label if ordinal[label] == 1 else f'{label}[{ordinal[label]}]'
            yield from walk(child, f'{path}/{segment}')
    return walk(root, text_field(root, 'Name') or root.name)


def page_sites(raw, glyphs, actions, style_routes):
    root = parse(raw)
    screen = text_field(root, 'Name') or root.name
    sites = {}
    for node, path in widget_paths(root):
        kind = text_field(node, 'type')
        if kind == 'UIIcon':
            value = text_field(node, 'IconToken')
            if isinstance(value, str) and EXPLICIT.fullmatch(value):
                sites[(path, 'explicit_icon')] = {'value': value, **token_evidence(value, glyphs, actions, screen)}
        hint = {field: text_field(node, field) for field in ('HintText', 'RawHintText')
                if node.find(field)}
        if hint:
            message = text_field(node, 'Message')
            visibility = text_field(node, 'HintVisible')
            sites[(path, 'behavior_hint')] = {'type': kind or node.name, 'text': hint,
                                               'message': message, 'default_visible': visibility,
                                               'possible_style_routes': style_routes.get(message, [])}
        member = node.find('MemberPath')
        setup = node.find('BindingSetup')
        if member and setup:
            target = text_field(member[0], 'Path')
            source = text_field(setup[0], 'Path')
            if isinstance(target, str) and target.rsplit('.', 1)[-1] in {
                'IconToken', 'HintText', 'RawHintText', 'HintVisible', 'primaryIcon', 'secondaryIcon',
                'primaryIconInputHintType', 'secondaryIconInputHintType',
            }:
                sites[(path, 'dynamic_binding')] = {'target': target, 'provider': source}
        if node.name != 'IconToken':
            value = node.text()
            if isinstance(value, str):
                tokens = [match[0] for match in INLINE.finditer(value)]
                if tokens:
                    sites[(path, 'inline_tokens')] = {'value': value,
                        'tokens': [{'token': token, **token_evidence(token, glyphs, actions, screen)} for token in tokens]}
    return screen, sites


def style_store(archive):
    raw = resource(archive, STYLE_STORE)
    if not raw.startswith(b'RBF0\0\0'):
        raise ValueError('Unexpected InputContextStyleStore header')
    root = parse(b'RBF0\xfb\xff\x01\x00' + raw[4:], width=4)
    styles, = root.find('Styles')
    result = defaultdict(list)
    for style in styles.find('Item'):
        name = text_field(style, 'key')
        actions, = style.find('Actions')
        for item in actions.find('Item'):
            message = item.find('Message')
            if not message:
                continue
            message_type = text_field(message[0], 'type')
            bindings = sorted({node.text() for node in item.walk()
                               if node.name in {'inputType', 'xInputType', 'yInputType', 'inputGroup'}
                               and isinstance(node.text(), str)})
            result[message_type].append({'style': name, 'inputs': bindings})
    return dict(result)


def movie_metadata(raw):
    if struct.unpack_from('<I', raw, 4)[0] != len(raw):
        raise ValueError('GFX file length differs from header')
    header_end = 8 + (5 + 4 * (raw[8] >> 3) + 7) // 8 + 4
    labels = [raw[start:start + length].split(b'\0', 1)[0].decode('ascii')
              for kind, start, length in glyph_tags(raw, header_end) if kind == 43]
    return {'name': labels[0] if labels else None,
            'uses_input_icon_renderer': b'rockstar.input_icons.InputIconV2' in raw,
            'updates_input_icon_config': b'updateInputIconConfiguration' in raw}


def locale_counts(raw):
    entries = text_entries(raw)
    if entries is None:
        return None
    return Counter(match[1].decode('ascii') for value in entries.values() for match in TEXT_TOKEN.finditer(value))


def audit(stock, candidate):
    with (
        stock.open('rb') as original,
        candidate.open('rb') as modified,
        mmap.mmap(original.fileno(), 0, access=mmap.ACCESS_READ) as base,
        mmap.mmap(modified.fileno(), 0, access=mmap.ACCESS_READ) as final,
    ):
        raw_slots = json.loads((HERE / 'native_keycap_art_slots.json').read_text(encoding='utf-8'))
        _, _, exported, _, _ = atlas_parts(resource(final, ATLAS))
        glyphs = {int(slot): art for slot, art in raw_slots.items() if int(slot) in exported}
        actions = action_codes(final)
        styles = style_store(final)
        counts = Counter()
        site_counts = {'stock': Counter(), 'candidate': Counter()}
        term_counts = {'stock': Counter(), 'candidate': Counter()}
        pages = []
        movies = []
        locale_changes = []
        unresolved = []
        for offset, parts in archive_resources(base):
            first = parts[0][2]
            identity = hex(offset)
            if first.startswith(b'RBF0'):
                counts['rbf_resources'] += 1
                if offset in KNOWN_UNHANDLED:
                    unresolved.append({'offset': identity, 'resource': KNOWN_UNHANDLED[offset], 'reason': 'legacy RBF variant'})
                    continue
                if offset == STYLE_STORE:
                    continue
                before = b''.join(part for _, _, part in parts)
                after = resource(final, offset)
                screen, old = page_sites(before, glyphs, actions, styles)
                updated_screen, new = page_sites(after, glyphs, actions, styles) if before != after else (screen, old)
                if not old and not new:
                    continue
                site_counts['stock'].update(category for _, category in old)
                site_counts['candidate'].update(category for _, category in new)
                sites = [{'path': path, 'category': category, 'stock': old.get((path, category)),
                          'candidate': new.get((path, category)),
                          'changed': old.get((path, category)) != new.get((path, category))}
                         for path, category in sorted(old.keys() | new.keys())]
                pages.append({'offset': identity, 'name': updated_screen, 'sites': sites})
            elif first.startswith(b'GFX*'):
                counts['gfx_resources'] += 1
                before = b''.join(part for _, _, part in parts)
                after = resource(final, offset)
                movies.append({'offset': identity, 'changed': before != after, **movie_metadata(after)})
            elif first[16:24] == PRD0:
                counts['prd0_resources'] += 1
                before = b''.join(part for _, _, part in parts)
                if b'~INPUT' not in before:
                    continue
                after = resource(final, offset)
                old = locale_counts(before)
                new = locale_counts(after) if before != after else old
                if old is None or new is None:
                    unresolved.append({'offset': identity, 'resource': 'PRD0', 'reason': 'unknown text index'})
                elif old or new:
                    counts['prd0_resources_with_indexed_prompts'] += 1
                    term_counts['stock'].update(old)
                    term_counts['candidate'].update(new)
                    if old != new:
                        locale_changes.append({'offset': identity, 'removed': dict(old - new), 'added': dict(new - old)})
    return {
        'scope': 'Aligned zlib streams and indexed PRD0 text in data.rpf. Dynamic provider outputs, gameplay scripts, and live visibility require separate evidence.',
        'stock_sha256': sha_file(stock), 'candidate_sha256': sha_file(candidate), 'counts': dict(counts),
        'rbf_prompt_site_counts': site_counts, 'prd0_token_counts': term_counts,
        'input_context_routes': styles, 'atlas_glyphs_read_back': glyphs,
        'pages': pages, 'movies': movies, 'locale_changes': locale_changes, 'unparsed_candidates': unresolved,
    }


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for argument in ('stock', 'candidate', 'report'):
        parser.add_argument(argument, type=Path)
    args = parser.parse_args()
    result = audit(args.stock, args.candidate)
    args.report.write_text(json.dumps(result, indent=2, ensure_ascii=False) + '\n', encoding='utf-8')
    print(len(result['pages']), 'RBF prompt-bearing pages,', len(result['movies']), 'movies,',
          len(result['locale_changes']), 'PRD0 resources with comparison changes')
