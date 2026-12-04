"""Correct separate horn and nitrous keyboard prompts in the locale settings records."""

import argparse
from collections import defaultdict
import json
import mmap
import os
from pathlib import Path
import struct
import shutil
import tempfile
import zlib

from native_action_archive import compress, joaat
from native_localized_keycaps import PRD0, TEXT_DATA, TEXT_INDEX, VIRTUAL_BASE, archive_resources, text_entries
from native_prompt_archive import action_codes
from native_ui_archive import check_unchanged, resource, sha_file


HINT = 0xA57F558F
HORN_NITROUS = 0x6EF068B2
CTRL = '~INPUT_40~'
SHIFT = '~INPUT_16~'


def record_locations(raw, strings):
    descriptor = struct.unpack_from('<Q', raw, 56)[0] - VIRTUAL_BASE
    count = struct.unpack_from('<H', raw, 76)[0]
    blocks = list(struct.iter_unpack('<IIQ', raw[descriptor:descriptor + 16 * count]))
    text_block, index_block, names_block = (next(index for index, block in enumerate(blocks, 1) if block[0] == kind)
                                             for kind in (TEXT_DATA, TEXT_INDEX, 0x101))
    _, text_size, text_pointer = blocks[text_block - 1]
    _, index_size, index_pointer = blocks[index_block - 1]
    _, names_size, names_pointer = blocks[names_block - 1]
    text_at = text_pointer - VIRTUAL_BASE
    index_at = index_pointer - VIRTUAL_BASE
    names_at = names_pointer - VIRTUAL_BASE
    refs = defaultdict(list)
    for location in range(index_at + 8, index_at + index_size, 16):
        ref = struct.unpack_from('<Q', raw, location)[0]
        assert ref & 0xfffff == text_block and text_at + (ref >> 20) in strings
        refs[text_at + (ref >> 20)].append(location)
    ids = {}
    for key, flags, ref in struct.iter_unpack('<IIQ', raw[names_at:names_at + names_size]):
        if not key or flags or (ref & 0xfffff) != index_block:
            continue
        where = index_at + (ref >> 20) + 8
        assert index_at + 8 <= where < index_at + index_size and (where - index_at) % 16 == 8
        assert key not in ids
        address = text_at + (struct.unpack_from('<Q', raw, where)[0] >> 20)
        ids[key] = (where, address)
    return ids, refs, text_block, text_at, text_size


def replacement(term, before):
    text = before.decode('utf-8')
    if term == HINT:
        if text.count(CTRL) != 1:
            raise ValueError('Unexpected nitrous activation-style text')
        return text.replace(CTRL, SHIFT).encode('utf-8')
    if not text.startswith(CTRL) or text.count('/') != 1:
        raise ValueError('Unexpected combined horn and nitrous text')
    horn, nitrous = text.split('/')
    leading = nitrous[:len(nitrous) - len(nitrous.lstrip())]
    return f'{horn}/{leading}{SHIFT} {nitrous.lstrip()}'.encode('utf-8')


