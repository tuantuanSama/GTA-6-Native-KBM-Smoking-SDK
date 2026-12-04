"""Build the runtime prompt index from the verified native archive bindings."""

import argparse
from collections import defaultdict
import json
from mmap import ACCESS_READ, mmap
from pathlib import Path
from struct import unpack_from

from native_action_archive import ActionTable, action_hash, spans, u32
from native_ui_archive import resource


LAYOUTS = ('experimental', 'standard', 'left-handed')
OPTION_CHAIN_LENGTHS = {
    'INPUT_SPECIAL_ABILITY': (2, 1, 1),
    'INPUT_MINIGAME_ARCADE_SURVIVOR_MEDKIT': (2, 2, 1),
}
INPUT_CONTEXTS = 0x957000
FRONTEND_DIRECTION_SOURCES = {
    frozenset((0x25, 0x27, 0x2004)),
    frozenset((0x26, 0x28, 0x2005)),
    frozenset((0x25, 0x26, 0x27, 0x28)),
    frozenset((0x25, 0x26, 0x27, 0x28, 0x2004, 0x2005)),
}


def option_chains(name, variants):
    lengths = OPTION_CHAIN_LENGTHS.get(name)
    if lengths is None or not (variants[0] == variants[1] == variants[2]):
        return None
    chains = {len(chain): chain for chain in variants[0]}
    if set(chains) != {1, 2} or len(variants[0]) != 2 or chains[1] != chains[2][:1]:
        return None
    return [chains[length] for length in lengths]


def group_bindings(archive, single_sources):
    with archive.open('rb') as handle, mmap(handle.fileno(), 0, access=ACCESS_READ) as data:
        contexts = resource(data, INPUT_CONTEXTS)
    section, size = unpack_from('<II', contexts, 0x18)
    count, capacity, reference = unpack_from('<IIQ', contexts, 0x98)
    if contexts[:4] != b'PSIN' or section != 0xf1dd9f84 or count != capacity or reference != 2 or size != 32 * count:
        raise ValueError('Unknown input-group metadata in the action contexts')
    group_hashes = set()
    for offset in range(0xb0, 0xb0 + size, 32):
        group, *fields = unpack_from('<8I', contexts, offset)
        length = fields.pop()
        if group in group_hashes or not 1 <= length <= len(fields) or any(fields[length:]):
            raise ValueError(f'Invalid input group {group:08x}')
        group_hashes.add(group)
        codes = tuple(single_sources.get(action) for action in fields[:length])
        if None in codes or len(set(codes)) != len(codes):
            continue
        # Front-end directions can expose both arrows and keyboard axes.
        if len(codes) == 2 or frozenset(codes) in FRONTEND_DIRECTION_SOURCES:
            yield f'INPUTHC_0x{group:08x}\tgroup\t' + ','.join(f'{code:x}' for code in codes)


def build(archive, report):
    table = ActionTable(b''.join(raw for _, _, raw in spans(archive)))
    selected = table.selected_actions()
    logical, physical = table.dictionary(6), table.dictionary(2)
    actions = defaultdict(lambda: [set() for _ in LAYOUTS])
    reported = {action_hash(row['action']): row['action'] for row in report['bindings']}
    for offset, layouts in selected.items():
        name = reported.get(u32(table.blocks[21], offset))
        if name is None:
            continue
        source = u32(table.blocks[21], offset + 8)
        chain = tuple(code for code, _ in table.chain(source, logical, physical))
        for layout in layouts:
            actions[name][LAYOUTS.index(layout)].add(chain)

    native = {int(code, 0) for row in report['bindings'] for code, _ in
              row.get('physical_sources', [[row['physical_code'], 0]])}
    lines = []
    uncertain = {}
    single_sources = {}
    for name, variants in sorted(actions.items()):
        options = option_chains(name, variants)
        if options is not None:
            columns = [','.join(format(code, 'x') for code in codes) for codes in options]
            lines.append('\t'.join((name, 'option', *columns)))
            continue
        resolved = []
        for chains in variants:
            codes = next(iter(chains)) if len(chains) == 1 else ()
            resolved.append(codes if len(codes) <= 6 and set(codes) <= native else ())
        if any(resolved):
            columns = [','.join(format(code, 'x') for code in codes) or '-' for codes in resolved]
            if columns[0] == columns[1] == columns[2]:
                columns = columns[:1]
                if len(resolved[0]) == 1:
                    single_sources[action_hash(name)] = resolved[0][0]
            lines.append('\t'.join((name, *columns)))
        if not all(resolved):
            uncertain[name] = {layout: sorted(chains) for layout, chains, codes in zip(LAYOUTS, variants, resolved)
                               if not codes}
    lines.extend(group_bindings(archive, single_sources))
    return '\n'.join(lines) + '\n', uncertain


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('archive', 'report', 'index', 'unresolved'):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    bindings = json.loads(args.report.read_text(encoding='utf-8-sig'))
    index, unresolved = build(args.archive, bindings)
    with args.index.open('x', encoding='ascii', newline='\n') as output:
        output.write(index)
    args.unresolved.write_text(json.dumps(unresolved, indent=2) + '\n', encoding='utf-8')
    groups = index.count('\tgroup\t')
    print(f'{len(index.splitlines()) - groups} dynamic actions, {groups} groups, '
          f'{len(unresolved)} actions with ambiguous or missing sources')
