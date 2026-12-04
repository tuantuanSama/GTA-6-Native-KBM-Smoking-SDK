"""Verify caller-declared fixed zlib frames in two arbitrary byte containers.

No container format is inferred. A JSON specification supplies every offset,
size, optional hash, and allowed decoded-byte change range. Reports never
contain decoded payloads or input paths.
"""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import re
import sys

if __package__:
    from .deflate_optimize import DEFAULT_MAX_DECODED, DEFAULT_MAX_INPUT, FormatError, check_output_paths, strict_decompress
else:
    from deflate_optimize import DEFAULT_MAX_DECODED, DEFAULT_MAX_INPUT, FormatError, check_output_paths, strict_decompress


def _number(value: object, name: str, minimum: int = 0) -> int:
    if isinstance(value, str):
        if not re.fullmatch(r"(?:0[xX][0-9a-fA-F]+|[0-9]+)", value):
            raise FormatError(f"{name} must be a nonnegative integer or hexadecimal string")
        value = int(value, 16 if value.lower().startswith("0x") else 10)
    if type(value) is not int or value < minimum:
        raise FormatError(f"{name} must be an integer >= {minimum}")
    return value


def _keys(value: object, allowed: set[str], required: set[str], name: str) -> dict:
    if not isinstance(value, dict) or set(value) - allowed or required - set(value):
        raise FormatError(f"invalid or unknown fields in {name}")
    return value


def _hash(value: object, name: str) -> str:
    if not isinstance(value, str) or not re.fullmatch(r"[0-9a-fA-F]{64}", value):
        raise FormatError(f"{name} must be a SHA-256 hexadecimal digest")
    return value.lower()


def validate_spec(spec: object, size: int, max_frame_bytes: int, max_decoded_bytes: int) -> dict:
    _number(max_frame_bytes, "max_frame_bytes", 1)
    _number(max_decoded_bytes, "max_decoded_bytes")
    root = _keys(spec, {"version", "frames", "baseline_sha256", "candidate_sha256"},
                 {"version", "frames"}, "specification")
    if type(root["version"]) is not int or root["version"] != 1:
        raise FormatError("unsupported specification version")
    if not isinstance(root["frames"], list) or not 1 <= len(root["frames"]) <= 4096:
        raise FormatError("frames must contain between 1 and 4096 declarations")
    result = {"version": 1, "frames": []}
    for key in ("baseline_sha256", "candidate_sha256"):
        if key in root:
            result[key] = _hash(root[key], key)
    allowed = {"name", "offset", "compressed_size", "decoded_size", "encoded_policy",
               "decoded_mutable_ranges", "baseline_decoded_sha256", "candidate_decoded_sha256"}
    names = set()
    for ordinal, declaration in enumerate(root["frames"]):
        frame = _keys(declaration, allowed, {"offset", "compressed_size", "decoded_size"}, "frame")
        name = frame.get("name", f"frame-{ordinal}")
        if not isinstance(name, str) or not re.fullmatch(r"[A-Za-z0-9_.-]{1,64}", name) or name in names:
            raise FormatError("frame names must be distinct simple identifiers")
        names.add(name)
        offset = _number(frame["offset"], "offset")
        encoded_size = _number(frame["compressed_size"], "compressed_size", 1)
        decoded_size = _number(frame["decoded_size"], "decoded_size")
        if offset + encoded_size > size or encoded_size > max_frame_bytes or decoded_size > max_decoded_bytes:
            raise FormatError("frame declaration exceeds file or configured limits")
        policy = frame.get("encoded_policy", "may_change")
        if policy not in ("may_change", "identical"):
            raise FormatError("encoded_policy must be may_change or identical")
        ranges = frame.get("decoded_mutable_ranges", [])
        if not isinstance(ranges, list) or len(ranges) > 4096:
            raise FormatError("decoded_mutable_ranges must be a bounded list")
        normalized_ranges = []
        for item in ranges:
            item = _keys(item, {"offset", "size"}, {"offset", "size"}, "decoded range")
            start, count = _number(item["offset"], "range offset"), _number(item["size"], "range size", 1)
            if start + count > decoded_size:
                raise FormatError("decoded range exceeds declared output size")
            normalized_ranges.append((start, start + count))
        normalized_ranges.sort()
        for previous, current in zip(normalized_ranges, normalized_ranges[1:]):
            if previous[1] > current[0]:
                raise FormatError("decoded ranges overlap")
        normalized = {"name": name, "offset": offset, "compressed_size": encoded_size,
                      "decoded_size": decoded_size, "encoded_policy": policy,
                      "decoded_mutable_ranges": normalized_ranges}
        for key in ("baseline_decoded_sha256", "candidate_decoded_sha256"):
            if key in frame:
                normalized[key] = _hash(frame[key], key)
        result["frames"].append(normalized)
    result["frames"].sort(key=lambda frame: frame["offset"])
    for previous, current in zip(result["frames"], result["frames"][1:]):
        if previous["offset"] + previous["compressed_size"] > current["offset"]:
            raise FormatError("compressed frames overlap")
    return result


