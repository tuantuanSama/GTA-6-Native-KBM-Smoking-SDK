"""Export unambiguous selected-layout sources to VIctory's prompt index."""

import argparse
from collections import defaultdict
import json
from pathlib import Path

from native_action_archive import ActionTable, action_hash, spans, u32


def export(archive, report):
    rows = json.loads(report.read_text(encoding='utf-8-sig'))['bindings']
    names = {action_hash(row['action']): row['action'] for row in rows}
    if len(names) != len({row['action'] for row in rows}):
        raise ValueError('The native action report has colliding hashes')
    table = ActionTable(b''.join(raw for _, _, raw in spans(archive)))
    logical, physical = table.dictionary(6), table.dictionary(2)
    sources = defaultdict(set)
    for offset in table.selected_actions():
        action = u32(table.blocks[21], offset)
        if action not in names:
            continue
        source = u32(table.blocks[21], offset + 8)
        sources[action].update(code for code, _ in table.chain(source, logical, physical))
    for row in rows:
        offset = int(row['action_table_offset'], 16)
        expected = int(row['physical_code'], 16), row['flags']
        source = u32(table.blocks[21], offset + 8)
        if (u32(table.blocks[21], offset) != action_hash(row['action'])
                or table.chain(source, logical, physical) != (expected,)):
            raise ValueError(f'Binding report does not match archive at {offset:#x}')
    mapped = []
    for action, codes in sources.items():
        if len(codes) == 1 and next(iter(codes)) < 0x3000:
            mapped.append((names[action], next(iter(codes))))
    return sorted(mapped)


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    for field in ('archive', 'report', 'output'):
        cli.add_argument(field, type=Path)
    args = cli.parse_args()
    bindings = export(args.archive, args.report)
    args.output.write_text(''.join(f'{name}\t{code:x}\n' for name, code in bindings), encoding='ascii')
    print(len(bindings), 'native prompt actions from the archive readback')
