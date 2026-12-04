"""Recover the title's serialized context-to-action lists for offline binding checks."""
import argparse
import hashlib
import json
import re
import struct
import zlib
from collections import defaultdict
from pathlib import Path

from native_action_archive import ActionTable, COMMANDS, align, hash_name, joaat, spans, u32
from native_action_coverage import lookup_rows


def resource(path, position):
    raw = bytearray()
    with path.open('rb') as f:
        while True:
            f.seek(position)
            frame = f.read(131072)
            decoder = zlib.decompressobj()
            block = decoder.decompress(frame)
            if not decoder.eof or len(block) > 65536:
                raise ValueError('Invalid context block')
            raw.extend(block)
            if len(block) < 65536:
                return raw
            position = align(position + len(frame) - len(decoder.unused_data))


def contexts(raw):
    if raw[:4] != b'PSIN' or raw[0x1e0a0:0x1e0a4] != b'LSCH':
        raise ValueError('Unrecognized title context resource')
    slots, capacity, array = struct.unpack_from('<IIQ', raw, 0x60 + 0x20)
    if slots != capacity or slots != 508 or array != 4 or u32(raw, 12+3*16) != slots * 176:
        raise ValueError('Unrecognized context table size')
    for i, name in {1:'Actions',2:'AllowedActions',3:'DisallowedActions',9:'ChildContexts'}.items():
        schema_entry=0x1e248+i*32
        stored_name,offset=struct.unpack_from('<II',raw,schema_entry)
        if stored_name!=hash_name(name) or offset != 16+i*16:
            raise ValueError('Unrecognized context field '+name)
    result = {}
    for i in range(slots):
        address = 0x80c0 + i*176
        key = u32(raw, address)
        refs = {}
        for field in range(16,176,16):
            count, capacity, ref = struct.unpack_from('<IIQ', raw, address+field)
            if not count:
                continue
            if not count == capacity or ref & 0xfffff != 3:
                raise ValueError(f'Invalid context action list at {address+field:#x}')
            start = 0x750+(ref>>20)
            if start < 0x750 or start+4*count > 0x750+0x7964:
                raise ValueError('Out of range action reference')
            refs[hex(field)]=[u32(raw,start+4*j) for j in range(count)]
        if key in result:
            raise ValueError('Duplicate context key')
        result[key] = {'offset':hex(address), 'lists':refs}
    return result


def candidate_names():
    phrases = '''OnFoot,OnFootAim,OnFootAiming,OnFootArmed,OnFootCombat,OnFootMelee,OnFootUnarmed,OnFootCover,OnFootGeneral,
    Player,PlayerOnFoot,PlayerInVehicle,InVehicle,InCar,InAircraft,InAir,InWater,Vehicle,Driver,VehicleDriver,Driving,Aircraft,
    Helicopter,Plane,LandVehicle,Pushbike,Bicycle,Bike,Motorbike,Swimming,SwimmingUnderwater,Swim,Underwater,UnderWaterSwimming,
    Diving,ScubaDiving,Parachute,Parachuting,Shop,Shops,Shopping,GunShop,WeaponShop,InShop,ShopMenu,ShopControllerMenu,
    Map,MapMenu,PauseMap,PauseMenuMap,PauseMenu,Settings,SettingsMenu,Frontend,GameMenu,Menu,InMenu,Store,StoreMenu,
    Phone,PhoneMenu,MobilePhone,CellPhone,CellPhoneMenu,PhoneCamera,Camera,PhoneHome,InPhone,InPhoneMenu,Scanning,Scan,
    Scanner,VehicleMenu,VehicleRadio,Radio,QuickSelect,WeaponWheel,WheelMenu,WeaponMenu,QuickSelectWheel,AudioSelection,
    Weapon,Weapons,Unarmed,Armed,Combat,Melee,MeleeCombat,MeleeGrapple,Grapple,Grappling,Grabbed,BeingGrappled,
    Action,Interaction,InteractionMenu,InteractLockon,LockOn,SocialInteraction,PlayerInteraction,Item,HeldItem,HoldingItem,
    HoldingObject,CarryObject,CarryingObject,Throwable,Throwing,GenericThrow,UsingItem,Smoking,Food,Drink,Pickup,
    Door,CarDoor,VehicleDoor,VehicleEntry,EnteringVehicle,ExitingVehicle,Carjacking,Arrest,BeingArrested,ShopPurchase,
    Purchasing,WeaponPurchase,WeaponShopMenu,VehicleSeat,Minigame,InCover,Aiming,Default,OnFootDefault,General,Global,Mission'''
    for item in re.split('[,\\s]+',phrases):
        if not item:
            continue
        words = re.findall(r'[A-Z][a-z]*',item)
        for stem in (item,'_'.join(words)):
            for prefix in ('','InputContext','InputContext_','Context','Context_','ControlContext_','Gameplay_'):
                yield prefix+stem


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    for arg in ('rpf','title','symbols','output'):
        parser.add_argument(arg,type=Path)
    args=parser.parse_args()
    raw=resource(args.rpf,0x957000)
    states=contexts(raw)
    table=ActionTable(b''.join(r for _,_,r in spans(args.rpf)))
    action_ids={u32(table.blocks[21],off) for off in table.selected_actions()}
    action_names={'INPUT_'+n for n in COMMANDS}
    action_names.update(json.loads(args.symbols.read_text(encoding='utf-8'))['actions'])
    for _,names,_ in lookup_rows().values():
        action_names.update(names)
    action_names.update('INPUT_'+s for s in ('MAP_MENU_SELECT','MAP_MENU_OPTION','MAP_MENU_EXTRA_OPTION',
        'MAP_POI','GAME_MENU_RIGHT_AXIS_X','FRONTEND_MAP_ZOOM','GAME_MENU_LS','VEH_AIM','VEH_DUCK'))
    labels={joaat(n):n for n in action_names}
    aliases=defaultdict(dict)
    for name in candidate_names():
        key=joaat(name)
        if key in states:
            aliases[key][name.lower()]='hash candidate'
    title=args.title.read_bytes()
    literals=set(re.findall(rb'(?<![A-Za-z_0-9])[A-Za-z][A-Za-z_0-9]{2,75}(?=\x00)',title))
    for literal in sorted(literals):
        name=literal.decode('ascii')
        key=joaat(name)
        if key in states:
            aliases[key][name.lower()]='title literal and hash'
        if name.startswith('INPUT_') and key in action_ids:
            labels[key]=name
    result={}
    for key,v in states.items():
        if not aliases[key]:
            continue
        children=v['lists'].get('0xa0',[])
        result[hex(key)]={**v,'names':aliases[key],'lists':{field:[labels.get(n,hex(n)) for n in ids] for field,ids in v['lists'].items()},
            'nested_contexts':{hex(child): {field:[labels.get(n,hex(n)) for n in ids] for field,ids in states[child]['lists'].items()}
                for child in children if child in states}}
    args.output.write_text(json.dumps(dict(state_psin_sha256=hashlib.sha256(raw).hexdigest(),
        context_count=len(states),resolved_contexts=result,notes='Context names are case-insensitive hash matches. Group fields are kept separate; list presence is not proof of an active or exclusive input.'),indent=2),encoding='utf-8')
    print('Contexts',len(states),'matched',len(result))
    for k,v in result.items():
        print(k,','.join(v['names']))


if __name__=='__main__':
    main()
