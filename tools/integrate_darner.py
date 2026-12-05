"""Apply the Darner source add-on to an exact, external source workspace."""
from __future__ import annotations

import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import tempfile

ADDON_ROOT = Path(__file__).resolve().parents[1]
MANIFEST = "native-kbm/darner/manifest.json"


def digest(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def read_text(path: Path) -> str:
    return path.read_text(encoding="utf-8-sig")


def contained(root: Path, relative: str) -> Path:
    if not relative or "\\" in relative or ":" in relative:
        raise ValueError(f"Invalid relative source path: {relative!r}")
    rel = Path(relative)
    if rel.is_absolute() or ".." in rel.parts:
        raise ValueError(f"Source path escapes its root: {relative!r}")
    result = (root / rel).resolve()
    if not result.is_relative_to(root):
        raise ValueError(f"Source path escapes its root: {relative!r}")
    return result


def patch_sections(text: str) -> dict[str, list[str]]:
    lines = text.splitlines(keepends=True)
    sections: dict[str, list[str]] = {}
    i = 0
    while i < len(lines):
        if not lines[i].startswith("--- a/"):
            raise ValueError("Expected a unified source patch header")
        target = lines[i][6:].rstrip("\r\n")
        if i + 1 >= len(lines) or lines[i + 1].rstrip("\r\n") != "+++ b/" + target:
            raise ValueError("Renames and different patch destinations are not supported")
        if target in sections:
            raise ValueError(f"Duplicate patch destination: {target}")
        end = i + 2
        while end < len(lines) and not lines[end].startswith("--- a/"):
            end += 1
        sections[target] = lines[i + 2:end]
        i = end
    return sections


def apply_hunks(original: str, hunks: list[str]) -> str:
    source = original.splitlines(keepends=True)
    output: list[str] = []
    cursor = i = 0
    while i < len(hunks):
        header = re.fullmatch(r"@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@[^\n]*\n?", hunks[i])
        if header is None:
            raise ValueError("Invalid unified source hunk")
        old_start = int(header[1])
        old_count = int(header[2] or 1)
        new_count = int(header[4] or 1)
        start = old_start if old_count == 0 else old_start - 1
        if not cursor <= start <= len(source):
            raise ValueError("Overlapping or out-of-range source hunk")
        output.extend(source[cursor:start])
        cursor = start
        removed = added = 0
        i += 1
        while i < len(hunks) and not hunks[i].startswith("@@ "):
            line = hunks[i]
            prefix, content = line[:1], line[1:]
            # Standard unified diffs encode a missing final newline on the next line.
            if i + 1 < len(hunks) and hunks[i + 1].rstrip("\r\n") == "\\ No newline at end of file":
                content = content.removesuffix("\n")
                i += 1
            if prefix in (" ", "-"):
                if cursor >= len(source) or source[cursor] != content:
                    raise ValueError("Source patch context differs from the required baseline")
                cursor += 1
                removed += 1
            if prefix in (" ", "+"):
                output.append(content)
                added += 1
            if prefix not in (" ", "-", "+"):
                raise ValueError("Unsupported source patch line")
            i += 1
        if (removed, added) != (old_count, new_count):
            raise ValueError("Source hunk line counts do not match its header")
    output.extend(source[cursor:])
    return "".join(output)


def plan(workspace: Path, addon: Path = ADDON_ROOT) -> list[tuple[Path, str]]:
    workspace, addon = workspace.resolve(), addon.resolve()
    if workspace == addon or workspace.is_relative_to(addon):
        raise ValueError("Choose a Darner workspace outside the source add-on")
    for relative in ("Cargo.toml", "apps/darner/Cargo.toml"):
        if not contained(workspace, relative).is_file():
            raise ValueError("Expected an external Darner Cargo workspace")
    manifest = json.loads(read_text(contained(addon, MANIFEST)))
    if manifest.get("format") != 1 or manifest.get("variant") != "darner":
        raise ValueError("Unsupported Darner source manifest")
    patch = read_text(contained(addon, manifest["patch"]))
    if digest(patch) != manifest["patch_sha256"]:
        raise ValueError("Source integration patch checksum differs")
    sections = patch_sections(patch)
    expected = [item["target"] for item in manifest["patches"]]
    if len(expected) != len(set(expected)) or set(sections) != set(expected):
        raise ValueError("Source patch inventory differs from the manifest")
    changes: list[tuple[Path, str]] = []
    destinations: set[Path] = set()
    for item in manifest["patches"]:
        path = contained(workspace, item["target"])
        destinations.add(path)
        before = read_text(path)
        found = digest(before)
        if found == item["after_sha256"]:
            continue
        if found != item["before_sha256"]:
            raise ValueError(f"Darner baseline differs: {item['target']}")
        after = apply_hunks(before, sections[item["target"]])
        if digest(after) != item["after_sha256"]:
            raise ValueError(f"Patched source checksum differs: {item['target']}")
        changes.append((path, after))
    for item in manifest["overlays"]:
        path = contained(workspace, item["target"])
        if path in destinations:
            raise ValueError(f"Duplicate source destination: {item['target']}")
        destinations.add(path)
        content = read_text(contained(addon, item["source"]))
        if digest(content) != item["sha256"]:
            raise ValueError(f"Source module checksum differs: {item['source']}")
        prior = item.get("previous_sha256", [])
        if not isinstance(prior, list) or any(
            not isinstance(value, str) or not re.fullmatch(r"[a-f0-9]{64}", value) for value in prior
        ):
            raise ValueError(f"Invalid previous overlay checksums: {item['target']}")
        if path.exists():
            found = digest(read_text(path))
            if found == item["sha256"]:
                continue
            if found not in prior:
                raise ValueError(f"Existing module differs: {item['target']}")
        changes.append((path, content))
    return changes


def integrate(workspace: Path, addon: Path = ADDON_ROOT, *, write: bool = False) -> list[str]:
    workspace = workspace.resolve()
    changes = plan(workspace, addon)
    names = [path.relative_to(workspace).as_posix() for path, _ in changes]
    if not write or not changes:
        return names
    # Validate every input first. Preserve every existing source before the first write.
    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%S%fZ")
    backup = workspace / ".native-kbm-backups" / stamp
    for path, _ in changes:
        if path.exists():
            saved = backup / path.relative_to(workspace)
            saved.parent.mkdir(parents=True, exist_ok=True)
            saved.write_bytes(path.read_bytes())
    for path, content in changes:
        path.parent.mkdir(parents=True, exist_ok=True)
        fd, temporary = tempfile.mkstemp(prefix=".native-kbm-", dir=path.parent)
        try:
            with os.fdopen(fd, "w", encoding="utf-8", newline="\n") as stream:
                stream.write(content)
            os.replace(temporary, path)
        finally:
            if os.path.exists(temporary):
                os.unlink(temporary)
    return names


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("workspace", type=Path, help="External Darner source workspace")
    parser.add_argument("--apply", action="store_true", help="Apply after all baseline checks pass")
    args = parser.parse_args()
    changes = integrate(args.workspace, write=args.apply)
    print(json.dumps({"mode": "applied" if args.apply else "check", "files": changes}, indent=2))


if __name__ == "__main__":
    main()