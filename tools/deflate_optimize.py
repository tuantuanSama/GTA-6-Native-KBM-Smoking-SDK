"""Optimize zlib-wrapped DEFLATE coding without changing decoded bytes.

This module depends only on the Python standard library. Inputs and outputs are
explicit; it has no knowledge of an archive, application, or resource format.
"""
from __future__ import annotations

import argparse
from collections import Counter
from dataclasses import dataclass
import hashlib
import json
from pathlib import Path
import sys
import zlib

LENGTH_BASE = (3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31,
               35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258)
LENGTH_EXTRA = (0,) * 8 + (1,) * 4 + (2,) * 4 + (3,) * 4 + (4,) * 4 + (5,) * 4 + (0,)
DISTANCE_BASE = (1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129,
                 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097,
                 6145, 8193, 12289, 16385, 24577)
DISTANCE_EXTRA = (0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7,
                  8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13)
CODE_LENGTH_ORDER = (16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15)
DEFAULT_MAX_INPUT = 4 * 1024 * 1024
DEFAULT_MAX_DECODED = 8 * 1024 * 1024


class FormatError(ValueError):
    """The input or a declared constraint is invalid or unsupported."""


def _integer(value: int, name: str, minimum: int = 0) -> int:
    if type(value) is not int or value < minimum:
        raise FormatError(f"{name} must be an integer >= {minimum}")
    return value


def strict_decompress(stream: bytes, max_decoded: int = DEFAULT_MAX_DECODED) -> bytes:
    """Decode one complete zlib stream with a bounded output and no trailing data."""
    _integer(max_decoded, "max_decoded")
    if len(stream) < 6:
        raise FormatError("truncated zlib wrapper")
    cmf, flags = stream[:2]
    if cmf & 15 != 8 or cmf >> 4 > 7 or (cmf * 256 + flags) % 31:
        raise FormatError("invalid zlib header")
    if flags & 32:
        raise FormatError("preset dictionaries are unsupported")
    decoder = zlib.decompressobj()
    try:
        decoded = decoder.decompress(stream, max_decoded + 1)
    except zlib.error as exc:
        raise FormatError("invalid DEFLATE stream or checksum") from exc
    if len(decoded) > max_decoded or decoder.unconsumed_tail:
        raise FormatError("decoded size limit exceeded")
    if not decoder.eof:
        raise FormatError("incomplete zlib stream")
    if decoder.unused_data:
        raise FormatError("trailing or concatenated data is forbidden")
    return decoded


