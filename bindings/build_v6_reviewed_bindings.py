"""Build an isolated default-layout candidate from reviewed action records."""

import argparse
from collections import Counter, defaultdict
import hashlib
import json
from pathlib import Path
import shutil
import struct
from tempfile import TemporaryDirectory

from export_native_prompt_index import build as build_index
from native_action_archive import (
    ActionTable, PHYSICAL_NAMES, action_hash, align, compact_property_run, encode_frames, property_entries, spans, u32,
)
from native_contexts import contexts, resource
from replace_default_controller_sources import (
    add_logical_sources, change_actuation, compact_logical_keys, controller, dictionary_capacity,
    encode_candidate, layouts_snapshot, verify_layouts,
)


def digest(path, skip=()):
    value = hashlib.sha256()
    with path.open('rb') as handle:
        for start, length in (*skip, (path.stat().st_size, 0)):
            remaining = start - handle.tell()
            if remaining < 0:
                raise ValueError('Overlapping digest intervals')
            while remaining:
                block = handle.read(min(remaining, 2**20))
                if not block:
                    raise ValueError('Truncated archive during digest')
                value.update(block)
                remaining -= len(block)
            handle.seek(length, 1)
    return value.hexdigest()


def indexed(index):
    entries = {}
    for line in index.splitlines():
        name, columns = line.split('\t', 1)
        key = action_hash(name)
        if key in entries:
            raise ValueError(f'Duplicate prompt index key {key:#x}')
        entries[key] = columns
    return entries


def reviewed_rows(table, context_data, plan, previous, source_keys=None):
    selected = table.selected_actions()
    physical, logical = (table.dictionary(i) for i in (2, 6))
    records = table.blocks[21]
    stock = {off: table.chain(u32(records, off + 8), logical, physical)
             for off, members in selected.items() if 'standard' in members}
    actions = defaultdict(set)
    subscriptions = defaultdict(set)
    parents = defaultdict(set)
    for off in stock:
        actions[u32(records, off)].add(off)
    for context, data in context_data.items():
        for action in data['lists'].get('0x20', ()):
            subscriptions[action].add(context)
        for child in data['lists'].get('0xa0', ()):
            parents[child].add(context)

    def scopes(action):
        direct = subscriptions[action]
        expanded = set(direct)
        todo = list(direct)
        while todo:
            for parent in parents[todo.pop()] - expanded:
                expanded.add(parent)
                todo.append(parent)
        return expanded

    include_parents = plan.get('check_parent_contexts', False)
    expanded = {action: scopes(action) for action in actions} if include_parents else subscriptions
    source_keys = source_keys or {}

    changes = {}
    patched = {}
    evidence = []
    registered_codes = {u32(row, 4) for row in physical.values()}
    for item in plan['actions']:
        name = item['action']
        action = action_hash(name)
        key = int(item['key'], 0)
        expected_contexts = {int(context, 0) for context in item['contexts']}
        offsets = [int(row[0], 0) for row in item['records']]
        if (action in patched or action in previous or not offsets or len(set(offsets)) != len(offsets)
                or set(offsets) != actions[action] or not expected_contexts
                or subscriptions[action] != expected_contexts or not item['evidence']):
            raise ValueError(f'Missing, changed or ambiguous action: {name}')
        if key not in PHYSICAL_NAMES or key not in registered_codes or not 0 < key < 0x100:
            raise ValueError(f'Unregistered digital keyboard key {key:#x}: {name}')
        originals = set()
        for off, (_, gesture, source) in zip(offsets, item['records']):
            code = int(source, 0)
            if (u32(records, off + 4) != int(gesture, 0) or not controller(code)
                    or stock[off] != ((code, 0),)):
                raise ValueError(f'Source or gesture changed at {off:#x}: {name}')
            changes[off] = ((key, 0),)
            originals.add(code)
        patched[action] = (key, originals, {action_hash(peer) for peer in item.get('shared_with', ())})
        evidence.append(dict(item, action_hash=f'0x{action:08x}', key_name=PHYSICAL_NAMES[key]))

    for action, (key, originals, reviewed_peers) in patched.items():
        for peer in reviewed_peers:
            counterpart = patched.get(peer)
            if (peer == action or counterpart is None or counterpart[0] != key or counterpart[1] != originals
                    or len(originals) != 1 or action not in counterpart[2]):
                raise ValueError(f'Broken stock shared-source pair: {action:#x} / {peer:#x}')
        for offset, chain in stock.items():
            peer = u32(records, offset)
            if peer == action or not (expanded[action] & subscriptions[peer]
                                      or subscriptions[action] & expanded[peer]):
                continue
            if not any(key in source_keys.get(code, (code,)) for code, _ in changes.get(offset, chain)):
                continue
            # Keep reviewed stock sharing, but never introduce a new shared input.
            if (peer not in reviewed_peers or peer not in patched or action not in patched[peer][2]
                    or len(originals) != 1 or originals != patched[peer][1]):
                raise ValueError(f'New same-context key collision: {action:#x} / {peer:#x} on {key:#x}')
    return changes, stock, evidence


