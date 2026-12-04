"""Add independently remappable native input sources to a verified profile."""
import argparse
import hashlib
import json
from mmap import ACCESS_READ, mmap
from pathlib import Path
import shutil
import struct
import zlib

from native_action_archive import ActionTable, action_hash, compress, spans, u32
from export_native_prompt_index import build as build_index
from native_ui_archive import check_unchanged, resource


SOURCES = {'INPUT_CONTEXT': 0x2011, 'INPUT_ENTER': 0x2012, 'INPUT_VEH_EXIT': 0x2012}
BASELINE_SHA = '5b82294c568843f9e517edfbfb70f6440a483a51b756596edf6910105e44898d'
# Independent of spans(): these are the fixed DirectStorage requests made by the title.
INDEXED_FRAMES = ((0x94b000, 11935, 65536), (0x94dea0, 32571, 59144))


def read_indexed_frames(archive):
    with archive.open('rb') as handle:
        for at, size, raw_size in INDEXED_FRAMES:
            handle.seek(at)
            packed = handle.read(size)
            assert len(packed) == size
            decoder = zlib.decompressobj()
            raw = decoder.decompress(packed, raw_size + 1)
            if not decoder.eof or decoder.unused_data or decoder.unconsumed_tail or len(raw) != raw_size:
                raise ValueError(f'Invalid indexed zlib stream at {at:#x} ({size} -> {raw_size} bytes)')
            yield raw


def active_logical_keys(table):
    return {u32(table.blocks[21], at + 8) for at in range(0, len(table.blocks[21]), 12)}


def has_external_reference(key, blob, contexts):
    token = struct.pack('<I', key)
    return blob.count(token) != 1 or token in contexts


def add_sources(table, contexts):
    logical, physical = table.dictionary(6), table.dictionary(2)
    groups = u32(table.blocks[17], 0x20)
    active = active_logical_keys(table)
    before = table.build()
    refs = {key: set(table.array(row, 8, 16, 12)) for key, row in logical.items()}
    # These two inactive chains have exclusive pool records. Reuse those
    # records instead of shifting every subsequent section in the archive.
    unused = (0xca00c365, 0xc62a039c)
    extension = {}
    for code, key in zip(sorted(set(SOURCES.values())), unused, strict=True):
        assert key not in active and not has_external_reference(key, before, contexts)
        assert not refs[key].intersection(
            set().union(*(positions for other, positions in refs.items() if other != key)))
        at = min(refs[key])
        # A logical key's bytes can also name its one physical entry, so
        # both hash-table lookups resolve back to the same private source.
        physical_key = key
        if physical_key in physical or sum((other >> 7) % groups == (key >> 7) % groups
                                           for other in physical) >= 16:
            physical_key = next(candidate for candidate in range(0xfc000001, 0xfc010001, 128)
                                if candidate not in physical and sum((other >> 7) % groups == (candidate >> 7) % groups
                                                                     for other in physical) < 16)
        physical[physical_key] = struct.pack('<III', physical_key, code, 0xf000)
        struct.pack_into('<III', table.blocks[16], at, physical_key, 0, 0)
        logical[key] = struct.pack('<IIIIQ', key, 0, 1, 1, (at << 20) | 16)
        extension[code] = key
    table.put_dictionary(2, physical, groups)
    table.put_dictionary(6, logical, u32(table.blocks[17], 0x30))
    return extension


