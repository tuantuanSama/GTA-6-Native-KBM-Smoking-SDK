"""Draw the keyboard and mouse glyphs from authored polygon geometry."""

import argparse
from dataclasses import dataclass, field
import json
from math import hypot
from pathlib import Path
import zipfile


INK = (21, 28, 35, 255)
EDGE = (91, 112, 123, 255)
FACE = (242, 249, 250, 255)
ACTIVE = (77, 229, 195, 255)
SHADOW = (10, 16, 22, 218)

# Hand-drawn stroke alphabet. Coordinates are on a 4 by 6 design grid.
STROKES = {
    "A": "06 02 20 42 46|04 44", "B": "06 00 30 41 42 33 03|33 44 45 36 06",
    "C": "41 30 10 01 05 16 36 45", "D": "06 00 20 42 44 26 06",
    "E": "40 00 06 46|03 33", "F": "40 00 06|03 33", "G": "41 30 10 01 05 16 36 45 43 23",
    "H": "00 06|40 46|03 43", "I": "00 40|20 26|06 46", "J": "10 40 45 36 16 05 04",
    "K": "00 06|40 03 46", "L": "00 06 46", "M": "06 00 23 40 46",
    "N": "06 00 46 40", "O": "10 30 41 45 36 16 05 01 10",
    "P": "06 00 30 41 42 33 03", "Q": "10 30 41 45 36 16 05 01 10|34 46",
    "R": "06 00 30 41 42 33 03|23 46", "S": "41 30 10 01 02 13 33 44 45 36 16 05",
    "T": "00 40|20 26", "U": "00 05 16 36 45 40", "V": "00 15 26 35 40",
    "W": "00 16 23 36 40", "X": "00 46|40 06", "Y": "00 23 40|23 26",
    "Z": "00 40 06 46", "0": "10 30 41 45 36 16 05 01 10|15 31",
    "1": "11 20 26|16 36", "2": "01 10 30 41 42 06 46", "3": "00 30 41 42 33 13|33 44 45 36 06",
    "4": "30 04 44|30 36", "5": "40 00 03 33 44 45 36 16 05",
    "6": "41 30 10 01 05 16 36 45 44 33 03", "7": "00 40 16",
    "8": "10 30 41 42 33 13 02 01 10|13 04 05 16 36 45 44 33",
    "9": "43 13 02 01 10 30 41 45 36 16 05",
    "~": "02 11 32 41", "`": "11 22", "-": "03 43", "+": "03 43|21 25",
    ".": "25 26", ",": "25 16", "/": "40 06", "\\": "00 46",
    "[": "30 10 16 36", "]": "10 30 36 16", "=": "02 42|04 44",
    ";": "21 22|24 15", "'": "21 22", "?": "01 10 30 41 42 23 24|26 26",
}


@dataclass
class Art:
    width: int
    height: int
    polygons: list = field(default_factory=list)

    def fill(self, color, points):
        self.polygons.append((color, tuple(points)))

    def line(self, color, start, end, width):
        x, y = start
        xx, yy = end
        dx, dy = xx - x, yy - y
        length = hypot(dx, dy)
        if length == 0:
            self.fill(color, ((x - width/2, y - width/2), (x + width/2, y - width/2),
                              (x + width/2, y + width/2), (x - width/2, y + width/2)))
            return
        ux, uy = dx * width / (2 * length), dy * width / (2 * length)
        self.fill(color, ((x-ux-uy, y-uy+ux), (xx+ux-uy, yy+uy+ux),
                          (xx+ux+uy, yy+uy-ux), (x-ux+uy, y-uy-ux)))

    def stroke(self, color, points, width):
        # Split loops at opposite corners to keep each filled contour hole-free.
        if len(points) > 3 and points[0] == points[-1]:
            middle = len(points) // 2
            self.stroke(color, points[:middle + 1], width)
            self.stroke(color, points[middle:], width)
            return
        if len(points) == 2:
            self.line(color, *points, width)
            return
        directions = []
        for (x,y), (xx,yy) in zip(points, points[1:]):
            length = hypot(xx-x, yy-y)
            directions.append(((xx-x)/length, (yy-y)/length))
        side_a, side_b = [], []
        radius = width / 2
        for i, (x,y) in enumerate(points):
            dx,dy = directions[min(i, len(directions) - 1)]
            ax,ay = directions[max(0, i - 1)]
            # A short miter at interior joints retains the angular legend.
            factor = min(1.20, 1 / max(0.83, 1 + dx*ax + dy*ay))
            x_offset = -(dy+ay)*radius*factor
            y_offset = (dx+ax)*radius*factor
            if i == 0:
                x,y = x-dx*radius,y-dy*radius
            elif i == len(points)-1:
                x,y = x+dx*radius,y+dy*radius
            side_a.append((x+x_offset,y+y_offset))
            side_b.append((x-x_offset,y-y_offset))
        self.fill(color, side_a + list(reversed(side_b)))

    def normalized(self):
        return [(color, [(round(x / self.width, 6), round(y / self.height, 6)) for x, y in points])
                for color, points in self.polygons]

    def svg(self):
        def element(color, points):
            hex_color = '#' + ''.join(f'{c:02x}' for c in color[:3])
            coords = ' '.join(f'{x:.3f},{y:.3f}' for x, y in points)
            return f'<polygon fill="{hex_color}" fill-opacity="{color[3]/255:.4f}" points="{coords}"/>'
        body = ''.join(element(color, points) for color, points in self.polygons)
        return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{self.width}" '
                f'height="{self.height}" viewBox="0 0 {self.width} {self.height}">{body}</svg>\n')


