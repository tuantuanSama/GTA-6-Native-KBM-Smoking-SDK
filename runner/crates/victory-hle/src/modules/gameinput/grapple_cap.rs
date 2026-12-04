use super::{C_CAP, Patch, WORLD_HEIGHT, WORLD_WIDTH, lum, rgb};

pub(super) const KIND: u8 = 12;

// Simplified-Chinese localization 0xbd0f99db, "Escape the grapple".
// The title draws the localized text and the button as separate elements.
const ESCAPE: [u64; 13] = [
    0x200000000000,
    0x7e20f199bc7c4,
    0x7f21998d2c7e4,
    0x61fbffdfac32e,
    0x6fa09198bcfe4,
    0x69a3ed90ac984,
    0x6973fb9fadfec,
    0x6f7961dfbcd8f,
    0x3923fd8d3cfe4,
    0x5922b58d24fe4,
    0x4123f5ada4184,
    0x7f3b85fdb41e6,
    0x100018900e6,
];

fn label_at(
    pixel: &impl Fn(i32, i32) -> u32,
    left: i32,
    top: i32,
    width: i32,
    height: i32,
) -> bool {
    if left < 0 || top < 0 || left + width >= WORLD_WIDTH || top + height >= WORLD_HEIGHT {
        return false;
    }
    let mut overlap = [0u32; 4];
    let mut ink = [0u32; 4];
    for (row, &expected) in ESCAPE.iter().enumerate() {
        let mut observed = 0u64;
        for col in 0..52 {
            let (r, g, b) = rgb(pixel(
                left + (col * width + 25) / 51,
                top + (row as i32 * height + 6) / 12,
            ));
            if r.min(g).min(b) > 160 && r.max(g).max(b) - r.min(g).min(b) < 49 {
                observed |= 1 << col;
            }
        }
        for i in 0..4 {
            let mask = 0x1fffu64 << (i * 13);
            overlap[i] += (observed & expected & mask).count_ones();
            ink[i] += (observed & mask).count_ones() + (expected & mask).count_ones();
        }
        if row == 5 && (0..4).any(|i| 200 * overlap[i] < 50 * ink[i]) {
            return false;
        }
    }
    (0..4).all(|i| 200 * overlap[i] >= 68 * ink[i])
        && 200 * overlap.iter().sum::<u32>() >= 75 * ink.iter().sum::<u32>()
}

