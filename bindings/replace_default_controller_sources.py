"""Replace selected controller sources in the default layout of one native candidate."""

import argparse
from collections import Counter
import hashlib
import json
from pathlib import Path
import shutil
import struct
from tempfile import TemporaryDirectory
import zlib

from export_native_prompt_index import build as build_prompt_index
from native_action_archive import (
    ActionTable, LAYOUTS, PHYSICAL_NAMES, align, compact_property_run, compress,
    joaat, spans, u32,
)


STANDARD = joaat('STANDARD_LAYOUT')
CONTROLS = dict(enumerate((
    ('十字键上', 0x26), ('十字键右', 0x27), ('十字键下', 0x28), ('十字键左', 0x25),
    ('Y', 0x46), ('B', 0x52), ('A', 0x20), ('X', 0x58),
    ('LB', 0x51), ('LT', 0x1001), ('LS', 0xa0), ('RB', 0x45),
    ('RT', 0x1000), ('RS', 0x1002), ('View', 0x4d), ('Menu', 0x1b),
    ('左摇杆横轴', 0x2004), ('左摇杆纵轴', 0x2005),
    ('右摇杆横轴', 0x100a), ('右摇杆纵轴', 0x100b),
), 0x3000))
ACTION_KEYS = {
    joaat(f'INPUT_VEH_PLANE_YAW_{side}'): (f'INPUT_VEH_PLANE_YAW_{side}', code)
    for side, code in (('LEFT', 0x51), ('RIGHT', 0x45))
}
ACTION_KEYS.update({
    joaat('INPUT_MELEE_GRAPPLE'): ('INPUT_MELEE_GRAPPLE', 0x47),
    joaat('INPUT_MELEE_GRAPPLE_AUTO_GRAB'): ('INPUT_MELEE_GRAPPLE_AUTO_GRAB', 0x47),
})


def controller(code):
    return 0x3000 <= code < 0x4000


def group_references(table, layout):
    for field, block, stride in ((8, 14, 4), (24, 1, 12)):
        for start in table.array(layout, field, block, stride):
            for offset in range(start, start + stride, 4):
                yield block, offset, u32(table.blocks[block], offset)


def dictionary_capacity(table, index):
    offset, _ = table.metadata[index]
    return u32(table.blocks[17], offset)


def new_dictionary_key(rows, buckets, prefix):
    used = Counter((key >> 7) & (buckets - 1) for key in rows)
    return next(key for key in range(prefix, prefix + 0x10000, 128)
                if key not in rows and used[(key >> 7) & (buckets - 1)] < 16)


def layouts_snapshot(table):
    physical, logical, groups = (table.dictionary(index) for index in (2, 6, 8))
    records = table.blocks[21]
    return {
        name: [(
            block, at, group,
            [(u32(records, off), u32(records, off + 4),
              table.chain(u32(records, off + 8), logical, physical))
             for off in table.array(groups[group], 8, 21, 12)] if group in groups else None,
        ) for block, at, group in group_references(table, layout)]
        for key, layout in table.dictionary(9).items() for name in (LAYOUTS[key],)
    }


def add_logical_sources(table, chains, *, similar_keys=False):
    physical, logical = (table.dictionary(index) for index in (2, 6))
    physical_keys = {u32(row, 4): key for key, row in physical.items()}
    available = {table.chain(key, logical, physical): key for key in logical}
    sources = {}
    buckets = dictionary_capacity(table, 6)
    if len(logical) + len(chains) > buckets * 16:
        buckets *= 2
    for previous, chain in sorted(chains):
        if not similar_keys and chain in available:
            sources[previous, chain] = available[chain]
            continue
        if any(code not in physical_keys for code, _ in chain):
            raise ValueError(f'Keyboard/mouse device needs a registered physical source: {chain}')
        packed = b''.join(struct.pack('<III', physical_keys[code], 0, flags) for code, flags in chain)
        pool = table.blocks[16]
        offset = next((at for at in range(0, len(pool) - len(packed) + 1, 12)
                       if pool[at:at + len(packed)] == packed), None)
        if offset is None:
            offset = len(pool)
            pool.extend(packed)
        key = None
        if similar_keys:
            # Adjacent layout arrays can share more Deflate matches when a
            # replacement logical-source ID differs from the old by one byte.
            same_bucket = sum((other >> 7) & (buckets - 1) == (previous >> 7) & (buckets - 1)
                              for other in logical)
            if same_bucket < 16:
                key = next((candidate for high in range(1, 256)
                            if (candidate := (previous & 0xffffff) | high << 24) not in logical), None)
        if key is None:
            try:
                key = new_dictionary_key(logical, buckets, 0xfb000001)
            except StopIteration:
                buckets *= 2
                key = new_dictionary_key(logical, buckets, 0xfb000001)
        logical[key] = struct.pack('<IIIIQ', key, 0, len(chain), len(chain), (offset << 20) | 16)
        available[chain] = key
        sources[previous, chain] = key
    table.put_dictionary(6, logical, buckets)
    return sources


