"""Export the exact-title action enum, input contexts and their source chains."""

import argparse
import hashlib
import json
import re
import struct
from collections import defaultdict
from pathlib import Path

from native_action_archive import ActionTable, joaat, spans, u32
from native_contexts import contexts, resource
from verify_title_devices import TITLE_SHA256

ACTION_RVA = 0x6191240
ACTION_COUNT = 0x35a
CONTEXT_RESOURCE = 0x957000


def action_enum(title):
    if hashlib.sha256(title).hexdigest() != TITLE_SHA256:
        raise ValueError("Unexpected title executable")
    pe = u32(title, 0x3c)
    section_count = struct.unpack_from("<H", title, pe + 6)[0]
    sections = pe + 24 + struct.unpack_from("<H", title, pe + 20)[0]
    size = ACTION_COUNT * 4
    for i in range(section_count):
        address, raw_size, offset = struct.unpack_from("<III", title, sections + 40*i + 12)
        if address <= ACTION_RVA and ACTION_RVA + size <= address + raw_size:
            actions = struct.unpack_from(f"<{ACTION_COUNT}I", title, offset + ACTION_RVA - address)
            if actions[0] != 0x2417f471 or actions[0x48] != joaat("INPUT_TOGGLE_HOLSTER"):
                raise ValueError("Unexpected input action table")
            return actions
    raise ValueError("Action table is outside the file-backed PE sections")


def export(title, archive, work):
    actions = action_enum(title)
    enum_ids = defaultdict(list)
    for index, hash_value in enumerate(actions):
        enum_ids[hash_value].append(index)
    symbols = json.loads((work / "原生上下文与动作符号.json").read_text(encoding="utf-8"))
    coverage = json.loads((work / "逐状态原生来源核对.json").read_text(encoding="utf-8"))
    labeled = json.loads((work / "状态引用动作.json").read_text(encoding="utf-8"))
    names = defaultdict(set)
    known_names = set(symbols["actions"])
    for row in coverage["rows"]:
        known_names.update(row["action_records"])
    for candidate in re.findall(rb"(?<![A-Z0-9_])INPUT_[A-Z0-9_]{1,80}(?![A-Z0-9_])", title):
        known_names.add(candidate.decode("ascii"))
    for name in known_names:
        names[joaat(name)].add(name)

    table = ActionTable(b"".join(raw for _, _, raw in spans(archive)))
    logical, physical = table.dictionary(6), table.dictionary(2)
    bindings = defaultdict(list)
    for at, layouts in table.selected_actions().items():
        key, property_id, source = struct.unpack_from("<III", table.blocks[21], at)
        bindings[key].append({
            "offset_in_action_section": hex(at),
            "property_hash": hex(property_id),
            "sources": [
                {"code": hex(code), "flags": hex(flags)}
                for code, flags in table.chain(source, logical, physical)
            ],
            "layouts": {name: sorted(map(hex, groups)) for name, groups in layouts.items()},
        })

    context_resource = resource(archive, CONTEXT_RESOURCE)
    states = contexts(context_resource)
    references = defaultdict(list)
    allowed = defaultdict(list)
    disallowed = defaultdict(list)
    context_rows = []
    for key, state in states.items():
        fields = {}
        children = []
        unresolved = []
        for field, values in state["lists"].items():
            fields[field] = list(map(hex, values))
            if field == "0x20":
                for value in values:
                    references[value].append(hex(key))
            elif field == "0x30":
                for value in values:
                    allowed[value].append(hex(key))
            elif field == "0x40":
                for value in values:
                    disallowed[value].append(hex(key))
            elif field == "0xa0":
                children = [hex(value) for value in values if value in states]
                unresolved = [hex(value) for value in values if value not in states]
        context_rows.append({
            "id": hex(key),
            "resource_offset": state["offset"],
            "names": labeled["resolved_contexts"].get(hex(key), {}).get("names", {}),
            "serialized_fields": fields,
            "child_context_ids": children,
            "unresolved_child_hashes": unresolved,
        })
    action_rows = [
        {"hash": hex(key), "enum_ids": enum_ids.get(key, []), "names": sorted(names.get(key, [])),
         "subscribed_context_ids": sorted(set(references.get(key, []))),
         "allowed_context_ids": sorted(set(allowed.get(key, []))),
         "disallowed_context_ids": sorted(set(disallowed.get(key, []))),
         "binding_records": bindings.get(key, [])}
        for key in dict.fromkeys([*actions, *bindings, *references, *allowed, *disallowed])
    ]
    return {
        "title_sha256": TITLE_SHA256,
        "enum_rva": hex(ACTION_RVA),
        "enum_count": len(actions),
        "named_enum_count": sum(bool(names.get(key)) for key in actions),
        "context_resource_offset": hex(CONTEXT_RESOURCE),
        "context_resource_sha256": hashlib.sha256(context_resource).hexdigest(),
        "context_count": len(context_rows),
        "contexts": context_rows,
        "actions": action_rows,
        "limitations": [
            "The executable enum counts registered IDs. Serialized action hashes outside that enum are also listed.",
            "A context reference identifies the resource subscription, not its current activation predicate.",
            "Names come from matching title literals or checked symbol lists. Unnamed entries retain their IDs."
        ],
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("title", "archive", "output"):
        parser.add_argument(arg, type=Path)
    args = parser.parse_args()
    result = export(args.title.read_bytes(), args.archive, Path(__file__).resolve().parent)
    args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(result["enum_count"], "action IDs,", result["named_enum_count"], "with names;",
          result["context_count"], "serialized contexts")
