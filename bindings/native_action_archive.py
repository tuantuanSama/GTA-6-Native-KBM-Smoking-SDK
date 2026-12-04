"""Build and inspect the Scarlett native action-table candidate, without gamepad translation."""
import argparse
import hashlib
import json
import shutil
import struct
import zlib
from pathlib import Path

from native_special_bindings import CHORD_BINDINGS, CHORD_GESTURE, install_chord_sources

OFFSET = 0x94B000
FRAMES = (65536, 59144)
LAYOUTS = {0x0706C5C6: "experimental", 0xF130222B: "standard", 0xC6B9F6E0: "left-handed"}


def hash_name(s):
    mask = 0xffffffff
    value = 0
    for char in s.encode("ascii"):
        value = (value + char) & mask
        value = (value * 1025) & mask
        value ^= value >> 6
    value = value * 9 & mask
    value ^= value >> 11
    return value * 32769 & mask

def joaat(s):
    return hash_name(s.lower())


def action_hash(action):
    if action.startswith('INPUT_'):
        return joaat(action)
    prefix = 'INPUTHC_0x'
    if action.startswith(prefix) and len(action) == len(prefix) + 8:
        digits = action[len(prefix):]
        if all(digit in '0123456789abcdefABCDEF' for digit in digits):
            return int(digits, 16)
    raise ValueError(f'Invalid native action identifier: {action}')


def align(n):
    return (n + 15) & ~15


def u32(buf, offset):
    return struct.unpack_from("<I", buf, offset)[0]


def u64(buf, offset):
    return struct.unpack_from("<Q", buf, offset)[0]


def spans(path):
    pos = OFFSET
    with path.open("rb") as f:
        for expected in FRAMES:
            f.seek(pos)
            field = f.read(65536)
            decoder = zlib.decompressobj()
            raw = decoder.decompress(field)
            assert decoder.eof and len(raw) == expected
            size = len(field) - len(decoder.unused_data)
            yield pos, size, raw
            pos = align(pos + size)


class ActionTable:
    def __init__(self, blob):
        assert blob[:4] == b"PSIN" and blob[0x15690:0x15694] == b"LSCH"
        self.header = bytearray(blob[:0x1b0])
        self.suffix = blob[0x15690:]
        self.blocks = [None]
        offset = len(self.header)
        for index in range(26):
            length = u32(blob, 8+index*16+4)
            self.blocks.append(bytearray(blob[offset:offset+length]))
            offset += align(length)
        assert offset == 0x15690
        self.metadata = {2: (0x20, 12), 6: (0x30, 24), 8: (0x70, 24), 9: (0x80, 40)}

    def dictionary(self, index):
        at, stride = self.metadata[index]
        groups, count, ref = struct.unpack_from("<IIQ", self.blocks[17], at)
        assert ref == index and len(self.blocks[index]) == groups*(16+16*stride)
        rows = {}
        for g in range(groups):
            head = g*(16+16*stride)
            for i, sig in enumerate(self.blocks[index][head:head+16]):
                if sig == 0x80: continue
                start = head+16+i*stride
                row = self.blocks[index][start:start+stride]
                key = u32(row, 0)
                assert sig == key & 127 and g == ((key>>7) & (groups-1)) and key not in rows
                rows[key] = row
        assert len(rows) == count
        return rows

    def put_dictionary(self, index, rows, groups):
        at, stride = self.metadata[index]
        bucket = 16+16*stride
        result = bytearray(bucket * groups)
        for g in range(groups): result[g*bucket:g*bucket+16] = bytes([128])*16
        for key, row in rows.items():
            head = ((key>>7) & (groups-1))*bucket
            i = result.index(128, head, head+16)-head
            result[head+i] = key & 127
            result[head+16+i*stride:head+16+(i+1)*stride] = row
        self.blocks[index] = result
        struct.pack_into("<IIQ", self.blocks[17], at, groups, len(rows), index)

    def array(self, row, at, target, width):
        count, capacity, ref = struct.unpack_from("<IIQ", row, at)
        assert count == capacity and ref & 0xfffff == target
        off = ref >> 20
        assert off + count*width <= len(self.blocks[target])
        return list(range(off, off+count*width, width))

    def chain(self, key, logical, physical):
        return tuple((u32(physical[u32(self.blocks[16], at)],4), u32(self.blocks[16],at+8))
                     for at in self.array(logical[key],8,16,12))

    def selected_actions(self):
        result = {}
        action_sets = self.dictionary(8)
        for key, layout in self.dictionary(9).items():
            assert key in LAYOUTS
            for start,section,width in [(8,14,4),(24,1,12)]:
                refs=self.array(layout,start,section,width)
                for at in (i+j for i in refs for j in range(0,width,4)):
                    group = u32(self.blocks[section],at)
                    if group not in action_sets:
                        continue
                    for off in self.array(action_sets[group],8,21,12):
                        result.setdefault(off,{}).setdefault(LAYOUTS[key],set()).add(group)
        return result

    def build(self):
        output = self.header[:]
        for i,block in enumerate(self.blocks[1:]):
            struct.pack_into("<I", output, 12+i*16, len(block))
            output.extend(block)
            output.extend(bytes(align(len(block))-len(block)))
        assert len(output) == 0x15690
        return bytes(output)+self.suffix


