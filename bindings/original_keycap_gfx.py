"""Compile locally drawn polygons into the existing game's keyboard glyphs."""

import argparse
import json
import mmap
import os
from pathlib import Path
import re
import shutil
import struct
import tempfile

from ctrl_back_ui import GLYPH_PREFIX, glyph_tags
from native_action_archive import compress
from native_ui_archive import ATLAS, check_unchanged, sha_file, stream


VECTOR_SIZE = 56
VECTOR_BOUNDS = (0, VECTOR_SIZE, 0, VECTOR_SIZE)
DIRECTION_GROUPS = frozenset((8, 9, 10, 11, 17, 18, 19, 20, 58))
MOUSE_SLOTS = frozenset((*range(21, 30), 35, 37, 59, 90, 91))


class Bits:
    def __init__(self, data=b''):
        self.data = bytearray(data)
        self.position = 0

    def append(self, value, width):
        value &= (1 << width) - 1
        for shift in reversed(range(width)):
            index, remainder = divmod(self.position, 8)
            if not remainder:
                self.data.append(0)
            self.data[index] |= ((value >> shift) & 1) << (7 - remainder)
            self.position += 1

    def read(self, width, signed=False):
        value = 0
        for _ in range(width):
            index, remainder = divmod(self.position, 8)
            value = (value << 1) | ((self.data[index] >> (7 - remainder)) & 1)
            self.position += 1
        return value - (1 << width) if signed and value & (1 << (width - 1)) else value


def signed_width(*values):
    return max((value if value >= 0 else ~value).bit_length() + 1 for value in values)


def shape_bounds(payload):
    bits = Bits(payload[2:])
    width = bits.read(5)
    return tuple(bits.read(width, signed=True) for _ in range(4))


def normalized_layers(polygons, bounds, depths):
    """Use the existing sprite bounds and placement order for each glyph."""
    left, right, top, bottom = bounds
    layers = [[] for _ in depths]
    for index, polygon in enumerate(polygons):
        color, points = polygon[:2]
        color = bytes(color)
        if len(color) != 4 or not all(0 <= v <= 1 for point in points for v in point):
            raise ValueError('Polygons require RGBA bytes and normalized x/y')
        if len(polygon) == 3:
            depth = polygon[2]
        elif len(depths) >= 3:
            # Keep the two base polygons together so a separately painted
            # face can be reused across the letters that share its outline.
            depth = depths[min(max(0, index - 1), 2)]
        else:
            depth = depths[-1]
        if depth not in depths:
            raise ValueError(f'Placement depth {depth} does not exist')
        contour = []
        for x, y in points:
            point = left + round(x * (right - left)), top + round(y * (bottom - top))
            if not contour or contour[-1] != point:
                contour.append(point)
        if contour and contour[0] == contour[-1]:
            contour.pop()
        area = sum(x * ny - y * nx for (x, y), (nx, ny) in zip(contour, contour[1:] + contour[:1]))
        if not area:
            raise ValueError('A polygon must enclose a nonzero area in twips')
        if area < 0:
            contour.reverse()
        layers[depths.index(depth)].append((color, contour))
    return layers


def directional_depths(drawing, depths):
    # The four disjoint keyboard cells can share their contour data across
    # the variants that highlight different directions.
    assert len(depths) == 8
    counts = [0] * 4
    grouped = []
    for color, points in drawing:
        x = sum(point[0] for point in points) / len(points)
        y = sum(point[1] for point in points) / len(points)
        cell = 0 if y < 0.47 else min(int(x * 3), 2) + 1
        depth = depths[2 * cell + (counts[cell] >= 3)]
        grouped.append((color, points, depth))
        counts[cell] += 1
    assert min(counts) >= 4
    return grouped


