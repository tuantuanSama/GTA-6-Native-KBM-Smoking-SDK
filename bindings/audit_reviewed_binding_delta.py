"""Audit cumulative keyboard prompt coverage against the original reviewed baseline."""

import argparse
from collections import Counter, defaultdict
import json
from pathlib import Path
import re

from build_v6_reviewed_bindings import digest, indexed
from native_action_archive import ActionTable, spans, u32


def index_entry(columns):
    parts = columns.split('\t')
    mode = parts.pop(0) if parts[0] in ('option', 'group') else 'layout'
    allowed = (1, 3) if mode == 'layout' else (3,) if mode == 'option' else (1,)
    if len(parts) not in allowed or not all(
            field == '-' and mode != 'group' or re.fullmatch(r'[a-f0-9]{1,8}(?:,[a-f0-9]{1,8}){0,5}', field)
            for field in parts):
        raise ValueError(f'Malformed {mode} prompt entry: {columns!r}')
    return mode, parts[1] if len(parts) == 3 and mode == 'layout' else parts[0]


def profile(archive, index_file):
    table = ActionTable(b''.join(row[2] for row in spans(archive)))
    logical, physical = (table.dictionary(i) for i in (6, 2))
    rows = defaultdict(list)
    for offset, layouts in table.selected_actions().items():
        if 'standard' not in layouts:
            continue
        action, gesture, source = (u32(table.blocks[21], offset + i) for i in (0, 4, 8))
        rows[action].append((gesture, table.chain(source, logical, physical)))
    action_index = {action: index_entry(value) for action, value in
                    indexed(index_file.read_text(encoding='ascii')).items()}
    result = {}
    for action, binding in sorted(rows.items()):
        mode, key = action_index.get(action, ('layout', ''))
        if mode == 'option':
            status, key = 'option-dependent', None
        elif mode == 'group':
            raise ValueError(f'Group token collides with action {action:#x}')
        else:
            if key not in ('', '-'):
                status = 'mapped'
            else:
                sources = {code for _, chain in binding for code, _ in chain}
                status = ('controller-only' if any(0x3000 <= code < 0x4000 for code in sources)
                          else 'unidentified-source' if sources & {0x6000, 0x6001} else 'missing-index')
        result[action] = dict(status=status, key=key, bindings=sorted(binding))
    return result


def count(profile):
    return dict(actions=len(profile), records=sum(len(row['bindings']) for row in profile.values()),
                **Counter(row['status'] for row in profile.values()))


def compare(before, after):
    if before.keys() != after.keys() or any([item[0] for item in before[action]['bindings']]
                                          != [item[0] for item in after[action]['bindings']] for action in before):
        raise ValueError('Default action or gesture inventory changed')
    accepted = {'mapped', 'option-dependent'}
    added, missing, changed = {}, {}, {}
    for action, now in after.items():
        previous = before[action]
        name = f'0x{action:08x}'
        if now['status'] not in accepted:
            if previous['status'] in accepted:
                raise ValueError(f'Lost a native mapping for {name}')
            missing[name] = now
        elif previous['status'] not in accepted:
            if now['status'] != 'mapped':
                raise ValueError(f'New option-dependent source needs separate verification for {name}')
            expected_keys = tuple(int(key, 16) for key in now['key'].split(','))
            if {tuple(code for code, _ in chain) for _, chain in now['bindings']} != {expected_keys}:
                raise ValueError(f'New index does not match every native input row for {name}')
            added[name] = now
        elif now != previous:
            changed[name] = {'before': previous, 'after': now}
    return {'baseline': count(before), 'candidate': count(after), 'new_mapping_count': len(added),
            'remaining_count': len(missing), 'new_mappings': added, 'remaining': missing,
            'previously_indexed_changes': changed}


def run(baseline, baseline_index, revised, revised_index):
    before, after = (profile(path, index) for path, index in ((baseline, baseline_index), (revised, revised_index)))
    report = compare(before, after)
    return {'scope': 'default layout only; offline prompt index and native sources, not runtime behavior',
            'baseline_sha256': digest(baseline), 'candidate_sha256': digest(revised), **report}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ('baseline', 'baseline_index', 'revised', 'revised_index', 'output'):
        parser.add_argument(field, type=Path)
    args = parser.parse_args()
    report = run(args.baseline, args.baseline_index, args.revised, args.revised_index)
    with args.output.open('x', encoding='utf-8') as handle:
        json.dump(report, handle, indent=2)
        handle.write('\n')
    print(json.dumps({key: report[key] for key in ('baseline', 'candidate', 'new_mapping_count', 'remaining_count')}))
