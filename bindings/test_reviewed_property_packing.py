import struct
from types import SimpleNamespace
import unittest

from build_v6_reviewed_bindings import property_snapshot, repack_reviewed_properties
from native_action_archive import property_entries


def maps():
    table = SimpleNamespace(blocks=[None] * 27)
    table.blocks[4] = bytearray(120)
    table.blocks[26] = bytearray(840)
    cursor = 0
    for owner, capacity, keys in ((0, 8, (3,)), (40, 8, (5,)), (80, 4, (1,))):
        table.blocks[4][owner:owner + 16] = bytes([owner + 1]) * 16
        struct.pack_into('<IIQ', table.blocks[4], owner + 16, capacity, len(keys), (cursor << 20) | 26)
        for key in keys:
            struct.pack_into('<II', table.blocks[26], cursor + (key & (capacity - 1)) * 40, key, key * 11)
        cursor += capacity * 40
    return table


class ReviewedPropertyPacking(unittest.TestCase):
    def test_swap_and_compaction_preserve_properties_and_extent(self):
        table = maps()
        meta = bytes(table.blocks[4])
        expected = repack_reviewed_properties(table, {'equal_size_swaps': [('0x0', '0x28')],
                                                       'halve_empty_buckets': ['0x28']})
        after = property_snapshot(table)
        self.assertEqual(after[40][0:3], (4, 1, 0))
        self.assertEqual(after[0][2], 160)
        self.assertEqual(len(table.blocks[26]), 840)
        for owner, (capacity, used, _, payload) in after.items():
            self.assertEqual(table.blocks[4][owner:owner + 16], meta[owner:owner + 16])
            self.assertEqual(property_entries(payload, capacity, used), expected[owner])

    def test_refuses_swap_of_different_capacity(self):
        with self.assertRaisesRegex(ValueError, 'same-size'):
            repack_reviewed_properties(maps(), {'equal_size_swaps': [('0', '80')], 'halve_empty_buckets': []})

    def test_refuses_shrink_and_keeps_input_on_error(self):
        table = maps()
        before = (bytes(table.blocks[4]), bytes(table.blocks[26]))
        with self.assertRaisesRegex(ValueError, 'insufficient empty buckets'):
            repack_reviewed_properties(table, {'equal_size_swaps': [('0', '40')],
                                               'halve_empty_buckets': ['80']})
        self.assertEqual((table.blocks[4], table.blocks[26]), before)

    def test_rejects_nonempty_padding_and_noncontiguous_run(self):
        table = maps()
        table.blocks[26][-1] = 1
        with self.assertRaisesRegex(ValueError, 'Nonempty property padding'):
            property_snapshot(table)
        table = maps()
        struct.pack_into('<Q', table.blocks[4], 40 + 24, (321 << 20) | 26)
        with self.assertRaisesRegex(ValueError, 'Non-contiguous'):
            property_snapshot(table)


if __name__ == '__main__':
    unittest.main()