def patch_text(raw, strings, locations):
    ids, refs, text_block, text_at, text_size = locations
    changed = {ids[key][0]: replacement(key, strings[ids[key][1]]) for key in (HINT, HORN_NITROUS)}
    revised = bytearray(raw)
    occupied = bytearray(bool(byte) for byte in raw[text_at:text_at + text_size])
    for address, rows in refs.items():
        offset = address - text_at
        width = len(strings[address]) + 1
        occupied[offset:offset + width] = bytes([not all(row in changed for row in rows)]) * width

    wanted = {}
    for key in (HINT, HORN_NITROUS):
        location, address = ids[key]
        value = changed[location]
        offset = address - text_at
        width = len(value) + 1
        padding = bytes(width)
        if offset + width > text_size or occupied[offset:offset + width] != padding:
            offset = occupied.find(padding)
        if offset < 0:
            raise ValueError(f'No vacant text extent for locale record {key:#x}')
        occupied[offset:offset + width] = bytes([1]) * width
        revised[text_at + offset:text_at + offset + width] = value + b'\0'
        struct.pack_into('<Q', revised, location, (offset << 20) | text_block)
        wanted[key] = {'before': strings[address].decode('utf-8'), 'after': value.decode('utf-8')}

    revised = bytes(revised)
    updated_strings = text_entries(revised)
    updated_ids, _, _, _, _ = record_locations(revised, updated_strings)
    assert ids.keys() == updated_ids.keys()
    before = {key: strings[address] for key, (_, address) in ids.items()}
    after = {key: updated_strings[address] for key, (_, address) in updated_ids.items()}
    assert after == before | {key: data['after'].encode('utf-8') for key, data in wanted.items()}
    return revised, {hex(key): data for key, data in wanted.items()}


def exact_streams(parts, revised, *, try_unsplit=False):
    edits = []
    cursor = 0
    for address, size, previous in parts:
        part = revised[cursor:cursor + len(previous)]
        cursor += len(previous)
        if part != previous:
            try:
                encoded = compress(part, size)
            except ValueError:
                if not try_unsplit:
                    raise
                encoded = compress(part, size, blocksplitting=False)
            edits.append((address, encoded))
    assert cursor == len(revised)
    return edits


def build(source, output):
    if output.exists() or source.resolve() == output.resolve():
        raise ValueError('Choose a new output path')
    report = []
    edits = []
    with source.open('rb') as handle, mmap.mmap(handle.fileno(), 0, access=mmap.ACCESS_READ) as before:
        actions = action_codes(before)
        assert actions[joaat('INPUT_VEH_HORN')] == {0xA2}
        assert actions[joaat('INPUT_VEH_QUICK_ABILITY_TAP')] == {0xA0}
        assert actions[joaat('INPUT_VEH_QUICK_ABILITY_HOLD')] == {0xA0}
        for offset, parts in archive_resources(before):
            if parts[0][2][16:24] != PRD0:
                continue
            raw = b''.join(part for _, _, part in parts)
            if CTRL.encode() not in raw or not all(struct.pack('<I', key) in raw for key in (HINT, HORN_NITROUS)):
                continue
            strings = text_entries(raw)
            locations = record_locations(raw, strings)
            assert {HINT, HORN_NITROUS} <= locations[0].keys()
            revised, details = patch_text(raw, strings, locations)
            edits.extend(exact_streams(parts, revised))
            report.append((offset, revised, details))
        if len(report) != 13:
            raise ValueError(f'Expected 13 nitrous-settings locale resources, found {len(report)}')

        fd, name = tempfile.mkstemp(dir=output.parent, suffix='.partial')
        os.close(fd)
        partial = Path(name)
        try:
            shutil.copyfile(source, partial)
            with partial.open('r+b') as handle, mmap.mmap(handle.fileno(), 0) as after:
                for address, encoded in edits:
                    after[address:address + len(encoded)] = encoded
                    assert zlib.decompress(after[address:address + len(encoded)]) == zlib.decompress(encoded)
                for offset, revised, _ in report:
                    assert resource(after, offset) == revised
                check_unchanged(before, after, [(address, len(encoded)) for address, encoded in edits])
            os.replace(partial, output)
        finally:
            partial.unlink(missing_ok=True)
    return {'archive_sha256': sha_file(output),
            'locales': [{'offset': hex(offset), 'records': details} for offset, _, details in report]}


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    for argument in ('source', 'output', 'report'):
        cli.add_argument(argument, type=Path)
    args = cli.parse_args()
    state = build(args.source, args.output)
    args.report.write_text(json.dumps(state, ensure_ascii=False, indent=2) + '\n', encoding='utf-8')
    print(len(state['locales']), 'locale resources with corrected nitrous settings keycaps')