# Earlier layouts share some action symbols, so list only commands with the
# same intended meaning for every use of that action in the selected layouts.
# Opposed keyboard buttons require a signed axis provider; a chord is not a signed axis.
COMMANDS = {
    "MOVE_UP_ONLY":0x57, "MOVE_DOWN_ONLY":0x53, "MOVE_LEFT_ONLY":0x41, "MOVE_RIGHT_ONLY":0x44,
    "ATTACK":0x1000, "AIM":0x1001, "RELOAD":0x52, "SPRINT":0xa0, "JUMP":0x20,
    "COVER":0x51, "ENTER":0x46, "PICKUP":0x46, "CONTEXT":0x46, "SHOP_BUY":0x46,
    "CONTEXT_A":0x45,"CONTEXT_Y":0x46,"CONTEXT_X":0x58,
    "CONTEXT_LT":0x1001,"CONTEXT_RT":0x1000,
    "INTERACT_LOCKON":0x1001,"INTERACT_LOCKON_NEG":0x58,"INTERACT_NEG":0x58,
    "TOGGLE_HOLSTER":9, "OPEN_WHEEL_MENU":0x200c,
    "PHONE":0x26, "REVEAL_HUD":0x28, "SHOW_SWITCH_CHARACTER":0x5a,
    "VEH_ACCELERATE":0x57, "VEH_BRAKE":0x53, "VEH_MOVE_LEFT_ONLY":0x41, "VEH_MOVE_RIGHT_ONLY":0x44,
    "VEH_HANDBRAKE":0x20, "VEH_HEADLIGHT":0x43, "VEH_EXIT":0x46, "VEH_HORN":0xa2,
    "VEH_QUICK_ABILITY_TAP":0xa0, "VEH_QUICK_ABILITY_HOLD":0xa0,
    "VEH_PUSHBIKE_JUMP":0x20,"VEH_PUSHBIKE_BELL":0x45,"VEH_PUSHBIKE_FRONT_BRAKE":0xa2,
    "VEH_PUSHBIKE_REAR_BRAKE":0x53,"VEH_PUSHBIKE_SPRINT":0xa0,"VEH_PUSHBIKE_SPRINT_ALT":0xa0,
    "VEH_PUSHBIKE_PEDAL":0x57,"VEH_PUSHBIKE_PEDAL_ALT":0x57,
    "VEH_FLY_YAW_LEFT":0x51,"VEH_FLY_YAW_RIGHT":0x45,
    "PARACHUTE_BRAKE_LEFT":0x51,"PARACHUTE_BRAKE_RIGHT":0x45,
    "LOOK_LR":0x100a,"LOOK_UD":0x100b,"LOOK_BEHIND":0x1002,"DUCK":0xa2,
    "MELEE_ATTACK":0x1000,"MELEE_FIRE":0x1000,"MELEE_BLOCK":0x20,"MELEE_GRAPPLE":0x52,
    "MAP":0x4d,"FRONTEND_PAUSE":0x1b,
    "FRONTEND_LB":0x51,"FRONTEND_RB":0x45,
    "FRONTEND_LEFT":0x25,"FRONTEND_RIGHT":0x27,"FRONTEND_UP":0x26,"FRONTEND_DOWN":0x28,
    "FRONTEND_NAV_LEFT":0x25,"FRONTEND_NAV_RIGHT":0x27,"FRONTEND_NAV_UP":0x26,"FRONTEND_NAV_DOWN":0x28,
    "FRONTEND_X":0x58,"GAME_MENU_OPTION":0x200d,"GAME_MENU_EXTRA_OPTION":0x200e,
    "GAME_MENU_TAB_LEFT":0x51,"GAME_MENU_TAB_RIGHT":0x45,
    "GAME_MENU_LEFT":0x25,"GAME_MENU_RIGHT":0x27,"GAME_MENU_UP":0x26,"GAME_MENU_DOWN":0x28,
    "GAME_MENU_LEFT_AXIS_X":0x2004,"GAME_MENU_LEFT_AXIS_Y":0x2005,
    "MAP_MENU_ACCEPT":0x20,"MAP_MENU_CANCEL":0x2008,"MAP_MENU_LEFT":0x25,"MAP_MENU_RIGHT":0x27,
    "MAP_MENU_OPTION":0x58,"FRONTEND_MAP_MOVE_LR":0x2004,"FRONTEND_MAP_MOVE_UD":0x2005,
    "HUD_QUICK_SELECT_NEXT_ITEM":0x1008,"HUD_QUICK_SELECT_PREV_ITEM":0x1009,
    "HUD_QUICK_SELECT_NEXT_WHEEL":0x51,"HUD_QUICK_SELECT_QUICK_USE_PRIMARY":0x58,
    "HUD_QUICK_SELECT_QUICK_USE_SECONDARY":0x43,"HUD_QUICK_SELECT_QUICK_USE_RDOWN":0x20,
    "HUD_QUICK_SELECT_QUICK_USE_RRIGHT":0x47,"HUD_QUICK_SELECT_TOGGLE_STATS_ALT":0x1002,
    "HUD_QUICK_SELECT_AUDIO_SELECTION_NEXT":0x45,"HUD_QUICK_SELECT_AUDIO_SELECTION_PREV":0x51,
    "VEH_OPEN_VEHICLE_MENU":0x200b,"VEH_INDICATOR_LEFT":0x25,"VEH_INDICATOR_RIGHT":0x27,
    "VEH_TOGGLE_HOLSTER":9,"VEH_ATTACK":0x1000,"VEH_CAR_ATTACK":0x1000,"VEH_CAR_AIM":0x1001,
    "VEH_AIM":0x1001,"VEHICLE_MELEE":0x43,
    "VEH_CAR_ACCELERATE":0x57,"VEH_CAR_BRAKE":0x53,
    "VEH_PLANE_ATTACK":0x1000,"VEH_FLY_ATTACK":0x1000,"PARACHUTE_ATTACK":0x1000,
    "VEH_FLY_THROTTLE_UP":0x57,"VEH_FLY_THROTTLE_DOWN":0x53,
    "VEH_PLANE_THROTTLE_UP":0x57,"VEH_PLANE_THROTTLE_DOWN":0x53,
    "VEH_FLY_ROLL_LEFT_ONLY":0x41,"VEH_FLY_ROLL_RIGHT_ONLY":0x44,
    "VEH_PLANE_ROLL_LEFT_ONLY":0x41,"VEH_PLANE_ROLL_RIGHT_ONLY":0x44,
    "VEH_FLY_PITCH_UP_ONLY":0x20,"VEH_FLY_PITCH_DOWN_ONLY":0xa2,
    "VEH_PLANE_PITCH_UP_ONLY":0x20,"VEH_PLANE_PITCH_DOWN_ONLY":0xa2,
    "PARACHUTE_TURN_LEFT_ONLY":0x41,"PARACHUTE_TURN_RIGHT_ONLY":0x44,
    "PARACHUTE_PITCH_UP_ONLY":0x57,"PARACHUTE_PITCH_DOWN_ONLY":0x53,
    "MAP_MENU_LS":0xa0,"MAP_MENU_RS":0x1002,
    "MOVE_LR":0x2004,"MOVE_UD":0x2005,"VEH_MOVE_LR":0x2004,
    "LOCKPICK_LEFT_LR":0x2004,"LOCKPICK_LEFT_UD":0x2005,
    "LOCKPICK_RIGHT_LR":0x100a,"LOCKPICK_RIGHT_UD":0x100b,
    "VEH_PLANE_ROLL_LR":0x2004,"VEH_FLY_ROLL_LR":0x2004,
    "PARACHUTE_TURN_LR":0x2004,"PARACHUTE_PITCH_UD":0x2005,
    "VEH_FLY_PITCH_UD":0x2006,"VEH_PLANE_PITCH_UD":0x2006,
    "GAME_MENU_ACCEPT":0x2007,"FRONTEND_ACCEPT":0x2007,
    "GAME_MENU_CANCEL":0x2008,"FRONTEND_CANCEL":0x2008,
    "DIVE":0xa2,"DIVE_ASCEND":0x20,"DROP":0x58,
    "HUD_QUICK_SELECT_RIGHT_AXIS_X":0x2009,"HUD_QUICK_SELECT_RIGHT_AXIS_Y":0x200a,
}

