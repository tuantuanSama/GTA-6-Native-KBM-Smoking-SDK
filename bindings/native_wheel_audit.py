"""Read the original radial axes and Tab gesture steps in a candidate title package."""
import argparse
import hashlib
import json
from pathlib import Path

from native_action_archive import ActionTable, hash_name, joaat, spans, u32, u64
from native_contexts import contexts, resource


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('candidate',type=Path)
    parser.add_argument('report',type=Path)
    parser.add_argument('--require-native-hold',action='store_true')
    args=parser.parse_args()
    raw=b''.join(b for _,_,b in spans(args.candidate))
    table=ActionTable(raw)
    states=contexts(resource(args.candidate,0x957000))
    selected=table.selected_actions()
    logical=table.dictionary(6)
    physical=table.dictionary(2)
    result={}
    for name in ('RADIAL_MENU_NAV_LR','RADIAL_MENU_NAV_UD','HUD_QUICK_SELECT_RIGHT_AXIS_X',
                 'HUD_QUICK_SELECT_RIGHT_AXIS_Y','OPEN_WHEEL_MENU','TOGGLE_HOLSTER','VEH_TOGGLE_HOLSTER'):
        key=joaat('INPUT_'+name)
        records=[]
        for off,layouts in selected.items():
            if u32(table.blocks[21],off)!=key:
                continue
            mode=u32(table.blocks[21],off+4)
            chain=table.chain(u32(table.blocks[21],off+8),logical,physical)
            records.append({'offset':hex(off),'layouts':sorted(layouts),'mode':hex(mode),
                'sources':[(hex(k),flags) for k,flags in chain]})
        result[name]={'hash':hex(key),'records':records,'context_fields':{hex(k):[f for f,v in row['lists'].items() if key in v]
            for k,row in states.items() if any(key in v for v in row['lists'].values())}}
    if args.require_native_hold:
        opened=result['OPEN_WHEEL_MENU']['records']
        assert {layout for row in opened for layout in row['layouts']} == {
            'experimental','left-handed','standard'
        }
        assert all(row['mode']=='0x96d04da8' and row['sources']==[('0x200c',0)] for row in opened)
        for action in ('TOGGLE_HOLSTER','VEH_TOGGLE_HOLSTER'):
            assert all(row['sources']==[('0x9',0)] for row in result[action]['records'])
    expected={0x3514be4e:(0x70,150,'DOWN'),0x44a27fb3:(0x390,200,'DOWN'),0xac2fcc52:(0x80,200,'RELEASED')}
    trigger_names={1:'DOWN',3:'PRESSED',5:'RELEASED'}
    schema=table.suffix[:table.suffix.index(b'LENM')]
    enums=table.suffix[table.suffix.index(b'LENM'):]
    import struct
    gestures={}
    for field,off in [('Duration',0x28),('Trigger',4),('Steps',0x10),('Conditions',0)]:
        assert struct.pack('<II',hash_name(field),off) in schema
    for mode,(slot,duration,expected_last) in expected.items():
        entry=table.blocks[22][slot:slot+16]
        assert u32(entry,0)==mode and u64(entry,8)&0xfffff==12
        at=u64(entry,8)>>20
        prop=table.blocks[12][at:at+48]
        steps=[]
        for index in table.array(prop,16,18,48):
            step=table.blocks[18][index:index+48]
            conds=table.array(step,0,11,8)
            assert len(conds)==1
            trig=u32(table.blocks[11],conds[0]+4)
            name=trigger_names[trig]
            assert struct.pack('<QQ',trig,hash_name(name)) in enums
            steps.append({'trigger':name,'duration_raw':int.from_bytes(step[0x28:0x2a],'little'),
                'commands_2a_to_2d':list(step[0x2a:0x2e]),'step_offset':hex(index)})
        assert len(steps)==2 and steps[0]['trigger']=='PRESSED' and steps[1]['trigger']==expected_last and steps[1]['duration_raw']==duration
        gestures[hex(mode)]=steps
    data={'archive_sha256':hashlib.file_digest(args.candidate.open('rb'),'sha256').hexdigest(),
        'actions':result,'tab_gestures':gestures,'timing_limit':'Duration is an unsigned 16-bit field. Native clock units, overlap consumption and ordering were not observed in gameplay.',
        'wheel_axis_sign':'The stock executable flips the OS right-thumbstick Y sign at RVA 0x7a44e2..0x7a450a, stores the value at +0x4a4, and passes it through 0x20cd2b0 to the deadzone processor. The device value at +0x44 goes unchanged to physical 0x3013 at RVA 0x323b73..0x323b91. Up is negative, down positive for the internal physical axis. Horizontal 0x3012 is positive to the right.',
        'wheel_ui_limit':'The package does not itself validate which of the four displayed slots a live HUD actually highlights or its release behavior.'}
    args.report.write_text(json.dumps(data,indent=2),encoding='utf-8')
    print('Verified four native axis actions and three gesture definitions.')


if __name__=='__main__':
    main()
