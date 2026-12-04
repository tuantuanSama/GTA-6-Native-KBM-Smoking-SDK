"""Build native game UI keyboard hints on the vehicle-menu archive or its native-action derivative."""
import argparse
import hashlib
import json
import mmap
import os
from pathlib import Path
import re
import shutil
import struct
import tempfile
import zlib

from native_action_archive import ActionTable, OFFSET, compress, joaat, spans, u32
from rbf import Node, parse

HERE = Path(__file__).resolve().parent
BASE = Path(os.environ.get("VICTORY_UI_SOURCE", "data-keyboard-vehicle-menu.rpf"))
BASE_SHA = "87abd60a57ed69ed510a93928f71d86b290e82042b1f92e421e1834617da6def"
SETTINGS = 0x1207B000
SHOP = 0x12097000
ATLAS = 0x117D7000
MAP_HINTS = 0x117DA000
PAUSE = 0x11F00000
AUDIO_PREFAB = 0x11E73000
QUICK_SELECT = 0x11E94000
WHEEL_SLOTS = {0x11E6E000:1,0x11E77000:8,0x11E83000:8,QUICK_SELECT:16}
DIGESTS = {SETTINGS:"2ed459236e2909ecc195f7bb360d97756d23d2b9c651a7aab33ea89fe21170e3",
           SHOP:"102b863a7b4a7624f46d325c3ae6732affe4396903fc51d81ca0fb6036745c1b",
           ATLAS:"7164e85cf8bbb68c667d782a27d9ab50507d95e3eea1d2fc03f103224143f878",
           MAP_HINTS:"0847ce934fb9c1284398484529af8740c5850377fcd42ec54bd92a841b4262a9",
           PAUSE:"2a19e8e6887e5323c09d4c5ede9a012d73c3006edf748f2b1007fcc501526226",
           AUDIO_PREFAB:"be8c00b18806f8710ba3a87d3240c9f63e19affd99abb3e3beebf9210e55bef7",
           0x11E6E000:"e4390058c4903b64ae35f35fb02a65369f957a6371f81fd261ed72f4f89574b2",
           0x11E77000:"082992c831e17e6ceafae28f665f4c52cdd4e0333f9b5c5866218f934c534067",
           0x11E83000:"a91f5cbc9bfa7fb45ed7cc671a0ce07799fa82856a6af2a7fc5baf50e9fcb3c5",
           QUICK_SELECT:"87d81579e757ba8257cc0ccdde88535710427af39cbcd6af6bb7adc8d985c34c"}

def sha(data): return hashlib.sha256(data).hexdigest()
def sha_file(path):
    with path.open("rb") as stream: return hashlib.file_digest(stream,"sha256").hexdigest()

def stream(mm, offset):
    dz=zlib.decompressobj()
    data=mm[offset:offset+0x50000]
    raw=dz.decompress(data)
    if not dz.eof: raise ValueError(f"Incomplete resource at {offset:x}")
    return raw,len(data)-len(dz.unused_data)

def chunks(mm,offset):
    result=[]
    while True:
        raw,length=stream(mm,offset)
        result.append((offset,length,raw))
        if len(raw)!=65536:return result
        offset=(offset+length+15)&~15

def resource(mm,offset): return b"".join(raw for _,_,raw in chunks(mm,offset))

def child(node, field):
    one,=node.find(field)
    return one

def named(root, name):
    one,=(node for node in root.walk() if node.find("Name") and child(node,"Name").text()==name)
    return one

