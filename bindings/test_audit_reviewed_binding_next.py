from pathlib import Path
import unittest

from audit_reviewed_binding_next import audit_aliases, load
from build_v6_reviewed_bindings import prior_plan_paths


class ReviewedCandidateAudit(unittest.TestCase):
    def test_inherits_installed_defaults_and_reviewed_aliases(self):
        base = {'installed_profile': {'fallback_rows': [['INSPECT', '0x2016', '0x49']]}}
        aliases = audit_aliases(base, [{'source_keys': {'0x201b': ['0x42', '0x4a']}}])
        self.assertEqual(aliases, {0x2016: (0x49,), 0x201b: (0x42, 0x4a)})

    def test_latest_reviewed_alias_replaces_previous_entry(self):
        base = {'installed_profile': {'fallback_rows': []}, 'source_keys': {'0x200b': ['0xc0']}}
        later = [{'source_keys': {'0x200b': ['0x54']}}]
        self.assertEqual(audit_aliases(base, later)[0x200b], (0x54,))

    def test_workspace_chain_reserves_trunk_hotkey_candidates(self):
        root = Path(__file__).parent
        base = root / 'native_v6_reviewed_binding_plan.json'
        paths = prior_plan_paths(root / 'native_v6_reviewed_plan_chain.json', base)
        aliases = audit_aliases(load(base), [load(path) for path in paths])
        self.assertIn(0x4a, aliases[0x201b])
        self.assertIn(0x4a, aliases[0x201c])
        self.assertEqual(aliases[0x200b], (0xc0,))


if __name__ == '__main__':
    unittest.main()
