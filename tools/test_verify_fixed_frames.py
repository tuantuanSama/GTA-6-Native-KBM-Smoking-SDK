"""Synthetic fixed-frame verifier tests; every byte container is generated here."""
from __future__ import annotations

from contextlib import redirect_stderr, redirect_stdout
import copy
import hashlib
import io
import json
from pathlib import Path
import struct
import sys
import tempfile
import unittest
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from tools import verify_fixed_frames as frames
from tools import deflate_optimize as codec


def stored_stream(raw: bytes) -> bytes:
    # Independent canonical final stored block. Both fixture variants have
    # exactly the same encoded size even when one decoded byte changes.
    return b"\x78\x01\x01" + struct.pack("<HH", len(raw), len(raw) ^ 65535) + raw + struct.pack(">I", zlib.adler32(raw))


def capture_main(arguments: list[str]) -> tuple[int, str, str]:
    stdout, stderr = io.StringIO(), io.StringIO()
    with redirect_stdout(stdout), redirect_stderr(stderr):
        code = frames.main(arguments)
    return code, stdout.getvalue(), stderr.getvalue()


class FixedFrameTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="fixed-frame-source-test-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.baseline, self.candidate = self.root / "before.bin", self.root / "after.bin"
        self.old_raw, self.new_raw, self.second_raw = b"ABCDEFGHIJ", b"ABCxEFGHIJ", b"unchanged second"
        first_old, first_new, second = map(stored_stream, (self.old_raw, self.new_raw, self.second_raw))
        self.prefix, self.gap, self.suffix = b"SYNTHETIC-CONTAINER", b"::gap::", b"::end::"
        self.baseline.write_bytes(self.prefix + first_old + self.gap + second + self.suffix)
        self.candidate.write_bytes(self.prefix + first_new + self.gap + second + self.suffix)
        self.spec = {"version": 1, "frames": [
            {"name": "first", "offset": len(self.prefix), "compressed_size": len(first_old),
             "decoded_size": len(self.old_raw), "decoded_mutable_ranges": [{"offset": 3, "size": 1}]},
            {"name": "second", "offset": len(self.prefix) + len(first_old) + len(self.gap),
             "compressed_size": len(second), "decoded_size": len(self.second_raw), "encoded_policy": "identical"}]}

    def verify(self, spec=None):
        return frames.verify_files(self.baseline, self.candidate, spec if spec is not None else self.spec)

    def test_explicit_decoded_mutation_and_verbatim_second_frame_pass(self):
        report = self.verify()
        self.assertEqual(report["status"], "passed")
        self.assertTrue(report["outside_frames_equal"])
        self.assertEqual(report["frames"][0]["changed_decoded_bytes"], 1)
        self.assertTrue(report["frames"][1]["encoded_equal"])
        self.assertTrue(report["frames"][1]["decoded_equal"])

    def test_default_policy_requires_all_decoded_bytes_identical(self):
        del self.spec["frames"][0]["decoded_mutable_ranges"]
        with self.assertRaisesRegex(codec.FormatError, "decoded changes"):
            self.verify()
        self.candidate.write_bytes(self.baseline.read_bytes())
        self.assertEqual(self.verify()["status"], "passed")

    def test_recompression_to_same_extent_with_identical_decoded_data_passes(self):
        raw = b"abcde" * 1000
        compressor = zlib.compressobj(9, zlib.DEFLATED, 15, 8, zlib.Z_FIXED)
        before = compressor.compress(raw) + compressor.flush()
        after = bytearray(before)
        # FLEVEL is advisory and does not change DEFLATE payload or stream size.
        after[:2] = b"\x78\xda"
        self.baseline.write_bytes(before)
        self.candidate.write_bytes(after)
        spec = {"version": 1, "frames": [{"offset": 0, "compressed_size": len(before), "decoded_size": len(raw)}]}
        report = self.verify(spec)
        self.assertFalse(report["frames"][0]["encoded_equal"])
        self.assertTrue(report["frames"][0]["decoded_equal"])

    def test_immutable_encoded_policy_rejects_recompression(self):
        self.spec["frames"][0]["encoded_policy"] = "identical"
        with self.assertRaisesRegex(codec.FormatError, "required to be identical"):
            self.verify()

    def test_mutation_outside_frames_is_rejected(self):
        for at in (0, len(self.prefix) + self.spec["frames"][0]["compressed_size"], self.candidate.stat().st_size - 1):
            with self.subTest(offset=at):
                original = self.candidate.read_bytes()
                changed = bytearray(original)
                changed[at] ^= 1
                self.candidate.write_bytes(changed)
                with self.assertRaisesRegex(codec.FormatError, "outside"):
                    self.verify()
                self.candidate.write_bytes(original)

    def test_container_size_change_rejected(self):
        self.candidate.write_bytes(self.candidate.read_bytes() + b"x")
        with self.assertRaisesRegex(codec.FormatError, "sizes differ"):
            self.verify()

    def test_declared_frame_cannot_include_trailing_padding(self):
        self.spec["frames"][0]["compressed_size"] += 1
        with self.assertRaisesRegex(codec.FormatError, "trailing"):
            self.verify()

    def test_declared_frame_cannot_be_truncated(self):
        self.spec["frames"][0]["compressed_size"] -= 1
        # First reject undeclared changed checksum byte, or incomplete zlib
        # when both containers are otherwise identical.
        self.candidate.write_bytes(self.baseline.read_bytes())
        with self.assertRaisesRegex(codec.FormatError, "incomplete"):
            self.verify()

    def test_wrong_decoded_size_and_hashes_rejected(self):
        for field, value in (("decoded_size", 99), ("baseline_decoded_sha256", "0" * 64),
                             ("candidate_decoded_sha256", "1" * 64)):
            with self.subTest(field=field):
                spec = copy.deepcopy(self.spec)
                spec["frames"][0][field] = value
                with self.assertRaises(codec.FormatError):
                    self.verify(spec)

    def test_optional_container_and_decoded_hashes_are_enforced(self):
        self.spec["baseline_sha256"] = hashlib.sha256(self.baseline.read_bytes()).hexdigest()
        self.spec["candidate_sha256"] = hashlib.sha256(self.candidate.read_bytes()).hexdigest()
        first = self.spec["frames"][0]
        first["baseline_decoded_sha256"] = hashlib.sha256(self.old_raw).hexdigest()
        first["candidate_decoded_sha256"] = hashlib.sha256(self.new_raw).hexdigest()
        self.assertEqual(self.verify()["status"], "passed")
        self.spec["candidate_sha256"] = "0" * 64
        with self.assertRaisesRegex(codec.FormatError, "container digest"):
            self.verify()

    def test_bad_frame_ranges_and_overlap_rejected(self):
        for change in (lambda s: s["frames"][0].update(offset=-1),
                       lambda s: s["frames"][0].update(offset=True),
                       lambda s: s["frames"][0].update(compressed_size=0),
                       lambda s: s["frames"][0].update(offset=10 ** 30),
                       lambda s: s["frames"][1].update(offset=s["frames"][0]["offset"]),
                       lambda s: s["frames"][1].update(name="first")):
            spec = copy.deepcopy(self.spec)
            change(spec)
            with self.subTest(spec=spec), self.assertRaises(codec.FormatError):
                self.verify(spec)

    def test_unknown_fields_and_versions_rejected(self):
        for change in (lambda s: s.update(version=2), lambda s: s.update(version=True),
                       lambda s: s.update(unrecognized=True),
                       lambda s: s["frames"][0].update(decoded_mutable_range=[]),
                       lambda s: s["frames"][0].update(encoded_policy="ignore")):
            spec = copy.deepcopy(self.spec)
            change(spec)
            with self.subTest(spec=spec), self.assertRaises(codec.FormatError):
                self.verify(spec)

    def test_decoded_mutable_ranges_must_fit_and_not_overlap(self):
        cases = ([{"offset": 8, "size": 3}], [{"offset": 0, "size": 0}],
                 [{"offset": 0, "size": 4}, {"offset": 3, "size": 2}],
                 [{"offset": True, "size": 2}])
        for ranges in cases:
            spec = copy.deepcopy(self.spec)
            spec["frames"][0]["decoded_mutable_ranges"] = ranges
            with self.subTest(ranges=ranges), self.assertRaises(codec.FormatError):
                self.verify(spec)

    def test_hexadecimal_offsets_and_unsorted_declarations_are_normalized(self):
        self.spec["frames"].reverse()
        for frame in self.spec["frames"]:
            frame["offset"] = hex(frame["offset"])
        self.assertEqual(self.verify()["status"], "passed")

    def test_explicit_encoded_and_decoded_limits(self):
        with self.assertRaises(codec.FormatError):
            frames.verify_files(self.baseline, self.candidate, self.spec, max_frame_bytes=1)
        with self.assertRaises(codec.FormatError):
            frames.verify_files(self.baseline, self.candidate, self.spec, max_decoded_bytes=1)

    def test_corrupt_checksum_in_declared_frame_rejected(self):
        data = bytearray(self.candidate.read_bytes())
        frame = self.spec["frames"][0]
        data[frame["offset"] + frame["compressed_size"] - 1] ^= 1
        self.candidate.write_bytes(data)
        with self.assertRaisesRegex(codec.FormatError, "checksum"):
            self.verify()

    def test_reports_never_include_input_paths_or_decoded_payload(self):
        encoded = json.dumps(self.verify())
        for marker in (str(self.root), self.old_raw.decode(), self.new_raw.decode(), self.second_raw.decode()):
            self.assertNotIn(marker, encoded)

    def test_cli_writes_explicit_report_and_never_touches_inputs(self):
        spec_path, report_path = self.root / "spec.json", self.root / "report.json"
        spec_path.write_text(json.dumps(self.spec), encoding="utf-8")
        original = self.baseline.read_bytes(), self.candidate.read_bytes()
        args = ["--baseline", str(self.baseline), "--candidate", str(self.candidate),
                "--spec", str(spec_path), "--report", str(report_path)]
        code, stdout, stderr = capture_main(args)
        self.assertEqual((code, stderr), (0, ""))
        self.assertEqual(json.loads(stdout), json.loads(report_path.read_text(encoding="utf-8")))
        self.assertEqual(original, (self.baseline.read_bytes(), self.candidate.read_bytes()))
        # Existing reports require force; input and spec aliases are always refused.
        self.assertEqual(capture_main(args)[0], 2)
        for path in (self.baseline, self.candidate, spec_path):
            with self.subTest(path=path.name):
                alias_args = args[:-1] + [str(path), "--force"]
                self.assertEqual(capture_main(alias_args)[0], 2)
        self.assertEqual(original, (self.baseline.read_bytes(), self.candidate.read_bytes()))

    def test_cli_rejects_duplicate_json_fields(self):
        spec_path = self.root / "duplicate.json"
        text = json.dumps(self.spec).replace('"version": 1', '"version": 2, "version": 1', 1)
        spec_path.write_text(text, encoding="utf-8")
        code, _, stderr = capture_main(["--baseline", str(self.baseline), "--candidate", str(self.candidate),
                                        "--spec", str(spec_path)])
        self.assertEqual(code, 2)
        self.assertIn("duplicate", json.loads(stderr)["error"])

    def test_cli_rejects_malformed_spec_without_a_traceback(self):
        spec_path = self.root / "malformed.json"
        spec_path.write_text("{", encoding="utf-8")
        code, stdout, stderr = capture_main(["--baseline", str(self.baseline), "--candidate", str(self.candidate),
                                            "--spec", str(spec_path)])
        self.assertEqual(code, 2)
        self.assertEqual(stdout, "")
        self.assertEqual(json.loads(stderr)["status"], "failed")
        self.assertNotIn("Traceback", stderr)


if __name__ == "__main__":
    unittest.main()
