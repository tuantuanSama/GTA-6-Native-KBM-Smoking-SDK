"""Build a private world-action keyboard source without changing any other action."""
from pathlib import Path
import hashlib
import shutil
import struct
import sys
import os

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / 'bindings'))
from native_action_archive import ActionTable, u32, compress
from native_ui_archive import check_unchanged
from mmap import mmap, ACCESS_READ
import blake3
from build_native_profile import INDEXED_FRAMES, read_indexed_frames

ACTIONS = {0x63a0d258, 0x65d24c98, 0x6e1f639b, 0xb9f544b0, 0xd1887b3f, 0x5b9fd4e2}
ALIASES = {0x57: 0x2017, 0x53: 0x2018, 0x20: 0x2019, 0xa2: 0x201a}
EXPECTED = {0x36c: 0xa2, 0x3c0: 0x20, 0x438: 0x53, 0x45c: 0x57, 0x468: 0x53, 0x474: 0x57, 0x26d0: 0xa2, 0x2730: 0x20, 0x27a8: 0x53, 0x27cc: 0x57, 0x27d8: 0x53, 0x27e4: 0x57}

base, out = map(Path, sys.argv[1:])
with base.open('rb') as f:
    assert hashlib.file_digest(f, 'sha256').hexdigest() == 'ed7e53317fe03ea026ce525a48c2785014491162e03817a2a8b699ea2a720aed'
raw = b''.join(read_indexed_frames(base))
before, table = ActionTable(raw), ActionTable(raw)
logical, physical = table.dictionary(6), table.dictionary(2)
selected = table.selected_actions()
old_logical, old_physical = before.dictionary(6), before.dictionary(2)
claimed = {at for row in logical.values() for at in table.array(row, 8, 16, 12)}
free = [at for at in range(0, len(table.blocks[16]), 12) if at not in claimed and not any(table.blocks[16][at:at+12])]
assert len(free) >= len(ALIASES), len(free)
gp, gl = u32(table.blocks[17], 0x20), u32(table.blocks[17], 0x30)
private = {}
for (stock, code), pool in zip(ALIASES.items(), free):
    assert not any(u32(row, 4) == code for row in physical.values())
    prefix = int(os.environ.get("VICTORY_WORKBENCH_SOURCE_PREFIX", "fe000000"), 16)
    name = next(key for key in range(prefix + 1, prefix + 0x10001, 128)
                if key not in logical and key not in physical
                and struct.pack('<I', key) not in raw
                and sum((k >> 7) % gp == (key >> 7) % gp for k in physical) < 16
                and sum((k >> 7) % gl == (key >> 7) % gl for k in logical) < 16)
    physical[name] = struct.pack('<III', name, code, 0xf000)
    logical[name] = struct.pack('<IIIIQ', name, 0, 1, 1, (pool << 20) | 16)
    struct.pack_into('<III', table.blocks[16], pool, name, 0, 0)
    private[stock] = name
assert set(EXPECTED) == {off for off in range(0, len(table.blocks[21]), 12) if u32(table.blocks[21], off) in ACTIONS}
for off, stock in EXPECTED.items():
    assert off in selected and u32(table.blocks[21], off + 4) == (0xc5763036 if stock == 0xa2 else 0x96d04da8)
    assert before.chain(u32(before.blocks[21], off + 8), old_logical, old_physical) == ((stock, 0),)
    struct.pack_into('<I', table.blocks[21], off + 8, private[stock])
table.put_dictionary(2, physical, gp)
table.put_dictionary(6, logical, gl)
patched = table.build()
assert len(patched) == len(raw)
held = 0
frames = []
for at, size, raw_size in INDEXED_FRAMES:
    frames.append((at, compress(patched[held:held + raw_size], size)))
    held += raw_size
assert held == len(patched)
candidate = out / 'world-key.rpf'
if not candidate.exists():
    shutil.copyfile(base, candidate)
    with candidate.open('r+b') as f:
        for at, encoded in frames:
            f.seek(at); f.write(encoded)
assert b''.join(read_indexed_frames(candidate)) == patched
with base.open('rb') as x, candidate.open('rb') as y, mmap(x.fileno(),0,access=ACCESS_READ) as a, mmap(y.fileno(),0,access=ACCESS_READ) as b:
    check_unchanged(a,b,[(at,size) for at,size,_ in INDEXED_FRAMES])
result = ActionTable(patched)
logical, physical = result.dictionary(6), result.dictionary(2)
assert result.selected_actions() == selected
for off in range(0, len(table.blocks[21]), 12):
    assert before.blocks[21][off:off+8] == result.blocks[21][off:off+8]
    prev = before.chain(u32(before.blocks[21],off+8),old_logical,old_physical)
    got = result.chain(u32(result.blocks[21],off+8),logical,physical)
    assert got == (((ALIASES[EXPECTED[off]], 0),) if off in EXPECTED else prev)
with candidate.open('rb') as f:
    hasher = blake3.blake3()
    for block in iter(lambda: f.read(2 << 20), b''):
        hasher.update(block)
    digest = hasher.hexdigest()
with candidate.open('rb') as f:
    sha = hashlib.file_digest(f, 'sha256').hexdigest()
print(f'world aliases: {len(EXPECTED)} verified action rows, all unrelated rows and indexed extents unchanged')
print(f'BLAKE3={digest}\nSHA256={sha}')
(out/'world-key-checks.txt').write_text(f'{digest}\n{sha}\n', encoding='ascii')