def retain_installed_fallbacks(index, fallback_rows):
    remaining = dict(fallback_rows)
    result = []
    for line in index.splitlines():
        name, columns = line.split('\t', 1)
        if name in remaining:
            source, fallback = remaining.pop(name)
            if columns != f'{source:x}':
                raise ValueError(f'Installed hotkey source changed: {name}')
            line = f'{name}\t{fallback:x}'
        result.append(line)
    if remaining:
        raise ValueError(f'Missing installed hotkey entries: {sorted(remaining)}')
    return '\n'.join(result) + '\n'


def verify_source_keys(plan, defaults):
    keys = {source: (key,) for source, key in defaults}
    keys.update({int(source, 0): tuple(int(key, 0) for key in possibilities)
                 for source, possibilities in plan.get('source_keys', {}).items()})
    return keys


def reviewed_source_keys(prior_plans, current_plan):
    keys = {}
    for plan in (*prior_plans, current_plan):
        keys.update(plan.get('source_keys', {}))
    return keys


def property_snapshot(table):
    owners, payload = table.blocks[4], table.blocks[26]
    if len(owners) % 40:
        raise ValueError('Unexpected property owner record size')
    runs = {}
    end = 0
    for at in range(0, len(owners), 40):
        capacity, used, ref = struct.unpack_from('<IIQ', owners, at + 16)
        offset = ref >> 20
        if ref & 0xfffff != 26 or not capacity or capacity & (capacity - 1) or offset + capacity * 40 > len(payload):
            raise ValueError(f'Unexpected property map {at:#x}')
        raw = bytes(payload[offset:offset + capacity * 40])
        runs[at] = (capacity, used, offset, raw)
    for capacity, _, offset, _ in sorted(runs.values(), key=lambda entry: entry[2]):
        if offset != end:
            raise ValueError('Non-contiguous property map data')
        end += capacity * 40
    if any(payload[end:]):
        raise ValueError('Nonempty property padding')
    return runs


def repack_reviewed_properties(table, layout):
    runs = property_snapshot(table)
    order = sorted(runs, key=lambda owner: runs[owner][2])
    for left, right in layout['equal_size_swaps']:
        left, right = int(left, 0), int(right, 0)
        if left == right or left not in runs or right not in runs or runs[left][0] != runs[right][0]:
            raise ValueError('Property swap must reference two distinct same-size maps')
        a, b = order.index(left), order.index(right)
        order[a], order[b] = order[b], order[a]
    shrink = {int(owner, 0) for owner in layout['halve_empty_buckets']}
    if not shrink <= runs.keys():
        raise ValueError('Expected existing property map owners')
    properties = {owner: property_entries(raw, capacity, used)
                  for owner, (capacity, used, _, raw) in runs.items()}
    owners = bytearray(table.blocks[4])
    payload = bytearray()
    for owner in order:
        capacity, used, _, raw = runs[owner]
        if owner in shrink:
            if capacity <= 4 or used * 2 > capacity // 2:
                raise ValueError(f'Property map has insufficient empty buckets: {owner:#x}')
            raw = compact_property_run(raw, capacity, used)
            capacity //= 2
        struct.pack_into('<I', owners, owner + 16, capacity)
        struct.pack_into('<Q', owners, owner + 24, (len(payload) << 20) | 26)
        payload.extend(raw)
    budget = len(table.blocks[26])
    if len(payload) > budget:
        raise ValueError('Repacked property data exceeds its fixed extent')
    table.blocks[4] = owners
    table.blocks[26] = payload + bytes(budget - len(payload))
    return properties