def chamfer(x, y, w, h, c):
    return ((x+c,y), (x+w-c,y), (x+w,y+c), (x+w,y+h-c),
            (x+w-c,y+h), (x+c,y+h), (x,y+h-c), (x,y+c))


def legend(art, text, y=12.5):
    units = 5.7 * len(text) - 1.7
    scale = min(2.2, (art.width - 8) / (units + 0.9))
    left = (art.width - units * scale) / 2
    for index, letter in enumerate(text):
        for part in STROKES[letter].split('|'):
            points = [(left + (5.7*index + int(pair[0])) * scale, y + (int(pair[1])-3) * scale)
                      for pair in part.split()]
            art.stroke(INK, points, scale * 0.90)


def arrow(art, origin, direction, size, color):
    ox, oy = origin
    dx, dy = direction
    art.fill(color, tuple((ox + dx*v - dy*u, oy + dy*v + dx*u) for u, v in (
        (0,size), (size*.79,-size*.1), (size*.28,-size*.1),
        (size*.28,-size*.82), (-size*.28,-size*.82), (-size*.28,-size*.1), (-size*.79,-size*.1))))


def keyboard(label):
    label = label.upper()
    wide = {"ESC": 44, "TAB": 44, "CTRL": 56, "SHIFT": 64, "ENTER": 66,
            "BACK": 58, "ALT": 44, "CAPS": 52, "DEL": 43, "HOME": 56,
            "END": 43, "PGUP": 57, "PGDN": 57, "INS": 43, "SPACE": 68}
    art = Art(wide.get(label, 38 if len(label) > 1 and label not in DIRECTIONS else 30), 27)
    w = art.width
    art.fill(SHADOW, chamfer(0.5, 1, w-1, 25.5, 4))
    art.fill(EDGE, chamfer(1.7, 1.1, w-3.4, 23.8, 3.5))
    art.fill(FACE, chamfer(2.5, 1.4, w-5, 20.4, 3))
    if label in DIRECTIONS:
        arrow(art, (w/2, 11.8), DIRECTIONS[label], 7, INK)
    elif label == 'SPACE':
        art.line(INK, (w/2 - 14, 9), (w/2 - 14, 14), 1.9)
        art.line(INK, (w/2 - 14, 14), (w/2 + 14, 14), 1.9)
        art.line(INK, (w/2 + 14, 14), (w/2 + 14, 9), 1.9)
    else:
        legend(art, label, 11.8)
    return art


DIRECTIONS = {"UP": (0,-1), "DOWN": (0,1), "LEFT": (-1,0), "RIGHT": (1,0)}
MOUSE_PARTS = ("left", "right", "middle", "wheel_up", "wheel_down", "side_1", "side_2", "move")
MOUSE_VARIANTS = ("move_x", "move_y", "move_xy", "move_left", "move_right",
                  "middle_idle", "left_idle", "right_idle", "both")


