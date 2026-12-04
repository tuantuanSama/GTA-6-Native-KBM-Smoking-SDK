"""Check native phone, character switching and crouch gesture records."""

import argparse
import json
import mmap
from pathlib import Path

from native_action_archive import ActionTable, OFFSET, hash_name, joaat, u32, u64
from native_contexts import contexts
from native_localized_keycaps import text_entries
from native_prompt_archive import text_field
from native_ui_archive import ATLAS, resource
from original_keycap_gfx import atlas_parts
from rbf import parse


SCARLETT_ACTIONS = {
    'INPUT_PHONE': (0x26, {0x672F4642}),
    'INPUT_PHONE_CAMERA': (0x26, {0x9C275D02}),
    'INPUT_DUCK': (0xA2, {0xAC2FCC52}),
    'INPUT_SHOW_SWITCH_CHARACTER': (0x5A, {0x13343B57, 0x44A27FB3}),
    'INPUT_SWITCH_CHARACTER': (0x49, {0x96D04DA8}),
}
CUSTOM_GESTURES = {
    0x9C275D02: (('PRESSED', 0), ('DOWN', 250)),
    0xAC2FCC52: (('PRESSED', 0), ('RELEASED', 200)),
    0x13343B57: (('PRESSED', 0), ('DOWN', 200), ('UP', 0)),
    0x44A27FB3: (('PRESSED', 0), ('DOWN', 200)),
}
TRIGGERS = {1: 'DOWN', 2: 'UP', 3: 'PRESSED', 5: 'RELEASED'}
SWITCH_CONTEXTS = {0x40BD8A98, 0xE57C49BE, 0x62E5CA01, 0x4C3E62D7}
REST_LABELS = {0x1B83010: b'Rest', 0x3106010: '\u4f11\u606f'.encode()}
SCANNER_BEHAVIORS = {
    'AI_assistant_scan': ('rage__fwuiInputMessageToggleHold', 'SCAN_WITH_PIP',
                          'CCAM_SCAN_PIP', 'UiCameraApp._AIAssistantScanPrompt'),
    'activate_AI_assistant_scan': ('uiInputMessageSimpleMenuScrollUp', 'ACTIVATE_SCANNING',
                                   'CCAM_ACTIVATE_SCAN_PIP', 'UiCameraApp._activateAIAssistantScanPrompt'),
}


def read_gesture(table, identity):
    index, = (at for at in range(0, len(table.blocks[22]), 16)
              if u32(table.blocks[22], at) == identity)
    record = u64(table.blocks[22], index + 8)
    assert record & 0xFFFFF == 12
    start = record >> 20
    step_array = table.array(table.blocks[12][start:start + 48], 16, 18, 48)
    steps = []
    for at in step_array:
        step = table.blocks[18][at:at + 48]
        condition, = table.array(step, 0, 11, 8)
        trigger = u32(table.blocks[11], condition + 4)
        name = TRIGGERS[trigger]
        enum = trigger.to_bytes(8, 'little') + hash_name(name).to_bytes(8, 'little')
        assert enum in table.suffix[table.suffix.index(b'LENM'):]
        steps.append((name, int.from_bytes(step[0x28:0x2A], 'little')))
    return tuple(steps)


def read_archive(path):
    with path.open('rb') as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
        table = ActionTable(resource(data, OFFSET))
        states = contexts(resource(data, 0x957000))
        scanner_ui = parse(resource(data, 0x11F154F0))
        _, _, glyphs, _, _ = atlas_parts(resource(data, ATLAS))
        for offset, label in REST_LABELS.items():
            labels = text_entries(resource(data, offset))
            assert b'~INPUT_40|PromptStyle=1~ ' + label in labels.values()
        return table, states, scanner_ui, glyphs


