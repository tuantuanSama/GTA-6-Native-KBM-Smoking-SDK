"""Assemble the opt-in native hotkey test package from verified local inputs."""

import argparse
import csv
import hashlib
import json
from pathlib import Path
import re
import shutil
from tempfile import TemporaryDirectory
from xml.etree import ElementTree

import blake3


PREVIOUS = 'context-hotkey-reviewed-sdr'
RUNTIME = 'context-hotkey-reviewed-live-sdr'
LAUNCH = 'GTA VI 启动器（后备箱热改测试）.exe'
LIST = '后备箱热改测试校验清单.csv'
GUIDE = '后备箱热改测试说明.txt'
ARCHIVE_SHA256 = '6c7557657bab51edacdda435c47ed442e7399d8d42ea29b6f1ba43af486659ab'
MINIGAME_CAPS = {
    '1bc42a84': 'B', '378d778f': 'X', '5737d14a': 'C', '72e56985': 'Space',
    '83a3cd53': 'T', 'b3781bbe': 'Y', 'bc588e2d': 'R',
}
MINIGAME_RUNTIME = 'context-hotkey-reviewed-minigames-sdr'
MINIGAME_LIST = '小游戏补绑测试校验清单.csv'
MINIGAME_ARCHIVE = 'be1ee654f85a27d73e310d0a73e1e1fe7f6d7fb36a8e188f4f0af8b9334eed90'
RADIO_CAPS = {'b727b129': '←', 'e4fba92e': '←'}
RADIO_LABELS = {'b727b129': '徒步电台 · 单击切台或恢复', 'e4fba92e': '徒步电台 · 双击开关'}
RADIO_RUNTIME = 'context-hotkey-reviewed-radio-sdr'
RADIO_LIST = '徒步电台补绑测试校验清单.csv'
RADIO_ARCHIVE = '368e29aaa89e7ddf7e4539efbccf3b81fa0c46319e3c491ba9f7558d1c5a9ffb'
VEHICLE_CAPS = {'7d7cf35a': 'V', 'c7083798': 'V', 'eb2ac491': 'C'}
VEHICLE_RUNTIME = 'context-hotkey-reviewed-vehicles-sdr'
VEHICLE_LIST = '车辆互动补绑测试校验清单.csv'
VEHICLE_ARCHIVE = '189e26aef107f2a80bec56cbd711ffbd41c201dd2cadf5d879087c341212294d'
SHOP_CAPS = {'90fa19ab': 'H', 'f45318fb': 'V'}


def digest(path, hashfn='sha256'):
    with path.open('rb') as handle:
        return hashlib.file_digest(handle, hashfn).hexdigest()


def copy(source, target):
    target.parent.mkdir(parents=True, exist_ok=True)
    with source.open('rb') as inp, target.open('xb') as out:
        shutil.copyfileobj(inp, out)


def verified(path, row):
    if path.stat().st_size != int(row['Bytes']) or digest(path) != row['SHA256'].lower():
        raise ValueError(f'Hash or size mismatch: {path}')


def stage(base, target, resources, runner, launcher, guide, output, minigames=False, radio=False, vehicles=False, shop=False, profile=None):
    if output.exists():
        raise FileExistsError(output)
    with TemporaryDirectory(dir=output.parent) as temp:
        package = Path(temp) / output.name
        assemble(base, target, resources, runner, launcher, guide, package,
                 minigames=minigames, radio=radio, vehicles=vehicles, shop=shop, profile=profile)
        package.rename(output)


def update_catalog(path, caps, labels):
    rows = [line.split('\t', 3) for line in path.read_text(encoding='utf-8').splitlines()]
    seen = set()
    for row in rows:
        if row[0] not in caps:
            continue
        if len(row) != 4 or row[0] in seen or not row[3].startswith('Pad '):
            raise ValueError('Unexpected baseline catalog entry')
        seen.add(row[0])
        row[1] = labels.get(row[0], row[1])
        row[3] = caps[row[0]]
    if seen != caps.keys():
        raise ValueError('Incomplete reviewed catalog')
    path.write_text(''.join('\t'.join(row) + '\n' for row in rows), encoding='utf-8', newline='\n')