def settings(raw):
    root=parse(raw)
    group=named(root,"PREFAB_TabGroup")
    update=bytearray(raw)
    evidence=[]
    for side,action,number,key in (("left","INPUT_FRONTEND_LB",36,"Q"),("right","INPUT_FRONTEND_RB",41,"E")):
        icon=named(child(group,"Children"),"ICON_"+side)
        assert child(icon,"type").text()=="UIIcon"
        entry=child(child(icon,"IconToken"),"#data")
        old=("~"+action+"~").encode()+b"\0"
        assert entry.val==old and raw.count(old)==1
        replacement=f"~INPUT_{number}~".encode()
        at=entry.data_at
        assert raw[at:at+len(old)]==old
        update[at:at+len(old)]=replacement.ljust(len(old),b"\0")
        evidence.append(dict(widget="PREFAB_TabGroup/ICON_"+side,previous=action,
                             symbol=number,key=key,decompressed_offset=hex(at)))
    result=bytes(update)
    checked=parse(result)
    for row in evidence:
        assert child(named(checked,row["widget"].split("/")[-1]),"IconToken").text()==f'~INPUT_{row["symbol"]}~'
    route=b"rage__fwuiInputMessageItemNavigatePage\0"
    assert raw.count(route)==result.count(route)>0
    return result,evidence

def purchase_scope(raw,scoped=False):
    r=parse(raw)
    assert child(r,"Name").text()=="MV_ShopMenu"
    screen=named(r,"SCRN_ShopsIndex")
    back=named(screen,"backButton")
    operation=child(back,"ScriptEventOp")
    evidence={k:child(operation,k).text() for k in ("EventChannel","HashParameter")}
    evidence.update({k:child(back,k).text() for k in ("Message","HintText")})
    paths={}
    for link in screen.walk():
        if not link.find("MemberPath") or not link.find("BindingSetup"):continue
        member=child(child(link,"MemberPath"),"Path").text()
        if isinstance(member,str) and member.startswith("BehaviorSet.Behaviors.backButton."):
            paths[member.split(".")[-1]]=child(child(link,"BindingSetup"),"Path").text()
    assert evidence=={"EventChannel":"SHOP_MENU","HashParameter":"Backward",
                      "Message":"rage__fwuiInputMessageBack","HintText":"IB_BACK"}
    expected_paths={"Enabled":"shop_controller_menu.ShowBackButton","HintText":"shop_controller_menu.BackButtonText"}
    if not scoped:expected_paths['HintVisible']='shop_controller_menu.ShowBackButton'
    assert paths==expected_paths
    if scoped:
        footer=child(screen,'Children').children[-1]
        assert child(back,'HintVisible').text() is False
        assert {'shop_controller_menu.ShowBackButton','shop_controller_menu.BackButtonText','~INPUT_40~'} <= {
            n.text() for n in footer.walk() if isinstance(n.text(),str)}
    return {"resource":hex(SHOP),"path":"MV_ShopMenu/SCRN_ShopsIndex/backButton","native":evidence,
            "data_bindings":paths,"applies_to":"使用同一 SHOPS 购物面板的武器、一般商品、服饰等页面；柜台世界交互另有动作。",
            "requested_physical":"Ctrl","status":"购物面板对游戏返回消息的原有事件、启用条件与文字来源已保留；同一显示条件驱动独立 Ctrl 图标。柜台交互另行处理。" if scoped else "original"}

def map_keys(raw):
    assert b'platform_xbsx.map_scripted_movie.Main\0' in raw
    pattern=bytes.fromhex('d2241e140300002450d6')
    assert raw.count(pattern)==1
    fixed=raw.replace(pattern,pattern[:8]+bytes([81])+pattern[9:])
    branches=[(m[0][2],m[0][8]) for m in re.finditer(rb'\xd2\x24.\x14\x03\x00\x00\x24.\xd6',fixed,re.S)]
    assert branches==[(16,94),(30,81),(31,99),(32,83),(34,84),(35,91),(36,97),(37,90)]
    return fixed

def audio_page_keys(raw):
    root=parse(raw)
    container=named(root,'PAN_TrayScrollBarContainer')
    updated=bytearray(raw)
    for label,verb,number in (('LB','PREV',36),('RB','NEXT',41)):
        icon=named(container,f'ICON_{label}_Prompt')
        assert child(icon,'type').text()=='UIIcon'
        token=child(child(icon,'IconToken'),'#data')
        original=f'INPUT_HUD_QUICK_SELECT_AUDIO_SELECTION_{verb}'
        assert token.val==f'{original}|PromptId={original}\0'.encode()
        start=token.data_at
        updated[start:start+len(token.val)]=f'~INPUT_{number}~'.encode().ljust(len(token.val),b'\0')
    checked=named(parse(bytes(updated)),'PAN_TrayScrollBarContainer')
    assert [child(named(checked,f'ICON_{label}_Prompt'),'IconToken').text() for label in ('LB','RB')]==['~INPUT_36~','~INPUT_41~']
    return bytes(updated)

