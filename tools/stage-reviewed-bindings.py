"""Stage reviewed assets and the launcher source for a separate SDR test entry."""

import argparse
import csv
import hashlib
import json
from pathlib import Path
import shutil

import blake3


RUNTIME = 'context-hotkey-arrow-hud-sdr'
TEST_RUNTIME = 'context-hotkey-reviewed-sdr'
BASELINE_LIST = '互动改键与鼠标修订校验清单.csv'
TEST_ENTRY = 'GTA VI 启动器（原生补绑测试）.exe'
LABELS = {
    '085e9ac1': ('活动确认：接受', 'Space'),
    '18d32fbe': ('船只离开码头', 'X'),
    '1fea780a': ('打开目标车门', 'U'),
    '20a15217': ('在梯子上向下速滑', 'C'),
    '28ca46bf': ('后备箱：清空并存放物品', 'P'),
    '5e38baeb': ('船只停靠码头', 'X'),
    '9046260a': ('切换当前车道辅助档位', '←'),
    'c231bb0f': ('关闭后备箱', 'B'),
}


def digest(path, hashfn):
    with path.open('rb') as handle:
        return hashlib.file_digest(handle, hashfn).hexdigest()


def stage(target, candidate, output):
    candidate = candidate / 'native-state-prompts-v6-reviewed'
    evidence = json.loads(candidate.with_suffix('.json').read_text(encoding='utf-8'))
    if {a['action_hash'][2:] for a in evidence['actions']} != LABELS.keys():
        raise ValueError('Incomplete workbench catalog')
    archive, index = candidate.with_suffix('.rpf'), candidate.with_suffix('.tsv')
    if digest(archive, 'sha256') != evidence['archive_sha256']:
        raise ValueError('Unexpected staged archive')
    expected_index = {'KEY_LEFT': '←', 'KEY_SPACE': 'Space'}
    for row in evidence['actions']:
        key = row['key_name']
        if LABELS[row['action_hash'][2:]][1] != expected_index.get(key, key.removeprefix('KEY_')):
            raise ValueError(f'Catalog refers to wrong keyboard key: {row["action"]}')
    original_index = target / 'runtime' / RUNTIME / 'phone-ui'

    def index_rows(path):
        return set(path.read_text(encoding='ascii').splitlines())

    with (target / BASELINE_LIST).open(encoding='utf-8-sig', newline='') as handle:
        records = list(csv.DictReader(handle))
    if len(records) != 26 or len({row['File'] for row in records}) != len(records):
        raise ValueError('Unexpected installed checksum inventory')
    test_runtime = output / 'install' / 'runtime' / TEST_RUNTIME
    test_runtime.mkdir(parents=True, exist_ok=False)
    old_runtime = Path('runtime', RUNTIME)
    shared = []
    for row in records:
        relative = Path(row['File'])
        if relative.is_absolute() or '..' in relative.parts:
            raise ValueError('Invalid baseline manifest path')
        source = target / relative
        if source.stat().st_size != int(row['Bytes']) or digest(source, 'sha256') != row['SHA256'].lower():
            raise ValueError(f'Baseline file changed: {source}')
        if relative.is_relative_to(old_runtime):
            leaf = relative.relative_to(old_runtime)
            if leaf.name.startswith('data-native-'):
                if row['SHA256'].lower() != evidence['baseline_archive_sha256']:
                    raise ValueError('Candidate is not based on the installed archive')
            elif leaf.name.startswith('key-bindings-'):
                previous, updated = index_rows(original_index / leaf.name), index_rows(index)
                added = {f"{r['action']}\t-\t{int(r['key'], 0):x}\t-" for r in evidence['actions']}
                if previous & added or updated != previous | added:
                    raise ValueError('Candidate index does not retain all installed entries')
            elif leaf.name != 'native-kbm.blake3':
                target_file = test_runtime / leaf
                target_file.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(source, target_file)
        elif len(relative.parts) > 1:
            if relative.parts[:2] != ('runtime', 'streamline') and relative.parts[:4] != (
                    'runtime', 'v2026.11.28.01', 'nvidia', 'fidelityfx'):
                raise ValueError(f'Unexpected shared runtime component: {relative}')
            shared.append(row)
    if len(shared) != 12:
        raise ValueError('Missing shared runtime files')

    ui = test_runtime / 'phone-ui'
    atlas, = ui.glob('input-icons-*.gfx')
    keys = [digest(path, blake3.blake3) for path in (archive, atlas, index)]
    if atlas.name != f'input-icons-{keys[1]}.gfx':
        raise ValueError('Unexpected atlas digest')
    for path, name in ((archive, f'data-native-{keys[0]}.rpf'), (index, f'key-bindings-{keys[2]}.tsv')):
        shutil.copyfile(path, ui / name)
    (ui / 'native-kbm.blake3').write_text('\n'.join(keys) + '\n', encoding='ascii', newline='\n')

    catalog = test_runtime / 'plugins' / 'context-actions.tsv'
    rows = [line.split('\t', 3) for line in catalog.read_text(encoding='utf-8').splitlines()]
    seen = set()
    for row in rows:
        if row[0] in LABELS:
            if row[0] in seen or len(row) != 4:
                raise ValueError('Duplicate or malformed catalog action')
            seen.add(row[0])
            row[1], row[3] = LABELS[row[0]]
    if seen != LABELS.keys():
        raise ValueError('Missing catalog action')
    catalog.write_text(''.join('\t'.join(row) + '\n' for row in rows), encoding='utf-8', newline='\n')

    launcher = output / 'launcher'
    launcher.mkdir()
    source = Path(__file__).resolve().parent.parent / 'launcher'
    for name in ('Launcher.cs', 'SmokeTest.cs', 'Panel.xaml', 'LaunchProgress.cs', 'SaveReplacement.cs', 'build.ps1'):
        text = (source / name).read_text(encoding='utf-8-sig')
        if name in ('Launcher.cs', 'SmokeTest.cs'):
            if text.count(RUNTIME) != 1:
                raise ValueError(f'Expected exactly one runtime selector: {name}')
            text = text.replace(RUNTIME, TEST_RUNTIME)
        if name == 'Panel.xaml':
            text = text.replace('Title="VIctory · GTA VI 启动器"', 'Title="VIctory · GTA VI 原生补绑测试"', 1)
        (launcher / name).write_text(text, encoding='utf-8')
    (output / 'shared.json').write_text(json.dumps(shared, ensure_ascii=False), encoding='utf-8')
    print(f'Staged native archive BLAKE3: {keys[0]}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ('target', 'candidate', 'output'):
        parser.add_argument(field, type=Path)
    args = parser.parse_args()
    stage(args.target, args.candidate, args.output)
