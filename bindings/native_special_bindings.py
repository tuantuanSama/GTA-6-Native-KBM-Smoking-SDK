"""Native keyboard chords for Scarlett's two-source button gestures."""

import struct


CHORD_GESTURE = 0xFBE1582A
CHORD_BINDINGS = {
    'SPECIAL_ABILITY': (ord('Y'), ord('G')),
    'MINIGAME_ARCADE_SURVIVOR_MEDKIT': (ord('E'), ord('C')),
}


def install_chord_sources(table, source_ids, names):
    """Install two-source chains in the existing logical-source extent."""
    logical = table.dictionary(6)
    source_rows = {
        key: tuple(bytes(table.blocks[16][at:at + 12]) for at in table.array(row, 8, 16, 12))
        for key, row in logical.items()
    }
    capacity = len(table.blocks[16])
    slot_count = len(table.blocks[6]) // (16 + 16 * 24)
    loads = [0] * slot_count
    for key in logical:
        loads[(key >> 7) & (slot_count - 1)] += 1

    chord_ids = {}
    for name in sorted(names):
        codes = CHORD_BINDINGS[name]
        chain = tuple(source_rows[source_ids[code]][0] for code in codes)
        key = next((key for key, source in source_rows.items() if source == chain), None)
        if key is None:
            bucket = min(range(slot_count), key=lambda i: loads[i])
            if loads[bucket] >= 16:
                raise ValueError('No logical-source bucket can store a keyboard chord')
            key = 0xfd000001 | (bucket << 7)
            while key in logical:
                key += slot_count << 7
            loads[bucket] += 1
            logical[key] = bytes(24)
            source_rows[key] = chain
        chord_ids[name] = key

    pool = bytearray()
    for key, source in sorted(source_rows.items(), key=lambda item: -len(item[1])):
        row = logical[key]
        if struct.unpack_from('<I', row, 4)[0] != 0:
            raise ValueError('Unknown logical-source flags')
        data = b''.join(source)
        at = next((i for i in range(0, len(pool) - len(data) + 1, 12)
                   if pool[i:i + len(data)] == data), None)
        if at is None:
            at = len(pool)
            pool.extend(data)
        logical[key] = struct.pack('<IIIIQ', key, 0, len(source), len(source), at << 20 | 16)
    table.put_dictionary(6, logical, slot_count)
    table.blocks[16] = pool.ljust(capacity, b'\0')
    return chord_ids