def wheel_slot_keys(raw,count):
    root=parse(raw)
    def containers(r):
        return [n for n in r.walk() if n.find('Name') and child(n,'Name').text()=='PAN_MultipleItemIndicatorsCombatCross']
    slots=containers(root)
    assert len(slots)==count
    updated=bytearray(raw)
    targets=(('ICON_LT_Prompt','PREV',22),('ICON_RT_Prompt','NEXT',21))
    for slot in slots:
        for label,command,glyph in targets:
            icon=named(slot,label)
            assert child(icon,'type').text()=='UIIcon'
            token=child(child(icon,'IconToken'),'#data')
            action=f'INPUT_HUD_QUICK_SELECT_{command}_ITEM'
            assert token.val==f'{action}|PromptId={action}\0'.encode()
            updated[token.data_at:token.data_at+len(token.val)]=f'~INPUT_{glyph}~'.encode().ljust(len(token.val),b'\0')
    quick_slots=[n for n in root.walk() if n.find('Name') and child(n,'Name').text()=='PAN_RightQuickUseSlot']
    assert len(quick_slots)==count//8
    secondary='INPUT_HUD_QUICK_SELECT_QUICK_USE_SECONDARY'
    for slot in quick_slots:
        icon=named(slot,'ICON_RightIcon')
        token=child(child(icon,'IconToken'),'#data')
        assert child(icon,'type').text()=='UIIcon' and token.val==f'{secondary}|PromptId={secondary}\0'.encode()
        updated[token.data_at:token.data_at+len(token.val)]=b'~INPUT_44~'.ljust(len(token.val),b'\0')
    result=bytes(updated)
    checked=parse(result)
    for slot in containers(checked):
        assert all(child(named(slot,label),'IconToken').text()==f'~INPUT_{glyph}~' for label,_,glyph in targets)
    for slot in checked.walk():
        if slot.find('Name') and child(slot,'Name').text()=='PAN_RightQuickUseSlot':
            assert child(named(slot,'ICON_RightIcon'),'IconToken').text()=='~INPUT_44~'
    return result