def encode_shape(bounds, polygons):
    # DefineShape3 stores positive winding filled contours in twips.
    colors = tuple(dict.fromkeys(color for color, _ in polygons))
    if len(colors) > 254:
        raise ValueError('Too many fill styles for one shape')
    extent = Bits()
    width = signed_width(*bounds)
    extent.append(width, 5)
    for value in bounds:
        extent.append(value, width)
    shape = bytearray(extent.data)
    shape.append(len(colors))
    for color in colors:
        shape.extend(b'\0' + color)
    shape.append(0)  # No line styles.

    edges = Bits()
    fill_width = len(colors).bit_length()
    edges.append(fill_width, 4)
    edges.append(0, 4)
    for color, contour in polygons:
        x, y = contour[0]
        edges.append(0b000101, 6)  # MoveTo | FillStyle1.
        width = signed_width(x, y)
        edges.append(width, 5)
        edges.append(x, width)
        edges.append(y, width)
        edges.append(colors.index(color) + 1, fill_width)
        for (x, y), (nx, ny) in zip(contour, contour[1:] + contour[:1]):
            dx, dy = nx - x, ny - y
            width = max(2, signed_width(dx, dy))
            edges.append(0b11, 2)  # Edge | Straight.
            edges.append(width - 2, 4)
            edges.append(bool(dx and dy), 1)
            if dx and dy:
                edges.append(dx, width)
                edges.append(dy, width)
            else:
                edges.append(bool(dy), 1)
                edges.append(dy if dy else dx, width)
    edges.append(0, 6)
    shape.extend(edges.data)
    return bytes(shape)


def decode_shape(payload):
    extent = Bits(payload)
    width = extent.read(5)
    bounds = tuple(extent.read(width, signed=True) for _ in range(4))
    count_at = (extent.position + 7) // 8
    count = payload[count_at]
    colors = []
    offset = count_at + 1
    for _ in range(count):
        assert payload[offset] == 0
        colors.append(payload[offset + 1:offset + 5])
        offset += 5
    assert payload[offset] == 0
    edges = Bits(payload[offset + 1:])
    fill_width = edges.read(4)
    assert edges.read(4) == 0
    result = []
    while marker := edges.read(6):
        if marker == 0b000101:
            width = edges.read(5)
            x = edges.read(width, signed=True)
            y = edges.read(width, signed=True)
            result.append((colors[edges.read(fill_width) - 1], [(x, y)]))
        else:
            assert marker >> 4 == 0b11
            width = (marker & 15) + 2
            if edges.read(1):
                x += edges.read(width, signed=True)
                y += edges.read(width, signed=True)
            elif edges.read(1):
                y += edges.read(width, signed=True)
            else:
                x += edges.read(width, signed=True)
            result[-1][1].append((x, y))
    for _, contour in result:
        assert contour.pop() == contour[0]
    return bounds, result


def tag(kind, payload):
    size = len(payload)
    if size < 63:
        return struct.pack('<H', (kind << 6) | size) + payload
    return struct.pack('<HI', (kind << 6) | 63, size) + payload


def atlas_parts(movie):
    assert movie[:4] == b'GFX*' and struct.unpack_from('<I', movie, 4)[0] == len(movie)
    header_end = 8 + (5 + 4 * (movie[8] >> 3) + 7) // 8 + 4
    blocks = tuple((kind, movie[at:at + size]) for kind, at, size in glyph_tags(movie, header_end))
    assert blocks[-1] == (0, b'')
    exports, = (payload for kind, payload in blocks if kind == 56)
    slots = {
        int(match[1]): struct.unpack_from('<H', exports, match.start() - 2)[0]
        for match in re.finditer(GLYPH_PREFIX + rb'(\d+)\0', exports)
    }
    shapes = {struct.unpack_from('<H', payload)[0]: payload for kind, payload in blocks if kind == 32}
    sprites = {struct.unpack_from('<H', payload)[0]: payload for kind, payload in blocks if kind == 39}
    return header_end, blocks, slots, shapes, sprites


