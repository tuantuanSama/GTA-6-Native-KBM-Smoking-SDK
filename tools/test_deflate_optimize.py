"""Synthetic RFC-format regressions; no external fixture, asset, or runtime is read."""
from __future__ import annotations

from contextlib import redirect_stderr, redirect_stdout
import hashlib
import io
import itertools
import json
from pathlib import Path
import random
import struct
import sys
import tempfile
import unittest
import zlib

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from tools import deflate_optimize as codec


def compressed(data: bytes, strategy: int = zlib.Z_DEFAULT_STRATEGY, level: int = 9) -> bytes:
    compressor = zlib.compressobj(level, zlib.DEFLATED, 15, 8, strategy)
    return compressor.compress(data) + compressor.flush()


def fixed_then_stored(data: bytes, tail: bytes) -> bytes:
    """Construct an independent mixed stream that needs stored-block realignment."""
    literal_codes = codec.canonical_codes([8] * 144 + [9] * 112 + [7] * 24 + [8] * 8)
    writer = codec.BitWriter()
    writer.write(0, 1)
    writer.write(1, 2)
    for value in data:
        writer.write(*literal_codes[value])
    writer.write(*literal_codes[256])
    writer.write(1, 1)
    writer.write(0, 2)
    writer.align()
    writer.write(len(tail), 16)
    writer.write(len(tail) ^ 65535, 16)
    writer.write_bytes(tail)
    return b"\x78\x9c" + writer.finish() + struct.pack(">I", zlib.adler32(data + tail))


def capture_main(arguments: list[str]) -> tuple[int, str, str]:
    stdout, stderr = io.StringIO(), io.StringIO()
    with redirect_stdout(stdout), redirect_stderr(stderr):
        code = codec.main(arguments)
    return code, stdout.getvalue(), stderr.getvalue()