def action_group_runs(table):
    records = table.blocks[21]
    groups = table.dictionary(8)
    runs = []
    for key, row in groups.items():
        offsets = table.array(row, 8, 21, 12)
        if offsets:
            start = offsets[0]
            runs.append((start, key, bytes(records[start:offsets[-1] + 12])))
    runs.sort()
    cursor = 0
    for start, _, data in runs:
        if start != cursor:
            raise ValueError('Action group data is not a disjoint contiguous partition')
        cursor += len(data)
    if cursor != len(records):
        raise ValueError('Action group data does not cover the record section')
    return groups, runs


def action_group_contents(table):
    groups, runs = action_group_runs(table)
    arrays = {key: data for _, key, data in runs}
    return {key: (bytes(row[:16]), arrays[key]) if key in arrays else (bytes(row), b'')
            for key, row in groups.items()}


def repack_reviewed_action_groups(table, swaps):
    groups, runs = action_group_runs(table)
    expected = action_group_contents(table)
    data = {key: rows for _, key, rows in runs}
    order = [key for _, key, _ in runs]
    for left, right in swaps:
        a, b = int(left, 0), int(right, 0)
        if a == b or a not in data or b not in data:
            raise ValueError('Action swap must reference two distinct nonempty groups')
        i, j = order.index(a), order.index(b)
        order[i], order[j] = order[j], order[i]
    payload = bytearray()
    for key in order:
        row = bytearray(groups[key])
        struct.pack_into('<Q', row, 16, (len(payload) << 20) | 21)
        groups[key] = row
        payload.extend(data[key])
    table.blocks[21] = payload
    table.put_dictionary(8, groups, dictionary_capacity(table, 8))
    return expected


def sort_reviewed_logical_dictionary(table):
    rows = table.dictionary(6)
    table.put_dictionary(6, dict(sorted(rows.items())), dictionary_capacity(table, 6))
    if table.dictionary(6) != rows:
        raise ValueError('Logical dictionary entries changed during sorting')
    return rows


