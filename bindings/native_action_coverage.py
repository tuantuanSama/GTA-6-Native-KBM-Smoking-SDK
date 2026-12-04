"""Join requested state/gesture rows to checked physical-source chains in a built RPF."""
import argparse
import hashlib
import json
from collections import Counter, defaultdict
from pathlib import Path

from native_action_archive import ActionTable, COMMANDS, PHYSICAL_NAMES, joaat, spans, u32


# ref = matching native source; partial = incomplete route, aliases or a gesture; shared = a
# generic action would need an exclusive context; unknown = no defensible native binding.
# The second/third columns identify candidate actions, even when the package still uses a pad.
ROWS = """
foot.move|ref|MOVE_UP_ONLY MOVE_DOWN_ONLY MOVE_LEFT_ONLY MOVE_RIGHT_ONLY MOVE_LR MOVE_UD|OnFoot 子组订阅的四个方向与两根有符号键盘轴均已回读。
foot.look|partial|LOOK_LR LOOK_UD|两个相对鼠标轴已回读，游戏取增量、灵敏度及方向待验证。
foot.sprint|ref|SPRINT
foot.jump|ref|JUMP
foot.crouch|ref|DUCK
foot.rest|shared|DUCK|休息与蹲下同用 Ctrl；休息长按拥有者未定位。
foot.cover|ref|COVER
foot.look_back|ref|LOOK_BEHIND
foot.holster|partial|TOGGLE_HOLSTER OPEN_WHEEL_MENU|两项均用 Tab；需核对长按开轮盘时会不会也触发掏枪或收枪。
foot.wheel|partial|OPEN_WHEEL_MENU TOGGLE_HOLSTER|轮盘与掏枪共用 Tab；两种动作仍保留各自原生手势，长短分流待证。
foot.interact|ref|ENTER CONTEXT PICKUP|上车、通用互动、拾取分别使用游戏现有动作，原生输入均接 F。
foot.phone|partial|PHONE|手机已接 ↑；与长按扫描的分流待证。
foot.scan|shared|PHONE|普通手机与扫描共用 ↑，没有独立的长按扫描记录。
foot.hud|partial|REVEAL_HUD|显示 HUD 已接 ↓；长按快捷导航的分流待证。
foot.navigate|shared|REVEAL_HUD|快捷导航与显示 HUD 同键，尚未确认长按路由。
foot.partner|partial|SHOW_SWITCH_CHARACTER|角色切换／同伴选择符号已接 Z，当前模式是否打开伴侣菜单待验。
foot.pause|ref|FRONTEND_PAUSE
foot.map|ref|MAP
firearm.fire|ref|ATTACK|普通攻击两条动作源均为左键；未瞄准能否开火需观察游戏，换弹单独接 R。
firearm.aim|ref|AIM
firearm.reload|ref|RELOAD
firearm.melee|shared|MELEE_FIRE AIM ATTACK|没有确认能识别 Shift 加两枚鼠标键的原生组合。
melee.strike|ref|MELEE_ATTACK
melee.lock|shared|AIM|瞄准共享右键；未分辨近战锁定程序使用的动作。
melee.dodge|shared|MELEE_BLOCK|格挡操作已接空格，闪避时机和动作尚未确认。
melee.grapple|ref|MELEE_GRAPPLE
melee.escape|shared|MELEE_ATTACK ATTACK|主动擒抱与受擒抱不同。缺少当前挣脱提示实际订阅左键的证明。
door.smash|shared|ATTACK MELEE_ATTACK|未发现独立砸窗动作；不能把普通攻击一起改成 C，且未证明车窗旁屏蔽了左键。
door.police|unknown||拖人下车和拒捕的动作及目标物理键尚待确认。
item.smoke|shared|CONTEXT CONTEXT_LT CONTEXT_RT|缺少吸烟提示与动作的专属路由。
item.discard|partial|DROP|原生徒步丢弃动作绑定 X。烟的提示是否调用这一动作仍待验证。
item.place|partial|CONTEXT_A|情境 A 动作绑定 E；放置点可用性需要游戏确认。
item.throw|shared|ATTACK CONTEXT_RT|普通攻击已有左键；缺少投掷提示可用时独占该键的路径。
item.target_throw|shared|ATTACK CONTEXT_RT|缺少目标投掷与普通投掷的状态分辨及左键消费证据。
stranger.aim|shared|AIM CONTEXT_RT|显示瞄准武器时的左键与普通开枪共享，尚未确认专属动作。
stranger.taunt|shared|INTERACT_LOCKON_NEG INTERACT_NEG CONTEXT_X|负向互动有多个通用候选，具体挑衅提示与 X 的关系未确认。
stranger.talk|shared|INTERACT_LOCKON CONTEXT|未确认右键加 F 的锁定谈话组合。
shop.deli|partial|CONTEXT_A|情境 A 动作绑定 E；熟食柜台使用的具体分支待验证。
shop.goods|partial|CONTEXT_Y SHOP_BUY|情境 Y 和购买分别绑定 F，柜台和已打开的购物界面仍由游戏状态决定。
shop.back|partial|GAME_MENU_CANCEL FRONTEND_CANCEL|共用购物界面的返回动作接 Ctrl。柜台在世界内显示的返回仍待核实。
shop.gun_catalog|partial|SHOP_BUY|F 接原生柜台买货动作。安德鲁的任务回调待运行验证。
shop.greet|shared|CONTEXT_A INTERACT_LOCKON|问好提示尚无专属空格动作。
shop.gun_back|ref|GAME_MENU_CANCEL FRONTEND_CANCEL|购买页返回动作和独立 Ctrl 提示均已回读。
wheel.select|partial|HUD_QUICK_SELECT_RIGHT_AXIS_X HUD_QUICK_SELECT_RIGHT_AXIS_Y RADIAL_MENU_NAV_LR RADIAL_MENU_NAV_UD|装备轮盘专用的两条连续轴已绑定到鼠标累计方向；另一套通用放射菜单方向也被普通菜单使用，保留原来源。当前轮盘消费哪组及各槽高亮待实机确认。
wheel.page|ref|HUD_QUICK_SELECT_NEXT_WHEEL
wheel.next|ref|HUD_QUICK_SELECT_NEXT_ITEM
wheel.prev|ref|HUD_QUICK_SELECT_PREV_ITEM
wheel.use|partial|HUD_QUICK_SELECT_QUICK_USE_RDOWN|快捷使用动作已接空格，但各槽的使用、装备、穿戴语义待核实。
wheel.quick1|ref|HUD_QUICK_SELECT_QUICK_USE_PRIMARY
wheel.quick2|ref|HUD_QUICK_SELECT_QUICK_USE_SECONDARY
wheel.drop|partial|HUD_QUICK_SELECT_QUICK_USE_RRIGHT|已接轮盘中原方向动作 G，尚未确认当前所选物品允许丢弃。
wheel.stats|ref|HUD_QUICK_SELECT_TOGGLE_STATS_ALT
wheel.close|partial|OPEN_WHEEL_MENU|打开动作已接 Tab；松开关闭以及由菜单接管时的消费顺序仍待证。
phone.nav|partial|GAME_MENU_LEFT GAME_MENU_RIGHT GAME_MENU_UP GAME_MENU_DOWN GAME_MENU_LEFT_AXIS_X GAME_MENU_LEFT_AXIS_Y|菜单箭头及 WASD 双轴均已接；手机首页和应用各自的焦点路由待验证。
phone.confirm|partial|GAME_MENU_ACCEPT|原生手机入口子组订阅该动作；识别到手机时读空格，应用内逐页消费未验证。
phone.back|partial|GAME_MENU_CANCEL|手机入口共用的返回动作已接 Ctrl，应用内逐页消费待验。
phone.reminder|unknown||手机提醒事项的 X 动作尚未确认。
scan.walk|partial|MOVE_LEFT_ONLY MOVE_RIGHT_ONLY MOVE_UP_ONLY MOVE_DOWN_ONLY MOVE_LR MOVE_UD|慢走方向键已接，扫描覆盖层保留移动能力尚未证明。
scan.look|partial|LOOK_LR LOOK_UD|普通视角已接相对鼠标，扫描相机的轴与优先级待验证。
scan.scan|unknown||未定位独立扫描操作及其目标条件。
scan.exit|partial|GAME_MENU_CANCEL FRONTEND_CANCEL|共用菜单返回已接 Ctrl，扫描覆盖层是否消费此动作待验。
map.pan|ref|FRONTEND_MAP_MOVE_LR FRONTEND_MAP_MOVE_UD|地图的独立双轴绑定 WASD。
map.nav|ref|MAP_MENU_LEFT MAP_MENU_RIGHT GAME_MENU_UP GAME_MENU_DOWN|Map 明确订阅四个方向动作，来源均已读取。
map.zoom|unknown||地图左右鼠标键的缩放输入未确认。
map.center|ref|MAP_MENU_LS|Map 中该动作原为左摇杆按下，与使用记录及 Shift 提示相符，现已改为左 Shift。
map.view|ref|MAP_MENU_RS|Map 中该动作原为右摇杆按下，与鼠标中键操作记录相符，现已直接接中键。
map.marker|partial|MAP_MENU_OPTION|地图专用选项动作绑定 X；标记脚本使用此动作待实机验证。
map.destination|partial|MAP_MENU_ACCEPT|MAP_MENU_ACCEPT 已接空格；可设目的地时消费该事件仍待证明。
map.back|ref|MAP_MENU_CANCEL|地图专属取消动作及地图返回键帽已经统一为 Ctrl。
pause.nav|ref|FRONTEND_LEFT FRONTEND_RIGHT FRONTEND_UP FRONTEND_DOWN GAME_MENU_LEFT GAME_MENU_RIGHT GAME_MENU_UP GAME_MENU_DOWN
pause.select|ref|GAME_MENU_ACCEPT FRONTEND_ACCEPT|两组原生确认来源接共同的菜单键位选择，在暂停层用回车。
pause.photo|partial|FRONTEND_X GAME_MENU_EXTRA_OPTION|两组菜单选项动作绑定 X；摄影工坊具体入口待确认。
pause.back|ref|GAME_MENU_CANCEL FRONTEND_CANCEL|两个原生菜单返回动作均接 Ctrl。Esc 暂停入口独立保留。
settings.prev|ref|FRONTEND_LB GAME_MENU_TAB_LEFT
settings.next|ref|FRONTEND_RB GAME_MENU_TAB_RIGHT
settings.select|ref|GAME_MENU_ACCEPT FRONTEND_ACCEPT|两组原生确认在设置层均使用回车。
settings.back|ref|GAME_MENU_CANCEL FRONTEND_CANCEL|两个原生菜单返回动作均接 Ctrl。
lock.left|ref|LOCKPICK_LEFT_LR LOCKPICK_LEFT_UD|开锁专属上下文中左锁芯的水平和垂直轴分别接 D/A 和 S/W。
lock.right|ref|LOCKPICK_RIGHT_LR LOCKPICK_RIGHT_UD|开锁专属上下文中右锁芯的水平和垂直轴分别接鼠标横纵位移。
drive.accelerate|ref|VEH_ACCELERATE VEH_CAR_ACCELERATE
drive.brake|ref|VEH_BRAKE VEH_CAR_BRAKE
drive.steer|ref|VEH_MOVE_LEFT_ONLY VEH_MOVE_RIGHT_ONLY VEH_MOVE_LR|InVehicle 子组中的 A/D 独立动作及 D 减 A 的转向轴已回读。
drive.handbrake|ref|VEH_HANDBRAKE
drive.headlights|ref|VEH_HEADLIGHT
drive.horn|ref|VEH_HORN
drive.boost|partial|VEH_QUICK_ABILITY_TAP VEH_QUICK_ABILITY_HOLD|两种载具快捷能力已接 Shift；是否是特定车型的氮气待验。
drive.wheel|partial|OPEN_WHEEL_MENU VEH_TOGGLE_HOLSTER|通用轮盘已接 Tab，驾驶位是否选择该组及长按排除收枪待证。
drive.holster|partial|VEH_TOGGLE_HOLSTER OPEN_WHEEL_MENU|车辆收枪已接 Tab，长按轮盘和短按收枪分流待验证。
drive.door|shared|VEHICLE_MELEE|驾驶原键与载具近战共用，车门开放条件尚未独立接 Q。
drive.partner|partial|SHOW_SWITCH_CHARACTER|InVehicle 的首层列表显式订阅此动作，已接 Z；当前同伴模式是否打开指定页面待验。
drive.menu|partial|VEH_OPEN_VEHICLE_MENU|波浪号点按开合，松手维持电台输入。车辆状态和输入边沿已离线验证，实机页面停留待验。
drive.turn_left|ref|VEH_INDICATOR_LEFT
drive.turn_right|ref|VEH_INDICATOR_RIGHT
drive.exit|ref|VEH_EXIT
drive.fire|ref|VEH_ATTACK VEH_CAR_ATTACK
vehicle_menu.prev|partial|HUD_QUICK_SELECT_AUDIO_SELECTION_PREV GAME_MENU_TAB_LEFT|音源切换及通用页签接 Q，载具菜单每一项的事件尚未确认。
vehicle_menu.next|partial|HUD_QUICK_SELECT_AUDIO_SELECTION_NEXT GAME_MENU_TAB_RIGHT|音源切换及通用页签接 E，载具菜单每一项的事件尚未确认。
vehicle_menu.open|shared|FRONTEND_ACCEPT GAME_MENU_ACCEPT|需专属载具菜单接空格，同时让设置确认用回车。
bike.pedal|ref|VEH_PUSHBIKE_PEDAL VEH_PUSHBIKE_PEDAL_ALT
bike.brake|ref|VEH_PUSHBIKE_REAR_BRAKE
bike.front_brake|ref|VEH_PUSHBIKE_FRONT_BRAKE
bike.steer|partial|VEH_MOVE_LEFT_ONLY VEH_MOVE_RIGHT_ONLY VEH_MOVE_LR|有 A/D 独立动作与有符号转向轴，自行车子状态和通用载具转向的选择次序待验。
bike.sprint|ref|VEH_PUSHBIKE_SPRINT VEH_PUSHBIKE_SPRINT_ALT
bike.jump|ref|VEH_PUSHBIKE_JUMP
bike.bell|ref|VEH_PUSHBIKE_BELL
bike.melee|partial|VEHICLE_MELEE|载具近战动作绑定 C，启用范围沿用游戏的载具近战子状态。
bike.gun|partial|VEH_ATTACK VEH_CAR_ATTACK|载具射击已接左键，自行车射击程序使用哪一入口待证。
bike.partner|partial|SHOW_SWITCH_CHARACTER|角色切换已接 Z，自行车伴侣菜单使用它待证。
bike.wheel|partial|OPEN_WHEEL_MENU VEH_TOGGLE_HOLSTER|尚需确认自行车状态和长按选择正确的动作。
bike.holster|partial|VEH_TOGGLE_HOLSTER TOGGLE_HOLSTER|两类收枪都接 Tab，需确认自行车短按与轮盘长按互斥。
plane.throttle|ref|VEH_FLY_THROTTLE_UP VEH_FLY_THROTTLE_DOWN VEH_PLANE_THROTTLE_UP VEH_PLANE_THROTTLE_DOWN
plane.roll|ref|VEH_FLY_ROLL_LEFT_ONLY VEH_FLY_ROLL_RIGHT_ONLY VEH_PLANE_ROLL_LEFT_ONLY VEH_PLANE_ROLL_RIGHT_ONLY VEH_PLANE_ROLL_LR VEH_FLY_ROLL_LR|飞机与通用飞行的独立方向、连续滚转均接 A/D。
plane.pitch|ref|VEH_FLY_PITCH_UP_ONLY VEH_FLY_PITCH_DOWN_ONLY VEH_PLANE_PITCH_UP_ONLY VEH_PLANE_PITCH_DOWN_ONLY VEH_FLY_PITCH_UD VEH_PLANE_PITCH_UD|机头拉起用空格、压低用 Ctrl。两类飞行动作的四个独立方向与两根连续轴均已接入，当前键盘方向固定。
plane.left_yaw|ref|VEH_FLY_YAW_LEFT
plane.right_yaw|ref|VEH_FLY_YAW_RIGHT
plane.gear|unknown||尚未确认飞机收放起落架专属动作。
plane.fire|ref|VEH_PLANE_ATTACK VEH_FLY_ATTACK
swim.move|ref|MOVE_LEFT_ONLY MOVE_RIGHT_ONLY MOVE_UP_ONLY MOVE_DOWN_ONLY MOVE_LR MOVE_UD|Swimming 子组直接引用四个方向和两根连续移动轴。
swim.fast|ref|SPRINT|Swimming 对原动作的子状态引用已读到；Shift 直接接冲刺。
swim.up|ref|DIVE_ASCEND|Swimming 引用潜水子组；该组的 Actions 列表明列上浮动作，已接空格。
swim.down|ref|DIVE|Swimming 的潜水子组明确列出下潜动作，已接左 Ctrl；其他三处位于 DisallowedActions。
parachute.steer|ref|PARACHUTE_TURN_LEFT_ONLY PARACHUTE_TURN_RIGHT_ONLY PARACHUTE_PITCH_UP_ONLY PARACHUTE_PITCH_DOWN_ONLY PARACHUTE_TURN_LR PARACHUTE_PITCH_UD|Parachute 明确订阅四个独立方向和两根连续轴，均已接 WASD。
parachute.left|ref|PARACHUTE_BRAKE_LEFT
parachute.right|ref|PARACHUTE_BRAKE_RIGHT
parachute.shoot|ref|PARACHUTE_ATTACK
"""


