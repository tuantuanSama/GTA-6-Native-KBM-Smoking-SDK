import unittest

from audit_reviewed_binding_delta import compare, index_entry


def row(status, key, source, gesture=7):
    return {'status': status, 'key': key, 'bindings': [(gesture, ((source, 0),))]}


class ReviewedBindingAudit(unittest.TestCase):
    def test_layout_default_column_and_option_are_distinct(self):
        self.assertEqual(index_entry('-\t45\t-'), ('layout', '45'))
        self.assertEqual(index_entry('45'), ('layout', '45'))
        self.assertEqual(index_entry('option\t46\t47\t48'), ('option', '46'))
        self.assertEqual(index_entry('group\t45,47'), ('group', '45,47'))

    def test_rejects_malformed_index_rows(self):
        for entry in ('', '-\t45', 'xy', 'group\t45\t47', 'option\t45', 'layout\t45', '45,'):
            with self.subTest(entry=entry), self.assertRaisesRegex(ValueError, 'Malformed'):
                index_entry(entry)

    def test_counts_only_new_verified_mapping(self):
        before = {1: row('controller-only', '', 0x3000), 2: row('unidentified-source', '', 0x6000)}
        after = before | {1: row('mapped', '45', 0x45)}
        report = compare(before, after)
        self.assertEqual(report['new_mapping_count'], 1)
        self.assertEqual(report['remaining_count'], 1)

    def test_wrong_keycap_cannot_count_as_new_mapping(self):
        before = {1: row('controller-only', '', 0x3000)}
        after = {1: row('mapped', '46', 0x45)}
        with self.assertRaisesRegex(ValueError, 'does not match'):
            compare(before, after)

    def test_dropped_mapping_fails(self):
        with self.assertRaisesRegex(ValueError, 'Lost a native mapping'):
            compare({1: row('mapped', '45', 0x45)}, {1: row('missing-index', '', 0x45)})

    def test_new_option_source_requires_separate_evidence(self):
        with self.assertRaisesRegex(ValueError, 'option-dependent'):
            compare({1: row('controller-only', '', 0x3000)}, {1: row('option-dependent', None, 0x45)})

    def test_changed_gesture_or_missing_action_fails(self):
        before = {1: row('mapped', '45', 0x45)}
        with self.assertRaisesRegex(ValueError, 'gesture inventory'):
            compare(before, {1: row('mapped', '45', 0x45, gesture=8)})
        with self.assertRaisesRegex(ValueError, 'gesture inventory'):
            compare(before, {})


if __name__ == '__main__':
    unittest.main()