def parse_profile(path):
    node = ElementTree.parse(path).getroot()
    runtime, previous, title, baseline_title, archive = (node.attrib[name] for name in (
        'runtime', 'previous-runtime', 'title', 'baseline-title', 'baseline-archive'))
    if (node.tag != 'reviewed-package' or runtime == previous or any(len(name) > 80 or not re.fullmatch(
            r'context-hotkey-reviewed-[a-z0-9]+(?:-[a-z0-9]+)*-sdr', name) for name in (runtime, previous))
            or not all(re.fullmatch(r'[\w .（）·-]{1,48}', name) for name in (title, baseline_title))
            or not re.fullmatch('[0-9a-f]{64}', archive)):
        raise ValueError('Invalid reviewed package profile')
    caps, labels = {}, {}
    for child in node:
        action, cap = (child.attrib[key] for key in ('hash', 'cap'))
        if child.tag != 'action' or action in caps or not re.fullmatch('[0-9a-f]{8}', action):
            raise ValueError('Invalid reviewed package action')
        caps[action] = cap
        label = child.attrib.get('label')
        if label:
            if any(ord(char) < 32 for char in label):
                raise ValueError('Invalid reviewed action label')
            labels[action] = label
    if not caps:
        raise ValueError('No reviewed package actions')
    return previous, runtime, title, f'{baseline_title}校验清单.csv', caps, labels, archive