def build_candidate(baseline, baseline_report, baseline_index, plan, output):
    if output.exists():
        raise FileExistsError(output)
    baseline_sha = digest(baseline)
    installed = plan.get('installed_profile', {})
    fallback_rows = {}
    prior = plan.get('reviewed_profile', {})
    if baseline_sha == prior.get('archive_sha256'):
        if hashlib.sha256(baseline_index.encode('ascii')).hexdigest() != prior['index_sha256']:
            raise ValueError('Unexpected reviewed baseline index digest')
        index_sources = installed['index_sources'] + prior['prior_fixed_and_private_sources']
        baseline_report = dict(baseline_report, candidate_psin_sha256=prior['action_table_sha256'],
                               bindings=baseline_report['bindings'] + index_sources)
        fallback_rows = {name: (int(source, 0), int(key, 0))
                         for name, source, key in installed['fallback_rows']}
    elif baseline_sha == installed.get('archive_sha256'):
        # The installed profile already uses dedicated native hotkey sources.
        # Keep them in the index's source allowlist rather than reverting to F.
        baseline_report = dict(baseline_report, candidate_psin_sha256=installed['action_table_sha256'],
                               bindings=baseline_report['bindings'] + installed['index_sources'])
        fallback_rows = {name: (int(source, 0), int(key, 0))
                         for name, source, key in installed['fallback_rows']}
    elif baseline_sha != plan['archive_sha256']:
        raise ValueError('Unexpected baseline archive digest')
    frames = list(spans(baseline))
    original = b''.join(raw for _, _, raw in frames)
    context_bytes = resource(baseline, 0x957000)
    if (hashlib.sha256(original).hexdigest() != baseline_report['candidate_psin_sha256']
            or hashlib.sha256(context_bytes).hexdigest() != plan['context_sha256']):
        raise ValueError('Unexpected source action or context resource digest')
    regenerated, _ = build_index(baseline, baseline_report)
    if indexed(retain_installed_fallbacks(regenerated, fallback_rows)) != indexed(baseline_index):
        raise ValueError('Baseline runtime index does not match its archive')
    previous = indexed(baseline_index)
    table = ActionTable(original)
    before = layouts_snapshot(table)
    selected = table.selected_actions()
    changes, stock, evidence = reviewed_rows(table, contexts(context_bytes), plan, previous,
                                             verify_source_keys(plan, fallback_rows.values()))
    pairs = {(u32(table.blocks[21], offset + 8), chain) for offset, chain in changes.items()}
    sources = add_logical_sources(table, pairs)
    change_actuation(table, changes, sources)
    property_layout = plan.get('property_packing')
    action_layout = plan.get('action_group_packing')
    if property_layout is not None and action_layout is not None:
        raise ValueError('Only one explicit packing method can be selected')
    if (property_layout is not None or action_layout is not None) and not plan.get('preserve_packing'):
        raise ValueError('Explicit packing requires the preserved layout path')
    properties = repack_reviewed_properties(table, property_layout) if property_layout is not None else None
    groups = repack_reviewed_action_groups(table, action_layout['swaps']) if action_layout is not None else None
    logical_rows = (sort_reviewed_logical_dictionary(table) if action_layout is not None
                    and action_layout.get('sort_logical_dictionary', False) else None)
    if plan.get('preserve_packing', False):
        extent = len(table.header) + len(table.suffix) + sum(align(len(block)) for block in table.blocks[1:])
        if extent != len(original):
            raise ValueError('Preserved packing cannot accommodate a change in the action-table extent')
        raw = table.build()
        packing = action_layout if action_layout is not None else property_layout
        if packing is not None and hashlib.sha256(raw).hexdigest() != packing['expected_psin_sha256']:
            raise ValueError('Unexpected action table after explicit packing')
        encoded = encode_frames(raw, frames, keep_unchanged=True)
    else:
        compact_logical_keys(table)
        raw, encoded = encode_candidate(table, frames)

    name = 'native-state-prompts-v6-reviewed'
    intervals = [(pos, size) for pos, size, _ in frames]
    with TemporaryDirectory(dir=output.parent) as temporary:
        directory = Path(temporary) / output.name
        directory.mkdir()
        archive = directory / f'{name}.rpf'
        shutil.copyfile(baseline, archive)
        with archive.open('r+b') as handle:
            for position, data in encoded:
                handle.seek(position)
                handle.write(data)
        actual_frames = list(spans(archive))
        if [(pos, size) for pos, size, _ in actual_frames] != intervals:
            raise ValueError('The fixed compressed frame extents changed')
        readback = b''.join(data for _, _, data in actual_frames)
        if (readback != raw or archive.stat().st_size != baseline.stat().st_size
                or digest(archive, intervals) != digest(baseline, intervals)):
            raise ValueError('Unexpected bytes in archive round trip')
        after_table = ActionTable(readback)
        if groups is not None and action_group_contents(after_table) != groups:
            raise ValueError('Action group metadata or records changed during repacking')
        if logical_rows is not None and after_table.dictionary(6) != logical_rows:
            raise ValueError('Logical dictionary entries changed in the archive')
        if properties is not None:
            read_properties = {owner: property_entries(data, capacity, used) for owner, (capacity, used, _, data)
                               in property_snapshot(after_table).items()}
            if read_properties != properties:
                raise ValueError('Property entries changed during the binding build')
        after = layouts_snapshot(after_table)
        verify_layouts(before, after, changes, selected, stock, shared=False, full=False)
        prompt_input = {'bindings': baseline_report['bindings'] + [
            {'action': row['action'], 'physical_code': row['key']} for row in evidence
        ]}
        index, uncertain = build_index(archive, prompt_input)
        index = retain_installed_fallbacks(index, fallback_rows)
        expected = dict(previous)
        for row in evidence:
            expected[action_hash(row['action'])] = f"-\t{int(row['key'], 0):x}\t-"
        if indexed(index) != expected:
            raise ValueError('Runtime prompt index differs from the reviewed default-only assignments')

        (directory / f'{name}.tsv').write_text(index, encoding='ascii', newline='\n')
        selected_counts = Counter(layout for row in after_table.selected_actions().values() for layout in row)
        result = {
            'verification': 'Offline archive round trip and prompt index only; not installed or live tested',
            'archive_sha256': digest(archive),
            'candidate_psin_sha256': hashlib.sha256(raw).hexdigest(),
            'baseline_archive_sha256': baseline_sha,
            'context_sha256': plan['context_sha256'],
            'verified_frame_extents': [[hex(offset), size] for offset, size in intervals],
            'selected_layout_record_counts': dict(selected_counts),
            'changed_default_records': len(changes),
            'new_default_prompt_entries': len(evidence),
            'unresolved_in_reported_layouts': uncertain,
            'actions': evidence,
        }
        if properties is not None:
            result['verified_property_entries'] = sum(len(entries) for entries in properties.values())
        if groups is not None:
            result['verified_action_groups'] = len(groups)
        if logical_rows is not None:
            result['verified_logical_source_entries'] = len(logical_rows)
        (directory / f'{name}.json').write_text(json.dumps(result, indent=2) + '\n', encoding='utf-8')
        directory.rename(output)
    return result