PHYSICAL_NAMES={**{ord(ch):"KEY_"+ch for ch in "ABCDEFGHIJKLMNOPQRSTUVWXYZ"},
    0xa2:"KEY_LCONTROL",0xa3:"KEY_RCONTROL",0xa0:"KEY_LSHIFT",9:"KEY_TAB",0x20:"KEY_SPACE",0x1b:"KEY_ESCAPE",
    8:"KEY_BACK",0x25:"KEY_LEFT",0x26:"KEY_UP",0x27:"KEY_RIGHT",0x28:"KEY_DOWN",0x2e:"KEY_DELETE",
    0xc0:"KEY_GRAVE",0x1000:"MOUSE_LEFT",0x1001:"MOUSE_RIGHT",0x1002:"MOUSE_MIDDLE",
    0x1008:"MOUSE_WHEEL_UP",0x1009:"MOUSE_WHEEL_DOWN",0x100a:"MOUSE_X",0x100b:"MOUSE_Y",
    0x2004:"KEY_D_MINUS_KEY_A",0x2005:"KEY_S_MINUS_KEY_W",0x2006:"KEY_LCONTROL_MINUS_KEY_SPACE",
    0x2007:"CONTEXT_MENU_CONFIRM",0x2008:"CONTEXT_MENU_BACK",0x0d:"KEY_RETURN",
    0x2009:"MOUSE_WHEEL_SELECTION_X",0x200a:"MOUSE_WHEEL_SELECTION_Y",0x200b:"KEY_GRAVE_RADIO_TOGGLE",
    0x200c:"KEY_TAB_WHEEL_HOLD",0x200d:"CONTEXT_MENU_OPTION",0x200e:"CONTEXT_MENU_EXTRA_OPTION",
    0x200f:"CONTEXT_ON_FOOT_MELEE",0x2010:"CONTEXT_ON_FOOT_FIRE"}

# Flags from the title's LSCH/LENM: 1=Inverted, 2=Axis. These device extensions
# opt into the runner's signed keyboard axes and are not stock physical enum members.
EXTENSION_AXES={0x2004:('KEY_D','KEY_A'),0x2005:('KEY_S','KEY_W'),0x2006:('KEY_LCONTROL','KEY_SPACE')}
MENU_SOURCES={0x2007:('KEY_SPACE','KEY_RETURN'),0x2008:('KEY_LCONTROL','KEY_RCONTROL'),
              0x200d:('KEY_X','KEY_R'),0x200e:('KEY_R','KEY_X')}
