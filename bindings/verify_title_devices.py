"""Print verified Scarlett hardware identifiers and GameInput call-site metadata.

Reads the supplied PE and (optionally) the supplied RPF. Uses only Python's
standard library. All reported locations refer to the original image's RVA.
"""

import argparse
import hashlib
import json
import struct
import zlib
from pathlib import Path


TITLE_SHA256 = "e95020b2fa4a721db3df59fdecf75621730ac559d8835252f6c3b658d5a08993"
DEVICE_NAMES = (
    "KEY_TAB", "KEY_SPACE", "KEY_ESCAPE", "KEY_C", "KEY_E", "KEY_Q", "KEY_Z",
    "MOUSE_LEFT", "MOUSE_RIGHT", "MOUSE_MIDDLE", "MOUSE_WHEEL_UP",
    "MOUSE_WHEEL_DOWN", "MOUSE_X", "MOUSE_Y",
)


def name_hash(name):
    value = 0
    for c in name.encode("ascii"):
        value = ((value + c) * 1025) & 0xffffffff
        value ^= value >> 6
    value = value * 9 & 0xffffffff
    return (value ^ (value >> 11)) * 32769 & 0xffffffff


def inspect_title(data):
    digest = hashlib.sha256(data).hexdigest()
    if digest != TITLE_SHA256:
        raise ValueError(f"Unrecognised title SHA-256 {digest}")
    pe = struct.unpack_from("<I", data, 0x3c)[0]
    count = struct.unpack_from("<H", data, pe + 6)[0]
    optional = pe + 24
    section_table = optional + struct.unpack_from("<H", data, pe + 20)[0]
    base = struct.unpack_from("<Q", data, optional + 24)[0]
    sections = [struct.unpack_from("<III", data, section_table + i*40 + 12)
                for i in range(count)]

    def offset(rva):
        for address, size, raw in sections:
            if address <= rva < address + size:
                return raw + rva - address
        raise ValueError(f"RVA out of file bounds {rva:#x}")

    table_rva = struct.unpack_from("<Q", data, offset(0x6cece28))[0] - base
    table = offset(table_rva)
    names = {name_hash(name): name for name in DEVICE_NAMES}
    found = {}
    for i in range(160):
        hashed, code = struct.unpack_from("<IQ", data, table + 12*i)
        if code > 0x2003:
            break
        if hashed in names:
            found[names[hashed]] = {"code": hex(code), "hash": hex(hashed)}
    if len(found) != len(names):
        raise ValueError("Hardware identifier table incomplete")

    # The dispatcher uses signed offsets relative to the jump table start.
    wheel = []
    dispatch = 0x6766fa0
    for name in ("MOUSE_WHEEL_UP", "MOUSE_WHEEL_DOWN"):
        index = int(found[name]["code"], 16) - 0x1000
        branch = dispatch + struct.unpack_from("<i", data, offset(dispatch) + 4*index)[0]
        wheel.append({"button": name, "stock_branch": hex(branch)})

    # At the four call sites, the title loads a 32-bit GameInputKind parameter.
    kinds = {}
    for name, rva in {"keyboard_current": 0x43a1d05, "keyboard_next": 0x43a1e5f,
                      "gamepad_current": 0x2211b98, "gamepad_previous": 0x2211c43}.items():
        kinds[name] = hex(struct.unpack_from("<I", data, offset(rva))[0])
    expected = {"keyboard_current":"0x10","keyboard_next":"0x10",
                "gamepad_current":"0x40000","gamepad_previous":"0x40000"}
    if kinds != expected:
        raise ValueError(f"Reading kind mismatch {kinds}")
    return {"title_sha256": digest, "hardware_table_rva": hex(table_rva),
            "reading_kinds": kinds, "hardware": found, "wheel_dispatch": wheel}


def inspect_layouts(path, names):
    hits = {}
    with path.open("rb") as fp:
        for offset in (0x94b000, 0x956000, 0x957000):
            fp.seek(offset)
            inflater = zlib.decompressobj()
            data = inflater.decompress(fp.read(0x40000))
            if not inflater.eof or not data.startswith(b"PSIN"):
                raise ValueError(f"Layout is missing at {offset:#x}")
            hits[hex(offset)] = [name for name in names
                                 if struct.pack("<I", name_hash(name)) in data]
    return hits


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("title", type=Path)
    parser.add_argument("rpf", type=Path, nargs="?")
    arguments = parser.parse_args()
    result = inspect_title(arguments.title.read_bytes())
    if arguments.rpf:
        result["matching_device_hashes_in_rpf_blocks"] = inspect_layouts(
            arguments.rpf, result["hardware"]
        )
    print(json.dumps(result, indent=2))