def verify_scanner_ui(ui):
    assert text_field(ui, 'InputContextType') == 'CELL_PHONE_CAMERA_THIRD_PERSON'
    routes = {}
    for node in ui.walk():
        if node.find('MemberPath') and node.find('BindingSetup'):
            member, = node.find('MemberPath')
            binding, = node.find('BindingSetup')
            routes[text_field(member, 'Path')] = text_field(binding, 'Path')
    for name, (message, event, hint, provider) in SCANNER_BEHAVIORS.items():
        behavior, = (node for node in ui.walk() if text_field(node, 'Name') == name)
        operation, = behavior.find('ScriptEventOp')
        assert text_field(operation, 'EventChannel') == 'CELLPHONE'
        assert text_field(operation, 'HashParameter') == event
        assert text_field(behavior, 'Message') == message
        assert text_field(behavior, 'HintText') == hint
        for property_name, suffix in (('HintVisible', 'Visible'), ('Enabled', 'Enabled')):
            assert text_field(behavior, property_name) is False
            assert routes[f'BehaviorSet.Behaviors.{name}.{property_name}'] == provider + suffix


def verify(stock, candidate):
    original, original_states, original_ui, _ = read_archive(stock)
    table, states, scanner_ui, glyphs = read_archive(candidate)
    phone, scan = map(joaat, ('INPUT_PHONE', 'INPUT_PHONE_CAMERA'))
    for context in (0xF5A638B9, 0x282E07DF):
        assert {phone, scan} <= set(original_states[context]['lists']['0x20'])
        assert {phone, scan} <= set(states[context]['lists']['0x20'])
    verify_scanner_ui(original_ui)
    verify_scanner_ui(scanner_ui)
    assert 40 in glyphs

    checked_gestures = {}
    for identity, steps in CUSTOM_GESTURES.items():
        assert read_gesture(original, identity) == read_gesture(table, identity) == steps
        checked_gestures[hex(identity)] = steps

    original_sources = original.dictionary(6), original.dictionary(2)
    physical = table.dictionary(6), table.dictionary(2)
    selected = table.selected_actions()
    switch = joaat('INPUT_SWITCH_CHARACTER')
    for archive_states in (original_states, states):
        assert {context for context, state in archive_states.items()
                if switch in state['lists'].get('0x20', [])} == SWITCH_CONTEXTS
    shared = {action for context in SWITCH_CONTEXTS
              for action in states[context]['lists']['0x20']} - {switch}
    for offset in selected:
        if u32(table.blocks[21], offset) in shared:
            bound = table.chain(u32(table.blocks[21], offset + 8), *physical)
            assert all(code != 0x49 for code, _ in bound), hex(offset)

    actions = {}
    for name, (expected_code, gestures) in SCARLETT_ACTIONS.items():
        action = joaat(name)
        matching = {offset: layouts for offset, layouts in selected.items()
                    if u32(table.blocks[21], offset) == action}
        assert {layout for layouts in matching.values() for layout in layouts} == {
            'standard', 'experimental', 'left-handed',
        }
        assert {u32(table.blocks[21], offset + 4) for offset in matching} == gestures
        old = {original.chain(u32(original.blocks[21], offset + 8), *original_sources)
               for offset in original.selected_actions() if u32(original.blocks[21], offset) == action}
        if action in (phone, scan):
            assert old == {((0x3000, 0),)}
        if action == switch:
            assert old == {((0x3008, 0),), ((0x300B, 0),)}
        actual = {table.chain(u32(table.blocks[21], offset + 8), *physical) for offset in matching}
        assert actual == {((expected_code, 0),)}, (name, actual)
        actions[name] = {'physical': hex(expected_code), 'gestures': sorted(map(hex, gestures)),
                         'records': sorted(map(hex, matching))}
    return {'actions': actions, 'custom_gesture_steps': checked_gestures,
            'switch_contexts': sorted(map(hex, SWITCH_CONTEXTS)),
            'scanner_ui_behaviors': {name: event for name, (_, event, _, _) in SCANNER_BEHAVIORS.items()},
            'rest_control_list_slot': 40}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('stock', type=Path)
    parser.add_argument('candidate', type=Path)
    args = parser.parse_args()
    print(json.dumps(verify(args.stock, args.candidate), indent=2))