def atlas_keycaps(raw):
    def tags(blob,start):
        offset=start
        while offset<len(blob):
            header,=struct.unpack_from('<H',blob,offset)
            kind,size=header>>6,header&63
            offset+=2
            if size==63:
                size,=struct.unpack_from('<I',blob,offset)
                offset+=4
            payload=blob[offset:offset+size]
            offset+=size
            yield kind,payload
            if kind==0:break
    movie=list(tags(raw,8+(5+4*(raw[8]>>3)+7)//8+4))
    exports,=(payload for kind,payload in movie if kind==56)
    sprites={int.from_bytes(payload[:2],'little'):payload for kind,payload in movie if kind==39}
    shapes={}
    for match in re.finditer(rb'platform_xbsx\.input_icons\.Main_Button_(\d+)\0',exports):
        sprite=sprites[int.from_bytes(exports[match.start()-2:match.start()],'little')]
        shapes[int(match[1])]=[int.from_bytes(record[3:5],'little') for kind,record in tags(sprite,4) if kind==26]
    keys=(('phone_select',30,81),('phone_back',31,89),('pause_photo',32,83),('pause_select',43,88),('wheel_secondary',44,86),
          ('shop_back',40,95),('previous_page',36,97),('next_page',41,85))
    result={}
    for name,alias,reference in keys:
        assert len(shapes[alias])==3 and shapes[alias]==shapes[reference]
        result[name]={'symbol':alias,'independent_symbol':reference,'shape_ids':shapes[alias]}
    bounds={}
    for kind,payload in movie:
        if kind!=32:continue
        identity=int.from_bytes(payload[:2],'little')
        if identity not in (170,183,184):continue
        width=payload[2]>>3
        bits=''.join(f'{c:08b}' for c in payload[2:20])
        values=[int(bits[5+i*width:5+(i+1)*width],2) for i in range(4)]
        bounds[identity]=[v-(1<<width) if v&(1<<(width-1)) else v for v in values]
    assert shapes[21]==[170,171,172,173,183] and shapes[22]==[170,171,172,173,184]
    assert bounds[183][3]<bounds[170][2] and bounds[184][2]>bounds[170][3]
    for key,number in (('wheel_up',21),('wheel_down',22)):
        result[key]={'symbol':number,'shape_ids':shapes[number],'arrow_bounds':bounds[shapes[number][-1]]}
    return result

def widget(name,*children,attrs=0):
    return Node(name,0,0,children=list(children),attributes=attrs)

def field(name,text):
    return widget(name,Node('#data',0,253,val=text.encode()+b'\0'))

def typed(name,kind,*children):
    return widget(name,Node('type',0,6,val=kind),*children,attrs=1)

def encode_tree(root):
    names={}
    output=bytearray(b'RBF0\xfb\xff\x01\x00')
    def write(n):
        if n.kind==253:
            output.extend(struct.pack('<HI',0xfffd,len(n.val))+n.val)
            return
        fresh=n.name not in names
        index=names.setdefault(n.name,len(names))
        output.extend(struct.pack('<H',index|n.kind<<12))
        if fresh:
            label=n.name.encode('ascii')
            output.extend(struct.pack('<H',len(label))+label)
        if n.kind==0:
            output.extend(struct.pack('<IH',0,n.attributes))
            for child_node in n.children:write(child_node)
            output.extend(b'\xff\xff')
        elif n.kind==1:output.extend(struct.pack('<Q',n.val))
        elif n.kind==4:output.extend(struct.pack('<d',n.val))
        elif n.kind==5:output.extend(struct.pack('<3f',*n.val))
        elif n.kind==6:
            val=n.val.encode('utf-8')
            output.extend(struct.pack('<H',len(val))+val)
        elif n.kind not in (2,3):raise ValueError(n.kind)
    write(root)
    return bytes(output)

def binding(member,provider):
    return widget('Item',
        widget('MemberPath',field('PathType','PATH_LOCAL'),field('Path',member)),
        widget('BindingSetup',field('PathType','PATH_ABSOLUTE'),field('Path',provider)))

def footer(label,glyph,back=False):
    text=typed('Item','UIText',field('Style','BUTTON_PROMPT_TEXT_NEUTRAL_ENABLED'),field('Text',label),field('VAlign','CENTER'))
    if back:
        text.children.insert(1,widget('BindingSet',widget('LinkRequests',binding('Text','shop_controller_menu.BackButtonText'))))
    icon=typed('Item','UIIcon',field('Style','PROMPT_ACTION_ICON'),field('IconToken',f'~INPUT_{glyph}~'),Node('ForceHorizontalGutterSpace',0,2,True))
    layout=widget('LayoutParams',Node('rightMargin',0,4,val=32.0),Node('bottomMargin',0,4,val=74.0),
                  field('horizontalAlignment','HALIGN_RIGHT'),field('verticalAlignment','VALIGN_BOTTOM'))
    row=typed('Item','rage__fwuiStackPanel',layout,
              typed('SpecializedLayoutParams','rage__StackPanelParams',field('orientation','PANEL_ORIENT_HORIZONTAL')),widget('Children',text,icon))
    if back:
        row.children.insert(1,widget('BindingSet',widget('LinkRequests',binding('Visible','shop_controller_menu.ShowBackButton'))))
        row.children.insert(2,Node('Visible',0,3,False))
    return row

def local_legend(raw,shop,compact=0,pad_index=-1,full=False):
    root=parse(raw)
    if encode_tree(root)!=raw:raise ValueError('Noncanonical original tree')
    panel=named(root,'SCRN_ShopsIndex' if shop else 'PAN_Menu_Open')
    def invariant(r):
        important={'Name','Message','Link','SubscreenLink','EventChannel','HashParameter','CodeEvent','Screen'}
        return [(n.name,n.text()) for n in r.walk() if n.name in important and isinstance(n.text(),str)]
    original_routes=invariant(root)
    if shop:
        button=named(panel,'backButton')
        assert child(button,'HintVisible').text() is False
        links=child(child(panel,'BindingSet'),'LinkRequests')
        old,=(link for link in links.children if child(child(link,'MemberPath'),'Path').text()=='BehaviorSet.Behaviors.backButton.HintVisible')
        assert child(child(old,'BindingSetup'),'Path').text()=='shop_controller_menu.ShowBackButton'
        links.children.remove(old)
    else:
        options=named(panel,'PREFAB_Options_Root_Index')
        buttons=[n for n in options.walk() if n.find('Message') and child(n,'Message').text()=='rage__fwuiInputMessageAccept']
        assert len(buttons)==6
        for button in buttons:
            assert child(button,'HintText').text()=='IB_SELECT' and not button.find('HintVisible')
            button.children.append(Node('HintVisible',0,3,False))
    row=footer('IB_BACK' if shop else 'IB_SELECT',40 if shop else 43,shop)
    child(panel,'Children').children.append(row)
    # RPF stores the original uncompressed size. Omitted auto-size resolves to
    # the native default. The pause resource needs savings across its entire screen.
    excess=len(encode_tree(root))-len(raw)+compact
    budget_root=root if full else panel
    for layout in budget_root.walk():
        if excess<=0:break
        if layout.name!='LayoutParams':continue
        for entry in list(layout.children):
            if entry.name in ('widthContentMode','heightContentMode') and entry.text()=='CONTENT_MODE_AUTO':
                layout.children.remove(entry)
                excess-=entry.end-entry.at
                if excess<=0:break
    data=encode_tree(root)
    if len(data)>len(raw):raise ValueError('Insufficient reserved space for scoped footer')
    # Add reserved space only past an existing string terminator.
    if pad_index<0:
        pad=child(child(row,'LayoutParams'),'verticalAlignment').children[0]
    else:
        strings=[n for n in budget_root.walk() if n.kind==253 and n.val.endswith(b'\0')]
        pad=strings[(len(strings)-1)*pad_index//100]
    pad.val+=bytes(len(raw)-len(data))
    result=encode_tree(root)
    checked=parse(result)
    assert len(result)==len(raw) and invariant(checked)==original_routes
    new_row=child(named(checked,'SCRN_ShopsIndex' if shop else 'PAN_Menu_Open'),'Children').children[-1]
    assert any(n.name=='IconToken' and n.text()==f'~INPUT_{40 if shop else 43}~' for n in new_row.walk())
    return result

def screen_commands(root, names):
    result={}
    for name in names:
        widget=named(child(child(root,'BehaviorSet'),'Behaviors'),name)
        entry={k:child(widget,k).text() for k in ('Message','HintText','HintVisible','Enabled') if widget.find(k)}
        for field in ('EventChannel','HashParameter','Link'):
            nodes=[c for c in widget.walk() if c.name==field]
            if nodes:entry[field]=nodes[0].text()
        bindings=[]
        for request in root.find('BindingSet'):
            for link in request.walk():
                if not link.find('MemberPath') or not link.find('BindingSetup'):continue
                member=child(child(link,'MemberPath'),'Path').text()
                if member.startswith('BehaviorSet.Behaviors.'+name+'.'):
                    bindings.append({member.rsplit('.',1)[1]:child(child(link,'BindingSetup'),'Path').text()})
        if bindings:entry['bindings']=bindings
        result[name]=entry
    return result

def frontend_routes(mm):
    phone=screen_commands(parse(resource(mm,0x11f54000)),('select','back','suggestions'))
    app=screen_commands(parse(resource(mm,0x11f1f000)),('accept','back'))
    assert [phone[k]['HashParameter'] for k in ('select','back','suggestions')]==['LaunchFocusedApp','TEMP_EXIT_SCREEN','LaunchSuggestionsView']
    assert all(phone[k]['EventChannel']=='CELLPHONE' for k in phone)
    assert [app[k]['HashParameter'] for k in ('accept','back')]==['ACCEPT','EXIT']
    assert phone['select']['Message']==app['accept']['Message']=='rage__fwuiInputMessageAccept'
    assert phone['back']['Message']==app['back']['Message']=='rage__fwuiInputMessageBack'
    pause=named(parse(resource(mm,0x11f00000)),'PAN_Menu_Open')
    options=[n for n in named(pause,'PREFAB_Options_Root_Index').walk() if n.find('Message') and child(n,'Message').text()=='rage__fwuiInputMessageAccept']
    assert len(options)==6
    pause_rows=screen_commands(pause,('photoMode','selectable'))
    assert pause_rows['photoMode']['Link']=='to_photo_mode' and pause_rows['selectable']['HashParameter']=='EXIT_TO_GAME'
    map_screen=named(parse(resource(mm,0x11edc000)),'SCRN_Map')
    map_rows=screen_commands(named(map_screen,'PauseMap'),('waypointPrompt','playerMarkerPrompt','togglePerspectivePrompt'))
    assert map_rows['playerMarkerPrompt']['HashParameter']=='MARKER_MENU'
    assert all(child(b,'HintVisible').text() is False for b in options)
    assert child(child(child(pause,'Children').children[-1],'Children').children[-1],'IconToken').text()=='~INPUT_43~'
    return {'map':{'resource':'0x11edc000','screen':'SCRN_Map','prompts':map_rows},
            'phone_home':{'resource':'0x11f54000','screen':'SCRN_HomeScreen','prompts':phone},
            'phone_contacts':{'resource':'0x11f1f000','screen':'SCRN_App_Contacts_All','prompts':app},
            'pause_home':{'resource':'0x11f00000','screen':'SCRN_PauseMenu/PAN_Menu_Open','prompts':pause_rows,'accept_rows':len(options),'keycap':'~INPUT_43~ (Enter)'},
            'scope':'原生屏幕、动作消息、启用条件与回调的结构回读。实际物理输入依赖运行器当前界面的键盘设备，实机另验。'}

def archive_ui_pages(mm):
    # Only aligned zlib streams are candidates. Advance over whole resources.
    pos=(struct.unpack_from("<I",mm,4)[0]+15)&~15
    signature=re.compile(rb"\x78[\x01\x5e\x9c\xda]")
    while (m:=signature.search(mm,pos)):
        start=m.start()
        if start%16:
            pos=start+1
            continue
        try: parts=chunks(mm,start)
        except (ValueError,zlib.error):
            pos=start+16
            continue
        end,n,_=parts[-1]
        pos=(end+n+15)&~15
        if parts[0][2].startswith(b"RBF0"):
            yield start,b"".join(r for _,_,r in parts)

def inventory(mm):
    result=[]
    for offset,raw in archive_ui_pages(mm):
        if not any(s in raw for s in [b"IconToken",b"uiScreenHotkeyBehavior",b"~INPUT_"]):continue
        try: r=parse(raw)
        except (ValueError,IndexError,KeyError,struct.error):continue
        data={"fixed":set(),"named_action":set(),"bound_icon_paths":set(),"hotkey_messages":set()}
        for n in r.walk():
            if n.kind==253:
                for token in re.findall(rb"~(INPUT_[A-Za-z_0-9]+)(?:\|[^~\0]{1,100})?~",n.val):
                    token=token.decode()
                    data["fixed" if token[6:].isdigit() else "named_action"].add(token)
            if n.name=='IconToken' and isinstance(n.text(),str):
                for token in re.findall(r'\bINPUT_[A-Z0-9_]+\b',n.text()):
                    data['fixed' if token[6:].isdigit() else 'named_action'].add(token)
            if n.find("MemberPath") and n.find("BindingSetup"):
                local=n.find("MemberPath")[0].find("Path")
                src=n.find("BindingSetup")[0].find("Path")
                if local and src and isinstance(local[0].text(),str) and local[0].text().endswith("IconToken"):
                    data["bound_icon_paths"].add(str(src[0].text()))
            if n.find("type") and n.find("Message") and n.find("type")[0].text()=="uiScreenHotkeyBehavior":
                data["hotkey_messages"].add(n.find("Message")[0].text())
        if any(data.values()):
            result.append({"offset":hex(offset),"screen":r.find("Name")[0].text() if r.find("Name") else r.name,
                **{k:sorted(v) for k,v in data.items() if v}})
    return result

def check_unchanged(src,dst,edits):
    if len(src)!=len(dst):raise ValueError("Archive size differs from source")
    end=0
    for start,size in sorted(edits)+[(len(src),0)]:
        for i in range(end,start,1<<20):assert src[i:min(start,i+(1<<20))]==dst[i:min(start,i+(1<<20))]
        end=start+size

def read_page_bindings(mm):
    table=ActionTable(resource(mm,OFFSET))
    logical,physical=table.dictionary(6),table.dictionary(2)
    names={joaat(name):name for name in EXPECTED_PHYSICAL}
    result=[]
    for at,layouts in table.selected_actions().items():
        action=names.get(u32(table.blocks[21],at))
        if action:
            chain=table.chain(u32(table.blocks[21],at+8),logical,physical)
            result.append({"action":action,"physical_codes":[hex(code) for code,_ in chain],"layouts":sorted(layouts)})
    return result

EXPECTED_PHYSICAL={"INPUT_FRONTEND_LB":"0x51","INPUT_FRONTEND_RB":"0x45","INPUT_GAME_MENU_TAB_LEFT":"0x51","INPUT_GAME_MENU_TAB_RIGHT":"0x45",
                   "INPUT_HUD_QUICK_SELECT_AUDIO_SELECTION_PREV":"0x51","INPUT_HUD_QUICK_SELECT_AUDIO_SELECTION_NEXT":"0x45",
                   "INPUT_HUD_QUICK_SELECT_NEXT_ITEM":"0x1008","INPUT_HUD_QUICK_SELECT_PREV_ITEM":"0x1009",
                   "INPUT_HUD_QUICK_SELECT_QUICK_USE_SECONDARY":"0x43","INPUT_HUD_QUICK_SELECT_QUICK_USE_RDOWN":"0x20",
                   "INPUT_HUD_QUICK_SELECT_QUICK_USE_RRIGHT":"0x47"}

def build(source,dest,reportfile,reference=BASE):
    if source.resolve()==dest.resolve() or dest.resolve()==reference.resolve(): raise ValueError("Use a separate output path")
    if sha_file(reference)!=BASE_SHA: raise ValueError("Installed vehicle-menu baseline differs")
    dest.parent.mkdir(exist_ok=True,parents=True)
    reportfile.parent.mkdir(exist_ok=True,parents=True)
    with source.open("rb") as sf, mmap.mmap(sf.fileno(),0,access=mmap.ACCESS_READ) as src:
        # A composed input archive may differ from the installed baseline only in the two action frames.
        if source.resolve()!=reference.resolve():
            with reference.open("rb") as f,mmap.mmap(f.fileno(),0,access=mmap.ACCESS_READ) as base:
                check_unchanged(base,src,[(addr,size) for addr,size,_ in spans(reference)])
        for offset,digest in DIGESTS.items():
            if sha(resource(src,offset))!=digest: raise ValueError(f"Unexpected UI baseline at {offset:x}")
        settings_data,settings_rows=settings(resource(src,SETTINGS))
        expected={SETTINGS:settings_data, MAP_HINTS:map_keys(resource(src,MAP_HINTS)),
                  PAUSE:local_legend(resource(src,PAUSE),False,8700,54,True),
                  SHOP:local_legend(resource(src,SHOP),True,2100,70),
                  AUDIO_PREFAB:audio_page_keys(resource(src,AUDIO_PREFAB)),
                  QUICK_SELECT:audio_page_keys(resource(src,QUICK_SELECT))}
        for offset,count in WHEEL_SLOTS.items():
            expected[offset]=wheel_slot_keys(expected[offset] if offset in expected else resource(src,offset),count)
        purchase_scope(resource(src,SHOP))
        changes=[]
        for resource_offset,data in expected.items():
            pos=0
            frames=chunks(src,resource_offset)
            for addr,size,body in frames:
                part=data[pos:pos+len(body)];pos+=len(body)
                if part!=body:
                    # DirectStorage uses the indexed size, excluding alignment bytes.
                    updated=compress(part,size)
                    assert zlib.decompress(updated)==part and len(updated)==size
                    changes.append((addr,updated))
        fd,name=tempfile.mkstemp(prefix=dest.name+".",suffix=".partial",dir=dest.parent)
        os.close(fd)
        tmp=Path(name)
        try:
            shutil.copyfile(source,tmp)
            with tmp.open("r+b") as df,mmap.mmap(df.fileno(),0) as dst:
                for addr,blob in changes:dst[addr:addr+len(blob)]=blob
                assert all(resource(dst,offset)==raw for offset,raw in expected.items())
                shop=purchase_scope(resource(dst,SHOP),scoped=True)
                check_unchanged(src,dst,[(a,len(b)) for a,b in changes])
                page_bindings=read_page_bindings(dst)
                if source.resolve()!=reference.resolve():
                    assert {row["action"] for row in page_bindings}==EXPECTED_PHYSICAL.keys()
                    assert all(row["physical_codes"]==[EXPECTED_PHYSICAL[row["action"]]] for row in page_bindings)
                map_code=resource(dst,MAP_HINTS)
                assert map_code.count(bytes.fromhex("d2241014030000245ed6"))==1
                observed=inventory(dst)
                routes=frontend_routes(dst)
                shapes=atlas_keycaps(resource(dst,ATLAS))
            summary={"baseline":str(reference),"baseline_sha256":BASE_SHA,"source":str(source),
                "source_sha256":sha_file(source),"output":str(dest),"output_sha256":sha_file(tmp),
                "settings":{"resource":hex(SETTINGS),"actions":settings_rows,
                           "event":"rage__fwuiInputMessageItemNavigatePage","bindings":page_bindings,"verified":"结构、物理动作与资源回读，实机另验"},
                "map_keycaps":{"resource":hex(MAP_HINTS),"recenter":"Shift (94)","waypoint":"Space (81)","previous_waypoint":"F (80)","marker":"X (83)","sha256":sha(map_code)},
                "vehicle_audio":{"prefab":hex(AUDIO_PREFAB),"movie":hex(QUICK_SELECT),"scope":"SUB_Audio/PAN_TrayScrollBarContainer",
                    "previous":{"action":"INPUT_HUD_QUICK_SELECT_AUDIO_SELECTION_PREV","key":"Q","symbol":36},
                    "next":{"action":"INPUT_HUD_QUICK_SELECT_AUDIO_SELECTION_NEXT","key":"E","symbol":41},
                    "vehicle_tab_property":"WeaponWheelRoot._isCurrentTabVehicle"},
                "frontend_event_routes":routes,
                "wheel_slot_keycaps":{"previous":"滚轮下（22）","next":"滚轮上（21）",
                    "verified_native_ui_pairs":{hex(k):v for k,v in WHEEL_SLOTS.items()},
                    "secondary":"PAN_RightQuickUseSlot/ICON_RightIcon，C（44）；4 处原生模板与实例。",
                    "quick_use":"G 和空格的物理码已读回；物品页丢弃和使用的实际显示未验证。音源页 RRIGHT、RDOWN 提示另有用途。"},
                "atlas_shape_readback":shapes,
                "purchase":shop,"archive_coverage":{"rbf_resources_with_hints":len(observed),
                    "readback":"完整扫描此 RPF 中可解压且可解析的 RBF，按具名动作、固定图标、动态路径和热键消息分类。脚本实时提示、语言包和外部 RPF 不在这项计数内。",
                    "resources":observed}}
            os.replace(tmp,dest)
            reportfile.write_text(json.dumps(summary,ensure_ascii=False,indent=2),encoding="utf-8")
        finally: tmp.unlink(missing_ok=True)
    print(summary["output_sha256"],len(observed),"resources")

if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source",type=Path,default=BASE)
    parser.add_argument("--output",type=Path,required=True)
    parser.add_argument("--report",type=Path,default=HERE/"原生界面回读.json")
    options=parser.parse_args()
    build(options.source,options.output,options.report)
