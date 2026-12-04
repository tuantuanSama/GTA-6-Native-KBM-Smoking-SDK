"""Find preserved-extent packing for a reviewed plan; never write an archive."""

import argparse
import hashlib
from itertools import combinations, product
import json
from pathlib import Path
import struct
import zlib

import zopfli.zlib

from build_v6_reviewed_bindings import digest, indexed, property_snapshot, reviewed_rows, verify_source_keys
from native_action_archive import ActionTable, align, compact_property_run, encode_frames, spans, u32
from native_contexts import contexts, resource
from replace_default_controller_sources import add_logical_sources, change_actuation


def variants(maps, width):
    order = sorted(maps, key=lambda owner: maps[owner][2])
    swaps = [(a, b) for a, b in combinations(order, 2) if maps[a][0] == maps[b][0]]
    shrinks = [owner for owner in order if maps[owner][0] > 4 and maps[owner][1] * 4 <= maps[owner][0]]
    for swap, shrink in product([None, *swaps], [None, *shrinks]):
        if width and swap and shrink and abs(order.index(swap[1]) - order.index(shrink)) > width:
            continue
        yield (() if swap is None else (swap,)), (() if shrink is None else (shrink,))


def trial(table, maps, order, compact, swaps, shrinks):
    sequence = order.copy()
    for left, right in swaps:
        a, b = sequence.index(left), sequence.index(right)
        sequence[a], sequence[b] = sequence[b], sequence[a]
    owners = table.blocks[4]
    budget = len(table.blocks[26])
    payload = bytearray()
    for owner in sequence:
        raw = compact[owner] if owner in shrinks else maps[owner][3]
        struct.pack_into('<I', owners, owner + 16, len(raw) // 40)
        struct.pack_into('<Q', owners, owner + 24, (len(payload) << 20) | 26)
        payload.extend(raw)
    table.blocks[26] = payload + bytes(budget - len(payload))
    return table.build()


def probe(archive, index, plan, source_plan, limit):
    if digest(archive) != plan['archive_sha256']:
        raise ValueError('Unexpected probe baseline archive')
    index_text = index.read_text(encoding='ascii')
    if hashlib.sha256(index_text.encode('ascii')).hexdigest() != plan['reviewed_profile']['index_sha256']:
        raise ValueError('Unexpected probe baseline index')
    frames = list(spans(archive))
    raw = b''.join(frame[2] for frame in frames)
    table = ActionTable(raw)
    context_bytes = resource(archive, 0x957000)
    if hashlib.sha256(context_bytes).hexdigest() != plan['context_sha256']:
        raise ValueError('Unexpected probe context resource')
    source_keys = verify_source_keys(source_plan, ())
    source_keys.setdefault(0x200b, (0xc0,))
    changes, _, _ = reviewed_rows(table, contexts(context_bytes), plan, indexed(index_text), source_keys)
    pairs = {(u32(table.blocks[21], off + 8), chain) for off, chain in changes.items()}
    sources = add_logical_sources(table, pairs)
    change_actuation(table, changes, sources)
    if len(table.build()) != len(raw):
        raise ValueError('Probe cannot resize the action table')
    maps = property_snapshot(table)
    order = sorted(maps, key=lambda owner: maps[owner][2])
    compact = {owner: compact_property_run(run, cap, used) for owner, (cap, used, _, run) in maps.items()
               if cap > 4 and used * 4 <= cap}
    split = len(frames[0][2])
    property_start = len(table.header) + sum(align(len(block)) for block in table.blocks[1:26])
    targets = [frame[1] for frame in frames]
    stats = []
    for swaps, shrinks in variants(maps, width=6):
        sample = trial(table, maps, order, compact, swaps, shrinks)
        stats.append((len(zlib.compress(sample[:split], 9)), len(zlib.compress(sample[split:], 9)), swaps, shrinks))
    # The cheap compressor is only a ranking heuristic. Explore both frame preferences.
    shortlist = []
    for weight in (0.0, 0.25, 1.0, 4.0):
        shortlist.extend(sorted(stats, key=lambda row: row[0] + weight * row[1])[:limit])
    shortlist.extend(sorted(stats, key=lambda row: (row[1], row[0]))[:limit])
    ranked = []
    for _, _, swaps, shrinks in dict.fromkeys(shortlist):
        sample = trial(table, maps, order, compact, swaps, shrinks)
        sizes = [len(zopfli.zlib.compress(data, numiterations=25)) for data in (sample[:split], sample[split:])]
        excess = max(size - target for size, target in zip(sizes, targets))
        ranked.append((excess, sum(sizes), swaps, shrinks))

    def verify(candidate):
        _, _, swaps, shrinks = candidate
        sample = trial(table, maps, order, compact, swaps, shrinks)
        try:
            encode_frames(sample, frames, keep_unchanged=True)
        except ValueError:
            return None
        return {'equal_size_swaps': [[hex(a), hex(b)] for a, b in swaps],
                'halve_empty_buckets': [hex(owner) for owner in shrinks],
                'expected_psin_sha256': hashlib.sha256(sample).hexdigest()}

    close = sorted(ranked)[:4]
    for candidate in close:
        fit = verify(candidate)
        if fit:
            return fit
    print(f'No exact fit among single changes; estimated minimum overflow {close[0][0]:+} bytes', flush=True)
    # Try a second end-of-payload compaction on the strongest first candidates.
    # This keeps all table keys and owners; the installer never runs this probe.
    combined = []
    for _, _, swaps, shrinks in close:
        for owner in order[-12:]:
            if owner in shrinks or owner not in compact:
                continue
            selected = tuple(sorted((*shrinks, owner)))
            sample = trial(table, maps, order, compact, swaps, selected)
            cheap = sum(len(zlib.compress(part, 9)) for part in (sample[:split], sample[split:]))
            combined.append((cheap, swaps, selected))
    tested = []
    for _, swaps, shrinks in sorted(set(combined))[:18]:
        sample = trial(table, maps, order, compact, swaps, shrinks)
        sizes = [len(zopfli.zlib.compress(data, numiterations=25)) for data in (sample[:split], sample[split:])]
        tested.append((max(size - target for size, target in zip(sizes, targets)), sum(sizes), swaps, shrinks))
    for candidate in sorted(tested)[:3]:
        fit = verify(candidate)
        if fit:
            return fit
    print('Checking equal-size swaps near the best combined variants', flush=True)
    followups = []
    for _, _, swaps, shrinks in sorted(set((*close, *tested)))[:4]:
        for a, b in combinations(order, 2):
            if maps[a][0] != maps[b][0] or (a, b) in swaps:
                continue
            if not (maps[a][2] < split - property_start <= maps[b][2]):
                continue
            selected = (*swaps, (a, b))
            sample = trial(table, maps, order, compact, selected, shrinks)
            left, right = (len(zlib.compress(part, 9)) for part in (sample[:split], sample[split:]))
            followups.append((left, right, selected, shrinks))
    extra = []
    for weight in (0.0, 0.5, 1.5, 6.0):
        extra.extend(sorted(followups, key=lambda row: row[0] + weight * row[1])[:6])
    for _, _, swaps, shrinks in dict.fromkeys(extra):
        sample = trial(table, maps, order, compact, swaps, shrinks)
        sizes = [len(zopfli.zlib.compress(data, numiterations=25)) for data in (sample[:split], sample[split:])]
        candidate = (max(size - target for size, target in zip(sizes, targets)), sum(sizes), swaps, shrinks)
        tested.append(candidate)
        if candidate[0] <= 2:
            fit = verify(candidate)
            if fit:
                return fit
    for candidate in sorted(tested)[:3]:
        fit = verify(candidate)
        if fit:
            return fit
    best = min(row[0] for row in (*close, *tested))
    raise ValueError(f'No exact fit within the bounded probe; best estimated overflow {best:+} bytes')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('archive', 'index', 'plan', 'source_plan'):
        parser.add_argument(name, type=Path)
    parser.add_argument('--per-ranking', type=int, default=8)
    args = parser.parse_args()
    if not 1 <= args.per_ranking <= 48:
        parser.error('--per-ranking must be between 1 and 48')
    load = lambda path: json.loads(path.read_text(encoding='utf-8'))
    print(json.dumps(probe(args.archive, args.index, load(args.plan), load(args.source_plan), args.per_ranking), indent=2))
