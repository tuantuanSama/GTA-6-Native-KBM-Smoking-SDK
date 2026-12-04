"""Set the Ctrl glyph on explicit Back prompts in the native UI archive."""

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

from native_action_archive import compress
from native_ui_archive import (
    ATLAS, MAP_HINTS, SHOP, archive_ui_pages, atlas_keycaps, check_unchanged,
    child, chunks, purchase_scope, resource, sha_file,
)
from rbf import parse


BACK_MESSAGE = 'rage__fwuiInputMessageBack'
CTRL_TOKEN = '~INPUT_40~'
CANCEL_ACTION = re.compile(
    r'^~?(INPUT_(?:GAME_MENU|FRONTEND|MAP_MENU)_CANCEL)(?:\|PromptId=\1)?~?$'
)
MAP_BACK = bytes.fromhex('d2241f140300002463d6')
MAP_CTRL = bytes.fromhex('d2241f140300002428d6')
GLYPH_PREFIX = b'platform_xbsx.input_icons.Main_Button_'


def get(node, field):
    matches = node.find(field)
    return matches[0].text() if matches else None


def inspect_page(raw):
    if not any(name in raw for name in (b'InputMessageBack', b'MENU_CANCEL', b'FRONTEND_CANCEL')):
        return None
    try:
        root = parse(raw)
    except (ValueError, IndexError, KeyError, AssertionError):
        return None
    return root


def patch_page(raw, root):
    patched = bytearray(raw)
    replaced = []
    for node in root.walk():
        token = get(node, 'IconToken')
        if get(node, 'type') != 'UIIcon' or not isinstance(token, str):
            continue
        matched = CANCEL_ACTION.fullmatch(token)
        if not matched:
            continue
        payload = child(child(node, 'IconToken'), '#data')
        end = payload.data_at + len(payload.val)
        assert raw[payload.data_at:end] == payload.val
        patched[payload.data_at:end] = CTRL_TOKEN.encode().ljust(len(payload.val), b'\0')
        replaced.append({'name': get(node, 'Name'), 'action': matched[1], 'offset': payload.data_at})
    updated = bytes(patched)
    if replaced:
        offsets = {item['offset'] for item in replaced}
        tokens = [child(node, '#data') for node in parse(updated).walk() if node.name == 'IconToken']
        assert offsets <= {node.data_at for node in tokens if node.val.startswith(CTRL_TOKEN.encode() + b'\0')}
    return updated, replaced


def glyph_tags(movie, offset):
    while offset < len(movie):
        tag, = struct.unpack_from('<H', movie, offset)
        size = tag & 63
        payload = offset + 2
        if size == 63:
            size, = struct.unpack_from('<I', movie, payload)
            payload += 4
        yield tag >> 6, payload, size
        offset = payload + size
        if tag >> 6 == 0:
            break


def backspace_keycap(movie):
    assert movie.startswith(b'GFX')
    start = 8 + (5 + 4 * (movie[8] >> 3) + 7) // 8 + 4
    tags = tuple(glyph_tags(movie, start))
    exports, = (movie[start:start + size] for kind, start, size in tags if kind == 56)

    def labels(slot):
        label = GLYPH_PREFIX + str(slot).encode() + b'\0'
        assert exports.count(label) == 1
        start = exports.index(label)
        symbol = exports[start - 2:start]
        offset, size = next((at, n) for kind, at, n in tags if kind == 39 and movie[at:at + 2] == symbol)
        return [offset + field + 3 for kind, field, n in glyph_tags(movie[offset:offset + size], 4)
                if kind == 26 and n == 6]

    back, ctrl = labels(89), labels(40)
    assert [struct.unpack_from('<H', movie, at)[0] for at in back] == [204, 205, 224]
    assert [struct.unpack_from('<H', movie, at)[0] for at in ctrl] == [204, 205, 251]
    return movie[:back[-1]] + movie[ctrl[-1]:ctrl[-1] + 2] + movie[back[-1] + 2:]


def build(source, output, report):
    if source.resolve() == output.resolve() or output.exists():
        raise ValueError('Choose a new output archive')
    planned = {}
    rows = []
    automatic = Counter()
    with source.open('rb') as original, mmap.mmap(original.fileno(), 0, access=mmap.ACCESS_READ) as src:
        atlas_movie = resource(src, ATLAS)
        atlas = atlas_keycaps(atlas_movie)
        assert atlas['shop_back']['symbol'] == 40
        planned[ATLAS] = backspace_keycap(atlas_movie)
        map_movie = resource(src, MAP_HINTS)
        assert map_movie.count(MAP_BACK) == 1 and MAP_CTRL not in map_movie
        planned[MAP_HINTS] = map_movie.replace(MAP_BACK, MAP_CTRL, 1)
        for offset, raw in archive_ui_pages(src):
            root = inspect_page(raw)
            if root is None:
                continue
            label = get(root, 'Name') or get(root, 'Id') or root.name
            pending = sum(
                get(node, 'Message') == BACK_MESSAGE and get(node, 'HintVisible') is not False
                for node in root.walk()
            )
            if pending:
                automatic[label] += pending
            revised, replaced = patch_page(raw, root)
            if replaced:
                planned[offset] = revised
                rows.append({'resource': hex(offset), 'screen': label, 'icons': replaced})
        shop = purchase_scope(resource(src, SHOP), scoped=True)

        edits = []
        for offset, revised in planned.items():
            pos = 0
            for addr, length, raw in chunks(src, offset):
                part = revised[pos:pos + len(raw)]
                pos += len(raw)
                if part != raw:
                    edits.append((addr, compress(part, length)))
            assert pos == len(revised)

        fd, temporary = tempfile.mkstemp(dir=output.parent, suffix='.partial')
        os.close(fd)
        partial = Path(temporary)
        try:
            shutil.copyfile(source, partial)
            with partial.open('r+b') as f, mmap.mmap(f.fileno(), 0) as dst:
                for addr, updated in edits:
                    dst[addr:addr + len(updated)] = updated
                for offset, expected in planned.items():
                    assert resource(dst, offset) == expected
                check_unchanged(src, dst, [(addr, len(updated)) for addr, updated in edits])
            os.replace(partial, output)
        finally:
            partial.unlink(missing_ok=True)

    summary = {
        'source_sha256': sha_file(source),
        'output_sha256': sha_file(output),
        'ctrl_atlas': atlas['shop_back'],
        'keyboard_backspace_atlas': {'resource': hex(ATLAS), 'alias': 89, 'artwork_from': 40,
                                   'scope': 'Separate keyboard Backspace artwork. Standard B (31) and Escape (99) glyphs remain intact.'},
        'compressed_frames_changed': len(edits),
        'scripted_map': {'resource': hex(MAP_HINTS), 'previous_symbol': 99, 'symbol': 40},
        'shop': shop,
        'explicit_cancel_icons': rows,
        'generated_back_prompts': dict(sorted(automatic.items())),
        'verification': 'Fixed-size archive and unrelated bytes verified. Generated keycaps and button behavior have not been exercised in game.',
    }
    report.write_text(json.dumps(summary, indent=2, ensure_ascii=False) + '\n', encoding='utf8')
    print(summary['output_sha256'], len(rows), 'explicit Cancel resources', flush=True)


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument('source', type=Path)
    cli.add_argument('output', type=Path)
    cli.add_argument('report', type=Path)
    args = cli.parse_args()
    build(args.source, args.output, args.report)
