"""Resolve explicit title UI icons against the native action table."""

import argparse
from collections import Counter, defaultdict
import json
import mmap
import os
from pathlib import Path
import re
import shutil
import struct
import tempfile
import zlib

from native_action_archive import ActionTable, OFFSET, PHYSICAL_NAMES, compress, joaat, u32
from native_ui_archive import ATLAS, archive_ui_pages, check_unchanged, chunks, resource, sha_file, stream
from original_keycap_gfx import atlas_parts
from rbf import parse


HERE = Path(__file__).resolve().parent
TOKEN = re.compile(r"(~?)(INPUT_[A-Z][A-Z_0-9]*)((?:\|[A-Za-z][A-Za-z0-9]*=[^|~\x00]+)*)\1")
ICON_BINDING_FIELDS = frozenset(("OnTrue", "OnFalse"))
ART = {
    "KEY_ESCAPE": "ESC",
    "KEY_RETURN": "ENTER",
    "KEY_BACK": "BACKSPACE",
    "KEY_LMENU": "ALT",
    "KEY_RMENU": "ALT",
    "KEY_LCONTROL": "CTRL",
    "KEY_RCONTROL": "CTRL",
    "KEY_LSHIFT": "SHIFT",
    "KEY_RSHIFT": "SHIFT",
    "KEY_GRAVE": "~",
    "MOUSE_X": "mouse_move_x",
    "MOUSE_Y": "mouse_move_y",
    "KEY_D_MINUS_KEY_A": "wasd_horizontal",
    "KEY_S_MINUS_KEY_W": "wasd_vertical",
    "CONTEXT_MENU_BACK": "CTRL",
    "MOUSE_WHEEL_SELECTION_X": "mouse_move_x",
    "MOUSE_WHEEL_SELECTION_Y": "mouse_move_y",
    "KEY_GRAVE_RADIO_TOGGLE": "~",
    "KEY_TAB_WHEEL_HOLD": "TAB",
}


def text_field(node, name):
    field = node.find(name)
    return field[0].text() if field else None


def icon_art(code, screen):
    if code in (0x200d, 0x200e):
        # Choose these glyphs at runtime from the active menu layer.
        return None
    if code == 0x2007:
        return "SPACE" if screen.startswith(("SCRN_Phone", "SCRN_App", "SCRN_HomeScreen",
                                              "MV_ShopMenu", "SCRN_Shop")) else "ENTER"
    name = PHYSICAL_NAMES.get(code, "")
    if name in ART:
        return ART[name]
    if name.startswith("KEY_"):
        return name.removeprefix("KEY_")
    if name.startswith("MOUSE_"):
        return name.lower()
    return None


def action_codes(archive):
    table = ActionTable(resource(archive, OFFSET))
    logical, physical = table.dictionary(6), table.dictionary(2)
    actions = defaultdict(set)
    for row in table.selected_actions():
        action = u32(table.blocks[21], row)
        source = u32(table.blocks[21], row + 8)
        actions[action].update(code for code, _ in table.chain(source, logical, physical))
    return actions


def icon_fields(root):
    def walk(node, icon_binding=False):
        if node.find("MemberPath") and node.find("BindingSetup"):
            path = text_field(node.find("MemberPath")[0], "Path")
            icon_binding = isinstance(path, str) and path.rsplit(".", 1)[-1] == "IconToken"
        if node.name == "IconToken" or (icon_binding and node.name in ICON_BINDING_FIELDS):
            yield node
        for child in node.children:
            yield from walk(child, icon_binding)

    yield from walk(root)


def patch_icons(raw, actions, glyphs):
    root = parse(raw)
    screen = text_field(root, "Name") or root.name
    revised = bytearray(raw)
    changed = Counter()
    unresolved = Counter()
    for field in icon_fields(root):
        value = field.text()
        token = TOKEN.fullmatch(value) if isinstance(value, str) else None
        if token is None:
            continue
        action = token[2]
        modifiers = dict(part.split("=", 1) for part in token[3].split("|") if part)
        if modifiers.pop("PromptId", action) != action:
            unresolved[action] += 1
            continue
        codes = actions.get(joaat(action), ())
        arts = {icon_art(code, screen) for code in codes}
        if len(arts) != 1 or None in arts or not arts <= glyphs.keys():
            unresolved[action] += 1
            continue
        payloads = field.find("#data")
        if len(payloads) != 1:
            unresolved[action] += 1
            continue
        payload = payloads[0]
        art = next(iter(arts))
        suffix = "".join(f"|{name}={value}" for name, value in modifiers.items())
        replacement = f"~INPUT_{glyphs[art]}{suffix}~".encode("ascii") + b"\0"
        if len(replacement) > len(payload.val):
            unresolved[action] += 1
            continue
        begin = payload.data_at
        end = begin + len(payload.val)
        assert raw[begin:end] == payload.val
        revised[begin:end] = replacement.ljust(len(payload.val), b"\0")
        changed[(action, art)] += 1
    return screen, bytes(revised), changed, unresolved