class BitReader:
    def __init__(self, data: bytes, position: int = 0):
        self.data = data
        self.position = position

    def read(self, width: int) -> int:
        if width < 0 or self.position + width > len(self.data) * 8:
            raise FormatError("truncated DEFLATE bits")
        start = self.position // 8
        shift = self.position % 8
        value = int.from_bytes(self.data[start:(self.position + width + 7) // 8], "little")
        self.position += width
        return (value >> shift) & ((1 << width) - 1)

    def align(self) -> None:
        self.position = (self.position + 7) // 8 * 8

    def read_bytes(self, count: int) -> bytes:
        if self.position % 8 or self.position + count * 8 > len(self.data) * 8:
            raise FormatError("truncated or unaligned stored block")
        start = self.position // 8
        self.position += count * 8
        return self.data[start:start + count]


class BitWriter:
    def __init__(self):
        self.data = bytearray()
        self.pending = 0
        self.width = 0
        self.position = 0

    def write(self, value: int, width: int) -> None:
        if width < 0 or value < 0 or value >= 1 << width:
            raise FormatError("invalid encoded bit field")
        self.pending |= value << self.width
        self.width += width
        self.position += width
        while self.width >= 8:
            self.data.append(self.pending & 255)
            self.pending >>= 8
            self.width -= 8

    def copy(self, source: bytes, start: int, width: int) -> None:
        reader = BitReader(source, start)
        while width:
            count = min(width, 24)
            self.write(reader.read(count), count)
            width -= count

    def align(self) -> None:
        self.write(0, (-self.position) % 8)

    def write_bytes(self, data: bytes) -> None:
        if self.width:
            raise FormatError("unaligned stored block output")
        self.data.extend(data)
        self.position += len(data) * 8

    def finish(self) -> bytes:
        return bytes(self.data) + (bytes((self.pending,)) if self.width else b"")


def canonical_codes(lengths: list[int] | tuple[int, ...]) -> dict[int, tuple[int, int]]:
    """Return reversed canonical codes as symbol -> (bits, width)."""
    counts = [0] * 16
    for width in lengths:
        if type(width) is not int or not 0 <= width <= 15:
            raise FormatError("invalid Huffman code length")
        if width:
            counts[width] += 1
    available = 1
    for width in range(1, 16):
        available = available * 2 - counts[width]
        if available < 0:
            raise FormatError("oversubscribed Huffman tree")
    next_code = [0] * 16
    code = 0
    for width in range(1, 16):
        code = (code + counts[width - 1]) << 1
        next_code[width] = code
    result = {}
    for symbol, width in enumerate(lengths):
        if not width:
            continue
        code = next_code[width]
        next_code[width] += 1
        reversed_code = 0
        for _ in range(width):
            reversed_code = reversed_code * 2 + (code & 1)
            code >>= 1
        result[symbol] = (reversed_code, width)
    return result


def _read_symbol(reader: BitReader, codes: dict[tuple[int, int], int]) -> int:
    code = 0
    for width in range(1, 16):
        code |= reader.read(1) << (width - 1)
        if (code, width) in codes:
            return codes[code, width]
    raise FormatError("invalid Huffman symbol")


@dataclass
class Block:
    kind: int
    final: bool
    start: int
    end: int
    header_end: int
    literal_lengths: list[int]
    distance_lengths: list[int]
    code_lengths: list[int]
    tokens: list[tuple[int, int]]  # (literal, 0) or (match length, distance)
    stored: bytes = b""


def parse_blocks(stream: bytes, *, max_decoded: int = DEFAULT_MAX_DECODED,
                 max_blocks: int = 4096, max_tokens: int = 1_000_000) -> list[Block]:
    """Validate the wrapper first, then parse stored, fixed, and dynamic blocks."""
    _integer(max_blocks, "max_blocks", 1)
    _integer(max_tokens, "max_tokens", 1)
    decoded = strict_decompress(stream, max_decoded)
    reader = BitReader(stream[2:-4])
    blocks = []
    raw_position = 0
    token_count = 0
    while True:
        if len(blocks) >= max_blocks:
            raise FormatError("block limit exceeded")
        start = reader.position
        final, kind = bool(reader.read(1)), reader.read(2)
        if kind == 0:
            reader.align()
            count, inverse = reader.read(16), reader.read(16)
            if count ^ inverse != 65535:
                raise FormatError("invalid stored block length")
            stored = reader.read_bytes(count)
            raw_position += count
            blocks.append(Block(kind, final, start, reader.position, start + 3,
                                [], [], [], [], stored))
        else:
            code_lengths = []
            if kind == 1:
                literal_lengths = [8] * 144 + [9] * 112 + [7] * 24 + [8] * 8
                distance_lengths = [5] * 32
            elif kind == 2:
                nl, nd, nc = reader.read(5) + 257, reader.read(5) + 1, reader.read(4) + 4
                if nl > 286:
                    raise FormatError("reserved literal/length alphabet size")
                code_lengths = [0] * 19
                for symbol in CODE_LENGTH_ORDER[:nc]:
                    code_lengths[symbol] = reader.read(3)
                code_decoder = {code: symbol for symbol, code in canonical_codes(code_lengths).items()}
                sequence = []
                while len(sequence) < nl + nd:
                    symbol = _read_symbol(reader, code_decoder)
                    if symbol < 16:
                        sequence.append(symbol)
                    elif symbol == 16:
                        if not sequence:
                            raise FormatError("repeat without a previous code length")
                        sequence.extend([sequence[-1]] * (reader.read(2) + 3))
                    elif symbol == 17:
                        sequence.extend([0] * (reader.read(3) + 3))
                    else:
                        sequence.extend([0] * (reader.read(7) + 11))
                    if len(sequence) > nl + nd:
                        raise FormatError("code-length repeat exceeds alphabet")
                literal_lengths, distance_lengths = sequence[:nl], sequence[nl:]
            else:
                raise FormatError("reserved DEFLATE block type")
            if not literal_lengths[256]:
                raise FormatError("end-of-block symbol is absent")
            literal_decoder = {code: symbol for symbol, code in canonical_codes(literal_lengths).items()}
            distance_decoder = {code: symbol for symbol, code in canonical_codes(distance_lengths).items()}
            header_end = reader.position
            tokens = []
            while True:
                symbol = _read_symbol(reader, literal_decoder)
                if symbol == 256:
                    break
                if symbol < 256:
                    tokens.append((symbol, 0))
                    raw_position += 1
                else:
                    index = symbol - 257
                    if not 0 <= index < len(LENGTH_BASE):
                        raise FormatError("reserved length symbol")
                    length = LENGTH_BASE[index] + reader.read(LENGTH_EXTRA[index])
                    distance_symbol = _read_symbol(reader, distance_decoder)
                    if distance_symbol >= 30:
                        raise FormatError("reserved distance symbol")
                    distance = DISTANCE_BASE[distance_symbol] + reader.read(DISTANCE_EXTRA[distance_symbol])
                    if distance > raw_position:
                        raise FormatError("match precedes decoded history")
                    tokens.append((length, distance))
                    raw_position += length
                token_count += 1
                if token_count > max_tokens or raw_position > max_decoded:
                    raise FormatError("decoded token limit exceeded")
            blocks.append(Block(kind, final, start, reader.position, header_end,
                                literal_lengths, distance_lengths, code_lengths, tokens))
        if final:
            break
    if raw_position != len(decoded) or len(stream[2:-4]) != (reader.position + 7) // 8:
        raise FormatError("parsed extent disagrees with zlib decoder")
    return blocks


def bounded_code_lengths(frequencies: list[int], max_bits: int) -> list[int]:
    """Construct an optimal length-limited tree using deterministic package merge."""
    if type(max_bits) is not int or not 1 <= max_bits <= 15:
        raise FormatError("max_bits must be between 1 and 15")
    for frequency in frequencies:
        _integer(frequency, "frequency")
    leaves = sorted((weight, (symbol,)) for symbol, weight in enumerate(frequencies) if weight)
    count = len(leaves)
    if not count or count > 1 << max_bits:
        raise FormatError("alphabet does not fit the requested code length limit")
    result = [0] * len(frequencies)
    if count == 1:
        result[leaves[0][1][0]] = 1
        return result
    level = leaves
    for _ in range(1, max_bits):
        pairs = [(level[i][0] + level[i + 1][0], level[i][1] + level[i + 1][1])
                 for i in range(0, len(level) - 1, 2)]
        level = sorted(leaves + pairs)[:2 * count - 2]
    for _, symbols in level[:2 * count - 2]:
        for symbol in symbols:
            result[symbol] += 1
    if max(result) > max_bits or sum(1 << (max_bits - width) for width in result if width) != 1 << max_bits:
        raise FormatError("invalid package-merge result")
    return result


def _length_rle(sequence: list[int], costs: list[int]) -> list[tuple[int, int, int]] | None:
    count = len(sequence)
    infinity = 10 ** 12
    best = [infinity] * (count + 1)
    best[count] = 0
    choices = {}
    for at in range(count - 1, -1, -1):
        value = sequence[at]
        if costs[value]:
            best[at] = costs[value] + best[at + 1]
            choices[at] = (value, 1, 0, 0)
        if at and value == sequence[at - 1] and costs[16]:
            run = 0
            while at + run < count and sequence[at + run] == value and run < 6:
                run += 1
            for length in range(3, run + 1):
                score = costs[16] + 2 + best[at + length]
                if score < best[at]:
                    best[at], choices[at] = score, (16, length, length - 3, 2)
        if value == 0:
            run = 0
            while at + run < count and sequence[at + run] == 0 and run < 138:
                run += 1
            for symbol, low, high, extra_bits in ((17, 3, 10, 3), (18, 11, 138, 7)):
                if not costs[symbol]:
                    continue
                for length in range(low, min(high, run) + 1):
                    score = costs[symbol] + extra_bits + best[at + length]
                    if score < best[at]:
                        best[at], choices[at] = score, (symbol, length, length - low, extra_bits)
    if best[0] >= infinity:
        return None
    result = []
    at = 0
    while at < count:
        symbol, length, extra, extra_bits = choices[at]
        result.append((symbol, extra, extra_bits))
        at += length
    return result


def _alphabet_sizes(literal_lengths: list[int], distance_lengths: list[int]) -> tuple[int, int]:
    nl = max(257, max(i + 1 for i, width in enumerate(literal_lengths) if width))
    nd = max(1, max((i + 1 for i, width in enumerate(distance_lengths) if width), default=0))
    return nl, nd


def _pack_header(literal_lengths: list[int], distance_lengths: list[int],
                 code_lengths: list[int], tokens: list[tuple[int, int, int]]) -> tuple[bytes, int]:
    nl, nd = _alphabet_sizes(literal_lengths, distance_lengths)
    nc = max(4, max(i + 1 for i, symbol in enumerate(CODE_LENGTH_ORDER) if code_lengths[symbol]))
    writer = BitWriter()
    writer.write(0, 1)  # Finality is assigned when all blocks are assembled.
    writer.write(2, 2)
    writer.write(nl - 257, 5)
    writer.write(nd - 1, 5)
    writer.write(nc - 4, 4)
    for symbol in CODE_LENGTH_ORDER[:nc]:
        writer.write(code_lengths[symbol], 3)
    codes = canonical_codes(code_lengths)
    for symbol, extra, width in tokens:
        writer.write(*codes[symbol])
        writer.write(extra, width)
    return writer.finish(), writer.position


def _complete_header_tree(frequencies: list[int]) -> list[int]:
    frequencies = frequencies[:]
    if sum(bool(value) for value in frequencies) == 1:
        frequencies[next(i for i, value in enumerate(frequencies) if not value)] = 1
    return bounded_code_lengths(frequencies, 7)


def _header_candidates(literal_lengths: list[int], distance_lengths: list[int],
                       original_costs: list[int] | None, iterations: int) -> list[tuple[bytes, int]]:
    nl, nd = _alphabet_sizes(literal_lengths, distance_lengths)
    sequence = literal_lengths[:nl] + distance_lengths[:nd]
    seeds = [[5] * 19, _complete_header_tree([sequence.count(i) + 1 for i in range(19)])]
    if original_costs:
        seeds.insert(0, original_costs)
    result = []
    for costs in seeds:
        seen = set()
        for _ in range(iterations):
            if tuple(costs) in seen:
                break
            seen.add(tuple(costs))
            tokens = _length_rle(sequence, costs)
            if tokens is None:
                break
            frequencies = Counter(token[0] for token in tokens)
            costs = _complete_header_tree([frequencies[i] for i in range(19)])
            result.append(_pack_header(literal_lengths, distance_lengths, costs, tokens))
    return result


def _symbol_index(value: int, bases: tuple[int, ...]) -> int:
    for index in range(len(bases) - 1, -1, -1):
        if value >= bases[index]:
            return index
    raise FormatError("unencodable match")


def _encode_tokens(tokens: list[tuple[int, int]], literal_lengths: list[int],
                   distance_lengths: list[int], header: bytes, header_bits: int) -> tuple[bytes, int]:
    writer = BitWriter()
    writer.copy(header, 0, header_bits)
    literal_codes = canonical_codes(literal_lengths)
    distance_codes = canonical_codes(distance_lengths)
    for value, distance in tokens:
        if not distance:
            writer.write(*literal_codes[value])
        else:
            length_symbol = _symbol_index(value, LENGTH_BASE)
            distance_symbol = _symbol_index(distance, DISTANCE_BASE)
            writer.write(*literal_codes[257 + length_symbol])
            writer.write(value - LENGTH_BASE[length_symbol], LENGTH_EXTRA[length_symbol])
            writer.write(*distance_codes[distance_symbol])
            writer.write(distance - DISTANCE_BASE[distance_symbol], DISTANCE_EXTRA[distance_symbol])
    writer.write(*literal_codes[256])
    return writer.finish(), writer.position


def _recode_tree(block: Block, iterations: int) -> list[tuple[bytes, int]]:
    literal_frequency = Counter({256: 1})
    distance_frequency = Counter()
    for value, distance in block.tokens:
        if not distance:
            literal_frequency[value] += 1
        else:
            literal_frequency[257 + _symbol_index(value, LENGTH_BASE)] += 1
            distance_frequency[_symbol_index(distance, DISTANCE_BASE)] += 1
    if not distance_frequency:
        distance_frequency[0] = 1
    result = []
    for scale in (0, 1, 4, 1024):
        def weights(frequency: Counter, count: int) -> list[int]:
            return [frequency[i] if scale == 0 else frequency[i] * scale + bool(frequency[i])
                    for i in range(count)]
        literal_lengths = bounded_code_lengths(weights(literal_frequency, 286), 15)
        distance_lengths = bounded_code_lengths(weights(distance_frequency, 30), 15)
        headers = _header_candidates(literal_lengths, distance_lengths, None, iterations)
        header, width = min(headers, key=lambda item: item[1])
        result.append(_encode_tokens(block.tokens, literal_lengths, distance_lengths, header, width))
    return result


def optimize_stream(stream: bytes, *, mode: str = "trees", iterations: int = 16,
                    max_decoded: int = DEFAULT_MAX_DECODED,
                    max_blocks: int = 4096, max_tokens: int = 1_000_000) -> tuple[bytes, dict]:
    """Return a no-larger equivalent stream and a payload-free metadata report.

    This is a bounded local optimization, not a proof of minimum DEFLATE size.
    Preset dictionaries are unsupported. The original LZ token sequence is kept.
    """
    if mode not in ("headers", "trees"):
        raise FormatError("mode must be headers or trees")
    if type(iterations) is not int or not 1 <= iterations <= 64:
        raise FormatError("iterations must be between 1 and 64")
    decoded = strict_decompress(stream, max_decoded)
    blocks = parse_blocks(stream, max_decoded=max_decoded, max_blocks=max_blocks, max_tokens=max_tokens)
    body = stream[2:-4]
    writer = BitWriter()
    statistics = []
    for block in blocks:
        old_bits = block.end - block.start
        if block.kind == 0:
            # A preceding compressed block may shrink by a non-byte multiple.
            writer.write(int(block.final), 1)
            writer.write(0, 2)
            writer.align()
            writer.write(len(block.stored), 16)
            writer.write(len(block.stored) ^ 65535, 16)
            writer.write_bytes(block.stored)
            statistics.append({"type": "stored", "decoded_bytes": len(block.stored)})
            continue
        original = BitWriter()
        original.copy(body, block.start, old_bits)
        best, best_bits = original.finish(), old_bits
        if block.kind == 2:
            for header, header_bits in _header_candidates(block.literal_lengths, block.distance_lengths,
                                                         block.code_lengths, iterations):
                candidate = BitWriter()
                candidate.copy(header, 0, header_bits)
                candidate.copy(body, block.header_end, block.end - block.header_end)
                if candidate.position < best_bits:
                    best, best_bits = candidate.finish(), candidate.position
        if mode == "trees":
            for candidate, bits in _recode_tree(block, iterations):
                if bits < best_bits:
                    best, best_bits = candidate, bits
        writer.write(int(block.final), 1)
        writer.copy(best, 1, best_bits - 1)
        statistics.append({"type": "fixed" if block.kind == 1 else "dynamic",
                           "old_bits": old_bits, "new_bits": best_bits})
    candidate = stream[:2] + writer.finish() + stream[-4:]
    if strict_decompress(candidate, max_decoded) != decoded:
        raise FormatError("optimized bytes failed independent zlib roundtrip")
    kept_original = len(candidate) >= len(stream)
    result = stream if kept_original else candidate
    report = {"status": "passed", "mode": mode, "input_bytes": len(stream),
              "output_bytes": len(result), "saved_bytes": len(stream) - len(result),
              "decoded_bytes": len(decoded), "decoded_sha256": hashlib.sha256(decoded).hexdigest(),
              "input_sha256": hashlib.sha256(stream).hexdigest(),
              "output_sha256": hashlib.sha256(result).hexdigest(),
              "kept_original_stream": kept_original, "block_count": len(blocks),
              "blocks": statistics, "roundtrip_equal": True}
    return result, report


def check_output_paths(inputs: list[Path], outputs: list[Path], force: bool = False) -> None:
    resolved_inputs = {path.resolve() for path in inputs}
    resolved_outputs = [path.resolve() for path in outputs]
    if len(set(resolved_outputs)) != len(resolved_outputs) or any(path in resolved_inputs for path in resolved_outputs):
        raise FormatError("outputs must be distinct and must not overwrite an input")
    for index, path in enumerate(outputs):
        if path.exists():
            for source in inputs + outputs[:index]:
                if source.exists() and path.samefile(source):
                    raise FormatError("outputs must not be hard-link aliases of another input or output")
        if not path.parent.is_dir():
            raise FormatError("output parent directory must already exist")
        if path.exists() and not force:
            raise FormatError("output already exists; use --force to replace it")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--input", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--report", type=Path)
    parser.add_argument("--mode", choices=("headers", "trees"), default="trees")
    parser.add_argument("--iterations", type=int, default=16)
    parser.add_argument("--max-input-bytes", type=int, default=DEFAULT_MAX_INPUT)
    parser.add_argument("--max-decoded-bytes", type=int, default=DEFAULT_MAX_DECODED)
    parser.add_argument("--max-blocks", type=int, default=4096)
    parser.add_argument("--max-tokens", type=int, default=1_000_000)
    parser.add_argument("--force", action="store_true", help="replace output files; never an input")
    args = parser.parse_args(argv)
    try:
        _integer(args.max_input_bytes, "max_input_bytes", 1)
        if args.input.stat().st_size > args.max_input_bytes:
            raise FormatError("encoded input size limit exceeded")
        outputs = [args.output] + ([args.report] if args.report else [])
        check_output_paths([args.input], outputs, args.force)
        result, report = optimize_stream(args.input.read_bytes(), mode=args.mode,
            iterations=args.iterations, max_decoded=args.max_decoded_bytes,
            max_blocks=args.max_blocks, max_tokens=args.max_tokens)
        with args.output.open("wb" if args.force else "xb") as handle:
            handle.write(result)
        if args.report:
            with args.report.open("w" if args.force else "x", encoding="utf-8", newline="\n") as handle:
                json.dump(report, handle, indent=2)
                handle.write("\n")
        print(json.dumps(report, sort_keys=True))
        return 0
    except (FormatError, OSError) as exc:
        message = exc.strerror if isinstance(exc, OSError) else str(exc)
        print(json.dumps({"status": "failed", "error": message}), file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
