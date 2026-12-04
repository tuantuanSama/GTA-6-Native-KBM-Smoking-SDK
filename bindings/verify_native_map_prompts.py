"""Read native map prompt routes and their keycap artwork from an RPF."""

import argparse
import json
import mmap
from pathlib import Path
import re
import struct

from ctrl_back_ui import GLYPH_PREFIX
from native_action_archive import ActionTable, OFFSET, joaat, u32
from native_ui_archive import ATLAS, MAP_HINTS, child, named, resource, screen_commands
from original_keycap_gfx import atlas_parts, placements, shape_bounds
from rbf import parse


MAP_PAGES = (0x11ED2000, 0x11EDC000)
MAP_PROMPTS = (
    ('recenter', 'INPUT_MAP_MENU_LS', 0xA0, 'SHIFT', 16),
    ('perspective', 'INPUT_MAP_MENU_RS', 0x1002, 'mouse_middle', 25),
    ('marker', 'INPUT_MAP_MENU_OPTION', 0x58, 'X', 32),
    ('waypoint', 'INPUT_MAP_MENU_ACCEPT', 0x20, 'SPACE', 30),
    ('exit', 'INPUT_MAP_MENU_CANCEL', 0x2008, 'CTRL', 31),
)
MAP_ICON_REMAP = re.compile(rb'\xd2\x24(.)\x14\x03\x00\x00\x24(.)\xd6', re.S)


def map_routes(raw):
    root = parse(raw)
    view = named(root, 'PauseMap')
    routes = screen_commands(view, ('togglePerspectivePrompt', 'playerMarkerPrompt', 'waypointPrompt'))
    assert child(named(view, 'Cursor'), 'RecenterPromptHintText').text() == 'IB_RESETMAPCAM'
    (screen,) = (node for node in root.walk() if node.find('BehaviorSet') and node.find('InputContextType')
                 and child(node, 'InputContextType').text() == 'MAP'
                 and any(descendant is view for descendant in node.walk()))
    exit_route = screen_commands(screen, ('exit',))['exit']
    assert exit_route['Message'] == 'rage__fwuiInputMessageBack'
    assert exit_route['EventChannel'] == 'MAP_MENU'
    assert exit_route['HashParameter'] == 'MenuExit'
    assert routes['togglePerspectivePrompt']['Message'] == 'rage__fwuiInputMessageMapTogglePerspective'
    assert routes['playerMarkerPrompt']['Message'] == 'rage__fwuiInputMessageMapAddPlayerMarker'
    assert routes['waypointPrompt']['Message'] == 'rage__fwuiInputMessageMapAddWaypoint'
    state_bindings = {
        name: {key: value for binding in route['bindings'] for key, value in binding.items()}
        for name, route in routes.items()
    }
    state = 'BehaviorSet.Behaviors.Cursor.'
    assert state_bindings['togglePerspectivePrompt'] == {
        'Enabled': state + 'PerspectiveToggleEnabled', 'HintText': state + 'IsCameraIn2DView',
    }
    assert state_bindings['playerMarkerPrompt'] == {
        'Enabled': state + 'SettablePlayerMarker', 'HintVisible': state + 'FocusedGamer',
        'HintText': state + 'FocusedPlayerMarker',
    }
    assert state_bindings['waypointPrompt'] == {
        'Enabled': state + 'SettableWaypoint', 'HintVisible': state + 'WaypointPromptVisible',
        'RawHintText': state + 'WaypointObjectiveTargetName', 'HintText': state + 'FocusedWaypointMarker',
    }
    for label in (b'IB_USE2DMAP', b'IB_USE3DMAP', b'IB_ADD_PLAYER_MARKER',
                  b'IB_REM_PLAYER_MARKER', b'COMMAND_CLEAR_WAYPOINT', b'IB_CLOSEMENU'):
        assert label + b'\0' in raw, label
    return {'screen': child(screen, 'Name').text(), 'recenter_hint': 'IB_RESETMAPCAM',
            'exit': exit_route, **routes}


def verify(archive, atlas_report=None):
    art_path = Path(__file__).with_name('native_keycap_art_slots.json')
    art_slots = {int(number): art for number, art in json.loads(art_path.read_bytes()).items()}
    generated = json.loads(atlas_report.read_bytes())['slots'] if atlas_report else None
    with archive.open('rb') as handle, mmap.mmap(handle.fileno(), 0, access=mmap.ACCESS_READ) as data:
        table = ActionTable(resource(data, OFFSET))
        logical = table.dictionary(6)
        physical = table.dictionary(2)
        map_movie = resource(data, MAP_HINTS)
        assert b'platform_xbsx.map_scripted_movie.Main\0' in map_movie
        assert b'COLOR_STATE_DISABLED' in map_movie
        remaps = {source[0]: target[0] for source, target in MAP_ICON_REMAP.findall(map_movie)}
        _, tags, exports, shapes, sprites = atlas_parts(resource(data, ATLAS))
        (classes,) = (payload for kind, payload in tags if kind == 76)
        prompts = []
        for label, action, expected_code, art, stock_slot in MAP_PROMPTS:
            rows = [row for row in table.selected_actions() if u32(table.blocks[21], row) == joaat(action)]
            assert rows, action
            for row in rows:
                sources = table.chain(u32(table.blocks[21], row + 8), logical, physical)
                assert sources == ((expected_code, 0),), (action, sources)
            glyph_slot = remaps.get(stock_slot, stock_slot)
            assert art_slots[glyph_slot] == art, (action, glyph_slot)
            sprite = exports[glyph_slot]
            assert struct.pack('<H', sprite) + GLYPH_PREFIX + str(glyph_slot).encode() + b'\0' in classes
            pieces = [shape for _, shape, _ in placements(sprites[sprite])]
            for shape in pieces:
                left, right, top, bottom = shape_bounds(shapes[shape])
                if left < right and top < bottom:
                    break
            else:
                raise ValueError(f'Empty keycap artwork for {action}: {glyph_slot}')
            if generated is not None:
                expected = generated[str(glyph_slot)]
                assert (expected['art'], expected['sprite'], expected['shapes']) == (art, sprite, pieces)
            prompts.append({'prompt': label, 'action': action, 'physical_code': hex(expected_code),
                            'action_rows': [hex(row) for row in rows], 'art': art,
                            'stock_icon': stock_slot, 'map_movie_icon': glyph_slot,
                            'sprite': sprite, 'shapes': pieces})
        pages = {hex(offset): map_routes(resource(data, offset)) for offset in MAP_PAGES}
    return {'prompts': prompts, 'map_pages': pages, 'verification': 'Offline archive readback'}


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('archive', type=Path)
    parser.add_argument('--atlas-report', type=Path)
    args = parser.parse_args()
    print(json.dumps(verify(args.archive, args.atlas_report), indent=2))