def build(stock, source, output, atlas=None):
    if output.exists() or output.resolve() in (stock.resolve(), source.resolve()):
        raise ValueError("Choose a new output archive")
    art_slots = json.loads((HERE / "native_keycap_art_slots.json").read_text(encoding="utf-8"))
    pages = []
    unresolved = Counter()
    over_budget = []
    unparsed = []
    edits = []
    with (
        stock.open("rb") as original,
        source.open("rb") as candidate,
        mmap.mmap(original.fileno(), 0, access=mmap.ACCESS_READ) as base,
        mmap.mmap(candidate.fileno(), 0, access=mmap.ACCESS_READ) as src,
    ):
        actions = action_codes(src)
        _, _, exported, _, _ = atlas_parts(atlas if atlas is not None else resource(src, ATLAS))
        glyphs = {}
        for slot, art in sorted(art_slots.items(), key=lambda pair: int(pair[0])):
            if int(slot) in exported:
                glyphs.setdefault(art, int(slot))
        for offset, raw in archive_ui_pages(src):
            if b"IconToken" not in raw or b"INPUT_" not in raw:
                continue
            try:
                screen, revised, changed, uncertain = patch_icons(raw, actions, glyphs)
            except (ValueError, IndexError, KeyError, AssertionError, struct.error) as error:
                unparsed.append({"offset": hex(offset), "error": str(error)})
                continue
            unresolved.update(uncertain)
            if not changed:
                continue
            cursor = 0
            page_edits = []
            for addr, previous_size, old in chunks(src, offset):
                part = revised[cursor:cursor + len(old)]
                cursor += len(old)
                if part == old:
                    continue
                stock_data, stock_size = stream(base, addr)
                if len(stock_data) != len(old) or previous_size > stock_size:
                    raise ValueError(f"Archive index mismatch at {addr:#x}")
                try:
                    encoded = compress(part, stock_size)
                except ValueError:
                    over_budget.append({"screen": screen, "offset": hex(addr),
                                        "icons": {f"{action}:{art}": count
                                                  for (action, art), count in changed.items()}})
                    break
                page_edits.append((addr, encoded))
            else:
                assert cursor == len(revised)
                pages.append((offset, screen, revised, changed))
                edits.extend(page_edits)
        fd, filename = tempfile.mkstemp(dir=output.parent, suffix=".partial")
        os.close(fd)
        temporary = Path(filename)
        try:
            shutil.copyfile(source, temporary)
            with temporary.open("r+b") as handle, mmap.mmap(handle.fileno(), 0) as target:
                for offset, encoded in edits:
                    target[offset:offset + len(encoded)] = encoded
                    assert zlib.decompress(target[offset:offset + len(encoded)]) == zlib.decompress(encoded)
                for offset, _, expected, _ in pages:
                    assert resource(target, offset) == expected
                    assert parse(expected)
                check_unchanged(src, target, [(offset, len(encoded)) for offset, encoded in edits])
            os.replace(temporary, output)
        finally:
            temporary.unlink(missing_ok=True)
    return {
        "archive_sha256": sha_file(output),
        "icon_count": sum(sum(replacements.values()) for _, _, _, replacements in pages),
        "pages": [
            {"offset": hex(offset), "screen": screen,
             "icons": [{"action": action, "art": art, "count": count}
                       for (action, art), count in sorted(replacements.items())]}
            for offset, screen, _, replacements in pages
        ],
        "unresolved_explicit_icons": dict(sorted(unresolved.items())),
        "unchanged_size_limited_pages": over_budget,
        "unparsed_candidate_pages": unparsed,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ("stock", "source", "output", "report"):
        parser.add_argument(field, type=Path)
    parser.add_argument("--atlas", type=Path)
    args = parser.parse_args()
    result = build(args.stock, args.source, args.output, args.atlas.read_bytes() if args.atlas else None)
    args.report.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(result["icon_count"], "native icons across", len(result["pages"]), "pages")