def lookup_rows():
    result = {}
    for line in ROWS.strip().splitlines():
        item, grade, actions, *note = line.split('|')
        if item in result:
            raise ValueError(f'Duplicate coverage entry {item}')
        result[item] = grade, ['INPUT_' + name for name in actions.split()], ''.join(note)
    return result


def source_codes(chain):
    return [dict(code=hex(code), transform=hex(transform), name=PHYSICAL_NAMES.get(code)) for code, transform in chain]


def read_table(path):
    raw = b''.join(frame for _, _, frame in spans(path))
    return ActionTable(raw), hashlib.sha256(raw).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ('inventory', 'source', 'candidate', 'output'):
        parser.add_argument(arg, type=Path)
    args = parser.parse_args()
    inventory = json.loads(args.inventory.read_text(encoding='utf-8'))['bindings']
    choices = lookup_rows()
    if len(inventory) != len(choices) or {i['id'] for i in inventory} != choices.keys():
        raise ValueError('The action inventory and coverage rows differ')
    names = {'INPUT_' + name for name in COMMANDS}
    for _, actions, _ in choices.values():
        names.update(actions)
    symbols = {joaat(name): name for name in names}
    source, before_digest = read_table(args.source)
    candidate, after_digest = read_table(args.candidate)
    selected = candidate.selected_actions()
    if source.selected_actions() != selected or len(selected)*12 != len(source.blocks[21]):
        raise ValueError('Native layouts or group membership changed')
    tables = [(table, table.dictionary(6), table.dictionary(2)) for table in (source, candidate)]
    actions = defaultdict(list)
    physical = defaultdict(set)
    for off, layouts in sorted(selected.items()):
        action, mode = (u32(candidate.blocks[21], off + d) for d in (0, 4))
        if action not in symbols:
            continue
        chains = [table.chain(u32(table.blocks[21], off+8), logical, hardware) for table, logical, hardware in tables]
        name = symbols[action]
        changed = chains[0] != chains[1]
        actions[name].append(dict(offset=hex(off), action_hash=hex(action), gesture_hash=hex(mode),
            written=changed, before=source_codes(chains[0]), after=source_codes(chains[1]),
            possible_layout_groups={k:sorted(map(hex,v)) for k,v in layouts.items()}))
        if changed:
            for code, _ in chains[1]:
                physical[code].add(name)
    report = []
    for item in inventory:
        grade, related, note = choices[item['id']]
        rows = {name: actions[name] for name in related if actions[name]}
        written = [name for name, records in rows.items() if all(r['written'] for r in records)]
        if grade == 'ref' and (not related or set(written) != set(related)):
            raise ValueError(f"Direct row lacks complete physical source rewrites: {item['id']}")
        report.append({**{k:item[k] for k in ('id','context','action','physical','gesture','condition')},
            'grade':grade, 'note':note or '请求的物理来源已在该原生命名动作的全部匹配记录中回读。',
            'written_actions':written,'action_records':list(rows),'unmatched_symbols':[n for n in related if n not in rows]})
    result = dict(grades={'ref':'原生命名动作与来源已回读','partial':'部分来源已回读，仍缺分支、别名或手势证明',
        'shared':'状态专用路由未证，存在通用动作或键位共用','unknown':'尚无与请求匹配的已改写来源'},
        verification='离线回读。布局与动作组表示可能关联，并不表示同时激活；均未实机验证。',
        source_psin=before_digest,candidate_psin=after_digest,all_action_records=len(selected),
        counts=Counter(r['grade'] for r in report),rows=report,action_records={k:v for k,v in sorted(actions.items()) if v},
        repeated_physical_sources={PHYSICAL_NAMES[k]:sorted(v) for k,v in sorted(physical.items()) if len(v)>1})
    args.output.write_text(json.dumps(result,ensure_ascii=False,indent=2),encoding='utf-8')
    print(len(report), result['counts'], 'native actions referenced', len(result['action_records']))


if __name__ == '__main__':
    main()