WHEEL_AXES={0x2009:('MOUSE_X',),0x200a:('MOUSE_Y',)}
RADIO_SOURCES={0x200b:('KEY_GRAVE',)}
WHEEL_OPEN_SOURCES={0x200c:('KEY_TAB',)}
COMBAT_SOURCES={0x200f:('KEY_LSHIFT','MOUSE_RIGHT','MOUSE_LEFT'),0x2010:('MOUSE_LEFT',)}

def source_flags(code):
    # Aircraft positive pitch is nose up. The 0x6108d753 original group pairs
    # a non-inverted signed axis with positive up-only / inverted down-only.
    if code==0x2006:
        return 3
    return 2 if code in EXTENSION_AXES or code in WHEEL_AXES or code in (0x100a,0x100b) else 0

def source_provider(code):
    if code in COMBAT_SOURCES:
        return 'runner_on_foot_combat'
    if code in RADIO_SOURCES:
        return 'runner_vehicle_radio_button'
    if code in WHEEL_AXES:
        return 'runner_equipment_wheel_mouse_direction'
    if code in WHEEL_OPEN_SOURCES:
        return 'runner_equipment_wheel_hold'
    if code in EXTENSION_AXES:
        return 'runner_signed_keyboard_axis'
    if code in MENU_SOURCES:
        return 'runner_menu_keyboard_state'
    return 'title_device_enum'


def empty_prefix(size):
    empty = {}
    for count in range(12):
        bits=([0,1,0]+[0]*7)*count+[0,0,0]
        bits += [0]*(-len(bits)%8)
        block = bytes(sum(v<<s for s,v in enumerate(bits[i:i+8])) for i in range(0,len(bits),8))+bytes.fromhex("0000ffff")
        empty[len(block)] = block
    paths={0:b""}
    for n in range(1,size+1):
        for length,block in empty.items():
            if n-length in paths:
                paths[n]=paths[n-length]+block
                break
    return paths.get(size)


