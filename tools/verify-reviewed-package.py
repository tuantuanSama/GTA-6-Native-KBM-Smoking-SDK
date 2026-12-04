"""Read-only verification of a staged SDR package and optional incremental report."""

import argparse
import csv
import hashlib
import json
from pathlib import Path

import blake3


def digest(path, algorithm):
    with path.open('rb') as file:
        return hashlib.file_digest(file, algorithm).hexdigest()


def require(condition, message):
    if not condition:
        raise ValueError(message)


def file_at(root, relative):
    path = root / relative
    require(path.resolve(strict=True).is_relative_to(root.resolve()), f'Outside declared root: {path}')
    require(path.is_file(), f'Not a file: {path}')
    return path


def rows_by_key(path):
    lines = path.read_text(encoding='utf-8').splitlines()
    rows = dict(line.split('\t', 1) for line in lines)
    require(len(rows) == len(lines), f'Duplicate entries: {path}')
    return rows


def package_paths(package):
    manifest, = package.glob('*校验清单.csv')
    with manifest.open(encoding='utf-8-sig', newline='') as handle:
        reader = csv.DictReader(handle)
        require(reader.fieldnames == ['File', 'Bytes', 'SHA256'], f'Unexpected manifest columns: {manifest}')
        records = list(reader)
        rows = {Path(row['File']): row for row in records}
        require(len(rows) == len(records), f'Duplicate manifest paths: {manifest}')
    runtime, = (path for path in (package / 'runtime').iterdir() if path.is_dir())
    return manifest, rows, runtime


def native_paths(runtime):
    ui = runtime / 'phone-ui'
    ids = (ui / 'native-kbm.blake3').read_text(encoding='ascii').splitlines()
    require(len(ids) == 3 and all(len(key) == 64 and set(key) <= set('0123456789abcdef') for key in ids),
            'Malformed native manifest')
    files = [ui / f'{name}-{key}.{ext}' for (name, ext), key in zip(
        [('data-native', 'rpf'), ('input-icons', 'gfx'), ('key-bindings', 'tsv')], ids)]
    return files, ids


def preflight(package, target):
    manifest, rows, runtime = package_paths(package)
    launchers = [path for path in rows if len(path.parts) == 1 and path.suffix == '.exe']
    guides = [path for path in rows if len(path.parts) == 1 and path.suffix == '.txt']
    require(len(launchers) == len(guides) == 1, 'Unexpected launcher or guide inventory')
    require(runtime.name.startswith('context-hotkey-reviewed-') and runtime.name.endswith('-sdr'),
            f'Unexpected test runtime: {runtime.name}')
    root = target / 'runtime'
    for directory in (target, root):
        require(directory.is_dir() and not directory.is_junction() and not directory.is_symlink(),
                f'Installation directory is not a plain directory: {directory}')
    destinations = [target / path for path in (*launchers, *guides, manifest.name)] + [root / runtime.name]
    occupied = [str(path) for path in destinations if path.exists() or path.is_symlink() or path.is_junction()]
    require(not occupied, 'Existing destination; would overwrite: ' + ', '.join(occupied))
    print('Read-only deployment preflight: four new paths are clear; write permission was not tested')


def verify(package, target, previous=None, report=None):
    manifest, rows, runtime = package_paths(package)
    require(len(rows) == 26, 'Unexpected file count')
    local = {path.relative_to(package) for path in package.rglob('*') if path.is_file() and path != manifest}
    require(len(local) == 14 and local <= rows.keys(), 'Unexpected staged file inventory')
    for relative, row in rows.items():
        require(not relative.is_absolute() and '..' not in relative.parts, f'Unsafe path: {relative}')
        if relative not in local:
            require(relative.parent in (Path('runtime/streamline'), Path('runtime/v2026.11.28.01/nvidia/fidelityfx')),
                    f'Unexpected shared path: {relative}')
        path = file_at(package if relative in local else target, relative)
        require(path.stat().st_size == int(row['Bytes']) and digest(path, 'sha256') == row['SHA256'].lower(),
                f'Package inventory mismatch: {relative}')
    files, ids = native_paths(runtime)
    for path, expected in zip(files, ids):
        require(digest(path, blake3.blake3) == expected, f'Native manifest mismatch: {path}')
    runners = ('nvidia/victory.exe', 'nvidia-mfg/victory.exe')
    require(digest(runtime / runners[0], 'sha256') == digest(runtime / runners[1], 'sha256'), 'Runner modes disagree')
    if previous is not None:
        _, _, old_runtime = package_paths(previous)
        old_files, _ = native_paths(old_runtime)
        facts = json.loads(report.read_text(encoding='utf-8'))
        for path, key in ((files[0], 'archive_sha256'), (old_files[0], 'baseline_archive_sha256')):
            require(digest(path, 'sha256') == facts[key], f'Archive is not in the incremental report: {path}')
        old_index, new_index = rows_by_key(old_files[2]), rows_by_key(files[2])
        additions = {row['action']: f"-\t{int(row['key'], 0):x}\t-" for row in facts['actions']}
        require(not old_index.keys() & additions.keys() and new_index == old_index | additions,
                'Unexpected native index delta')
        catalog = 'plugins/context-actions.tsv'
        before, after = (rows_by_key(place / catalog) for place in (old_runtime, runtime))
        expected = {row['action_hash'][2:] for row in facts['actions']}
        require(before.keys() == after.keys() and {key for key in before if before[key] != after[key]} == expected,
                'Unexpected workbench catalog delta')
        cap_names = {'KEY_LEFT': '←', 'KEY_RIGHT': '→', 'KEY_SPACE': 'Space', 'KEY_DELETE': 'Delete',
                     'KEY_BACK': 'Backspace', 'KEY_UP': '\u2191', 'KEY_DOWN': '\u2193'}
        for row in facts['actions']:
            cap = cap_names.get(row['key_name'], row['key_name'].removeprefix('KEY_'))
            require(after[row['action_hash'][2:]].rsplit('\t', 1)[-1] == cap, f'Wrong workbench cap for {row["action"]}')
        for path in (*runners, 'plugins/script-hud.tsv', 'plugins/victory-context-hotkey.dll',
                     'nvidia-mfg/dxgi.dll', 'nvidia-mfg/renodx-mfgunlock.addon64', 'nvidia-mfg/ReShade.ini'):
            require(digest(runtime / path, 'sha256') == digest(old_runtime / path, 'sha256'), f'Unexpected change: {path}')
        require(digest(files[1], 'sha256') == digest(old_files[1], 'sha256'), 'Atlas changed')
        print(f'Incremental delta: {len(additions)} native entries and workbench caps; runners and plugins unchanged')
    print(f'26 verified files (14 staged, 12 shared); native archive {ids[0]}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('package', type=Path)
    parser.add_argument('target', type=Path, help='Read-only source of the shared runtime components')
    parser.add_argument('--previous', type=Path)
    parser.add_argument('--report', type=Path)
    parser.add_argument('--preflight', action='store_true', help='also check all destination names, without writing')
    args = parser.parse_args()
    if bool(args.previous) != bool(args.report):
        parser.error('--previous and --report must be given together')
    verify(args.package, args.target, args.previous, args.report)
    if args.preflight:
        preflight(args.package, args.target)