fn caption(pixel: &impl Fn(i32, i32) -> u32, x: i32, y: i32) -> bool {
    for width in [102, 100, 104, 98] {
        for height in [24, 22, 26] {
            for gap in [25, 27, 23, 21, 29] {
                for left in [x - width - gap, x + gap] {
                    if [-1, 0, 1]
                        .iter()
                        .any(|dy| label_at(pixel, left, y - height / 2 + dy, width, height))
                    {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn native_c(pixel: &impl Fn(i32, i32) -> u32, x: i32, y: i32, face: i32) -> bool {
    let mut error = 0;
    for (row, mask) in C_CAP.iter().enumerate() {
        for (col, &coverage) in mask.iter().enumerate() {
            let dark = lum(pixel(x + col as i32 - 5, y + row as i32 - 6)) < face - 70;
            if dark != (coverage >= b'8') {
                error += 1;
            }
        }
        if error > 25 {
            return false;
        }
    }
    error <= 25
}

fn sample(pixel: &impl Fn(i32, i32) -> u32, x: i32, y: i32, old: bool) -> Option<Patch> {
    let bg = pixel(x - 9, y - 5);
    let face = lum(bg);
    if face < 175
        || [(-9, 5), (9, 5), (9, -5)]
            .iter()
            .any(|&(dx, dy)| lum(pixel(x + dx, y + dy)).abs_diff(face) > 21)
    {
        return None;
    }
    let overlay = old
        && [(-3, -5), (-3, -3), (-3, -2)].iter().all(|&(dx, dy)| {
            let (r, g, b) = rgb(pixel(x + dx, y + dy));
            b - r > 85 && g - r > 55 && b - g > 20
        });
    if !(overlay || native_c(pixel, x, y, face)) || !caption(pixel, x, y) {
        return None;
    }
    Some(Patch {
        x,
        y,
        kind: KIND,
        bg,
        fg: 0x15202a,
    })
}

pub(super) fn find(pixel: &impl Fn(i32, i32) -> u32, previous: Option<Patch>) -> Option<Patch> {
    if let Some(p) = previous.filter(|p| p.kind == KIND)
        && let Some(p) = sample(pixel, p.x, p.y, true)
    {
        return Some(p);
    }
    // Candidate caps have a near-flat white face and a dark left stroke.
    // Walking dark-to-light stroke edges avoids OCR work on scene scenery.
    for y in (18..WORLD_HEIGHT - 18).step_by(2) {
        for x in (20..WORLD_WIDTH - 20).step_by(2) {
            if lum(pixel(x - 4, y)) > 94
                || lum(pixel(x + 2, y)) < 180
                || lum(pixel(x - 9, y - 5)) < 180
                || lum(pixel(x + 9, y + 5)) < 180
                || lum(pixel(x - 15, y)) > 130
            {
                continue;
            }
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if let Some(p) = sample(pixel, x + dx, y + dy, false) {
                        return Some(p);
                    }
                }
            }
        }
    }
    None
}

pub(super) fn paint(p: Patch, x: i32, y: i32) -> u32 {
    // Keep the native button rim and fill only the face. Dark borders preserve
    // the mouse silhouette on both pressed and idle backgrounds.
    const MOUSE: [&[u8; 12]; 16] = [
        b"....####....",
        b"..##LLRR##..",
        b".#LLL#RRRR#.",
        b".#LLL#RRRR#.",
        b"#LLLL#RRRRR#",
        b"#LLLL#RRRRR#",
        b"#LLLL#RRRRR#",
        b"############",
        b"#RRRRRRRRRR#",
        b"#RRRRRRRRRR#",
        b"#RRRRRRRRRR#",
        b".#RRRRRRRR#.",
        b".#RRRRRRRR#.",
        b"..#RRRRRR#..",
        b"...##RR##...",
        b".....##.....",
    ];
    let ink = MOUSE
        .get((y + 8) as usize)
        .and_then(|r| r.get((x + 6) as usize));
    0xff000000
        | match ink {
            Some(b'#') => p.fg,
            Some(b'L') => 0x52b9f2,
            Some(b'R') => 0xf0f3f4,
            _ => p.bg,
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Independently rendered at HUD text size; the recognition template was
    // sampled from a different raster size. Each bit represents one lit pixel.
    const ESCAPE_HUD: [u128; 25] = [
        0x183800e00e020400000f038,
        0x383801f00e0e0e7f800f038,
        0x3838073c0c071c7f81ff838,
        0x7ffc381e0f1e039c7f81ffc38,
        0x7ffc787eefff878c7381e1efe,
        0x700eff7fffbf8fff7380e0cfe,
        0x700fff03080e0ffe7387ffc38,
        0x73ffb833b90e0c067f87ffe38,
        0x73ffb839f38e0c067f87ffc38,
        0x73ff383b3b0e0c067f861c038,
        0x738e383a1b3e0c0673871c038,
        0x738ef83fffbf0e06739fffe78,
        0x738efe39f13f8ffe739fffe7e,
        0x73deff00600f8fff73871c07e,
        0x73fe3f3fff8e039c7f87ffc3e,
        0x3ffe383fff8e03987f87ffe38,
        0x3f0e3831398e039c7f87ffc38,
        0x7f0e3833998e139c73861c038,
        0xe00e3837fd8e339c71801c038,
        0xe00e3837f98f339e71c01c038,
        0xf01e383e018fbf8f71c01fc3e,
        0xfffc3e3e018f3f8779c01fc3e,
        0x7ff81e0000001f027dc007c1e,
        0x3c8000000,
        0x0,
    ];
    const BOUND_HUD: [u128; 25] = [
        0x318010000e08020400000f038,
        0x3b80387f8e1c0e0e7f800f038,
        0xffff387f8e1c071c7f81ff838,
        0xffff1c7fff8e039c7f81ffc38,
        0x7fffcc73ff8e078c7381e1efe,
        0x7fffce738e070fff7380e0cfe,
        0x73ceff3b8e730ffe7387ffc38,
        0x718e7e3b8e3f8c067f87ffe38,
        0x7ffe7e3bbfbf8c067f87ffc38,
        0x7ffe383bbf9f0c067f861c038,
        0x738e3c1fbf9c0c0673871c038,
        0x7ffe1c3b8e0e0e06739fffe78,
        0x73ce1e3b8e0f0ffe739fffe7e,
        0x100efe739f3f0fff73871c07e,
        0xfffffe73ffff039c7f87ffc3e,
        0x1ffff0073ffc303987f87ffe38,
        0xbe9f00738700039c7f87ffc38,
        0x1c1ce073873c139c73861c038,
        0x1c38fe7f873fb39c71801c038,
        0x1c30ff7f839fb39e71c01c038,
        0x1f800e1b83c03f8f71c01fc3e,
        0xf80000381c03f8779c01fc3e,
        0x380801f027dc007c1e,
        0x3c8000000,
        0x0,
    ];

    fn hud(
        row_masks: &[u128; 25],
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        side: i32,
        show_c: bool,
    ) -> u32 {
        let (dx, dy) = (x - cx, y - cy);
        let left = if side < 0 { -126 } else { 24 };
        if (left..left + 101).contains(&dx) && (-12..=12).contains(&dy) {
            return if (row_masks[(dy + 12) as usize] >> (dx - left)) & 1 != 0 {
                0xeeeeee
            } else {
                0x181818
            };
        }
        if !(-14..=14).contains(&dx) || !(-12..=12).contains(&dy) {
            return 0x181818;
        }
        if show_c && (-5..=5).contains(&dx) && (-6..=4).contains(&dy) {
            return if C_CAP[(dy + 6) as usize][(dx + 5) as usize] >= b'8' {
                0x141414
            } else {
                0xf0f0f0
            };
        }
        0xf0f0f0
    }

    #[test]
    fn grapple_cap_requires_caption_and_c_and_expires() {
        for (cx, cy, side) in [(1859, 1037, -1), (643, 575, 1)] {
            let original = |x, y| hud(&ESCAPE_HUD, x, y, cx, cy, side, true);
            let found = find(&original, None).expect("escape caption beside native C");
            assert_eq!((found.x, found.y), (cx, cy));
            let rendered = |x, y| {
                let (dx, dy) = (x - cx, y - cy);
                if (-9..9).contains(&dx) && (-9..9).contains(&dy) {
                    paint(found, dx, dy) & 0xffffff
                } else {
                    original(x, y)
                }
            };
            assert_eq!(
                find(&rendered, Some(found)).map(|p| (p.x, p.y)),
                Some((cx, cy))
            );
            assert!(
                find(
                    &|x, y| hud(&BOUND_HUD, x, y, cx, cy, side, true),
                    Some(found)
                )
                .is_none()
            );
            assert!(
                find(
                    &|x, y| hud(&ESCAPE_HUD, x, y, cx, cy, side, false),
                    Some(found)
                )
                .is_none()
            );
            assert!(find(&|_, _| 0, Some(found)).is_none());
        }
    }
}