def prior_plan_paths(chain_path, current_plan):
    workspace = chain_path.resolve().parent
    entries = json.loads(chain_path.read_text(encoding='utf-8'))
    if (not isinstance(entries, list) or not all(isinstance(name, str) and Path(name).name == name
            and Path(name).suffix == '.json' for name in entries)):
        raise ValueError('Expected local reviewed plan names in oldest-first order')
    paths = [(workspace / name).resolve(strict=True) for name in entries]
    if len(set(paths)) != len(paths) or any(path.parent != workspace for path in paths):
        raise ValueError('Duplicate or nonlocal reviewed plan')
    current = current_plan.resolve()
    return paths[:paths.index(current)] if current in paths else paths


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('baseline', 'baseline_report', 'baseline_index', 'plan', 'output'):
        parser.add_argument(name, type=Path)
    parser.add_argument('--base-profile', type=Path, help='Reuse installed source aliases from the initial plan')
    prior = parser.add_mutually_exclusive_group()
    prior.add_argument('--prior-batch-plan', type=Path, action='append', default=[],
                       help='Carry reviewed batches into the baseline index, oldest first')
    prior.add_argument('--reviewed-plan-chain', type=Path,
                       help='Read an oldest-first list of plan filenames; stop before the current plan if listed')
    args = parser.parse_args()
    plan = json.loads(args.plan.read_text(encoding='utf-8'))
    if args.base_profile is not None:
        profile = json.loads(args.base_profile.read_text(encoding='utf-8'))
        plan.setdefault('installed_profile', profile['installed_profile'])
    prior_paths = (prior_plan_paths(args.reviewed_plan_chain, args.plan) if args.reviewed_plan_chain is not None
                   else args.prior_batch_plan)
    if prior_paths:
        sources = {}
        prior_plans = [json.loads(path.read_text(encoding='utf-8')) for path in prior_paths]
        for prior in prior_plans:
            inherited = prior['reviewed_profile'].get('prior_fixed_and_private_sources', ())
            for row in inherited:
                sources.setdefault(action_hash(row['action']), row)
            for row in prior['actions']:
                sources[action_hash(row['action'])] = {'action': row['action'], 'physical_code': row['key']}
        plan['reviewed_profile'].setdefault('prior_fixed_and_private_sources', list(sources.values()))
        plan['source_keys'] = reviewed_source_keys(prior_plans, plan)
    result = build_candidate(args.baseline, json.loads(args.baseline_report.read_text(encoding='utf-8-sig')),
                             args.baseline_index.read_text(encoding='ascii'), plan, args.output)
    print(f"{result['changed_default_records']} changed default bindings, "
          f"{result['new_default_prompt_entries']} new default prompt entries; {result['archive_sha256']}")


if __name__ == '__main__':
    main()