def compact_logical_keys(table):
    """Re-encode local IDs referenced by the serialized action rows."""
    logical = table.dictionary(6)
    records = table.blocks[21]
    frequency = Counter(u32(records, at) for at in range(8, len(records), 12))
    buckets = 1
    while len(logical) > buckets * 16:
        buckets *= 2
    keys = {}
    compact = {}
    for index, old in enumerate(sorted(logical, key=lambda key: (-frequency[key], key))):
        key = (index // 16) * 128 + index % 16 + 1
        row = bytearray(logical[old])
        struct.pack_into('<I', row, 0, key)
        keys[old] = key
        compact[key] = row
    for offset in range(8, len(records), 12):
        struct.pack_into('<I', records, offset, keys[u32(records, offset)])
    table.put_dictionary(6, compact, buckets)


def change_actuation(table, changes, sources):
    layouts, groups = (table.dictionary(index) for index in (9, 8))
    lookup = {group: table.array(row, 8, 21, 12) for group, row in groups.items()}
    other_groups = {
        group for key, layout in layouts.items() if key != STANDARD
        for _, _, group in group_references(table, layout)
    }
    default_refs = list(group_references(table, layouts[STANDARD]))
    other_ref_positions = {
        (block, at) for key, layout in layouts.items() if key != STANDARD
        for block, at, _ in group_references(table, layout)
    }
    buckets = dictionary_capacity(table, 8)
    replacements = {}
    current = table.blocks[21]
    records = bytearray()
    rewritten = {}
    for group in dict.fromkeys(group for _, _, group in default_refs):
        offsets = lookup.get(group, ())
        if not any(off in changes for off in offsets):
            continue
        if group not in other_groups:
            rewritten[group] = offsets
            continue
        private_key = new_dictionary_key(groups, buckets, 0xfa000001)
        entry = bytearray(groups[group])
        struct.pack_into('<I', entry, 0, private_key)
        groups[private_key] = entry
        replacements[group] = private_key
        rewritten[private_key] = offsets

    def append_group(group, offsets, revised=False):
        if not offsets:
            return
        entry = bytearray(groups[group])
        struct.pack_into('<Q', entry, 16, (len(records) << 20) | 21)
        groups[group] = entry
        for offset in offsets:
            action, gesture, source = struct.unpack_from('<III', current, offset)
            if revised and offset in changes:
                source = sources[source, changes[offset]]
            records.extend(struct.pack('<III', action, gesture, source))

    for group, offsets in sorted(lookup.items(), key=lambda item: item[1][0] if item[1] else -1):
        append_group(group, offsets, group in rewritten)
        if group in replacements:
            append_group(replacements[group], offsets, True)
    table.blocks[21] = records
    for block, offset, group in default_refs:
        if group in replacements:
            if (block, offset) in other_ref_positions:
                raise ValueError('Default layout shares the actual group reference field')
            struct.pack_into('<I', table.blocks[block], offset, replacements[group])
    table.put_dictionary(8, groups, buckets)


def property_runs(table, original_size):
    """Reclaim unused buckets while retaining every original property entry."""
    owners, data = table.blocks[4], table.blocks[26]
    runs = {}
    for at in range(0, len(owners), 40):
        capacity, used, ref = struct.unpack_from('<IIQ', owners, at + 16)
        offset = ref >> 20
        runs[at] = bytes(data[offset:offset + capacity * 40])
        if ref & 0xfffff != 26 or len(runs[at]) != capacity * 40:
            raise ValueError('Invalid property owner')
    budget = original_size - len(table.header) - sum(align(len(block)) for block in table.blocks[1:26])
    remaining = sum(map(len, runs.values()))
    for at in sorted(runs, key=lambda owner: u32(owners, owner + 20)):
        if remaining <= budget:
            break
        capacity, used = struct.unpack_from('<II', owners, at + 16)
        while used * 2 <= capacity // 2 and capacity > 4 and remaining > budget:
            runs[at] = compact_property_run(runs[at], capacity, used)
            remaining -= capacity * 20
            capacity //= 2
        struct.pack_into('<I', owners, at + 16, capacity)
    if remaining > budget:
        raise ValueError(f'Action groups require {remaining - budget} more property bytes')
    return runs, budget


def encode_candidate(table, frames):
    import zopfli.zlib

    runs, budget = property_runs(table, sum(len(raw) for _, _, raw in frames) - len(table.suffix))
    owners = table.blocks[4]
    split = len(frames[0][2])
    first, second = frames
    initial_order = sorted(runs, key=lambda at: struct.unpack_from('<Q', owners, at + 24)[0])
    entropy_order = sorted(runs, key=lambda at: len(zlib.compress(runs[at], 9)) / len(runs[at]))
    variants = []
    for order in (initial_order, list(runs), entropy_order, list(reversed(entropy_order))):
        for shift in range(len(order)):
            sequence = order[shift:] + order[:shift]
            payload = bytearray()
            for at in sequence:
                struct.pack_into('<Q', owners, at + 24, (len(payload) << 20) | 26)
                payload.extend(runs[at])
            table.blocks[26] = payload + bytes(budget - len(payload))
            raw = table.build()
            sizes = (len(zlib.compress(raw[:split], 9)), len(zlib.compress(raw[split:], 9)))
            variants.append((max(sizes[0] - first[1], sizes[1] - second[1]), raw))
    best = None
    for _, raw in sorted(variants, key=lambda variant: variant[0])[:6]:
        start = zopfli.zlib.compress(raw[:split], numiterations=25)
        end = zopfli.zlib.compress(raw[split:], numiterations=25)
        size = max(len(start) - first[1], len(end) - second[1])
        best = size if best is None else min(best, size)
        if size > 0:
            continue
        try:
            start = compress(raw[:split], first[1])
            end = compress(raw[split:], second[1])
        except ValueError:
            continue
        return raw, [(first[0], start), (second[0], end)]
    raise ValueError(f'Default layout misses the original compressed frame sizes by at most {best} bytes')


def verify_layouts(before, after, changes, selected, old_records, *, shared, full):
    for layout, original in before.items():
        updated = after[layout]
        if layout != 'standard' and not shared:
            if original != updated:
                raise ValueError(f'{layout} layout changed')
            continue
        if len(original) != len(updated):
            raise ValueError('Default group references changed in number')
        expected = {}
        for offset, membership in selected.items():
            for group in membership.get(layout, ()):
                expected.setdefault(group, []).append(offset)
        for (block, at, group, old), (new_block, new_at, _, new) in zip(original, updated):
            if (block, at) != (new_block, new_at):
                raise ValueError('Default group reference moved')
            if old is None:
                if new is not None:
                    raise ValueError('Default layout gained an unrelated group')
                continue
            offsets = sorted(expected[group])
            wanted = [(action, gesture, changes.get(offset, chain))
                      for offset, (action, gesture, chain) in zip(offsets, old)]
            if len(offsets) != len(old) or new != wanted:
                raise ValueError(f'Default action records differ from the patch in group {group:08x}')
            if full and layout == 'standard' and any(controller(code) for _, _, chain in new for code, _ in chain):
                raise ValueError(f'Default group {group:08x} still contains controller sources')
    for offset in changes:
        if not any(controller(code) for code, _ in old_records[offset]):
            raise ValueError(f'Candidate edited an existing keyboard binding at {offset:#x}')


def describe(chain):
    return ' + '.join((CONTROLS[code][0] if code in CONTROLS else PHYSICAL_NAMES.get(code, hex(code)))
                      + (f' [{flags:#x}]' if flags else '') for code, flags in chain)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('candidate', 'bindings', 'source_audit', 'archive', 'output_prefix'):
        parser.add_argument(name, type=Path)
    parser.add_argument('--similar-keys', action='store_true', help='Prefer compact logical-source IDs when packing shared groups')
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument('--target-keys-only', action='store_true', help='Apply only keys confirmed by the target action table')
    mode.add_argument('--shared-preview', action='store_true', help='Apply the full substitution in a test package, including rows shared with other layouts')
    args = parser.parse_args()
    frames = list(spans(args.candidate))
    original = b''.join(raw for _, _, raw in frames)
    digest = hashlib.sha256(original).hexdigest()
    bindings = json.loads(args.bindings.read_text(encoding='utf-8-sig'))
    audit = json.loads(args.source_audit.read_text(encoding='utf-8-sig'))
    if digest != bindings['candidate_psin_sha256'] or digest != audit['action_table_sha256']:
        raise ValueError('The candidate does not match its saved source audit and binding report')
    table = ActionTable(original)
    before = layouts_snapshot(table)
    selected = table.selected_actions()
    stock_records = bytes(table.blocks[21])
    physical, logical = (table.dictionary(index) for index in (2, 6))
    old_records = {off: table.chain(u32(stock_records, off + 8), logical, physical)
                   for off in selected if 'standard' in selected[off]}
    diagnostics = {int(row['offset'], 16): row for row in audit['records'] if 'standard' in row['layouts']}
    changes = {}
    rows = []
    for off, chain in old_records.items():
        if not any(controller(code) for code, _ in chain):
            continue
        reference = diagnostics[off]
        action, gesture = struct.unpack_from('<II', stock_records, off)
        if action != int(reference['action_hash'], 16) or gesture != int(reference['gesture'], 16):
            raise ValueError(f'Action differs from the audit at {off:#x}')
        target = ACTION_KEYS.get(action)
        if args.target_keys_only and (target is None or 'YAW_' not in target[0]):
            continue
        if target and len(chain) != 1:
            raise ValueError(f'Expected a single source for {target[0]} at {off:#x}')
        revised = tuple((target[1] if target else CONTROLS[code][1], flags)
                        if controller(code) else (code, flags) for code, flags in chain)
        changes[off] = revised
        name = target[0] if target else next(iter(reference['action_names']), f'INPUTHC_0x{action:08x}')
        rows.append((off, action, name, reference['enum_ids'], gesture, chain, revised, bool(target)))
    if not args.target_keys_only and changes.keys() != diagnostics.keys():
        raise ValueError('The list of changed default rows differs from the controller audit')
    source_pairs = {(u32(stock_records, off + 8), chain) for off, chain in changes.items()}
    sources = add_logical_sources(table, source_pairs, similar_keys=args.similar_keys)
    if args.shared_preview:
        for off, chain in changes.items():
            struct.pack_into('<I', table.blocks[21], off + 8, sources[u32(stock_records, off + 8), chain])
    else:
        change_actuation(table, changes, sources)
    if not args.target_keys_only:
        compact_logical_keys(table)
    raw, encoded = encode_candidate(table, frames)
    verify_layouts(before, layouts_snapshot(ActionTable(raw)), changes, selected, old_records,
                   shared=args.shared_preview, full=not args.target_keys_only)

    stem = args.output_prefix
    files = [args.archive, stem.with_suffix('.tsv'), stem.with_suffix('.json'), stem.with_suffix('.md')]
    if any(path.exists() for path in files):
        raise FileExistsError('Supply unused candidate and companion paths')
    with TemporaryDirectory(dir=args.archive.parent) as temporary:
        staged = Path(temporary) / args.archive.name
        shutil.copyfile(args.candidate, staged)
        with staged.open('r+b') as handle:
            for offset, data in encoded:
                handle.seek(offset)
                handle.write(data)
        reread = b''.join(data for _, _, data in spans(staged))
        if reread != raw:
            raise ValueError('The on-disk action table failed its round trip')
        prompt_report = {'bindings': bindings['bindings'] + [
            {'action': name, 'physical_code': hex(revised[0][0]),
             'physical_sources': [[hex(code), flags] for code, flags in revised]}
            for _, _, name, _, _, _, revised, _ in rows
        ]}
        index, unresolved = build_prompt_index(staged, prompt_report)
        staged.rename(args.archive)

    counts = Counter(explicit for _, _, _, _, _, _, _, explicit in rows)
    header = [
        '# 默认（1/3）原版手柄与键鼠改绑', '',
        f'替换 {len(rows)} 条绑定，涉及 {len({row[1] for row in rows})} 个动作。'
        f'按动作指定的 {counts[True]} 条，其余 {counts[False]} 条采用原手柄控件对应的暂定键鼠输入。',
        ('沿用候选的动作、手势和上下文。此测试包中，实验与左手布局随共用动作改绑。'
         if args.shared_preview else '沿用候选的动作、手势和上下文。实验与左手布局已逐条对照。'), '',
        '| 原记录偏移 | 动作哈希 | 动作 | 枚举 | 原手柄 | 新键鼠 | 依据 |',
        '| --- | --- | --- | --- | --- | --- | --- |',
    ]
    report_rows = []
    for off, action, name, ids, gesture, old, new, explicit in sorted(rows):
        basis = '目标表偏航键位' if explicit and 'YAW' in name else '临时键 G，沿用取消 R 擒抱的决定' if explicit else '按手柄来源暂定'
        label = '、'.join(map(str, ids)) or '—'
        header.append(f'| {off:#06x} | 0x{action:08x} | {name} | {label} | {describe(old)} | {describe(new)} | {basis} |')
        report_rows.append({
            'previous_offset': hex(off), 'action': name, 'action_hash': f'0x{action:08x}', 'enum_ids': ids,
            'gesture': hex(gesture), 'controller_sources': old, 'keyboard_mouse_sources': new, 'basis': basis,
        })
    with files[1].open('x', encoding='ascii', newline='\n') as output:
        output.write(index)
    with files[2].open('x', encoding='utf-8') as output:
        json.dump({
            'candidate_psin_sha256': hashlib.sha256(raw).hexdigest(), 'replaced_records': report_rows,
            'unresolved_prompt_sources': unresolved,
        }, output, ensure_ascii=False, indent=2)
    with files[3].open('x', encoding='utf-8') as output:
        output.write('\n'.join(header) + '\n')
    print(f'{len(rows)} default controller bindings replaced; {len(unresolved)} prompts need review across layouts')


if __name__ == '__main__':
    main()