def assemble(base, target, resources, runner, launcher, guide, output, *, minigames, radio, vehicles, shop, profile):
    added = minigames or radio or vehicles or shop or profile is not None
    if added:
        if profile is not None:
            previous, runtime, title, baseline_list, catalog_caps, catalog_labels, baseline_archive = parse_profile(profile)
        elif shop:
            previous, runtime = VEHICLE_RUNTIME, 'context-hotkey-reviewed-shop-sdr'
            title, baseline_list = '商店补绑测试', VEHICLE_LIST
            catalog_caps, catalog_labels, baseline_archive = SHOP_CAPS, {}, VEHICLE_ARCHIVE
        elif vehicles:
            previous, runtime = RADIO_RUNTIME, VEHICLE_RUNTIME
            title, baseline_list = '车辆互动补绑测试', RADIO_LIST
            catalog_caps, catalog_labels, baseline_archive = VEHICLE_CAPS, {}, RADIO_ARCHIVE
        elif radio:
            previous, runtime = MINIGAME_RUNTIME, RADIO_RUNTIME
            title, baseline_list = '徒步电台补绑测试', MINIGAME_LIST
            catalog_caps, catalog_labels, baseline_archive = RADIO_CAPS, RADIO_LABELS, MINIGAME_ARCHIVE
        else:
            previous, runtime = RUNTIME, MINIGAME_RUNTIME
            title, baseline_list = '小游戏补绑测试', LIST
            catalog_caps, catalog_labels, baseline_archive = MINIGAME_CAPS, {}, ARCHIVE_SHA256
        launch, guide_name, checksum = f'GTA VI 启动器（{title}）.exe', f'{title}说明.txt', f'{title}校验清单.csv'
        archive_base = resources / 'native-state-prompts-v6-reviewed'
        report = json.loads(archive_base.with_suffix('.json').read_text(encoding='utf-8'))
        actions = report['actions']
        special = {'KEY_SPACE': 'Space', 'KEY_LEFT': '←', 'KEY_RIGHT': '→', 'KEY_DELETE': 'Delete',
                   'KEY_BACK': 'Backspace', 'KEY_UP': '\u2191', 'KEY_DOWN': '\u2193'}
        caps = {row['action_hash'][2:]: special.get(row['key_name'], row['key_name'].removeprefix('KEY_')) for row in actions}
        if caps != catalog_caps or len(actions) != len(caps) or report['baseline_archive_sha256'] != baseline_archive:
            raise ValueError('Unexpected incremental resource report')
        additions = {f"{row['action']}\t-\t{int(row['key'], 0):x}\t-" for row in actions}
        expected_archive = report['archive_sha256']
    else:
        previous, runtime = PREVIOUS, RUNTIME
        launch, guide_name, checksum = LAUNCH, GUIDE, LIST
        archive_base = resources / 'native-reviewed-hotkeys'
        baseline_list = '原生补绑测试校验清单.csv'
        expected_archive = ARCHIVE_SHA256
    archive, index = archive_base.with_suffix('.rpf'), archive_base.with_suffix('.tsv')
    if digest(archive) != expected_archive:
        raise ValueError('Unexpected reviewed archive')
    with (base / baseline_list).open(encoding='utf-8-sig', newline='') as handle:
        old = list(csv.DictReader(handle))
    if len(old) != 26 or len({row['File'] for row in old}) != 26:
        raise ValueError('Unexpected baseline inventory')
    old_root, new_root = Path('runtime', previous), Path('runtime', runtime)
    expected_aliases = {'INPUTHC_0xc231bb0f\t-\t42\t-': 'INPUTHC_0xc231bb0f\t-\t201b\t-',
                        'INPUTHC_0x28ca46bf\t-\t50\t-': 'INPUTHC_0x28ca46bf\t-\t201c\t-'}
    output.mkdir(parents=True, exist_ok=False)
    count = dict(old_index=0, runners=0)
    shared = []
    for row in old:
        relative = Path(row['File'])
        if relative.is_absolute() or '..' in relative.parts:
            raise ValueError('Invalid base manifest path')
        if relative.is_relative_to(old_root):
            source = base / relative
            verified(source, row)
            leaf = relative.relative_to(old_root)
            if leaf.name == 'victory.exe':
                if added:
                    verified(runner, row)
                copy(runner, output / new_root / leaf)
                count['runners'] += 1
            elif leaf.name.startswith('key-bindings-'):
                prior = source.read_text(encoding='ascii').splitlines()
                updated = index.read_text(encoding='ascii').splitlines()
                if added:
                    expected = set(prior) | additions
                    valid = not set(prior) & additions and set(updated) == expected and len(updated) == len(expected)
                else:
                    expected = [expected_aliases.get(line, line) for line in prior]
                    valid = expected_aliases.keys() <= set(prior) and updated == expected
                if not valid:
                    raise ValueError('Unexpected dynamic prompt changes')
                count['old_index'] += 1
            elif not leaf.name.startswith('data-native-') and leaf.name != 'native-kbm.blake3':
                copy(source, output / new_root / leaf)
        elif len(relative.parts) > 1:
            verified(target / relative, row)
            shared.append(row)
    if len(shared) != 12 or count != dict(old_index=1, runners=2):
        raise ValueError('Incomplete package inventory')

    ui = output / new_root / 'phone-ui'
    atlas, = ui.glob('input-icons-*.gfx')
    archive_id, atlas_id, index_id = [digest(path, blake3.blake3) for path in (archive, atlas, index)]
    if atlas.name != f'input-icons-{atlas_id}.gfx':
        raise ValueError('Unexpected atlas')
    copy(archive, ui / f'data-native-{archive_id}.rpf')
    copy(index, ui / f'key-bindings-{index_id}.tsv')
    (ui / 'native-kbm.blake3').write_text(f'{archive_id}\n{atlas_id}\n{index_id}\n', encoding='ascii', newline='\n')
    if added:
        update_catalog(output / new_root / 'plugins/context-actions.tsv', catalog_caps, catalog_labels)
    copy(launcher, output / launch)
    copy(guide, output / guide_name)
    local = [{'File': str(path.relative_to(output)), 'Bytes': path.stat().st_size, 'SHA256': digest(path).upper()}
             for path in sorted(output.rglob('*')) if path.is_file()]
    if len(local) != 14:
        raise ValueError('Unexpected local file count')
    with (output / checksum).open('x', encoding='utf-8', newline='') as handle:
        writer = csv.DictWriter(handle, fieldnames=['File', 'Bytes', 'SHA256'])
        writer.writeheader()
        writer.writerows(local + shared)
    print(f'26 package entries; archive BLAKE3 {archive_id}; runner SHA-256 {digest(runner)}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ('base', 'target', 'resources', 'runner', 'launcher', 'guide', 'output'):
        parser.add_argument(field, type=Path)
    variants = parser.add_mutually_exclusive_group()
    variants.add_argument('--minigames', action='store_true')
    variants.add_argument('--radio', action='store_true')
    variants.add_argument('--vehicles', action='store_true')
    variants.add_argument('--shop', action='store_true')
    variants.add_argument('--profile', type=Path)
    args = parser.parse_args()
    stage(**vars(args))
