"""Build and apply compact binary patches for native-kbm data-native-*.rpf."""

from __future__ import annotations

import argparse
import hashlib
import shutil
import struct
import urllib.request
import zipfile
import zlib
from pathlib import Path

MAGIC = b"NKBMDIFF1\x00"
HEADER_FMT = "<10sQ32s32s"
HEADER_SIZE = struct.calcsize(HEADER_FMT)
DEFAULT_RELEASE_URL = (
    "https://github.com/tuantuanSama/GTA-6-Native-KBM-Smoking-SDK/releases/download/"
    "v0.1.0-native-kbm-patch/native-kbm-patch-v1.zip"
)
TARGET_RPF_NAME = (
    "data-native-21a3f42cdc8b457e176bf2eed8f8926caf05708a2bfe48f9f715917d720c4c07.rpf"
)


def sha256_bytes(data: bytes) -> bytes:
    return hashlib.sha256(data).digest()


def create_patch(orig_path: Path, mod_path: Path, out_patch: Path) -> None:
    b1 = orig_path.read_bytes()
    b2 = mod_path.read_bytes()
    if len(b1) != len(b2):
        raise ValueError(f"Size mismatch: {len(b1)} != {len(b2)}")

    runs: list[tuple[int, bytes]] = []
    in_run = False
    run_start = 0
    for page_off in range(0, len(b1), 4096):
        c1 = b1[page_off : page_off + 4096]
        c2 = b2[page_off : page_off + 4096]
        if c1 == c2:
            if in_run:
                runs.append((run_start, b2[run_start:page_off]))
                in_run = False
            continue
        for j in range(len(c1)):
            if c1[j] != c2[j]:
                if not in_run:
                    in_run = True
                    run_start = page_off + j
            elif in_run:
                runs.append((run_start, b2[run_start : page_off + j]))
                in_run = False
    if in_run:
        runs.append((run_start, b2[run_start:]))

    chunks = [struct.pack("<I", len(runs))]
    for off, data in runs:
        chunks.append(struct.pack("<II", off, len(data)))
        chunks.append(data)
    compressed = zlib.compress(b"".join(chunks), level=9)

    header = struct.pack(HEADER_FMT, MAGIC, len(b1), sha256_bytes(b1), sha256_bytes(b2))
    out_patch.parent.mkdir(parents=True, exist_ok=True)
    out_patch.write_bytes(header + compressed)


def apply_patch(orig_path: Path, patch_path: Path, out_path: Path) -> None:
    raw_patch = patch_path.read_bytes()
    if len(raw_patch) < HEADER_SIZE:
        raise ValueError("Patch file is truncated")
    magic, expected_size, expected_in_sha, expected_out_sha = struct.unpack(
        HEADER_FMT, raw_patch[:HEADER_SIZE]
    )
    if magic != MAGIC:
        raise ValueError("Invalid patch magic header")

    buf = bytearray(orig_path.read_bytes())
    if len(buf) != expected_size or sha256_bytes(buf) != expected_in_sha:
        raise ValueError(
            f"Input {orig_path} does not match expected baseline data.rpf "
            f"(expected sha256={expected_in_sha.hex()})"
        )

    body = zlib.decompress(raw_patch[HEADER_SIZE:])
    (num_runs,) = struct.unpack_from("<I", body, 0)
    pos = 4
    for _ in range(num_runs):
        off, length = struct.unpack_from("<II", body, pos)
        pos += 8
        buf[off : off + length] = body[pos : pos + length]
        pos += length

    if sha256_bytes(buf) != expected_out_sha:
        raise ValueError("Patched output SHA-256 verification failed")

    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_bytes(buf)


def download_patch_bundle(url: str, dest_dir: Path) -> Path:
    dest_dir.mkdir(parents=True, exist_ok=True)
    zip_path = dest_dir / "native-kbm-patch-v1.zip"
    if not zip_path.exists():
        print(f"Downloading patch bundle from {url} ...")
        urllib.request.urlretrieve(url, zip_path)
    with zipfile.ZipFile(zip_path, "r") as zf:
        zf.extractall(dest_dir)
    return dest_dir


def main() -> None:
    parser = argparse.ArgumentParser(
        description="Generate local native-kbm runtime package from your game's data.rpf."
    )
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_create = sub.add_parser("create", help="Create .nkbm patch from orig and modified RPF")
    p_create.add_argument("--orig", type=Path, required=True)
    p_create.add_argument("--mod", type=Path, required=True)
    p_create.add_argument("--out", type=Path, required=True)

    p_apply = sub.add_parser("apply", help="Build local native-kbm/ folder from game_dir")
    p_apply.add_argument(
        "--game-dir",
        type=Path,
        required=True,
        help="Path to your game directory containing data.rpf",
    )
    p_apply.add_argument(
        "--output",
        type=Path,
        default=Path("native-kbm-out"),
        help="Output directory where native-kbm/ will be generated",
    )
    p_apply.add_argument(
        "--bundle-dir",
        type=Path,
        default=None,
        help="Optional local directory containing data-native.nkbm and metadata files",
    )
    p_apply.add_argument(
        "--release-url",
        default=DEFAULT_RELEASE_URL,
        help="GitHub Release zip URL if --bundle-dir is not provided",
    )

    args = parser.parse_args()
    if args.cmd == "create":
        create_patch(args.orig, args.mod, args.out)
        print(f"Created patch: {args.out} ({args.out.stat().st_size} bytes)")
        return

    orig_rpf = args.game_dir / "data.rpf"
    if not orig_rpf.is_file():
        raise FileNotFoundError(f"Could not find {orig_rpf}")

    bundle_dir = args.bundle_dir
    if bundle_dir is None:
        bundle_dir = download_patch_bundle(args.release_url, args.output / ".patch-cache")

    out_kbm = args.output / "native-kbm"
    out_phone = out_kbm / "phone-ui"
    out_plugins = out_kbm / "plugins"
    out_phone.mkdir(parents=True, exist_ok=True)
    out_plugins.mkdir(parents=True, exist_ok=True)

    apply_patch(orig_rpf, bundle_dir / "data-native.nkbm", out_phone / TARGET_RPF_NAME)

    for rel in (
        "phone-ui/input-icons-dff4af3e387cb361bf9e91669b7c57a15c198cc5cafd9630a892659cda5ac74a.gfx",
        "phone-ui/key-bindings-783fc1f66a792ae62497b3ba00dc9a7b9305d1520144ba49fd3ac54d2f34c385.tsv",
        "phone-ui/native-kbm.blake3",
        "plugins/darner-context-hotkey.dll",
        "plugins/context-actions.tsv",
        "plugins/script-hud.tsv",
    ):
        src = bundle_dir / rel
        if src.is_file():
            dst = out_kbm / rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(src, dst)

    print(f"Generated verified native-kbm package at: {out_kbm}")


if __name__ == "__main__":
    main()
