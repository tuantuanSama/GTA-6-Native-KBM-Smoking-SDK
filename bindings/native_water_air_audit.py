"""Verify swimming state ownership and the unresolved aircraft gear physical-input link."""
import argparse
import hashlib
import json
from pathlib import Path

from native_action_archive import ActionTable, joaat, spans, u32
from native_contexts import contexts, resource


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for argument in ('base','candidate','output'):
        parser.add_argument(argument,type=Path)
    args = parser.parse_args()
    tables = [ActionTable(b''.join(x[2] for x in spans(p))) for p in (args.base,args.candidate)]
    state_data = resource(args.base,0x957000)
    assert state_data == resource(args.candidate,0x957000)
    states = contexts(state_data)
    swimming = states[joaat('Swimming')]
    diving = 0xda99a270
    assert diving in swimming['lists']['0xa0']
    names = ('INPUT_DIVE','INPUT_DIVE_ASCEND')
    actions = states[diving]['lists']['0x20']
    assert actions == [joaat(n) for n in names]
    sources=[(t,t.dictionary(6),t.dictionary(2)) for t in tables]
    selected=tables[0].selected_actions()
    bindings={}
    for name,code in zip(names,(0xa2,0x20)):
        hashed=joaat(name)
        fields={f:[hex(k) for k,s in states.items() if hashed in s['lists'].get(f,())] for f in ('0x20','0x30','0x40')}
        assert fields['0x20']==[hex(diving)]
        rows=[]
        for off,layouts in selected.items():
            if u32(tables[0].blocks[21],off)!=hashed:
                continue
            before,after=[t.chain(u32(t.blocks[21],off+8),lu,ph) for t,lu,ph in sources]
            assert after==((code,0),)
            rows.append(dict(section21_offset=hex(off),layouts=sorted(layouts),
                before=[[hex(k),f] for k,f in before],after=[[hex(k),f] for k,f in after]))
        assert rows
        bindings[name]=dict(hash=hex(hashed), contexts=fields, rows=rows)
    actions_by_hash={}
    before,lu,ph=sources[0]
    for off in selected:
        ak=u32(before.blocks[21],off)
        actions_by_hash.setdefault(ak,set()).update(k for k,_ in before.chain(u32(before.blocks[21],off+8),lu,ph))
    aircraft={}
    for state in (0x5b9ae1ea,0x50343d6e):
        ids=states[state]['lists']['0x20']
        click_actions=[hex(k) for k in ids if actions_by_hash.get(k,set()) & {0x300a,0x300d}]
        assert not click_actions
        aircraft[hex(state)]={'actions_count':len(ids),'stick_click_sources_found':click_actions}
    text=[]
    for at,needles in ((0x199d010,(b'Press ~INPUT_42~ to lower the landing gear.',b'Press ~INPUT_42~ to raise the landing gear.')),
                       (0x1b72010,(b'Press ~INPUT_42~ to control the landing gear for a smoother landing.',)),
                       (0x1b83010,(b'~INPUT_30~ Surface',b'~INPUT_36~ Dive',b'~INPUT_42~ Undercarriage'))):
        raw=resource(args.base,at)
        for needle in needles:
            assert needle in raw
            text.append(dict(resource=hex(at),offset=hex(raw.index(needle)),line=needle.decode('ascii')))
    data=dict(context_resource_sha256=hashlib.sha256(state_data).hexdigest(),plugin_state_fields={'0x20':'Actions','0x30':'AllowedActions','0x40':'DisallowedActions','0xa0':'ChildContexts'},
        swimming_state=hex(joaat('Swimming')),diving_subcontext=hex(diving),bindings=bindings,
        aircraft_subcontexts=aircraft,text=text,landing_gear_status='Three stock tutorial references identify glyph 42; no stick-click source belongs to either aircraft-specific action list. Stock hint alone cannot establish which shared vehicle action or script controls landing gear.',
        runtime='Static resource/source readback; gameplay not launched.')
    args.output.write_text(json.dumps(data,indent=2,ensure_ascii=False),encoding='utf-8')
    print('Two water actions, five mappings, two aircraft context lists and six stock hints verified.')


if __name__=='__main__':
    main()