def _digest(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for data in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(data)
    return digest.hexdigest()


def _compare_file_ranges(baseline: Path, candidate: Path, ranges: list[tuple[int, int]]) -> bool:
    with baseline.open("rb") as before, candidate.open("rb") as after:
        for start, end in ranges:
            before.seek(start)
            after.seek(start)
            remaining = end - start
            while remaining:
                count = min(remaining, 1024 * 1024)
                left, right = before.read(count), after.read(count)
                if len(left) != count or len(right) != count or left != right:
                    return False
                remaining -= count
    return True


def _decoded_outside_ranges_equal(before: bytes, after: bytes, ranges: list[tuple[int, int]]) -> bool:
    cursor = 0
    for start, end in ranges:
        if before[cursor:start] != after[cursor:start]:
            return False
        cursor = end
    return before[cursor:] == after[cursor:]


def verify_files(baseline: Path, candidate: Path, spec: dict, *,
                 max_frame_bytes: int = DEFAULT_MAX_INPUT,
                 max_decoded_bytes: int = DEFAULT_MAX_DECODED) -> dict:
    """Verify storage invariants only; this does not establish application semantics."""
    if not baseline.is_file() or not candidate.is_file():
        raise FormatError("both inputs must be regular files")
    size = baseline.stat().st_size
    if candidate.stat().st_size != size:
        raise FormatError("container sizes differ")
    spec = validate_spec(spec, size, max_frame_bytes, max_decoded_bytes)
    baseline_sha, candidate_sha = _digest(baseline), _digest(candidate)
    if spec.get("baseline_sha256", baseline_sha) != baseline_sha:
        raise FormatError("baseline container digest mismatch")
    if spec.get("candidate_sha256", candidate_sha) != candidate_sha:
        raise FormatError("candidate container digest mismatch")
    outside = []
    cursor = 0
    for frame in spec["frames"]:
        outside.append((cursor, frame["offset"]))
        cursor = frame["offset"] + frame["compressed_size"]
    outside.append((cursor, size))
    if not _compare_file_ranges(baseline, candidate, outside):
        raise FormatError("bytes outside declared compressed frames differ")
    frames = []
    with baseline.open("rb") as before, candidate.open("rb") as after:
        for frame in spec["frames"]:
            offset, count = frame["offset"], frame["compressed_size"]
            before.seek(offset)
            after.seek(offset)
            old, new = before.read(count), after.read(count)
            if len(old) != count or len(new) != count:
                raise FormatError("frame read was incomplete")
            if frame["encoded_policy"] == "identical" and old != new:
                raise FormatError("an encoded frame required to be identical changed")
            # Decode each declared extent as a complete stream, including its trailer.
            old_decoded = strict_decompress(old, max_decoded_bytes)
            new_decoded = strict_decompress(new, max_decoded_bytes)
            if len(old_decoded) != frame["decoded_size"] or len(new_decoded) != frame["decoded_size"]:
                raise FormatError("decoded frame size differs from declaration")
            old_sha = hashlib.sha256(old_decoded).hexdigest()
            new_sha = hashlib.sha256(new_decoded).hexdigest()
            if frame.get("baseline_decoded_sha256", old_sha) != old_sha:
                raise FormatError("baseline decoded frame digest mismatch")
            if frame.get("candidate_decoded_sha256", new_sha) != new_sha:
                raise FormatError("candidate decoded frame digest mismatch")
            if not _decoded_outside_ranges_equal(old_decoded, new_decoded, frame["decoded_mutable_ranges"]):
                raise FormatError("decoded changes exceed explicitly mutable ranges")
            frames.append({"name": frame["name"], "offset": offset, "compressed_size": count,
                           "decoded_size": len(new_decoded), "encoded_equal": old == new,
                           "decoded_equal": old_decoded == new_decoded,
                           "decoded_outside_declared_ranges_equal": True,
                           "baseline_decoded_sha256": old_sha, "candidate_decoded_sha256": new_sha,
                           "changed_decoded_bytes": sum(a != b for a, b in zip(old_decoded, new_decoded))})
    return {"status": "passed", "container_bytes": size, "baseline_sha256": baseline_sha,
            "candidate_sha256": candidate_sha, "outside_frames_equal": True, "frames": frames,
            "scope": "declared storage invariants; no application or runtime validation"}


def _unique_object(pairs: list[tuple[str, object]]) -> dict:
    result = {}
    for key, value in pairs:
        if key in result:
            raise FormatError("duplicate specification field")
        result[key] = value
    return result


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", type=Path, required=True)
    parser.add_argument("--candidate", type=Path, required=True)
    parser.add_argument("--spec", type=Path, required=True)
    parser.add_argument("--report", type=Path)
    parser.add_argument("--max-frame-bytes", type=int, default=DEFAULT_MAX_INPUT)
    parser.add_argument("--max-decoded-bytes", type=int, default=DEFAULT_MAX_DECODED)
    parser.add_argument("--force", action="store_true", help="replace the report; never an input")
    args = parser.parse_args(argv)
    try:
        if args.spec.stat().st_size > 1024 * 1024:
            raise FormatError("specification size limit exceeded")
        if args.report:
            check_output_paths([args.baseline, args.candidate, args.spec], [args.report], args.force)
        spec = json.loads(args.spec.read_text(encoding="utf-8-sig"), object_pairs_hook=_unique_object)
        report = verify_files(args.baseline, args.candidate, spec,
                             max_frame_bytes=args.max_frame_bytes, max_decoded_bytes=args.max_decoded_bytes)
        if args.report:
            with args.report.open("w" if args.force else "x", encoding="utf-8", newline="\n") as handle:
                json.dump(report, handle, indent=2)
                handle.write("\n")
        print(json.dumps(report, sort_keys=True))
        return 0
    except (FormatError, OSError, json.JSONDecodeError, UnicodeError) as exc:
        message = exc.strerror if isinstance(exc, OSError) else str(exc)
        print(json.dumps({"status": "failed", "error": message}), file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
