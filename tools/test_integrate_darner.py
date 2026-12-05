"""Synthetic checks for version-safe Darner source integration."""
import difflib
import json
from pathlib import Path
import tempfile
import unittest

from integrate_darner import apply_hunks, digest, integrate, patch_sections, MANIFEST


class IntegrationTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        root = Path(self.temp.name)
        self.addon, self.workspace = root / "addon", root / "runtime"
        self.workspace.mkdir()
        for relative in ["Cargo.toml", "apps/darner/Cargo.toml"]:
            path = self.workspace / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("# synthetic workspace\n", encoding="utf-8")
        self.target = self.workspace / "crates/input.rs"
        self.target.parent.mkdir()
        self.target.write_text("old\n", encoding="utf-8")
        patch = "".join(difflib.unified_diff(["old\n"], ["new\n"], fromfile="a/crates/input.rs", tofile="b/crates/input.rs"))
        self.patch = self.addon / "native-kbm/darner/integration.patch"
        self.patch.parent.mkdir(parents=True)
        self.patch.write_text(patch, encoding="utf-8")
        self.module = self.addon / "native-kbm/darner-core/extra.rs"
        self.module.parent.mkdir()
        self.module.write_text("// synthetic module\n", encoding="utf-8")
        self.manifest = {
            "format": 1, "variant": "darner",
            "patch": "native-kbm/darner/integration.patch", "patch_sha256": digest(patch),
            "patches": [{"target": "crates/input.rs", "before_sha256": digest("old\n"), "after_sha256": digest("new\n")}],
            "overlays": [{"source": "native-kbm/darner-core/extra.rs", "target": "crates/extra.rs", "sha256": digest("// synthetic module\n")}],
        }
        self.save_manifest()

    def save_manifest(self):
        (self.addon / MANIFEST).write_text(json.dumps(self.manifest), encoding="utf-8")

    def test_preview_checks_every_file_without_writing(self):
        self.assertEqual(integrate(self.workspace, self.addon), ["crates/input.rs", "crates/extra.rs"])
        self.assertEqual(self.target.read_text(), "old\n")
        self.assertFalse((self.workspace / "crates/extra.rs").exists())
        self.assertFalse((self.workspace / ".native-kbm-backups").exists())

    def test_apply_backs_up_originals_and_is_idempotent(self):
        integrate(self.workspace, self.addon, write=True)
        self.assertEqual(self.target.read_text(), "new\n")
        saved = list((self.workspace / ".native-kbm-backups").rglob("input.rs"))
        self.assertEqual(len(saved), 1)
        self.assertEqual(saved[0].read_text(), "old\n")
        self.assertEqual(integrate(self.workspace, self.addon, write=True), [])

    def test_stale_upstream_refuses_before_any_file_changes(self):
        self.target.write_text("upstream changed\n")
        with self.assertRaisesRegex(ValueError, "baseline differs"):
            integrate(self.workspace, self.addon, write=True)
        self.assertEqual(self.target.read_text(), "upstream changed\n")
        self.assertFalse((self.workspace / "crates/extra.rs").exists())

    def test_tampered_module_refuses_before_patched_file_is_written(self):
        self.module.write_text("tampered\n")
        with self.assertRaisesRegex(ValueError, "module checksum"):
            integrate(self.workspace, self.addon, write=True)
        self.assertEqual(self.target.read_text(), "old\n")

    def test_existing_local_module_is_not_overwritten(self):
        extra = self.workspace / "crates/extra.rs"
        extra.write_text("local edits\n")
        with self.assertRaisesRegex(ValueError, "Existing module differs"):
            integrate(self.workspace, self.addon, write=True)
        self.assertEqual(extra.read_text(), "local edits\n")
        self.assertEqual(self.target.read_text(), "old\n")

    def test_known_prior_overlay_is_upgraded_and_backed_up(self):
        extra = self.workspace / "crates/extra.rs"
        previous = "// last released module\n"
        extra.write_text(previous)
        self.manifest["overlays"][0]["previous_sha256"] = [digest(previous)]
        self.save_manifest()
        self.assertEqual(integrate(self.workspace, self.addon), ["crates/input.rs", "crates/extra.rs"])
        self.assertEqual(extra.read_text(), previous)
        integrate(self.workspace, self.addon, write=True)
        backups = list((self.workspace / ".native-kbm-backups").rglob("extra.rs"))
        self.assertEqual([path.read_text() for path in backups], [previous])
        self.assertEqual(extra.read_text(), self.module.read_text())
        self.assertEqual(integrate(self.workspace, self.addon, write=True), [])

    def test_malformed_prior_overlay_checksums_fail_before_writing(self):
        self.manifest["overlays"][0]["previous_sha256"] = ["invalid"]
        self.save_manifest()
        with self.assertRaisesRegex(ValueError, "Invalid previous overlay checksums"):
            integrate(self.workspace, self.addon, write=True)
        self.assertEqual(self.target.read_text(), "old\n")
        self.assertFalse((self.workspace / "crates/extra.rs").exists())

    def test_traversal_destination_is_rejected(self):
        self.manifest["overlays"][0]["target"] = "../outside.rs"
        self.save_manifest()
        with self.assertRaisesRegex(ValueError, "escapes"):
            integrate(self.workspace, self.addon, write=True)
        self.assertFalse((self.workspace.parent / "outside.rs").exists())
        self.assertEqual(self.target.read_text(), "old\n")

    def test_patch_checksum_is_required(self):
        self.patch.write_text(self.patch.read_text() + "tampered\n")
        with self.assertRaisesRegex(ValueError, "patch checksum"):
            integrate(self.workspace, self.addon, write=True)

    def test_patch_deletions_and_insertions_preserve_surrounding_lines(self):
        before = "alpha\nbeta\ngamma\ndelta\n"
        after = "start\nalpha\ngamma\ndelta\nend\n"
        patch = "".join(difflib.unified_diff(before.splitlines(True), after.splitlines(True), fromfile="a/probe.rs", tofile="b/probe.rs"))
        self.assertEqual(apply_hunks(before, patch_sections(patch)["probe.rs"]), after)

    def test_patch_context_must_match(self):
        patch = self.patch.read_text()
        with self.assertRaisesRegex(ValueError, "context differs"):
            apply_hunks("other\n", patch_sections(patch)["crates/input.rs"])


    def test_standard_patch_preserves_a_missing_final_newline(self):
        marker = "\\ No newline at end of file\n"
        for before, after in [("old\n", "new"), ("old", "new\n"), ("old", "new")]:
            with self.subTest(before=before, after=after):
                lines = ["@@ -1 +1 @@\n", "-old\n"]
                if not before.endswith("\n"):
                    lines.append(marker)
                lines.append("+new\n")
                if not after.endswith("\n"):
                    lines.append(marker)
                self.assertEqual(apply_hunks(before, lines), after)

    def test_no_final_newline_integration_keeps_checksums_and_idempotence(self):
        patch = "--- a/crates/input.rs\n+++ b/crates/input.rs\n@@ -1 +1 @@\n-old\n+new\n\\ No newline at end of file\n"
        self.patch.write_text(patch, encoding="utf-8")
        self.manifest["patch_sha256"] = digest(patch)
        self.manifest["patches"][0]["after_sha256"] = digest("new")
        self.save_manifest()
        integrate(self.workspace, self.addon, write=True)
        self.assertEqual(self.target.read_bytes(), b"new")
        self.assertEqual(integrate(self.workspace, self.addon, write=True), [])


if __name__ == "__main__":
    unittest.main()