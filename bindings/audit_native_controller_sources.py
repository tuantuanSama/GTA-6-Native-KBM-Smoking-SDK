"""Inventory controller sources remaining in the candidate's selected action layouts."""

import argparse
import json
import re
from collections import defaultdict
from pathlib import Path

from native_action_archive import joaat, u32
from native_action_coverage import read_table, source_codes


RUNTIME_PROMPT = re.compile(r'victory_game::prompts::native: native prompt resolution token="([^"]*)"')
NAMED_ACTION = re.compile(r'(?:^|~)(INPUT_[A-Z0-9_]+)(?=$|[~|])')


def runtime_action_names(logs):
    sources = defaultdict(dict)
    for log in logs:
        with log.open(encoding='utf-8-sig', errors='replace') as lines:
            for line_number, line in enumerate(lines, 1):
                match = RUNTIME_PROMPT.search(line)
                if not match:
                    continue
                for name in NAMED_ACTION.findall(match[1]):
                    evidence = sources[joaat(name)].setdefault(name, {})
                    evidence.setdefault(str(log), line_number)
    return sources


def audit(archive, symbol_index, prompt_logs=(), include_all_sources=False):
    index = {int(action['hash'], 16): action for action in symbol_index['actions']}
    runtime_names = runtime_action_names(prompt_logs)
    table, digest = read_table(archive)
    logical, physical = table.dictionary(6), table.dictionary(2)
    selected = table.selected_actions()
    remaining = []
    all_records = []
    for offset, layouts in sorted(selected.items()):
        action = u32(table.blocks[21], offset)
        source = u32(table.blocks[21], offset + 8)
        chain = table.chain(source, logical, physical)
        has_controller = any(0x3000 <= code < 0x4000 for code, _ in chain)
        if not has_controller and not include_all_sources:
            continue
        stock = index.get(action, {})
        observed = runtime_names.get(action, {})
        row = {
            'offset': hex(offset),
            'action_hash': hex(action),
            'action_names': sorted(set(stock.get('names', [])) | observed.keys()),
            'enum_ids': stock.get('enum_ids', []),
            'gesture': hex(u32(table.blocks[21], offset + 4)),
            'sources': source_codes(chain),
            'layouts': {name: sorted(map(hex, groups)) for name, groups in sorted(layouts.items())},
            'contexts': {kind: stock.get(f'{kind}_context_ids', [])
                         for kind in ('subscribed', 'allowed', 'disallowed')},
        }
        if observed:
            row['runtime_prompt_names'] = observed
        if has_controller:
            remaining.append(row)
        if include_all_sources:
            all_records.append(row)
    result = {
        'action_table_sha256': digest,
        'selected_records': len(selected),
        'remaining_records': len(remaining),
        'remaining_actions': len({item['action_hash'] for item in remaining}),
        'records': remaining,
    }
    if include_all_sources:
        result['all_records'] = all_records
    return result


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('archive', 'symbol_index', 'output'):
        parser.add_argument(name, type=Path)
    parser.add_argument('--prompt-log', type=Path, action='append', default=[],
                        help='Add action names observed in native prompt logs and retain their line numbers')
    parser.add_argument('--include-all-sources', action='store_true',
                        help='Also include records with keyboard, mouse, or unidentified inputs only')
    args = parser.parse_args()
    index = json.loads(args.symbol_index.read_text(encoding='utf-8-sig'))
    result = audit(args.archive, index.get('registry', index), args.prompt_log, args.include_all_sources)
    with args.output.open('x', encoding='utf-8') as report:
        json.dump(result, report, ensure_ascii=False, indent=2)
        report.write('\n')
    print(f"{result['remaining_records']} remaining records across {result['remaining_actions']} action hashes")
