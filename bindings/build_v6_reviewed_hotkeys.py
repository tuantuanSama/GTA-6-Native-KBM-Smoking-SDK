"""Give two reviewed default-layout actions independent digital sources."""

import argparse
import json
from pathlib import Path
import shutil
import struct
from tempfile import TemporaryDirectory

from build_v6_reviewed_bindings import digest, indexed
from native_action_archive import ActionTable, spans, u32
from native_contexts import contexts, resource
from replace_default_controller_sources import compact_logical_keys, dictionary_capacity, encode_candidate


BASELINE = '6a24284380ace01e34a3eba62d3acaaa44b4b7cac90b6f2b89e2c84e24154386'
CONTEXT = 0x8eb0cfeb
ACTIONS = {0xc231bb0f: (0x42, 0x201b, 2), 0x28ca46bf: (0x50, 0x201c, 1)}


def rows(table):
    logical, physical = (table.dictionary(i) for i in (6, 2))
    return {at: (u32(table.blocks[21], at), u32(table.blocks[21], at + 4),
                 table.chain(u32(table.blocks[21], at + 8), logical, physical))
            for at in range(0, len(table.blocks[21]), 12)}


def check_alternates(baseline, table, mappings):
    data = contexts(resource(baseline, 0x957000))
    scopes = {CONTEXT}
    while True:
        parents = {key for key, context in data.items() if scopes.intersection(context['lists'].get('0xa0', ()))}
        if parents <= scopes:
            break
        scopes |= parents
    actions = {action for key in scopes for action in data[key]['lists'].get('0x20', ())}
    if not ACTIONS.keys() <= actions:
        raise ValueError('The reviewed context does not subscribe to both actions')
    for at, layout in table.selected_actions().items():
        action, _, chain = mappings[at]
        if 'standard' in layout and action in actions and any(code in (0x4a, 0x4b, 0x4c) for code, _ in chain):
            raise ValueError(f'Alternate key collides in a subscribed context: {action:#x}')


def add_sources(table, raw):
    physical, logical = (table.dictionary(i) for i in (2, 6))
    gp, gl = (dictionary_capacity(table, i) for i in (2, 6))
    ids = {}
    for _, code, _ in ACTIONS.values():
        if any(u32(row, 4) == code for row in physical.values()):
            raise ValueError(f'Source already registered: {code:#x}')
        name = next((key for key in range(0xfe020001, 0xfe030001, 128)
                     if key not in physical and key not in logical and struct.pack('<I', key) not in raw
                     and sum((other >> 7) % gp == (key >> 7) % gp for other in physical) < 16
                     and sum((other >> 7) % gl == (key >> 7) % gl for other in logical) < 16), None)
        if name is None:
            raise ValueError('No source dictionary bucket available')
        at = len(table.blocks[16])
        table.blocks[16].extend(struct.pack('<III', name, 0, 0))
        physical[name] = struct.pack('<III', name, code, 0xf000)
        logical[name] = struct.pack('<IIIIQ', name, 0, 1, 1, (at << 20) | 16)
        ids[code] = name
    table.put_dictionary(2, physical, gp)
    table.put_dictionary(6, logical, gl)
    return ids


def build(baseline, index, output):
    if output.exists() or digest(baseline) != BASELINE:
        raise ValueError('Expected a fresh output directory and the reviewed installed baseline')
    frames = list(spans(baseline))
    raw = b''.join(data for _, _, data in frames)
    table = ActionTable(raw)
    original = rows(table)
    selected = table.selected_actions()
    check_alternates(baseline, table, original)
    wanted = dict(original)
    offsets = {}
    for action, (stock, code, count) in ACTIONS.items():
        found = [at for at, membership in selected.items() if 'standard' in membership and original[at][0] == action]
        if len(found) != count or any(set(selected[at]) != {'standard'}
                                      or original[at][1:] != (0x96d04da8, ((stock, 0),)) for at in found):
            raise ValueError(f'Changed action row or layout sharing: {action:#x}')
        offsets[action] = found
        for at in found:
            wanted[at] = (action, original[at][1], ((code, 0),))
    sources = add_sources(table, raw)
    for found in offsets.values():
        for at in found:
            struct.pack_into('<I', table.blocks[21], at + 8, sources[wanted[at][2][0][0]])
    compact_logical_keys(table)
    revised, encoded = encode_candidate(table, frames)
    old_index = indexed(index)
    prefix = 'native-reviewed-hotkeys'
    fixed = [(position, size) for position, size, _ in frames]
    with TemporaryDirectory(dir=output.parent) as temp:
        stage = Path(temp) / output.name
        stage.mkdir()
        archive = stage / f'{prefix}.rpf'
        shutil.copyfile(baseline, archive)
        with archive.open('r+b') as handle:
            for pos, data in encoded:
                handle.seek(pos)
                handle.write(data)
        actual = list(spans(archive))
        reread = b''.join(data for _, _, data in actual)
        if (reread != revised or [(pos, size) for pos, size, _ in actual] != fixed
                or digest(archive, fixed) != digest(baseline, fixed)):
            raise ValueError('Mismatched fixed archive frame readback')
        checked = ActionTable(reread)
        if checked.selected_actions() != selected or rows(checked) != wanted:
            raise ValueError('Unexpected gesture, layout or physical source changes')

        new_index = []
        expected = dict(old_index)
        for action, (key, code, _) in ACTIONS.items():
            if old_index.get(action) != f'-\t{key:x}\t-':
                raise ValueError(f'Expected the baseline default cap for {action:#x}')
            expected[action] = f'-\t{code:x}\t-'
        for line in index.splitlines():
            name = line.split('\t', 1)[0]
            if name in (f'INPUTHC_0x{action:08x}' for action in ACTIONS):
                action = int(name.removeprefix('INPUTHC_0x'), 16)
                line = f'{name}\t{expected[action]}'
            new_index.append(line)
        text = '\n'.join(new_index) + '\n'
        if indexed(text) != expected:
            raise ValueError('Prompt index changed outside the two reviewed actions')
        (stage / f'{prefix}.tsv').write_text(text, encoding='ascii', newline='\n')
        report = {'archive_sha256': digest(archive), 'baseline_sha256': BASELINE,
                  'frames': fixed, 'verified_default_offsets': {hex(a): list(map(hex, offsets[a])) for a in offsets},
                  'verified_other_layouts_unchanged': True, 'live_tested': False}
        (stage / f'{prefix}.json').write_text(json.dumps(report, indent=2) + '\n', encoding='utf-8')
        stage.rename(output)
    print(json.dumps(report))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('baseline', 'index', 'output'):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    build(args.baseline, args.index.read_text(encoding='ascii'), args.output)