def clear_unreferenced_sources(table, contexts):
    blob = table.build()
    logical = table.dictionary(6)
    active = active_logical_keys(table)
    # Remove only dictionary entries whose key appears nowhere except its own record.
    # This makes the resource fit without shifting either compressed stream.
    stale = [key for key in logical if key not in active and not has_external_reference(key, blob, contexts)]
    for key in stale:
        del logical[key]
    table.put_dictionary(6, logical, u32(table.blocks[17], 0x30))
    kept = {at for row in logical.values() for at in table.array(row, 8, 16, 12)}
    pool = table.blocks[16]
    assert len(pool) % 12 == 0
    for at in set(range(0, len(pool), 12)) - kept:
        pool[at:at + 12] = bytes(12)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('baseline', 'report', 'output', 'index'):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    if args.output.exists() or args.index.exists():
        parser.error('output paths must not exist')
    with args.baseline.open('rb') as handle:
        if hashlib.file_digest(handle, 'sha256').hexdigest() != BASELINE_SHA:
            parser.error('wrong baseline archive')
    report = json.loads(args.report.read_text(encoding='utf-8-sig'))
    frames = list(spans(args.baseline))
    assert [(at, size, len(raw)) for at, size, raw in frames] == list(INDEXED_FRAMES)
    baseline = b''.join(read_indexed_frames(args.baseline))
    assert hashlib.sha256(baseline).hexdigest() == report['candidate_psin_sha256']
    table = ActionTable(baseline)
    selected = table.selected_actions()
    old_logical, old_physical = table.dictionary(6), table.dictionary(2)
    with args.baseline.open('rb') as handle, mmap(handle.fileno(), 0, access=ACCESS_READ) as data:
        contexts = resource(data, 0x957000)
    extension = add_sources(table, contexts)
    rows = {int(row['action_table_offset'], 0): row for row in report['bindings']}
    changed = {}
    for offset in selected:
        row = rows.get(offset)
        if not row or row['action'] not in SOURCES:
            continue
        action = row['action']
        assert action not in changed and u32(table.blocks[21], offset) == action_hash(action)
        assert u32(table.blocks[21], offset + 4) == int(row['gesture'], 0)
        old_source = u32(table.blocks[21], offset + 8)
        assert table.chain(old_source, old_logical, old_physical) == ((ord('F'), 0),)
        code = SOURCES[action]
        struct.pack_into('<I', table.blocks[21], offset + 8, extension[code])
        row['physical_code'] = hex(code)
        changed[action] = offset
    assert set(changed) == set(SOURCES)
    clear_unreferenced_sources(table, contexts)
    data = table.build()
    encoded = []
    cursor = 0
    for offset, size, raw_size in INDEXED_FRAMES:
        encoded.append((offset, compress(data[cursor:cursor + raw_size], size)))
        cursor += raw_size
    assert cursor == len(data)
    shutil.copyfile(args.baseline, args.output)
    with args.output.open('r+b') as handle:
        for offset, packed in encoded:
            handle.seek(offset)
            handle.write(packed)
    readback = b''.join(read_indexed_frames(args.output))
    assert readback == data
    with args.baseline.open('rb') as handle, args.output.open('rb') as candidate, \
            mmap(handle.fileno(), 0, access=ACCESS_READ) as old_bytes, \
            mmap(candidate.fileno(), 0, access=ACCESS_READ) as new_bytes:
        check_unchanged(old_bytes, new_bytes, [(offset, size) for offset, size, _ in INDEXED_FRAMES])
    check = ActionTable(readback)
    assert check.selected_actions() == selected
    logical, physical = check.dictionary(6), check.dictionary(2)
    before = ActionTable(baseline)
    for offset in range(0, len(check.blocks[21]), 12):
        old, new = before.blocks[21][offset:offset + 12], check.blocks[21][offset:offset + 12]
        assert old[:8] == new[:8]
        row = rows.get(offset)
        if row and row['action'] in changed:
            assert check.chain(u32(new, 8), logical, physical) == ((SOURCES[row['action']], 0),)
        else:
            assert new == old
            assert check.chain(u32(new, 8), logical, physical) == before.chain(u32(old, 8), old_logical, old_physical)
    index, _ = build_index(args.output, report)
    for name, code in SOURCES.items():
        assert f'{name}\t{code:x}' in index.splitlines()
    with args.index.open('x', encoding='ascii', newline='\n') as handle:
        handle.write(index)
    print(f'verified {len(changed)} changed records and {len(check.blocks[21]) // 12 - len(changed)} unchanged records')
    print('verified both exact indexed zlib requests; all bytes outside them unchanged')


if __name__ == '__main__':
    main()