def compress(raw, size, *, blocksplitting=True):
    import zopfli.zlib
    # Fewer passes can leave a gap that the empty Deflate blocks can fill exactly.
    for rounds in (8,25,50,70,160,2,1,51):
        payload = zopfli.zlib.compress(raw,numiterations=rounds,blocksplitting=blocksplitting)
        if len(payload) > size: continue
        prefix = empty_prefix(size-len(payload))
        if prefix is not None:
            encoded = payload[:2]+prefix+payload[2:]
            assert zlib.decompress(encoded)==raw
            return encoded
        # Try empty fixed blocks for gaps too small for a byte-aligned prefix.
        # A shifted stream with stored blocks may fail because alignment changes.
        gap = size - len(payload)
        if 1 <= gap <= 4:
            body = int.from_bytes(payload[2:-4], 'little')
            for count in range(1, (8 * gap + 7) // 10 + 1):
                pad = sum(2 << (10 * block) for block in range(count))
                shifted = body << (10 * count) | pad
                if shifted.bit_length() > (size - 6) * 8:
                    continue
                encoded = payload[:2] + shifted.to_bytes(size - 6, 'little') + payload[-4:]
                decoder = zlib.decompressobj()
                try:
                    if decoder.decompress(encoded) == raw and decoder.eof and not decoder.unused_data:
                        return encoded
                except zlib.error:
                    pass
    raise ValueError(f"Encoded stream is {len(payload)} bytes for a {size}-byte extent")


def native_sources(table, codes, axis_variants=()):
    physical, logical, layouts = (table.dictionary(i) for i in (2,6,9))
    source_rows = {}
    for key,row in logical.items():
        source_rows[key] = tuple(bytes(table.blocks[16][p:p+12]) for p in table.array(row,8,16,12))
    new = {}
    sequence = 0
    physical_groups = 4 if len(physical) + len(codes) <= 64 else 8
    mask = physical_groups - 1
    physical_load = [sum((key >> 7) & mask == i for key in physical) for i in range(physical_groups)]
    logical_load = [sum((key>>7)&7==i for key in logical) for i in range(8)]
    for code in sorted(codes):
        # The names are local keys in the resource's own hash tables; the packed code
        # and stock third field are preserved in the physical-source row. All 22
        # original entries use 0xf000; no keyboard-specific meaning is established.
        # Keep the private IDs compact on disk and distribute them across the
        # native 16-slot buckets. They are data keys, not engine action hashes.
        for _ in range(8):
            slot=sequence
            sequence+=1
            if physical_load[slot & mask]<16 and logical_load[slot&7]<16:
                break
        else:
            raise ValueError('No compatible physical/logical hash bucket is available')
        physical_load[slot & mask]+=1
        logical_load[slot&7]+=1
        name = 0xfe000001 | (slot << 7)
        assert name not in physical and name not in logical
        new[code] = name
        physical[name] = bytearray(struct.pack("<III",name,code,0xf000))
        logical[name] = bytearray(24)
        source_rows[name] = (struct.pack("<III",name,0,source_flags(code)),)
    alternate = {}
    for code, flags in sorted(axis_variants):
        for _ in range(8):
            slot = sequence
            sequence += 1
            if logical_load[slot & 7] < 16:
                break
        else:
            raise ValueError('No compatible logical hash bucket is available')
        logical_load[slot & 7] += 1
        name = 0xfe000001 | (slot << 7)
        assert name not in physical and name not in logical
        alternate[code, flags] = name
        logical[name] = bytearray(24)
        source_rows[name] = (struct.pack('<III', new[code], 0, flags),)
    pool = bytearray()
    for key,seq in sorted(source_rows.items(),key=lambda pair: -len(pair[1])):
        payload=b"".join(seq)
        pos=next((i for i in range(0,len(pool)-len(payload)+1,12) if pool[i:i+len(payload)]==payload),None)
        if pos is None:
            pos=len(pool);pool.extend(payload)
        logical[key] = bytearray(struct.pack("<IIIIQ",key,0,len(seq),len(seq),(pos<<20)|16))
    # Use one 16-slot bucket for the three original layout rows. The freed space
    # pays for a larger physical table while preserving both resource frame sizes.
    table.put_dictionary(9,layouts,1)
    table.put_dictionary(2,physical,physical_groups)
    table.put_dictionary(6,logical,8)
    capacity = max(len(table.blocks[16])+240, len(pool))
    table.blocks[16] = pool+bytes(capacity-len(pool))
    return new, alternate


def property_entries(raw, capacity, used):
    rows = [raw[at:at + 40] for at in range(0, len(raw), 40)]
    assert len(rows) == capacity
    entries = {}
    for index, row in enumerate(rows):
        key = u32(row, 0)
        if not key:
            assert not any(row)
            continue
        assert key not in entries
        probe = key & (capacity - 1)
        while probe != index:
            assert u32(rows[probe], 0)
            probe = (probe + 1) & (capacity - 1)
        entries[key] = row
    assert len(entries) == used
    return entries


def compact_property_run(raw, old_capacity, used):
    entries = property_entries(raw, old_capacity, used)
    capacity = old_capacity // 2
    revised = bytearray(40 * capacity)
    for key, row in entries.items():
        index = key & (capacity - 1)
        while u32(revised, index * 40):
            index = (index + 1) & (capacity - 1)
        revised[index * 40:index * 40 + 40] = row
    assert property_entries(revised, capacity, used) == entries
    return bytes(revised)


EXPANDED_PROPERTY_ORDER = (0, 1, 2, 6, 27, 5, 18, 8, 9, 29, 17, 7, 13, 19, 25, 12, 26, 3,
                           14, 4, 24, 21, 22, 23, 33, 15, 32, 16, 30, 31, 11, 28, 34, 20, 35, 10)


def pack_properties(table, space=0, expanded_order=False):
    # Each property map in section 4 owns a separate run of 40-byte entries in
    # section 26. Store the sparsest first to fit the existing 64 KiB frame budget.
    owners = table.blocks[4]
    payload = table.blocks[26]
    runs = []
    for at in range(0,len(owners),40):
        capacity, used, ref = struct.unpack_from("<IIQ",owners,at+16)
        assert ref & 0xfffff == 26 and used <= capacity
        offset = ref >> 20
        runs.append((at,offset,bytes(payload[offset:offset+capacity*40]),capacity,used))
    cursor=0
    for _,off,raw,_,_ in sorted(runs,key=lambda entry:entry[1]):
        assert off == cursor
        cursor += len(raw)
    assert cursor == len(payload)
    # Moving the dense run later balances the two fixed compressed frame sizes.
    # The expanded tables need a slightly sparser replacement in the first frame.
    replacement = 27 if space else 26
    runs[11], runs[replacement] = runs[replacement], runs[11]
    target_size = len(payload) - space
    reclaimed = 0
    packed_runs = {}
    for at,_,raw,capacity,used in runs:
        if reclaimed < space and capacity == 32 and used <= 8:
            compact = compact_property_run(raw, capacity, used)
            reclaimed += len(raw) - len(compact)
            raw = compact
            struct.pack_into("<I", owners, at + 16, capacity // 2)
        packed_runs[at] = raw
    if expanded_order:
        # The four expanded action lists move the split between the two
        # indexed Deflate frames. This order fits both original extents.
        packed_runs = {index * 40: packed_runs[index * 40] for index in EXPANDED_PROPERTY_ORDER}
    assert len(packed_runs) == len(runs)
    reordered = bytearray()
    for at, raw in packed_runs.items():
        struct.pack_into("<Q",owners,at+24,(len(reordered)<<20)|26)
        reordered.extend(raw)
    assert len(reordered) <= target_size
    table.blocks[26] = reordered + bytes(target_size - len(reordered))
    for at, raw in packed_runs.items():
        offset=u64(owners,at+24)>>20
        assert reordered[offset:offset+len(raw)]==raw


def read_overrides(files):
    overrides = {}
    for file in files:
        document = json.loads(file.read_text(encoding='utf-8-sig'))
        for record in document['records']:
            offset = int(record['offset'], 0)
            if offset in overrides:
                raise ValueError(f'Duplicate native action entry at {offset:#x}')
            overrides[offset] = record
    return overrides


def checked_override(offset, record, selected, records, chains):
    action = record['action']
    gesture = int(record['gesture'], 0)
    previous_sources = tuple((int(code, 0), flags) for code, flags in record['previous_sources'])
    if (offset not in selected or action_hash(action) != u32(records, offset)
            or gesture != u32(records, offset + 4)
            or previous_sources != chains[offset]):
        raise ValueError(f'Native action entry no longer matches the source at {offset:#x}: {action}')
    if record.get('restore_stock_source'):
        if 'previous_candidate_sources' not in record or 'physical_code' in record:
            raise ValueError(f'Stock source restoration requires the previous candidate sources at {offset:#x}')
        return action, None, previous_sources, None
    code = int(record['physical_code'], 0)
    if code not in PHYSICAL_NAMES:
        raise ValueError(f'Unknown native physical source {code:#x} for {action}')
    flags = record.get('physical_flags', source_flags(code))
    if 'physical_flags' in record and (code not in (0x100a, 0x100b) or type(flags) is not int
            or flags not in (2, 3) or len(previous_sources) != 1 or previous_sources[0][1] != flags):
        raise ValueError(f'Native axis flags do not match the source at {offset:#x}: {action}')
    return action, code, previous_sources, flags


def add_combat_overlay_sources(table, requested):
    physical, logical = (table.dictionary(i) for i in (2, 6))
    physical_groups = len(table.blocks[2]) // (16 + 16 * 12)
    logical_groups = len(table.blocks[6]) // (16 + 16 * 24)
    property_extent = max(
        (u64(table.blocks[4], offset + 24) >> 20) + u32(table.blocks[4], offset + 16) * 40
        for offset in range(0, len(table.blocks[4]), 40)
    )
    new_pool_size = len(table.blocks[16]) + 12 * len(requested)
    padding = align(new_pool_size) - align(len(table.blocks[16]))
    shortened_size = len(table.blocks[26]) - padding
    if shortened_size < property_extent or any(table.blocks[26][shortened_size:]):
        raise ValueError('Insufficient unused property padding for combat sources')

    def has_room(rows, groups, key):
        bucket = (key >> 7) & (groups - 1)
        return sum((other >> 7) & (groups - 1) == bucket for other in rows) < 16

    sources = {}
    for code in sorted(requested):
        key = next((key for key in range(0xfc000001, 0xfc010001, 128)
                    if key not in physical and key not in logical
                    and has_room(physical, physical_groups, key)
                    and has_room(logical, logical_groups, key)), None)
        if key is None:
            raise ValueError('No compatible physical/logical hash bucket for combat sources')
        offset = len(table.blocks[16])
        physical[key] = struct.pack('<III', key, code, 0xf000)
        logical[key] = struct.pack('<IIIIQ', key, 0, 1, 1, offset << 20 | 16)
        table.blocks[16].extend(struct.pack('<III', key, 0, 0))
        sources[((code, 0),)] = key

    table.blocks[26] = table.blocks[26][:shortened_size]
    table.put_dictionary(2, physical, physical_groups)
    table.put_dictionary(6, logical, logical_groups)
    return sources


def pack_combat_overlay_properties(table):
    # Locality in the first frame makes room for the two contextual sources.
    owners, payload = table.blocks[4], table.blocks[26]
    for first, second in ((9, 25), (5, 19)):
        owner_a, owner_b = first * 40 + 16, second * 40 + 16
        cap_a, _, ref_a = struct.unpack_from('<IIQ', owners, owner_a)
        cap_b, _, ref_b = struct.unpack_from('<IIQ', owners, owner_b)
        assert cap_a == cap_b and ref_a & 0xfffff == ref_b & 0xfffff == 26
        start_a, start_b = ref_a >> 20, ref_b >> 20
        end_a, end_b = start_a + cap_a * 40, start_b + cap_b * 40
        assert end_a <= start_b or end_b <= start_a
        assert max(end_a, end_b) <= len(payload)
        payload[start_a:end_a], payload[start_b:end_b] = payload[start_b:end_b], payload[start_a:end_a]
        struct.pack_into('<Q', owners, owner_a + 8, ref_b)
        struct.pack_into('<Q', owners, owner_b + 8, ref_a)


def overlay_native_sources(original, baseline, baseline_report, overrides):
    original_digest = hashlib.sha256(original).hexdigest()
    baseline_digest = hashlib.sha256(baseline).hexdigest()
    if (baseline_report['source_psin_sha256'] != original_digest
            or baseline_report['candidate_psin_sha256'] != baseline_digest):
        raise ValueError('The overlay report does not match the stock and candidate action tables')

    stock, overlay = ActionTable(original), ActionTable(baseline)
    selected = stock.selected_actions()
    stock_logical, stock_physical = stock.dictionary(6), stock.dictionary(2)
    logical, physical = overlay.dictionary(6), overlay.dictionary(2)
    sources = {overlay.chain(key, logical, physical): key for key in logical}
    requested = {int(record['physical_code'], 0) for record in overrides.values() if 'physical_code' in record}
    added = {code for code in requested & COMBAT_SOURCES.keys() if ((code, 0),) not in sources}
    if added:
        sources.update(add_combat_overlay_sources(overlay, added))
        pack_combat_overlay_properties(overlay)
    stock_chains = {off: stock.chain(u32(stock.blocks[21], off + 8), stock_logical, stock_physical)
                    for off in overrides if off in selected}
    rows = {int(row['action_table_offset'], 0): row for row in baseline_report['bindings']}
    for off, record in overrides.items():
        action, code, previous_sources, flags = checked_override(off, record, selected, stock.blocks[21], stock_chains)
        if overlay.blocks[21][off:off + 8] != stock.blocks[21][off:off + 8]:
            raise ValueError(f'Overlay action or gesture was already changed at {off:#x}: {action}')
        if 'previous_candidate_sources' in record:
            candidate_sources = tuple((int(code, 0), flags) for code, flags in record['previous_candidate_sources'])
            if off not in rows or rows[off]['action'] != action:
                raise ValueError(f'Overlay action report is missing the previous binding at {off:#x}: {action}')
        else:
            if off in rows:
                raise ValueError(f'Overlay action was already changed at {off:#x}: {action}')
            candidate_sources = previous_sources
        source = u32(overlay.blocks[21], off + 8)
        if overlay.chain(source, logical, physical) != candidate_sources:
            raise ValueError(f'Overlay source does not match at {off:#x}: {action}')
        target_sources = previous_sources if code is None else ((code, flags),)
        source = sources.get(target_sources)
        if (source is None or (action.removeprefix('INPUT_') in CHORD_BINDINGS
                              and int(record['gesture'], 0) == CHORD_GESTURE)):
            raise ValueError(f'No reusable source {target_sources} for {action}')
        struct.pack_into('<I', overlay.blocks[21], off + 8, source)
        if code is None:
            del rows[off]
            continue
        rows[off] = dict(action=action, physical_code=hex(code), physical_name=PHYSICAL_NAMES[code],
                         original_sources=previous_sources, original_gesture=record['gesture'],
                         gesture=record['gesture'], flags=flags, physical_provider=source_provider(code),
                         action_table_offset=hex(off), evidence=record['evidence'],
                         layouts={name: sorted(map(hex, groups)) for name, groups in selected[off].items()})
    data = overlay.build()
    if not added:
        action_start = len(overlay.header) + sum(align(len(block)) for block in overlay.blocks[1:21])
        assert data == baseline[:action_start] + overlay.blocks[21] + baseline[action_start + len(overlay.blocks[21]):]
    return data, [rows[off] for off in sorted(rows)]


def build_native(original, overrides=None, expanded_order=False):
    table=ActionTable(original)
    selected=table.selected_actions()
    old_logical,old_physical=table.dictionary(6),table.dictionary(2)
    old_records=bytes(table.blocks[21])
    old_chains={off:table.chain(u32(table.blocks[21],off+8),old_logical,old_physical) for off in selected}
    commands={joaat("INPUT_"+name):(name,code) for name,code in COMMANDS.items()}
    changed={off:commands[u32(table.blocks[21],off)] for off in selected if u32(table.blocks[21],off) in commands}
    overrides = overrides or {}
    axis_flags = {}
    for offset, record in overrides.items():
        action, code, _, flags = checked_override(offset, record, selected, old_records, old_chains)
        if offset in changed and changed[offset] != (action.removeprefix('INPUT_'), code):
            raise ValueError(f'Native action entry conflicts with an existing binding at {offset:#x}: {action}')
        if flags != source_flags(code):
            axis_flags[offset] = flags
        changed[offset] = (action.removeprefix('INPUT_'), code)
    variants = {(changed[offset][1], flags) for offset, flags in axis_flags.items()}
    sources, alternate = native_sources(table, {code for _, code in changed.values()}, variants)
    for code in sources:
        name = PHYSICAL_NAMES[code]
        derived=(EXTENSION_AXES.get(code) or MENU_SOURCES.get(code) or WHEEL_AXES.get(code)
                 or RADIO_SOURCES.get(code) or WHEEL_OPEN_SOURCES.get(code) or COMBAT_SOURCES.get(code))
        if derived:
            for member in derived:
                member_code=next(k for k,v in PHYSICAL_NAMES.items() if v==member)
                assert struct.pack('<QQ',member_code,hash_name(member)) in original[0x165c8+0xb0+16*10:0x165c8+0xb0+16*214]
            continue
        enum_member=struct.pack("<QQ",code,hash_name(name))
        assert enum_member in original[0x165c8+0xb0+16*10:0x165c8+0xb0+16*214], name
    chord_rows = {off: name for off, (name, code) in changed.items()
                  if name in CHORD_BINDINGS and u32(old_records, off + 4) == CHORD_GESTURE}
    for off, name in chord_rows.items():
        if changed[off][1] != CHORD_BINDINGS[name][0] or len(old_chains[off]) != 2:
            raise ValueError(f'Invalid native chord mapping for {name} at {off:#x}')
    chord_sources = install_chord_sources(table, sources, set(chord_rows.values())) if chord_rows else {}
    for off,(name,code) in changed.items():
        source = chord_sources[name] if off in chord_rows else alternate.get((code, axis_flags.get(off)), sources[code])
        struct.pack_into("<I", table.blocks[21], off + 8, source)
    radio_records={off for off,(name,_) in changed.items() if name=="VEH_OPEN_VEHICLE_MENU"}
    assert radio_records=={0x234c,0x30b4}
    # The title's hold-and-release gesture cannot own a latched source. Both
    # radio rows use the stock radio Hold gesture. Adjacent D-pad actions keep theirs.
    assert (u32(old_records,0x234c+4),u32(old_records,0x30b4+4))==(0x96d04da8,0x7403d847)
    struct.pack_into("<I",table.blocks[21],0x30b4+4,0x96d04da8)
    wheel_records={off:u32(old_records,off+4) for off,(name,_) in changed.items() if name=="OPEN_WHEEL_MENU"}
    assert wheel_records=={0x60c:0x44a27fb3,0x297c:0x3514be4e}
    # The runner recognizes the Tab hold. Keep the game's action active until release.
    for off in wheel_records:
        struct.pack_into("<I",table.blocks[21],off+4,0x96d04da8)
    extra = 0x1b0 + sum(align(len(block)) for block in table.blocks[1:]) - 0x15690
    pack_properties(table, extra, expanded_order)
    data=table.build()
    reverse=ActionTable(data)
    assert reverse.selected_actions()==selected
    logical,physical=reverse.dictionary(6),reverse.dictionary(2)
    report=[]
    for off,layouts in sorted(selected.items()):
        assert u32(old_records,off)==u32(reverse.blocks[21],off)
        if off!=0x30b4 and off not in wheel_records:
            assert u32(old_records,off+4)==u32(reverse.blocks[21],off+4)
        source=u32(reverse.blocks[21],off+8)
        new=reverse.chain(source,logical,physical)
        if off not in changed:
            assert new==old_chains[off]
            continue
        name,code=changed[off]
        flags = axis_flags.get(off, source_flags(code))
        expected = (tuple((member, source_flags(member)) for member in CHORD_BINDINGS[name])
                    if off in chord_rows else ((code, flags),))
        assert new == expected
        action = overrides[off]['action'] if off in overrides else 'INPUT_' + name
        report.append(dict(action=action, physical_code=hex(code), physical_name=PHYSICAL_NAMES[code], original_sources=old_chains[off],
            original_gesture=hex(u32(old_records,off+4)), gesture=hex(u32(reverse.blocks[21],off+4)),
            flags=flags, physical_provider=source_provider(code),
            action_table_offset=hex(off), layouts={key:sorted(map(hex,groups)) for key,groups in layouts.items()}))
        if off in overrides:
            report[-1]['evidence'] = overrides[off]['evidence']
        if off in chord_rows:
            report[-1]['physical_sources'] = [(hex(member), flags) for member, flags in new]
            report[-1]['native_chord'] = True
    return data,report


def encode_frames(data, frames, keep_unchanged=False):
    encoded = []
    start = 0
    for offset, size, previous in frames:
        end = start + len(previous)
        part = data[start:end]
        if not keep_unchanged or part != previous:
            encoded.append((offset, compress(part, size)))
        start = end
    assert start == len(data)
    return encoded


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("source",type=Path)
    p.add_argument("output",type=Path)
    p.add_argument("--report",type=Path,required=True)
    p.add_argument("--expected-digest")
    p.add_argument("--action-overrides", action="append", type=Path, default=[],
                   help="Apply verified physical-source changes to exact stock action records")
    p.add_argument("--overlay-on",type=Path,
                   help="Preserve the verified native archive outside the original action-table frames")
    p.add_argument('--overlay-report', type=Path,
                   help='Reuse existing native sources for new rows and preserve the prior action report')
    p.add_argument('--expected-overlay-digest', help='SHA-256 of the full candidate archive used as the overlay')
    args=p.parse_args()
    if args.overlay_report and not (args.overlay_on and args.expected_overlay_digest and args.action_overrides):
        p.error('--overlay-report requires --overlay-on, --expected-overlay-digest and at least one new override')
    if args.expected_overlay_digest and not args.overlay_on:
        p.error('--expected-overlay-digest requires --overlay-on')
    archive=args.overlay_on or args.source
    if archive.resolve()==args.output.resolve() or args.source.resolve()==args.output.resolve():
        p.error("Provide a new output path")
    frames=list(spans(args.source))
    original=b"".join(raw for _,_,raw in frames)
    if args.expected_digest:
        assert hashlib.sha256(original).hexdigest()==args.expected_digest
    if args.overlay_on:
        if args.expected_overlay_digest:
            with archive.open('rb') as handle:
                actual_digest = hashlib.file_digest(handle, 'sha256').hexdigest()
            if actual_digest != args.expected_overlay_digest:
                raise ValueError('The overlay archive SHA-256 does not match the expected candidate')
        overlay_frames=list(spans(archive))
        assert [(pos,size,len(raw)) for pos,size,raw in overlay_frames] == [
            (pos,size,len(raw)) for pos,size,raw in frames
        ], "The native archive uses different indexed action-table extents"
        baseline=b"".join(raw for _,_,raw in overlay_frames)
        installed=ActionTable(baseline)
        assert installed.selected_actions()==ActionTable(original).selected_actions()
    overrides = read_overrides(args.action_overrides)
    if not args.overlay_report and any(record.get('restore_stock_source') for record in overrides.values()):
        p.error('Restoring a stock source requires --overlay-report')
    if args.overlay_report:
        baseline_report = json.loads(args.overlay_report.read_text(encoding='utf-8-sig'))
        data, report = overlay_native_sources(original, baseline, baseline_report, overrides)
        encoded = encode_frames(data, overlay_frames, keep_unchanged=True)
    else:
        data, report = build_native(original, overrides)
        try:
            encoded = encode_frames(data, frames)
        except ValueError:
            if not overrides:
                raise
            data, report = build_native(original, overrides, expanded_order=True)
            encoded = encode_frames(data, frames)
    if args.output.exists(): raise FileExistsError(args.output)
    shutil.copyfile(archive,args.output)
    with args.output.open("r+b") as f:
        for pos,compressed in encoded:
            f.seek(pos); f.write(compressed)
    assert b"".join(raw for _,_,raw in spans(args.output))==data
    args.report.write_text(json.dumps(dict(
        source_psin_sha256=hashlib.sha256(original).hexdigest(), candidate_psin_sha256=hashlib.sha256(data).hexdigest(),
        verified="Native archive roundtrip and action-to-physical source chains; live dispatch unverified",
        stages=["layout","action group","action","logical source","physical source"], bindings=report
    ),indent=2),encoding="utf-8")
    print(len(report),"native binding records across",len({r['action'] for r in report}),"actions")


if __name__=="__main__": main()