def mouse(part):
    if part not in MOUSE_PARTS and part not in MOUSE_VARIANTS:
        raise ValueError(f"Unknown mouse control {part!r}")
    direction = -1 if part == 'wheel_up' else (1 if part == 'wheel_down' else 0)
    horizontal = part in ('move', 'move_x', 'move_xy', 'move_left', 'move_right')
    vertical = part in ('move_y', 'move_xy')
    art = Art(43 if horizontal else 31, 47 if vertical else (35 if direction else 30))
    offset_x = 6 if horizontal else 0
    offset_y = 9 if vertical else (7 if direction < 0 else 0)

    def fill(color, points):
        art.fill(color, [(x+offset_x, y+offset_y) for x,y in points])

    fill(SHADOW, ((7,2),(12,0.5),(19,0.5),(24,2),(27,7),(27,20),(24,25),(20,28),(11,28),(7,25),(4,20),(4,7)))
    fill(FACE, ((8,3),(13,1.9),(18,1.9),(23,3),(25.4,7),(25.4,19),(23.5,23.8),
                (19.4,26),(11.6,26),(7.5,23.8),(5.6,19),(5.6,7)))
    fill(INK, ((5.6,12.3),(25.4,12.3),(25.4,13.8),(5.6,13.8)))
    fill(ACTIVE if part in ('left', 'both') else FACE, ((8,3),(12.9,1.9),(12.9,12.3),(5.6,12.3),(5.6,7)))
    fill(ACTIVE if part in ('right', 'both') else FACE, ((18.1,1.9),(23,3),(25.4,7),(25.4,12.3),(18.1,12.3)))
    fill(INK, chamfer(12.9, 3, 5.2, 8.2, 1.5))
    if part in ('middle', 'wheel_up', 'wheel_down'):
        fill(ACTIVE, chamfer(14.05, 4, 2.9, 6, 0.9))
    if part in ('side_1', 'side_2'):
        for index in (1, 2):
            fill(ACTIVE if part[-1] == str(index) else INK, chamfer(2.5, 13 + index*3.1, 4.5, 2.6, 0.8))
    if direction:
        y = 4.3 if direction < 0 else 30.6
        arrow(art, (15.5, y), (0, direction), 4.2, INK)
        arrow(art, (15.5, y), (0, direction), 3.2, ACTIVE)
    if horizontal:
        for x, sign in ((4.4, -1), (38.6, 1)):
            if (part, sign) not in (('move_left', 1), ('move_right', -1)):
                arrow(art, (x, offset_y + 16), (sign, 0), 4, ACTIVE)
    if vertical:
        for y, sign in ((5.3, -1), (41.7, 1)):
            arrow(art, (art.width / 2, y), (0, sign), 4, ACTIVE)
    return art


def direction_group(name):
    group, _, active = name.partition('_')
    labels = ('UP','LEFT','DOWN','RIGHT') if group == 'arrows' else ('W','A','S','D')
    art = Art(82, 52)
    for label, (x, y) in zip(labels, ((28, 0), (0, 25), (28, 25), (56, 25))):
        cap = keyboard(label)
        active_labels = {
            'horizontal': ('A', 'D', 'LEFT', 'RIGHT'),
            'vertical': ('W', 'S', 'UP', 'DOWN'),
        }.get(active, (active.upper(),))
        for color, points in cap.polygons:
            fill = ACTIVE if color == FACE and label in active_labels else color
            art.fill(fill, [(x + a*26/cap.width, y+b*25/cap.height) for a,b in points])
    return art


def glyph(name):
    if name.startswith('mouse_'):
        return mouse(name.removeprefix('mouse_'))
    if name.startswith(('arrows_', 'wasd_')):
        return direction_group(name)
    return keyboard(name)


def glyphs():
    keys = list('ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789') + [f'F{i}' for i in range(1, 13)]
    keys += ['ESC','TAB','CTRL','SHIFT','ALT','CAPS','ENTER','SPACE','BACK','DEL','HOME','END',
             'PGUP','PGDN','INS','UP','DOWN','LEFT','RIGHT','~','`','-','+','.',',','/','\\','[',']','=',';',"'"]
    groups = [f'arrows_{side}' for side in ('up','left','down','right','all','horizontal','vertical')]
    groups += [f'wasd_{letter}' for letter in ('w','a','s','d','all','horizontal','vertical')]
    return {**{key:keyboard(key) for key in keys},
            **{f'mouse_{part}':mouse(part) for part in (*MOUSE_PARTS, *MOUSE_VARIANTS)},
            **{name:direction_group(name) for name in groups}}


def raster(art, height):
    from PIL import Image, ImageDraw
    scale = 4 * height / art.height
    large = Image.new("RGBA", (round(art.width*scale), height*4))
    draw = ImageDraw.Draw(large)
    for color, points in art.polygons:
        draw.polygon([(round(x*scale), round(y*scale)) for x,y in points], fill=color)
    return large.resize((round(art.width*height/art.height), height), Image.Resampling.LANCZOS)