def placements(sprite):
    for kind, offset, size in glyph_tags(sprite, 4):
        if kind == 26:
            assert size >= 5 and sprite[offset] & 0x02
            depth, shape_id = struct.unpack_from('<HH', sprite, offset + 1)
            yield depth, shape_id, offset + 3


def matrix(bounds):
    left, right, top, bottom = bounds
    horizontal = round((right - left) * 65536 / VECTOR_SIZE)
    vertical = round((bottom - top) * 65536 / VECTOR_SIZE)
    width = signed_width(horizontal, vertical)
    transform = Bits()
    transform.append(1, 1)
    transform.append(width, 5)
    transform.append(horizontal, width)
    transform.append(vertical, width)
    transform.append(0, 1)
    width = signed_width(left, top) if left or top else 0
    transform.append(width, 5)
    transform.append(left, width)
    transform.append(top, width)
    return bytes(transform.data)


def replace_slot_artwork(movie, artwork):
    header_end, blocks, slots, shapes, sprites = atlas_parts(movie)
    if not artwork or not set(artwork) <= set(slots):
        raise ValueError(f'Supply artwork for existing sprite slots. Unknown slots: {set(artwork) - set(slots)}')

    new_shapes = {}
    changed_sprites = {}
    previous_ids = set()
    mapping = {}
    next_id = max(*shapes, *sprites) + 1
    for slot, drawing in sorted(artwork.items()):
        sprite_id = slots[slot]
        sprite = sprites[sprite_id]
        places = tuple(placements(sprite))
        assert places and all(shape in shapes for _, shape, _ in places)
        coordinates = tuple(zip(*(shape_bounds(shapes[shape]) for _, shape, _ in places)))
        bounds = tuple(aggregate(points) for aggregate, points in zip((min, max, min, max), coordinates))
        depths = [depth for depth, _, _ in places]
        assert depths == sorted(set(depths))
        if slot in DIRECTION_GROUPS and all(len(polygon) == 2 for polygon in drawing):
            drawing = directional_depths(drawing, depths)
        layers = normalized_layers(drawing, VECTOR_BOUNDS, depths)
        flat_faces = slot not in DIRECTION_GROUPS | MOUSE_SLOTS and len(depths) == 3
        faces = normalized_layers(drawing[:3], bounds, depths) if flat_faces else []
        mapping[slot] = {'sprite': sprite_id, 'bounds_twips': bounds, 'placement_layers': depths,
                         'vector_shapes': [], 'painted_polygons': sum(map(len, layers))}
        replacements = {}
        transform = matrix(bounds)
        for index, ((depth, previous, _), polygons) in enumerate(zip(places, layers)):
            if not polygons:
                extent, placement = (0, 0, 0, 0), b'\0'
            elif flat_faces and index < 2:
                extent, polygons, placement = bounds, faces[index], b'\0'
                assert len(polygons) == len(layers[index])
            else:
                extent, placement = VECTOR_BOUNDS, transform
            shape = encode_shape(extent, polygons)
            assert decode_shape(shape) == (extent, polygons)
            if shape not in new_shapes:
                new_shapes[shape] = next_id
                next_id += 1
            replacement = new_shapes[shape]
            replacements[depth] = struct.pack('<H', replacement) + placement
            mapping[slot]['vector_shapes'].append(replacement)
            previous_ids.add(previous)
        changed = bytearray(sprite[:4])
        for kind, offset, size in glyph_tags(sprite, 4):
            payload = sprite[offset:offset + size]
            if kind == 26:
                # Preserve placement depth and flags. The original matrix is an
                # identity with no following tags in this PlaceObject2 payload.
                assert size == 6 and payload[0] == 0x06 and payload[-1] == 0
                depth, = struct.unpack_from('<H', payload, 1)
                payload = payload[:3] + replacements[depth]
            changed.extend(tag(kind, payload))
        changed_sprites[sprite_id] = bytes(changed)

    # The atlas uses PlaceObject2 only inside these sprites. Keep legacy shapes
    # that are still referenced by any unchanged sprite or symbol table entry.
    assert not any(kind in (4, 26, 70) for kind, _ in blocks)
    retained_ids = {shape for sid, sprite in sprites.items() if sid not in changed_sprites
                    for _, shape, _ in placements(sprite)}
    for kind, payload in blocks:
        if kind not in (56, 76):
            continue
        entries, = struct.unpack_from('<H', payload)
        offset = 2
        for _ in range(entries):
            retained_ids.add(struct.unpack_from('<H', payload, offset)[0])
            offset = payload.index(0, offset + 2) + 1
        assert offset == len(payload)
    removed = previous_ids - retained_ids

    revised = bytearray(movie[:header_end])
    inserted = False
    for kind, payload in blocks:
        if kind == 32 and struct.unpack_from('<H', payload)[0] in removed:
            continue
        if kind == 39:
            identity, = struct.unpack_from('<H', payload)
            if identity in changed_sprites:
                if not inserted:
                    for shape, new_id in new_shapes.items():
                        revised.extend(tag(32, struct.pack('<H', new_id) + shape))
                    inserted = True
                payload = changed_sprites[identity]
        revised.extend(tag(kind, payload))
    if len(revised) > len(movie):
        raise ValueError(f'Original artwork exceeds the fixed GFX size by {len(revised) - len(movie):,} bytes')
    revised.extend(bytes(len(movie) - len(revised)))

    _, updated_blocks, updated_slots, updated_shapes, updated_sprites = atlas_parts(revised)
    assert slots == updated_slots
    assert [item for item in blocks if item[0] not in (32, 39)] == [
        item for item in updated_blocks if item[0] not in (32, 39)
    ]
    for identity, original in sprites.items():
        current = updated_sprites[identity]
        assert current == changed_sprites.get(identity, original)
        if identity in changed_sprites:
            assert current[:4] == original[:4]
            assert all(shape in updated_shapes for _, shape, _ in placements(current))
    return bytes(revised), mapping


