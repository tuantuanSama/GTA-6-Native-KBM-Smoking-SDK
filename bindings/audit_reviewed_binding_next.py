"""Triage uncovered native bindings without producing or applying assignments."""

import argparse
from collections import Counter, defaultdict
import json
from pathlib import Path

from audit_reviewed_binding_delta import profile
from build_v6_reviewed_bindings import digest, prior_plan_paths, reviewed_source_keys, verify_source_keys
from native_action_archive import ActionTable, PHYSICAL_NAMES, spans, u32
from native_contexts import contexts, resource


BUTTONS = set(range(0x3000, 0x3010)) - {0x3009, 0x300c}
DIRECT_EVIDENCE = {
    '\u539f\u7248\u811a\u672c\u76f4\u63a5\u8bf4\u660e',
    '\u539f\u7248\u5f15\u64ce\u5904\u7406\u903b\u8f91',
    '\u539f\u7248\u5f15\u64ce\u9009\u9879\u4e0e\u6587\u6848\u5bf9\u5e94',
    '\u539f\u7248\u4ea4\u4e92\u9009\u9879\u4e0e\u811a\u672c\u5bf9\u5e94',
    '\u539f\u7248\u4ea4\u4e92\u8d44\u6e90\u4e0e\u6587\u6848\u5bf9\u5e94',
}


def load(path):
    return json.loads(path.read_text(encoding='utf-8-sig'))


def audit_aliases(base_plan, reviewed_plans):
    defaults = ((int(source, 0), int(key, 0))
                for _, source, key in base_plan['installed_profile']['fallback_rows'])
    return verify_source_keys({'source_keys': reviewed_source_keys([base_plan, *reviewed_plans], {})}, defaults)


def source_class(status, rows):
    if status != 'controller-only':
        return status
    if any(len(chain) != 1 for _, chain in rows):
        return 'combination'
    return ('digital-button' if all(chain[0][0] in BUTTONS and chain[0][1] == 0 for _, chain in rows)
            else 'axis-trigger-or-transform')


def scope_maps(context_data):
    sub, parents = defaultdict(set), defaultdict(set)
    for context, data in context_data.items():
        for action in data['lists'].get('0x20', ()):
            sub[action].add(context)
        for child in data['lists'].get('0xa0', ()):
            parents[child].add(context)
    scopes = {}
    for action, direct in sub.items():
        scope = set(direct)
        pending = list(direct)
        while pending:
            new = parents[pending.pop()] - scope
            scope.update(new)
            pending.extend(new)
        scopes[action] = scope
    return sub, scopes


def audit(archive, index, cumulative, meanings, aliases):
    if cumulative['candidate_sha256'] != digest(archive):
        raise ValueError('Cumulative report belongs to another archive')
    bindings = profile(archive, index)
    table = ActionTable(b''.join(raw for _, _, raw in spans(archive)))
    source_codes = {u32(row, 4) for row in table.dictionary(2).values()}
    keyboard = {key for key in source_codes if 0 < key < 0x100 and key in PHYSICAL_NAMES}
    sub, scopes = scope_maps(contexts(resource(archive, 0x957000)))
    by_hash = {int(row['action_hash'], 0): row for row in meanings}
    missing = {action for action, row in bindings.items() if row['status'] not in ('mapped', 'option-dependent')}
    if missing != {int(action, 0) for action in cumulative['remaining']}:
        raise ValueError('Current index does not reproduce the uncovered action set')

    summaries = []
    for action in sorted(missing):
        row = bindings[action]
        meaning = by_hash.get(action, {})
        kind = source_class(row['status'], row['bindings'])
        direct = sub[action]
        scope = scopes.get(action, set())
        busy = {key for peer, info in bindings.items() if peer != action
                and (scope & sub[peer] or direct & scopes.get(peer, set()))
                for _, chain in info['bindings'] for source, _ in chain for key in aliases.get(source, (source,))}
        free = sorted(keyboard - busy) if direct and kind == 'digital-button' else []
        rank = ('direct' if meaning.get('status') in DIRECT_EVIDENCE else
                'local-name' if meaning.get('dual_hash_verified') else 'unconfirmed')
        summaries.append(dict(action_hash=f'0x{action:08x}', description=meaning.get('description'),
                              name=meaning.get('action_name'), evidence=meaning.get('status'), rank=rank,
                              source_class=kind, records=row['bindings'], direct_contexts=sorted(direct),
                              scope_count=len(scope), unclaimed_static_keys=[PHYSICAL_NAMES[key] for key in free]))
    eligible = [row for row in summaries if row['rank'] != 'unconfirmed' and row['unclaimed_static_keys']]
    eligible.sort(key=lambda row: (row['rank'] != 'direct', row['scope_count'], len(row['records']), row['action_hash']))
    return dict(archive_sha256=cumulative['candidate_sha256'], unresolved=len(summaries),
                classes=Counter(row['source_class'] for row in summaries),
                caveat='Static overlap only. Keys are unclaimed, not approved bindings or runtime evidence.',
                shortlist=eligible, all_uncovered=summaries)


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ('archive', 'index', 'cumulative', 'meanings', 'source_plan', 'output'):
        parser.add_argument(field, type=Path)
    parser.add_argument('--reviewed-plan-chain', type=Path, required=True)
    args = parser.parse_args()
    prior = prior_plan_paths(args.reviewed_plan_chain, args.source_plan)
    aliases = audit_aliases(load(args.source_plan), [load(path) for path in prior])
    report = audit(args.archive, args.index, load(args.cumulative), load(args.meanings), aliases)
    with args.output.open('x', encoding='utf-8') as handle:
        json.dump(report, handle, ensure_ascii=False, indent=2)
        handle.write('\n')
    print(json.dumps({key: report[key] for key in ('unresolved', 'classes')}))
    print(f"{len(report['shortlist'])} review candidates, not approved bindings")