def save_preview(arts, preview):
    from PIL import Image, ImageDraw, ImageFont
    font_path = Path("C:/Windows/Fonts/msyh.ttc")
    font = lambda size: ImageFont.truetype(str(font_path), size) if font_path.is_file() else ImageFont.load_default()
    img = Image.new("RGB", (1080, 704), (16, 24, 29))
    draw = ImageDraw.Draw(img)
    pale = (234, 244, 247)
    muted = (159, 182, 193)
    draw.text((40, 27), "原创键鼠键帽", fill=pale, font=font(34))
    draw.text((40, 76), "原生矢量图标   ·   键盘和鼠标", fill=muted, font=font(17))
    draw.line((40, 116, 1040, 116), fill=(64, 86, 94), width=1)
    draw.text((40, 138), "键盘", fill=pale, font=font(21))
    rows = [
        list('1234567890'), list('QWERTYUIOP'), list('ASDFGHJKL'), list('ZXCVBNM'),
        ['ESC','TAB','CTRL','SHIFT','ENTER','SPACE','BACK','~'],
        ['LEFT','UP','DOWN','RIGHT','ALT','DEL','F1','F2','F12'],
    ]
    for j, row in enumerate(rows):
        x, y = 40, 180+j*59
        for key in row:
            part = raster(arts[key], 36 if j == 4 else 41)
            img.paste(part, (x,y), part)
            x += part.width + 14
    draw.line((726, 145, 726, 532), fill=(64,86,94), width=1)
    draw.text((762, 138), "鼠标", fill=pale, font=font(21))
    names = ['左键','右键','中键','滚轮上','滚轮下','侧键 1','侧键 2','移动']
    for index, (key, name) in enumerate(zip(MOUSE_PARTS, names)):
        x, y = 768+(index%2)*139, 182+(index//2)*88
        part = raster(arts[f'mouse_{key}'], 43)
        img.paste(part, (x,y), part)
        draw.text((x+max(48, part.width+8), y+11), name, fill=pale, font=font(15))
    draw.line((40, 570, 1040, 570), fill=(64,86,94), width=1)
    draw.text((40, 591), "游戏内小尺寸预览", fill=muted, font=font(17))
    for i, background in enumerate(((4, 13, 17), (106, 121, 127))):
        x, y = 266+i*389, 592
        draw.rectangle((x, y, x+364, y+55), fill=background)
        x += 18
        for key in ['CTRL','F','X','SPACE','mouse_left','mouse_wheel_up','mouse_wheel_down']:
            part = raster(arts[key], 22)
            img.paste(part, (x,y+15), part)
            x += part.width + 13
    img.save(preview)


def save_artwork(directory, slots):
    arts = glyphs()
    archive = directory / '原创键鼠键帽.zip'
    preview = directory / '原创键鼠键帽预览.png'
    with zipfile.ZipFile(archive, mode='w', compression=zipfile.ZIP_DEFLATED) as output:
        import io
        punctuation = {'~':'tilde', '`':'grave', '-':'minus', '+':'plus', '.':'dot', ',':'comma',
                       '/':'slash', '\\':'backslash', '[':'left_bracket', ']':'right_bracket',
                       '=':'equal', ';':'semicolon', "'":'apostrophe'}
        for name, art in arts.items():
            stem = punctuation.get(name, name.lower())
            output.writestr(f'svg/{stem}.svg', art.svg())
            png = io.BytesIO()
            raster(art, 128).save(png, format='PNG')
            output.writestr(f'png/{stem}.png', png.getvalue())
        output.writestr('README.txt', f'{len(arts)} original keyboard and mouse glyphs.\n'
                         'Every glyph is drawn from polygon geometry in original_keycaps.py.\n')
    save_preview(arts, preview)
    if slots:
        mapping = json.loads(slots.read_text(encoding='utf-8'))
        output = {str(slot): glyph(name).normalized() for slot, name in mapping.items()}
        for polygons in output.values():
            assert all(0 <= x <= 1 and 0 <= y <= 1 for _, vertices in polygons for x,y in vertices)
        (directory / 'original-keycap-vectors.json').write_text(
            json.dumps(output, separators=(',', ':')) + '\n', encoding='utf-8')
    print(f'{len(arts)} glyphs, {archive}, {preview}')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('directory', type=Path)
    parser.add_argument('--slots', type=Path)
    args = parser.parse_args()
    args.directory.mkdir(parents=True, exist_ok=True)
    save_artwork(args.directory, args.slots)
