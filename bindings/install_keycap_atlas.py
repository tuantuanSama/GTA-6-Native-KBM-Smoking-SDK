"""Write and verify a native glyph movie within the stock RPF extent."""

import argparse
import json
import mmap
import os
from pathlib import Path
import shutil
import tempfile

from native_action_archive import compress
from native_ui_archive import ATLAS, check_unchanged, sha_file, stream
from original_keycap_gfx import atlas_parts


def install(stock, source, movie, output):
    if output.exists() or output.resolve() in (stock.resolve(), source.resolve()):
        raise ValueError('Choose a new output archive')
    with (
        stock.open('rb') as original,
        source.open('rb') as candidate,
        mmap.mmap(original.fileno(), 0, access=mmap.ACCESS_READ) as base,
        mmap.mmap(candidate.fileno(), 0, access=mmap.ACCESS_READ) as src,
    ):
        stock_movie, extent = stream(base, ATLAS)
        source_movie, source_size = stream(src, ATLAS)
        _, _, old_slots, _, old_sprites = atlas_parts(source_movie)
        _, _, new_slots, _, new_sprites = atlas_parts(movie)
        if len(movie) != len(stock_movie) or old_slots != new_slots or source_size > extent:
            raise ValueError('Movie size, stream extent, or atlas exports do not match')
        if any(old_sprites[sprite] == new_sprites[sprite] for sprite in new_slots.values()):
            raise ValueError('An exported sprite still contains its previous placements')
        packed = compress(movie, extent)
        fd, name = tempfile.mkstemp(dir=output.parent, suffix='.partial')
        os.close(fd)
        partial = Path(name)
        try:
            shutil.copyfile(source, partial)
            with partial.open('r+b') as handle, mmap.mmap(handle.fileno(), 0) as dst:
                dst[ATLAS:ATLAS + extent] = packed
                assert stream(dst, ATLAS) == (movie, extent)
                check_unchanged(src, dst, [(ATLAS, extent)])
            os.replace(partial, output)
        finally:
            partial.unlink(missing_ok=True)
    return {'atlas_offset': hex(ATLAS), 'compressed_size': extent, 'glyph_slots': len(new_slots),
            'archive_sha256': sha_file(output)}


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ('stock', 'source', 'movie', 'output'):
        cli.add_argument(name, type=Path)
    args = cli.parse_args()
    print(json.dumps(install(args.stock, args.source, args.movie.read_bytes(), args.output), indent=2))