def inject(source, output, artwork, report=None):
    if output.exists() or output.resolve() == source.resolve():
        raise ValueError('Provide a new archive path')
    output.parent.mkdir(parents=True, exist_ok=True)
    with source.open('rb') as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as src:
        movie, source_size = stream(src, ATLAS)
        capacity = 9421  # Scarlett's indexed compressed size.
        assert len(movie) == 28148 and source_size in (capacity, 9644)
        revised, mapping = replace_slot_artwork(movie, {int(slot): drawing for slot, drawing in artwork.items()})
        compressed = compress(revised, capacity)
        fd, name = tempfile.mkstemp(dir=output.parent, suffix='.partial')
        os.close(fd)
        partial = Path(name)
        try:
            shutil.copyfile(source, partial)
            with partial.open('r+b') as handle, mmap.mmap(handle.fileno(), 0) as destination:
                destination[ATLAS:ATLAS + source_size] = compressed.ljust(source_size, b'\0')
                assert stream(destination, ATLAS) == (revised, capacity)
                check_unchanged(src, destination, [(ATLAS, source_size)])
            os.replace(partial, output)
        finally:
            partial.unlink(missing_ok=True)
    verified = {'source_sha256': sha_file(source), 'output_sha256': sha_file(output),
                'movie_at': hex(ATLAS), 'raw_size': len(movie), 'compressed_size': capacity, 'slots': mapping}
    if report:
        report.write_text(json.dumps(verified, indent=2) + '\n', encoding='utf8')
    return verified


if __name__ == '__main__':
    cli = argparse.ArgumentParser(description=__doc__)
    for field in ('source', 'artwork', 'output', 'report'):
        cli.add_argument(field, type=Path)
    args = cli.parse_args()
    artwork = json.loads(args.artwork.read_text(encoding='utf8'))
    result = inject(args.source, args.output, artwork, args.report)
    print(result['output_sha256'], len(result['slots']), 'verified sprite slots')
