import struct
import unittest

from build_v6_reviewed_bindings import (
    action_group_contents, action_group_runs, repack_reviewed_action_groups, sort_reviewed_logical_dictionary,
)
from native_action_archive import ActionTable


def table_fixture(second_offset=24):
    table = ActionTable.__new__(ActionTable)
    table.blocks = [None] * 27
    table.blocks[17] = bytearray(152)
    table.blocks[21] = bytearray(struct.pack('<9I', 1, 4, 7, 2, 5, 8, 3, 6, 9))
    table.metadata = {8: (0x70, 24)}
    rows = {
        1: struct.pack('<IIIIQ', 1, 21, 2, 2, 21),
        2: struct.pack('<IIIIQ', 2, 22, 1, 1, (second_offset << 20) | 21),
        3: struct.pack('<IIIIQ', 3, 23, 0, 0, 21),
    }
    table.put_dictionary(8, rows, 1)
    return table


class ReviewedActionGroupPacking(unittest.TestCase):
    def test_logical_sort_preserves_complete_key_value_rows(self):
        table = table_fixture()
        table.metadata[6] = (0x30, 24)
        rows = {key: struct.pack('<IIIIQ', key, 0, 1, 1, (offset << 20) | 16)
                for key, offset in ((4, 12), (1, 0), (2, 24))}
        table.put_dictionary(6, rows, 1)
        before = bytes(table.blocks[6])
        self.assertEqual(sort_reviewed_logical_dictionary(table), rows)
        self.assertEqual(table.dictionary(6), rows)
        self.assertEqual(list(table.dictionary(6)), [1, 2, 4])
        self.assertNotEqual(table.blocks[6], before)

    def test_swaps_whole_groups_of_unequal_size(self):
        table = table_fixture()
        before = action_group_contents(table)
        self.assertEqual(repack_reviewed_action_groups(table, [('1', '2')]), before)
        self.assertEqual(action_group_contents(table), before)
        _, runs = action_group_runs(table)
        self.assertEqual([(start, key, len(data)) for start, key, data in runs], [(0, 2, 12), (12, 1, 24)])

    def test_rejects_overlapping_arrays(self):
        with self.assertRaisesRegex(ValueError, 'disjoint contiguous'):
            repack_reviewed_action_groups(table_fixture(second_offset=12), [('1', '2')])

    def test_rejects_empty_group_and_keeps_input(self):
        table = table_fixture()
        before = action_group_contents(table)
        with self.assertRaisesRegex(ValueError, 'distinct nonempty'):
            repack_reviewed_action_groups(table, [('1', '2'), ('2', '3')])
        self.assertEqual(action_group_contents(table), before)
        _, runs = action_group_runs(table)
        self.assertEqual([(start, key) for start, key, _ in runs], [(0, 1), (24, 2)])


if __name__ == '__main__':
    unittest.main()