class DeflateRoundtripTests(unittest.TestCase):
    def test_strict_decoder_accepts_empty_stream(self):
        self.assertEqual(codec.strict_decompress(zlib.compress(b""), 0), b"")

    def test_fixed_stream_has_a_real_size_improvement(self):
        raw = b"abcde" * 2000
        original = compressed(raw, zlib.Z_FIXED)
        result, report = codec.optimize_stream(original)
        self.assertLess(len(result), len(original))
        self.assertEqual(zlib.decompress(result), raw)
        self.assertTrue(report["roundtrip_equal"])
        self.assertEqual(report["output_sha256"], hashlib.sha256(result).hexdigest())

    def test_header_mode_does_not_change_lz_tokens_or_coding_trees(self):
        raw = bytes((i * i + i // 7) % 17 for i in range(6000))
        original = compressed(raw)
        self.assertIn(2, [block.kind for block in codec.parse_blocks(original)])
        result, report = codec.optimize_stream(original, mode="headers")
        before, after = codec.parse_blocks(original), codec.parse_blocks(result)
        self.assertEqual(len(before), len(after))
        for old, new in zip(before, after):
            self.assertEqual(old.tokens, new.tokens)
            self.assertEqual(old.literal_lengths, new.literal_lengths)
            self.assertEqual(old.distance_lengths, new.distance_lengths)
        self.assertLessEqual(len(result), len(original))
        self.assertEqual(zlib.decompress(result), raw)
        self.assertEqual(report["mode"], "headers")

    def test_level_zero_stored_stream_is_preserved(self):
        raw = bytes(range(256)) * 30
        original = compressed(raw, level=0)
        result, report = codec.optimize_stream(original)
        self.assertEqual(result, original)
        self.assertTrue(report["kept_original_stream"])
        self.assertEqual({block.kind for block in codec.parse_blocks(result)}, {0})

    def test_stored_block_after_shrunk_block_is_realigned(self):
        raw, tail = b"a" * 600, bytes(range(93))
        original = fixed_then_stored(raw, tail)
        self.assertEqual(zlib.decompress(original), raw + tail)
        result, _ = codec.optimize_stream(original)
        self.assertLess(len(result), len(original))
        self.assertEqual(zlib.decompress(result), raw + tail)
        blocks = codec.parse_blocks(result)
        self.assertEqual([block.kind for block in blocks], [2, 0])
        self.assertEqual(blocks[-1].stored, tail)
        # The first block actually changed the following block's alignment.
        self.assertNotEqual(codec.parse_blocks(original)[0].end % 8, blocks[0].end % 8)

    def test_mixed_sync_flush_blocks_and_history_roundtrip(self):
        compressor = zlib.compressobj(6)
        first = b"nonsecret synthetic prefix " * 80
        second = b"nonsecret synthetic prefix " * 40 + b"tail"
        original = compressor.compress(first) + compressor.flush(zlib.Z_SYNC_FLUSH)
        original += compressor.compress(second) + compressor.flush()
        result, _ = codec.optimize_stream(original)
        self.assertEqual(zlib.decompress(result), first + second)
        self.assertLessEqual(len(result), len(original))

    def test_varied_synthetic_corpus(self):
        rng = random.Random(38491)
        samples = [b"", b"x", bytes(range(256)), b"z" * 4100,
                   bytes(rng.randrange(256) for _ in range(2300)),
                   bytes(rng.randrange(8) for _ in range(3200)),
                   b"synthetic recurring phrase\n" * 190]
        for ordinal, raw in enumerate(samples):
            for strategy in (zlib.Z_DEFAULT_STRATEGY, zlib.Z_FIXED, zlib.Z_HUFFMAN_ONLY):
                with self.subTest(sample=ordinal, strategy=strategy):
                    original = compressed(raw, strategy)
                    result, _ = codec.optimize_stream(original, iterations=4)
                    self.assertEqual(zlib.decompress(result), raw)
                    self.assertLessEqual(len(result), len(original))

    def test_deterministic_output(self):
        original = compressed(b"fixture-independent input" * 170, zlib.Z_FIXED)
        first, _ = codec.optimize_stream(original)
        second, _ = codec.optimize_stream(original)
        self.assertEqual(first, second)

    def test_trailing_and_concatenated_streams_are_rejected(self):
        stream = zlib.compress(b"sample")
        for suffix in (b"\0", b"unexpected suffix", stream):
            with self.subTest(suffix_length=len(suffix)), self.assertRaises(codec.FormatError):
                codec.optimize_stream(stream + suffix)

    def test_truncated_header_body_and_checksum_are_rejected(self):
        stream = zlib.compress(b"sample" * 99)
        for cut in (0, 1, 2, 5, len(stream) - 1):
            with self.subTest(cut=cut), self.assertRaises(codec.FormatError):
                codec.optimize_stream(stream[:cut])

    def test_wrong_checksum_is_rejected(self):
        stream = bytearray(zlib.compress(b"sample"))
        stream[-1] ^= 1
        with self.assertRaises(codec.FormatError):
            codec.optimize_stream(bytes(stream))

    def test_dictionary_raw_deflate_and_gzip_are_explicitly_rejected(self):
        compressor = zlib.compressobj(zdict=b"a prearranged synthetic dictionary")
        dictionary_stream = compressor.compress(b"synthetic dictionary") + compressor.flush()
        raw_deflate = zlib.compress(b"sample", wbits=-15)
        gzip = zlib.compress(b"sample", wbits=31)
        for stream in (dictionary_stream, raw_deflate, gzip):
            with self.subTest(wrapper=stream[:2]), self.assertRaises(codec.FormatError):
                codec.optimize_stream(stream)

    def test_decoded_size_is_bounded(self):
        stream = zlib.compress(b"a" * 20000)
        with self.assertRaises(codec.FormatError):
            codec.optimize_stream(stream, max_decoded=19999)
        self.assertEqual(codec.strict_decompress(stream, 20000), b"a" * 20000)

    def test_block_and_token_budgets_are_enforced(self):
        stream = fixed_then_stored(b"abcdef", b"tail")
        with self.assertRaises(codec.FormatError):
            codec.optimize_stream(stream, max_blocks=1)
        with self.assertRaises(codec.FormatError):
            codec.optimize_stream(stream, max_tokens=5)

    def test_invalid_budget_values_are_rejected_without_assertions(self):
        stream = zlib.compress(b"x")
        for kwargs in ({"iterations": 0}, {"iterations": 65}, {"max_blocks": 0},
                       {"max_tokens": -1}, {"max_decoded": -1}, {"mode": "unknown"}):
            with self.subTest(kwargs=kwargs), self.assertRaises(codec.FormatError):
                codec.optimize_stream(stream, **kwargs)

    def test_reports_never_contain_payloads(self):
        marker = b"unique_synthetic_marker_please_do_not_dump"
        _, report = codec.optimize_stream(zlib.compress(marker))
        encoded = json.dumps(report)
        self.assertNotIn(marker.decode(), encoded)
        self.assertNotIn(marker.hex(), encoded)


class HuffmanTests(unittest.TestCase):
    def test_package_merge_matches_bruteforce_small_optimum(self):
        # Independent exhaustive enumeration of legal code lengths, not a second
        # implementation of the optimizer's package-merge algorithm.
        for frequencies in ([1, 1, 9], [1, 2, 4, 10], [1, 2, 3, 5, 8]):
            with self.subTest(frequencies=frequencies):
                result = codec.bounded_code_lengths(list(frequencies), 3)
                valid = [widths for widths in itertools.product(range(1, 4), repeat=len(frequencies))
                         if sum(1 << (3 - width) for width in widths) <= 8]
                optimum = min(sum(w * f for w, f in zip(widths, frequencies)) for widths in valid)
                self.assertEqual(sum(w * f for w, f in zip(result, frequencies)), optimum)

    def test_single_symbol_and_unused_symbols(self):
        self.assertEqual(codec.bounded_code_lengths([0, 20, 0], 7), [0, 1, 0])

    def test_impossible_or_invalid_alphabets_rejected(self):
        for frequencies, bound in (([0, 0], 7), ([1] * 5, 2), ([1, -1], 7), ([True], 7), ([1], 0)):
            with self.subTest(frequencies=frequencies, bound=bound), self.assertRaises(codec.FormatError):
                codec.bounded_code_lengths(frequencies, bound)

    def test_oversubscribed_tree_and_truncated_bit_read_rejected(self):
        with self.assertRaises(codec.FormatError):
            codec.canonical_codes([1, 1, 1])
        with self.assertRaises(codec.FormatError):
            codec.BitReader(b"\0").read(9)


class OptimizerCommandLineTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="deflate-source-test-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.source = self.root / "input.zlib"
        self.output = self.root / "output.zlib"
        self.report = self.root / "report.json"
        self.raw = b"abcde" * 2000
        self.source.write_bytes(compressed(self.raw, zlib.Z_FIXED))

    def test_cli_writes_only_explicit_outputs_and_payload_free_report(self):
        code, stdout, stderr = capture_main(["--input", str(self.source), "--output", str(self.output),
                                            "--report", str(self.report)])
        self.assertEqual((code, stderr), (0, ""))
        self.assertEqual(zlib.decompress(self.output.read_bytes()), self.raw)
        self.assertEqual(json.loads(stdout), json.loads(self.report.read_text(encoding="utf-8")))
        self.assertNotIn(str(self.root), stdout)
        self.assertEqual({p.name for p in self.root.iterdir()}, {"input.zlib", "output.zlib", "report.json"})

    def test_cli_refuses_existing_output_and_input_alias_even_with_force(self):
        self.output.write_bytes(b"keep")
        code, _, _ = capture_main(["--input", str(self.source), "--output", str(self.output)])
        self.assertEqual(code, 2)
        self.assertEqual(self.output.read_bytes(), b"keep")
        original = self.source.read_bytes()
        code, _, _ = capture_main(["--input", str(self.source), "--output", str(self.source), "--force"])
        self.assertEqual(code, 2)
        self.assertEqual(self.source.read_bytes(), original)

    def test_cli_rejects_output_and_report_alias(self):
        code, _, _ = capture_main(["--input", str(self.source), "--output", str(self.output),
                                   "--report", str(self.output)])
        self.assertEqual(code, 2)
        self.assertFalse(self.output.exists())

    def test_cli_rejects_oversized_input_before_output_creation(self):
        code, _, stderr = capture_main(["--input", str(self.source), "--output", str(self.output),
                                        "--max-input-bytes", "1"])
        self.assertEqual(code, 2)
        self.assertIn("size limit", json.loads(stderr)["error"])
        self.assertFalse(self.output.exists())

    def test_cli_failure_has_no_payload_dump(self):
        self.source.write_bytes(b"private-looking synthetic marker, invalid stream")
        code, stdout, stderr = capture_main(["--input", str(self.source), "--output", str(self.output)])
        self.assertEqual(code, 2)
        self.assertEqual(stdout, "")
        self.assertNotIn("private-looking", stderr)
        self.assertFalse(self.output.exists())

    def test_force_output_that_hardlinks_input_is_rejected(self):
        alias = self.root / "hardlink.zlib"
        try:
            alias.hardlink_to(self.source)
        except OSError:
            self.skipTest("filesystem does not support hard links")
        original = self.source.read_bytes()
        code, _, _ = capture_main(["--input", str(self.source), "--output", str(alias), "--force"])
        self.assertEqual(code, 2)
        self.assertEqual(self.source.read_bytes(), original)


if __name__ == "__main__":
    unittest.main()
