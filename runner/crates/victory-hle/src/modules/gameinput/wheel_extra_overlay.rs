use std::ptr::{null, null_mut};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::thread;
use std::time::Duration;
#[path = "menu_page_caps.rs"]
mod menu_page_caps;
#[path = "grapple_cap.rs"]
mod grapple_cap;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const SLOTS:[(i32,i32);8]=[(960,255),(1191,365),(1251,526),(1191,688),(960,798),(729,688),(669,526),(729,365)];
const DROP:[u32;12]=[0x0208000,0x1f087fe,0x1f0807e,0x1fde060,0x1fc87fe,0x1fc8060,0x1858fff,0x1fdefff,0x0308118,0x1fe830c,0x1fe87fe,0x030ec3e];
const G: [[u8; 11]; 10] = [
    *b"004beffda20", *b"09ffebcfff3", *b"5ff80003efb", *b"cfc00000220",
    *b"ef900177777", *b"ef9002fffff", *b"bfd000449ff", *b"5ff90001aff",
    *b"08ffebcfffd", *b"004aeffea50",
];
const OFF:u8=0;
static PAINTED:AtomicU8=AtomicU8::new(OFF);
static FOOT_PROMPTS: Mutex<Option<(usize, Layer, std::time::Instant, FootPrompts)>> = Mutex::new(None);
pub(super) fn painted()->u8 {PAINTED.load(Ordering::Acquire)}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct FootPrompts {
    pub vehicle_menu: bool,
    pub smash_window: bool,
    pub smoking: bool,
    pub drop: bool,
    pub drop_disabled: bool,
    pub throw_item: bool,
    pub throw_into_bin: bool,
    pub shop: bool,
    pub gun_shop: bool,
    pub shop_return: bool,
    pub stranger: bool,
}

impl FootPrompts {
    pub(super) fn can_put_down(self) -> bool {
        self.drop && !self.drop_disabled && !self.smoking
    }
}

pub(super) fn foot_prompts(window: usize, layer: Layer) -> Option<FootPrompts> {
    FOOT_PROMPTS.lock().unwrap_or_else(|e| e.into_inner())
        .filter(|(hwnd, sampled, read, _)| *hwnd == window && *sampled == layer && read.elapsed() <= Duration::from_millis(100))
        .map(|(_, _, _, prompts)| prompts)
}

#[cfg(test)]
pub(super) fn check_frame(p:&impl Fn(i32,i32)->u32)->u8{
    let drop=drop_at(p,None);let pair=slot_pair(p,&[None;3]);
    let mut locked=[drop,None,None];
    if let Some([a,b])=pair{locked[1]=Some(a);locked[2]=Some(b)}
    let composite=|x:i32,y:i32|{
        for pt in locked.into_iter().flatten(){
            let(w,h)=size(pt);let(dx,dy)=(x-pt.x,y-pt.y);
            if (0..w).contains(&(dx+w/2))&&(0..h).contains(&(dy+h/2)){
                let col=paint(pt,dx,dy);if col>>24!=0{return col&0xffffff}
            }
        }
        p(x,y)
    };
    assert_eq!(drop_at(&composite,locked[0]).is_some(),drop.is_some());
    assert_eq!(slot_pair(&composite,&locked).is_some(),pair.is_some());
    u8::from(drop.is_some())|if pair.is_some(){6}else{0}
}

fn rgb(v:u32)->(i32,i32,i32){(((v>>16)&255) as i32,((v>>8)&255) as i32,(v&255) as i32)}
fn lum(v:u32)->i32{let(r,g,b)=rgb(v);(r+2*g+b)/4}
fn blend(base:u32,ink:u32, weight:u32)->u32{
    let mut out=0xff000000;
    for s in [0,8,16]{out|=((((base>>s)&255)*(16-weight)+((ink>>s)&255)*weight)/16)<<s}
    out
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
struct Patch {x:i32,y:i32,kind:u8,bg:u32,fg:u32}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Layer {
    Wheel,
    Settings,
    OnFoot,
    WorldThrow,
}

const HELD_DROP_E: u8 = 5;
const SHOP_DELI: u8 = 6;
const SHOP_RETURN: u8 = 8;
const SMASH_WINDOW: u8 = 9;
const SMASH_LABEL: [u64; 13] = [0,0,0x3ff9fde,0x300804c,0x1c60044,0x3199f44,
    0x1ff195c,0x1091b56,0x17d1b56,0x1290c54,0x179005c,0x1050044,0x1ff1fc4];
const C_CAP: [[u8; 11]; 11] = [
    *b"0029fffe810", *b"029ffccfff2", *b"2df900009f5", *b"8ff20000000",
    *b"cfe00000000", *b"efe00000000", *b"cfe00000000", *b"8ff20000000",
    *b"2df900009f5", *b"029ffccfff2", *b"0029fffe810",
];

fn smash_window_cap(pixel: &impl Fn(i32, i32) -> u32) -> Option<Patch> {
    // This world-space prompt can move with the vehicle. Sample its crime badge,
    // key face and action text; exclude the letter that this overlay replaces.
    let red = |x, y| {
        let (r,g,b)=rgb(pixel(x,y));
        r > 118 && r-g > 64 && r-b > 60
    };
    for y in 15..WORLD_HEIGHT-15 {
        for x in 16..WORLD_WIDTH-115 {
            if !red(x+38,y) || !red(x+45,y+3) { continue; }
            let face = pixel(x-10,y-7);
            let light = lum(face);
            if light > 178 && [(10,-7),(-10,6),(10,6)].iter().all(|&(dx,dy)|
                lum(pixel(x+dx,y+dy)).abs_diff(light) < 29)
                && matches_label(pixel,x,y,28,57,SMASH_LABEL) {
                return Some(Patch { x,y,kind:SMASH_WINDOW,bg:face,fg:0x162025 });
            }
        }
    }
    None
}
const RETURN_LABEL: [u64; 13] = [0, 0xffe3010, 0xffe1f30, 0xc020120, 0xc023f00, 0xdf22100, 0xd923738, 0xd921da0, 0xdf219a0, 0xc023ea0, 0xc022230, 0xffe7fd8, 0xc027f00];
const BIN_THROW_LABEL: [u64; 13] = [0, 0xfd21f30, 0xf721f30, 0x9f71378, 0x5671178, 0x52271b0, 0x5660030, 0x9ff3ff8, 0x9231138, 0x9621a30, 0xfd20e30, 0x19a3fb0, 0x1032098];
const BIN_DROP: [u32; 13] = [0x3fe10f, 0xed6f, 0xffe0c43, 0x607dfb, 0xf6f7c23, 0x1cef2627, 0x13efa7e7, 0x76fbea7, 0x146fd8b7, 0x116fdab7, 0x1f6fbc97, 0x1f6f669b, 0x1f6f42c3];
const BIN_HELD_THROW: [u32; 13] = [0x1f00708c, 0x4c023, 0xeb4de27, 0xa445222, 0xaff13f9, 0xa447123, 0x644002e, 0xafe3f62, 0xa673179, 0xa649320, 0xae41ea1, 0xfb41e23, 0x121e73b3];
const DIM_PUT_DOWN: [u32; 13] = [0,0xc60,0xffe0440,0x607df8,0x607c20,0xe02620,0x1e027e0,0x7603ea0,0x46018a0,0x6018b0,0x603c90,0x606698,0x6042c0];
const THROW_ALT: [u32; 13] = [0,0x40020,0xeb41e20,0xa441220,0xaff13f8,0xa447120,0x6440020,0xafe3f60,0xa673178,0xa641320,0xae41e20,0xfb41e20,0x21e73b0];
const BIN_THROW_ALT: [u64; 13] = [0,0xeb41e20,0xea41e20,0xafe12f8,0xafe13f8,0xa447120,0xa4c0020,0xafe3f78,0xa663330,0xae41620,0xea40c20,0x2347f20,0x21661b0];
const PATCH_COUNT: usize = 3;
const DELI: [u32; 13] = [0, 0x400840, 0xe009f8, 0x1b83e00, 0xf4e2990, 0xbfe2df0, 0x2082ff0, 0x3f83c40, 0x30827f8, 0x7f86360, 0x3c80000, 0x37c24b0, 0x43c6d90];
const GOODS: [u32; 13] = [0, 0x3f826c0, 0x3f81e60, 0x2084770, 0x3f87e40, 0x3f80040, 0x3fe0, 0xfbe3fe0, 0xcb23320, 0x8b23320, 0x8b20d80, 0xfbe78f0, 0x8b20010];
const THROW: [u32; 13] = [0, 0xe941e20, 0xea41e20, 0xafe1278, 0xaff13f8, 0x64471a0, 0xe6c0020, 0xaff3f78, 0xa663338, 0xa641e20, 0xea40c20, 0x2943f20, 0x21261b0];
const PUT_DOWN: [u32; 13] = [0, 0xffe0c40, 0xffe05f8, 0x607df8, 0x602620, 0x1e026e0, 0x3e03fa0, 0x66018b0, 0x46018b0, 0x601890, 0x603c90, 0x6066d8, 0];
const HELD_PUT_DOWN: [u32; 13] = [0, 0xc60, 0xffe0c40, 0x607df8, 0x607c20, 0xe02620, 0x3e027e0, 0x7603ea0, 0x46018b0, 0x6018b0, 0x603c90, 0x606698, 0x6042c0];
const AIM_WEAPON: [u64; 13] = [0, 0x3ef0af83623270, 0x36912002267f70, 0x3690200ff67f50, 0x3ef1ffc3343270, 0x19802003380050, 0x7ff8228fe87f50, 0xc606e83244970, 0x1830628fe47f50, 0x7ef84283246b70, 0x36935e83264970, 0x3ef1cfcfe27f10, 0x36918000204100];
const STRANGER: [u64; 13] = [0x800400000, 0x800487ff0, 0x8004c1890, 0x180ffc08d0, 0x1800467e50, 0x1c00424250, 0x3c00c14290, 0x3407fc7e90, 0x66004162d0, 0xc3005f4250, 0x1c180407e10, 0x380cffe7e10, 0];

fn matches_label(pixel: &impl Fn(i32, i32) -> u32, x: i32, y: i32, width: i32, left: i32, mask: impl IntoIterator<Item = u64>) -> bool {
    let mut ink = 0;
    let mut match_ink = 0;
    let mut excess = 0;
    for (row, pattern) in mask.into_iter().enumerate() {
        for column in 0..width {
            let marked = pattern & (1 << column) != 0;
            let bright = lum(pixel(x + left + 2 * column, y - 12 + 2 * row as i32)) > 174;
            ink += u32::from(marked);
            match_ink += u32::from(marked && bright);
            excess += u32::from(!marked && bright);
        }
    }
    match_ink * 100 >= ink * 77 && excess * 100 <= ink * 43
}
const E: [[u8; 9]; 10] = [
    *b"9ffffffff", *b"effffffff", *b"eff000000", *b"eff000000", *b"effffffe0",
    *b"effffffe0", *b"eff000000", *b"eff000000", *b"effffffff", *b"9ffffffff",
];

// The gun dealer offers the catalogue and a greeting on adjacent lines.
// Match both captions so the convenience-store and ordinary NPC prompts keep their bindings.
const GUN_CATALOGUE: [u64; 13] = [
    0, 0x2100800000000080, 0x21409f0060f3c29f, 0x3900981fe0924080, 0x210fd80030f3c7ff,
    0x21c4d800302600c0, 0x3904ff3ff0660088, 0x807833001ffe0b9, 0x3fc303300061c0b9,
    0x16030317fdf3e189, 0x21c39f1000d24509, 0x21478f100092453b, 0xf0cc11f00f3c70f,
];
const GREET: [u64; 13] = [
    0, 0, 0xf8c7f30, 0x8044060, 0xc3e4010, 0x6244f90, 0x6364d90, 0xfb24890, 0x63e4990,
    0x6184f90, 0x63c4090, 0x6264010, 0x3027010,
];

fn gun_dealer(pixel: &impl Fn(i32, i32) -> u32) -> bool {
    (1840..=1900).any(|x| (810..=986).any(|y| {
        let face = lum(pixel(x-9, y-6));
        face > 182 && lum(pixel(x+9,y+5)).abs_diff(face) < 18
            && lum(pixel(x,y)) < face - 55 && lum(pixel(x-15,y)) < face - 35
            && matches_label(pixel, x, y, 62, -158, GUN_CATALOGUE)
            && (48..=56).any(|dy| matches_label(pixel, x, y + dy, 28, -85, GREET))
    }))
}

fn action_prompts(
    layer: Layer, pixel: &impl Fn(i32, i32) -> u32, old: &[Option<Patch>; PATCH_COUNT],
) -> (FootPrompts, [Option<Patch>; PATCH_COUNT]) {
    if layer == Layer::Settings {
        return (FootPrompts::default(), menu_page_caps::find(pixel, old, true));
    }
    if layer == Layer::WorldThrow && menu_page_caps::vehicle_menu(pixel) {
        return (FootPrompts { vehicle_menu: true, ..FootPrompts::default() },
            menu_page_caps::find(pixel, old, false));
    }
    let label = |x, y, mask: &[u32; 13]| {
        matches_label(pixel, x, y, 29, -83, mask.iter().copied().map(u64::from))
    };
    let bright = |x, y| lum(pixel(x, y)) > 182;
    let find = |lo: i32, hi: i32, match_at: &dyn Fn(i32, i32) -> bool| -> Option<(i32, i32)> {
        // All three hints are in the right-justified interaction stack.
        (0..=17).flat_map(|delta| [1866 + delta, 1866 - delta]).find_map(|x| {
            (lo..=hi).find(|&y| match_at(x, y)).map(|y| (x, y))
        })
    };
    let solid_cap = |x, y| bright(x + 8, y - 6) && bright(x - 8, y + 5) && bright(x + 8, y + 5);
    let throw_item = find(14, WORLD_HEIGHT - 14, &|x,y| {
        let accent = pixel(x - 4, y - 8);
        accent & 0xff > 175 && (accent & 0xff) as i32 - rgb(accent).0 > 60
            && bright(x,y+5) && !bright(x-9,y-6) && !bright(x+9,y-6)
            && [THROW, BIN_HELD_THROW, THROW_ALT].iter().any(|mask| label(x,y,mask))
    });
    let throws = FootPrompts {
        throw_item: throw_item.is_some(), throw_into_bin: bin_throw(pixel), ..FootPrompts::default()
    };
    if layer == Layer::WorldThrow { return (throws, [None; PATCH_COUNT]); }
    let smash = smash_window_cap(pixel);
    let goods = |x, y| solid_cap(x, y) && label(x, y, &GOODS);
    let deli = find(808, 987, &|x, y| {
        solid_cap(x, y) && label(x, y, &DELI) && (48..=57).any(|delta| goods(x, y + delta))
    }).map(|(x, y)| Patch { x, y, kind: SHOP_DELI, bg: pixel(x + 8, y + 5), fg: 0x151b20 });
    let drop = find(833, 1045, &|x, y| {
        solid_cap(x, y)
            && !old[0].filter(|p| p.kind == HELD_DROP_E).is_some_and(|p| {
                [(8,-6),(-8,5),(8,5)].into_iter().any(|(dx,dy)| {
                    let (px,py) = (x + dx - p.x, y + dy - p.y);
                    (-9..9).contains(&px) && (-9..9).contains(&py) && paint(p,px,py) >> 24 != 0
                })
            })
            && [PUT_DOWN, HELD_PUT_DOWN, BIN_DROP].iter().any(|mask| label(x, y, mask))
    });
    let dim_drop = |x, y| {
        let face = lum(pixel(x + 8, y + 5));
        (60..165).contains(&face)
            && [(-8,5),(-8,-6),(8,-6)].iter().all(|&(dx,dy)| lum(pixel(x+dx,y+dy)).abs_diff(face) < 13)
            && matches_label(&|px,py| if lum(pixel(px,py)) > face - 15 { 0xffffff } else { 0 },
                x, y, 29, -83, DIM_PUT_DOWN.map(u64::from))
    };
    let disabled = if drop.is_none() {
        throw_item.and_then(|(x, y)|
            (47..=57).map(|delta| (x, y - delta)).find(|&(x, y)| y >= 12 && dim_drop(x, y)))
    } else { None };
    let stranger = find(1019, 1048, &|x, y| {
        matches_label(pixel, x, y, 43, -110, STRANGER)
            && (168..=177).any(|delta| matches_label(pixel, x, y - delta, 56, -136, AIM_WEAPON))
    }).is_some();
    let back = find(1027, 1047, &|x,y| {
        let p = |dx,dy| pixel(x + dx, y + dy);
        let face = lum(p(9,5));
        face > 210 && lum(p(-10,5)) > 210 && lum(p(9,-5)) > 210
            && matches_label(pixel, x, y, 29, -83, RETURN_LABEL)
            && (old[2].is_some_and(|old| old.kind == SHOP_RETURN && (old.x - x).abs() <= 2 && (old.y - y).abs() <= 2)
                || (lum(p(0, -2)) + 12 < face && lum(p(-9,0)) + 12 < face))
    }).map(|(x,y)| Patch {x,y,kind: SHOP_RETURN,bg:pixel(x+9,y+5),fg:0x151b20});
    let prompts = FootPrompts {
        smoking: smoking_actions(pixel), drop: drop.is_some() || disabled.is_some(), drop_disabled: disabled.is_some(),
        smash_window: smash.is_some(), shop: deli.is_some(), gun_shop: gun_dealer(pixel),
        shop_return: back.is_some(), stranger, ..throws
    };
    let drop_cap = drop.filter(|_| prompts.can_put_down()).map(|(x, y)| Patch {
        x, y, kind: HELD_DROP_E, bg: pixel(x + 8, y + 5), fg: 0x151b20,
    });
    let primary = smash.or(drop_cap).or_else(|| grapple_cap::find(pixel, old[0]));
    (prompts, [primary, deli, back])
}

const WORLD_LEFT: i32 = 0;
const WORLD_TOP: i32 = 0;
const WORLD_WIDTH: i32 = 1920;
const WORLD_HEIGHT: i32 = 1080;

fn bin_throw(pixel: &impl Fn(i32, i32) -> u32) -> bool {
    let at = |x, y| {
        let p = |dx,dy| pixel(x + dx, y + dy);
        let accent = p(-4, -8);
        let native = accent & 0xff > 175 && (accent & 0xff) as i32 - rgb(accent).0 > 60
            && lum(p(0, 5)) > 195 && lum(p(-3, 5)) > 195 && lum(p(3, 5)) > 195
            && lum(p(11, 0)) < 140;
        native && [BIN_THROW_LABEL, BIN_THROW_ALT].iter().any(|mask| matches_label(pixel, x, y, 31, 19, *mask))
    };
    for y in WORLD_TOP+12..WORLD_TOP+WORLD_HEIGHT-12 {
        for x in WORLD_LEFT+4..WORLD_LEFT+WORLD_WIDTH-79 {
            if at(x,y) { return true; }
        }
    }
    false
}

#[cfg(test)]
#[test]
fn gun_dealer_replay_needs_the_catalogue_and_greeting() {
    let Some(file) = std::env::var_os("VICTORY_TEST_GUN_SHOP_FRAME") else { return };
    let data = std::fs::read(file).unwrap();
    let pixel = |x: i32, y: i32| {
        let i = ((y*WORLD_WIDTH+x)*3) as usize;
        u32::from_le_bytes([data[i], data[i+1], data[i+2], 0])
    };
    let (foot, _) = action_prompts(Layer::OnFoot, &pixel, &[None;PATCH_COUNT]);
    assert!(foot.gun_shop && !foot.shop);
    assert!(!gun_dealer(&|x, y| if (943..=986).contains(&y) { 0 } else { pixel(x,y) }));
    assert!(!gun_dealer(&|x, y| if (896..=939).contains(&y) { 0 } else { pixel(x,y) }));
    if let Some(file) = std::env::var_os("VICTORY_TEST_SNACK_SHOP_FRAME") {
        let data = std::fs::read(file).unwrap();
        let snack = |x:i32, y:i32| {
            let i=((y*WORLD_WIDTH+x)*3) as usize;
            u32::from_le_bytes([data[i],data[i+1],data[i+2],0])
        };
        let (foot, _) = action_prompts(Layer::OnFoot,&snack,&[None;PATCH_COUNT]);
        assert!(foot.shop && !foot.gun_shop);
    }
}

#[cfg(test)]
#[test]
fn car_window_replay_requires_the_badge_label_and_key_face() {
    let Some(file)=std::env::var_os("VICTORY_TEST_WINDOW_FRAME") else { return };
    let data=std::fs::read(file).unwrap();
    assert_eq!(data.len(),1920*1080*3);
    let pixel=|x:i32,y:i32| {
        let i=((y*1920+x)*3) as usize;
        u32::from_le_bytes([data[i],data[i+1],data[i+2],0])
    };
    let (hints,patches)=action_prompts(Layer::OnFoot,&pixel,&[None;3]);
    let cap=patches[0].expect("real car-window prompt");
    assert!(hints.smash_window);
    assert_eq!(cap.kind,SMASH_WINDOW);
    assert!((cap.x-1047).abs()<=2 && (cap.y-557).abs()<=2);
    let composite=|x,y| {
        let (dx,dy)=(x-cap.x,y-cap.y);
        if (-9..9).contains(&dx) && (-9..9).contains(&dy) {paint(cap,dx,dy)&0xffffff} else {pixel(x,y)}
    };
    assert_eq!(smash_window_cap(&composite),Some(cap));
    for (left,right) in [(30,50),(56,112)] {
        let erase=|x: i32, y: i32| if (left..=right).contains(&(x-cap.x)) && (y-cap.y).abs()<17 {0} else {pixel(x,y)};
        assert!(smash_window_cap(&erase).is_none());
    }
    assert!(!action_prompts(Layer::WorldThrow,&pixel,&[None;3]).0.smash_window);
}

#[cfg(test)]
#[test]
fn put_down_keycap_follows_the_native_cap_through_table_transitions() {
    let (x, y) = (1866, 965);
    let frame = |near: bool, previous: Option<Patch>| {
        let pixel = |px: i32, py: i32| {
            if let Some(patch) = previous {
                let (dx, dy) = (px - patch.x, py - patch.y);
                if (-9..9).contains(&dx) && (-9..9).contains(&dy) {
                    let color = paint(patch, dx, dy);
                    if color >> 24 != 0 { return color & 0xffffff; }
                }
            }
            let dx = px - x;
            for (cy, mask) in [(y, if near { &HELD_PUT_DOWN } else { &DIM_PUT_DOWN }), (y+52, &THROW)] {
                let (col,row) = (dx+83, py-cy+12);
                if (0..58).contains(&col) && col%2==0 && (0..26).contains(&row) && row%2==0
                    && mask[(row/2) as usize] & (1 << (col/2)) != 0 { return 0xffffff; }
            }
            if dx.abs() <= 9 && (py-y).abs() <= 7 { return if near { 0xffffff } else { 0x808080 }; }
            match (dx, py-y-52) {
                (-4,-8) => 0x3388ee, (0,5) => 0xffffff, _ => 0,
            }
        };
        action_prompts(Layer::OnFoot, &pixel, &[previous,None,None])
    };
    let (far, caps) = frame(false, None);
    assert!(far.drop_disabled && far.throw_item && !far.can_put_down());
    assert!(caps[0].is_none());
    let (near, caps) = frame(true, None);
    assert!(near.can_put_down() && near.throw_item);
    let key = caps[0].expect("active put-down E");
    assert_eq!(key.kind, HELD_DROP_E);
    assert_eq!(frame(true, Some(key)).1[0], Some(key));
    let (left_table, caps) = frame(false, Some(key));
    assert_eq!(left_table, far);
    assert!(caps[0].is_none());
    assert_eq!(frame(true, None).1[0], Some(key));
}

#[cfg(test)]
#[test]
fn reads_user_shop_and_held_prompts() {
    let Some(fixtures) = std::env::var_os("VICTORY_TEST_SHOP_FRAMES") else { return; };
    let path = std::path::PathBuf::from(fixtures);
    for (id, expected) in [
        ("47a9", FootPrompts { drop: true, ..FootPrompts::default() }),
        ("eac6", FootPrompts { shop: true, ..FootPrompts::default() }),
        ("4152", FootPrompts { shop_return: true, ..FootPrompts::default() }),
        ("f267", FootPrompts { shop_return: true, ..FootPrompts::default() }),
        ("e1c3", FootPrompts { drop: true, throw_item: true, ..FootPrompts::default() }),
        ("450a", FootPrompts { drop: true, throw_item: true, throw_into_bin: true, ..FootPrompts::default() }),
        ("aeb6", FootPrompts { drop: true, drop_disabled: true, throw_item: true, throw_into_bin: true, ..FootPrompts::default() }),
        ("650b", FootPrompts { stranger: true, ..FootPrompts::default() }),
        ("7771", FootPrompts { smoking: true, throw_into_bin: true, ..FootPrompts::default() }),
        ("6ca0", FootPrompts { smoking: true, ..FootPrompts::default() }),
    ] {
        let frame = std::fs::read(path.join(format!("shop-{id}.raw"))).unwrap();
        assert_eq!(frame.len(), 1920 * 1080 * 3);
        let pixel = |x: i32, y: i32| {
            let offset = (y as usize * 1920 + x as usize) * 3;
            u32::from_le_bytes([frame[offset], frame[offset + 1], frame[offset + 2], 0])
        };
        let (actual, patches) = action_prompts(Layer::OnFoot, &pixel, &[None; PATCH_COUNT]);
        assert_eq!(actual, expected, "fixture {id}");
        let (outside_foot, other_patches) = action_prompts(Layer::WorldThrow, &pixel, &[None; PATCH_COUNT]);
        assert_eq!(outside_foot, FootPrompts { throw_item: expected.throw_item, throw_into_bin: expected.throw_into_bin,
            ..FootPrompts::default() }, "world throws {id}");
        assert_eq!(other_patches, [None; PATCH_COUNT]);
        assert_eq!(patches[0].is_some(), expected.can_put_down(), "put-down keycap {id}");
        if let Some(cap) = patches[0] {
            assert_eq!(cap.kind, HELD_DROP_E);
            assert!(lum(cap.bg) > 182);
            assert_eq!(paint(cap, 0, -5) & 0xffffff, cap.fg, "E top bar {id}");
            assert_eq!(paint(cap, 2, -3) & 0xffffff, cap.bg, "E interior {id}");
        }
        let composite = |x, y| {
            for patch in patches.into_iter().flatten() {
                let (w, h) = size(patch);
                let dx = x - patch.x;
                let dy = y - patch.y;
                if (-w/2..w/2).contains(&dx) && (-h/2..h/2).contains(&dy) {
                    let painted = paint(patch, dx, dy);
                    if painted >> 24 != 0 { return painted & 0xffffff; }
                }
            }
            pixel(x,y)
        };
        let (after, redrawn) = action_prompts(Layer::OnFoot, &composite, &patches);
        assert_eq!(after, expected, "composite {id}");
        assert_eq!(patches[0], redrawn[0], "put-down keycap stability {id}");
        if id == "7771" {
            let shifted = |x, y| if (214..324).contains(&x) && (107..143).contains(&y) {
                pixel(x + 789, y + 255)
            } else { 0 };
            let (world_only, _) = action_prompts(Layer::OnFoot, &shifted, &[None; PATCH_COUNT]);
            assert_eq!(world_only, FootPrompts { throw_into_bin: true, ..FootPrompts::default() });
            let dimmed = |x,y| (shifted(x,y) >> 1) & 0x7f7f7f;
            assert_eq!(action_prompts(Layer::OnFoot, &dimmed, &[None; PATCH_COUNT]).0, FootPrompts::default());
        }
        if id == "e1c3" {
            let shifted = |x, y| if (1750..1900).contains(&x) && (414..452).contains(&y) {
                pixel(x, y + 603)
            } else { 0 };
            assert_eq!(action_prompts(Layer::OnFoot, &shifted, &[None; PATCH_COUNT]).0,
                FootPrompts { throw_item: true, ..FootPrompts::default() });
            let dimmed = |x,y| (shifted(x,y) >> 1) & 0x7f7f7f;
            assert_eq!(action_prompts(Layer::OnFoot, &dimmed, &[None; PATCH_COUNT]).0, FootPrompts::default());
        }
    }
}
const PUFF_LABEL: [u64; 12] = [
    0x410, 0xffc0000410, 0xffc0000478, 0xc040003ff8, 0xc040002490, 0xc04fff2490,
    0xc04fff3ff8, 0xc040003f98, 0xc040002490, 0xffc0002590, 0xffc0003f90, 0xc040002098,
];
const SMOKING_DROP_LABEL: [u64; 12] = [
    0x10c0000000, 0x1f0c7fe0000, 0xf0c0260000, 0xffe0200000, 0x86c3fe0000, 0xfec0200000,
    0x87c7ff0000, 0xfee7ff0000, 0x30c1180000, 0x1fec30c0000, 0x1fec3fe0000, 0x10e61e0000,
];
const PUFF_KEY: [u32; 14] = [
    0x3fe0, 0x7870, 0x7038, 0x6038, 0x6038, 0x6038, 0x7038, 0x7070, 0x3ff0, 0x1fe0, 0x1f80, 0x3800, 0, 0,
];
const SMOKING_DROP_KEY: [u32; 14] = [
    0x3870, 0x1ce0, 0x1dc0, 0xfc0, 0x780, 0x700, 0x780, 0xfc0, 0x1dc0, 0x18e0, 0x3870, 0x7070, 0, 0,
];

fn smoking_actions(pixel: &impl Fn(i32, i32) -> u32) -> bool {
    let label = |x, y, mask: &[u64; 12]| {
        let (mut ink, mut overlap, mut excess) = (0, 0, 0);
        // Stop before the adjacent button face so the match depends on the text.
        for (row, &bits) in mask.iter().enumerate() {
            for column in 0..43 {
                let marked = bits & (1 << column) != 0;
                let color = pixel(x - 109 + 2 * column, y - 11 + 2 * row as i32);
                let (r, g, b) = rgb(color);
                let bright = lum(color) > 169 && r.max(g).max(b) - r.min(g).min(b) < 24;
                ink += usize::from(marked);
                overlap += usize::from(marked && bright);
                excess += usize::from(!marked && bright);
            }
        }
        overlap * 100 >= ink * 65 && excess * 100 <= ink * 56
    };
    let face = |x, y| {
        let color = pixel(x - 10, y - 7);
        let light = lum(color);
        (light > 165 && [(10, -7), (-10, 6), (10, 6)].iter().all(|&(dx, dy)| {
            light.abs_diff(lum(pixel(x + dx, y + dy))) <= 21
        })).then_some(color)
    };
    let at = |x, y| {
        let Some(bg) = face(x, y) else { return false };
        if !native_glyph(&|dx, dy| pixel(x + dx, y + dy), lum(bg), 21, -7, &SMOKING_DROP_KEY) {
            return false;
        }
        if !label(x, y, &SMOKING_DROP_LABEL) { return false; }
        (48..=54).any(|delta| {
            let top = y - delta;
            face(x, top).is_some_and(|bg| native_glyph(&|dx, dy| pixel(x + dx, top + dy), lum(bg), 21, -7, &PUFF_KEY))
                && label(x, top, &PUFF_LABEL)
        })
    };
    (1026..=1046).any(|y| (1840..=1890).rev().any(|x| at(x, y)))
}
const BACK: [u32; 10] = [
    0x6000f, 0x6001b, 0x36739b, 0x16f2db, 0x1e920f, 0x1e139b, 0x1e12d3, 0x3692db, 0x36f3df, 0x2080,
];
const CTRL: [[u8; 21]; 8] = [
    *b"0afd35eeee4deec31d100", *b"8e7cd27cc72f97db1f100",
    *b"d702800aa00f308c1f100", *b"f400000aa00fcbe81f100",
    *b"f400000aa00fcfb01f100", *b"d703b00aa00f36f21f100",
    *b"8e7cc00aa00f30da1f877", *b"0afd3009800d305d2eeee",
];

fn native_glyph(pixel: &impl Fn(i32, i32) -> u32, light: i32, width: i32, top: i32, rows: &[u32]) -> bool {
    let (mut overlap, mut excess, mut ink) = (0, 0, 0);
    for (row, &bits) in rows.iter().enumerate() {
        ink += bits.count_ones();
        for col in 0..width {
            if lum(pixel(col - width / 2, top + row as i32)) * 100 < light * 63 {
                if bits & (1 << col) != 0 { overlap += 1; } else { excess += 1; }
            }
        }
    }
    overlap * 100 >= ink * 51 && excess * 100 <= ink * 63
}


fn drop_at(p:&impl Fn(i32,i32)->u32, locked:Option<Patch>)->Option<Patch>{
    // Probe the adjacent caption even after painting over the cap interior.
    let check=|x:i32,y:i32,known:Option<Patch>| {
        let a=|dx,dy|p(x+dx,y+dy);
        let bg=a(-12,-7);let face=lum(bg);
        if face<40 || (face-lum(a(12,-7))).abs()>22 || (face-lum(a(-12,5))).abs()>22
            || (face-lum(a(12,5))).abs()>22 || face-lum(a(0,10))<17 {return None}
        let mut low=255;let mut high=0;
        for row in 0..12 {for col in 0..26 {let l=lum(a(-77+2*col,-11+2*row));low=low.min(l);high=high.max(l)}}
        if high-low<28{return None}
        let mut same=0;let mut overlap=0;let mut ink=0;
        for (row,&mask) in DROP.iter().enumerate(){for col in 0..26{
            let l=lum(a(-77+2*col,-11+2*row as i32));let mark=l>low+(high-low)*48/100;
            let expected=mask&(1<<col)!=0;
            same+=i32::from(mark==expected);overlap+=i32::from(mark&&expected);ink+=i32::from(expected);
        }}
        if same<232 || overlap*100<ink*66{return None}
        if known.is_none() && !(-1..=1).any(|dx| (-1..=1).any(|dy| {
            native_glyph(&|a_x, a_y| a(a_x+dx,a_y+dy), face, 25, -5, &BACK)
        })) {return None}
        Some(Patch{x,y,kind:0,bg,fg:0x151b20})
    };
    if let Some(v)=locked {if let Some(candidate)=check(v.x,v.y,Some(v)){return Some(candidate)}}
    (1018..=1045).rev().find_map(|y| (1440..=1892).rev().find_map(|x| check(x,y,None)))
}

fn slot_pair(p:&impl Fn(i32,i32)->u32, locked:&[Option<Patch>;3])->Option<[Patch;2]> {
    for &(cx,cy) in &SLOTS {for dy in [0,-1,1,-2,2,-3,3] {for dx in [0,-1,1,-2,2] {
        let x=cx+dx;let y=cy+dy;
        // The native focus frame surrounds only the currently highlighted tile.
        if [-98,97].iter().any(|&edge|[-6,0,6].iter().any(|&row|
            !(-1..=1).any(|v|lum(p(x+edge+v,y+row))>178))) {continue}
        let mouse=|mx:i32,kind:u8| {
            let lower=p(mx-6,y+3);let light=lum(lower);
            if light<55 || (light-lum(p(mx+6,y+3))).abs()>38 ||
               light-lum(p(mx,y-3))<22 || light-lum(p(mx,y+15))<22 {return None}
            let prev=locked[kind as usize];
            if !prev.is_some_and(|old|old.x==mx && old.y==y){
                let upper=p(mx+if kind==1{4}else{-4},y-7);let(r,_,b)=rgb(upper);
                let other=p(mx+if kind==1{-4}else{4},y-7);
                if b-r<24 || lum(other)-lum(upper)<13 {return None}
            }
            Some(Patch{x:mx,y,kind,bg:lower,fg:0x19232d})
        };
        if let (Some(a),Some(b))=(mouse(x-127,1),mouse(x+126,2)){return Some([a,b])}
    }}}
    None
}

// Reference crop is normalized to a 1920x1080 game viewport. Read only the
// bottom instruction strip and a 34px-tall strip through each wheel slot.
const ROW:usize=468;
const STRIP:usize=34;
const BOTTOM_X:i32=1346;
const BOTTOM_W:usize=548;
const BOTTOM_Y:i32=1017;
const H:usize=STRIP*8+46;
struct Dib{dc:HDC,bmp:HBITMAP,old:HGDIOBJ,bits:*mut u32}
impl Dib{
    fn new(device:HDC,w:i32,h:i32)->Option<Self>{unsafe{
        let dc=CreateCompatibleDC(device);
        if dc.is_null(){return None}
        let mut info=BITMAPINFO::default();
        info.bmiHeader.biSize=size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biHeight=-h;info.bmiHeader.biWidth=w;
        info.bmiHeader.biPlanes=1;info.bmiHeader.biBitCount=32;
        let mut pixels=null_mut();
        let bmp=CreateDIBSection(device,&info,DIB_RGB_COLORS,&mut pixels,null_mut(),0);
        let old=if bmp.is_null(){null_mut()}else{SelectObject(dc,bmp)};
        if pixels.is_null() || old.is_null() || old as isize == -1 {
            if !bmp.is_null(){DeleteObject(bmp);} DeleteDC(dc);return None
        }
        Some(Self{dc,bmp,old,bits:pixels.cast()})
    }}
}
impl Drop for Dib{fn drop(&mut self){unsafe{SelectObject(self.dc,self.old);DeleteObject(self.bmp);DeleteDC(self.dc);}}}

struct Geometry{x:i32,y:i32,scale:f32}
impl Geometry{fn pix(&self,n:i32)->i32{(n as f32*self.scale).round() as i32}}
fn detect(hwnd:HWND,bmp:&Dib,world:Option<&Dib>,old:&[Option<Patch>;PATCH_COUNT],layer:Layer)->Option<(Geometry,[Option<Patch>;PATCH_COUNT],FootPrompts)>{unsafe{
    if GetForegroundWindow()!=hwnd{return None}
    let mut rc=RECT::default();let mut origin=POINT::default();
    if GetClientRect(hwnd,&mut rc)==0 || ClientToScreen(hwnd,&mut origin)==0 || rc.right<640 || rc.bottom<360{return None}
    let scale=(rc.right as f32/1920.).min(rc.bottom as f32/1080.);
    let geo=Geometry{x:origin.x+(rc.right-(1920.*scale).round() as i32)/2,
        y:origin.y+(rc.bottom-(1080.*scale).round() as i32)/2,scale};
    let screen=GetDC(null_mut());if screen.is_null(){return None}
    let sample=|x,y,w,h,row|StretchBlt(bmp.dc,0,row,w,h,screen,geo.x+geo.pix(x),geo.y+geo.pix(y),geo.pix(w),geo.pix(h),SRCCOPY)!=0;
    SetStretchBltMode(bmp.dc,COLORONCOLOR);
    if matches!(layer, Layer::OnFoot | Layer::WorldThrow | Layer::Settings) {
        let ok = world.is_some_and(|world| {
            SetStretchBltMode(world.dc, COLORONCOLOR);
            StretchBlt(world.dc, 0, 0, WORLD_WIDTH, WORLD_HEIGHT, screen, geo.x, geo.y,
                geo.pix(WORLD_WIDTH), geo.pix(WORLD_HEIGHT), SRCCOPY) != 0 && GdiFlush() != 0
        });
        ReleaseDC(null_mut(),screen);
        if !ok || GetForegroundWindow() != hwnd { return None; }
        let pixels = std::slice::from_raw_parts(world?.bits, (WORLD_WIDTH * WORLD_HEIGHT) as usize);
        let pixel = |x, y| pixels[(y * WORLD_WIDTH + x) as usize] & 0xffffff;
        let (prompts, patches) = action_prompts(layer, &pixel, old);
        return Some((geo, patches, prompts));
    }
    let ok=sample(BOTTOM_X,BOTTOM_Y,BOTTOM_W as i32,46,(STRIP*8) as i32)
        && SLOTS.iter().enumerate().all(|(i,&(cx,cy))|sample(cx-ROW as i32/2,cy-17,ROW as i32,STRIP as i32,(i*STRIP) as i32))
        && GdiFlush()!=0;
    ReleaseDC(null_mut(),screen);
    if !ok || GetForegroundWindow()!=hwnd{return None}
    let buf=std::slice::from_raw_parts(bmp.bits,BOTTOM_W*H);
    let pixel=|x:i32,y:i32|{
        let loc=if (BOTTOM_X..BOTTOM_X+BOTTOM_W as i32).contains(&x) && (BOTTOM_Y..BOTTOM_Y+46).contains(&y){
            Some((x-BOTTOM_X,(STRIP*8) as i32+y-BOTTOM_Y))
        }else{
            SLOTS.iter().enumerate().find_map(|(i,&(cx,cy))|{
                let(xx,yy)=(x-cx+ROW as i32/2,y-cy+17);
                ((0..ROW as i32).contains(&xx)&&(0..STRIP as i32).contains(&yy)).then_some((xx,yy+(i*STRIP) as i32))
            })
        };
        loc.map_or(0,|(xx,yy)|buf[yy as usize*BOTTOM_W+xx as usize]&0xffffff)
    };
    let mut found=[drop_at(&pixel,old[0]),None,None];
    if let Some([left,right])=slot_pair(&pixel,&[old[0],old[1],old[2]]){found[1]=Some(left);found[2]=Some(right)}
    Some((geo,found,FootPrompts::default()))
}}

fn size(p:Patch)->(i32,i32){
    if let Some(dim) = menu_page_caps::size(p.kind) { return dim; }
    match p.kind {
        HELD_DROP_E | SMASH_WINDOW | grapple_cap::KIND => (18, 18),
        SHOP_DELI => (26, 16),
        SHOP_RETURN => (24, 12),
        0 => (28, 16),
        _ => (17, 27),
    }
}
fn key_letter<const W: usize>(p: Patch, pixels: &[[u8; W]], x: i32, y: i32) -> u32 {
    // These are 4-bit glyph coverage masks at the target HUD size.
    let value = pixels.get(y as usize).and_then(|row| row.get(x as usize)).copied().unwrap_or(b'0');
    let weight = if value >= b'a' { value - b'a' + 10 } else { value - b'0' };
    blend(p.bg, p.fg, u32::from(weight) + u32::from(weight == 15))
}
fn paint(p:Patch,x:i32,y:i32)->u32{
    if let Some(color) = menu_page_caps::paint(p,x,y) { return color; }
    if p.kind == grapple_cap::KIND { return grapple_cap::paint(p,x,y); }
    if p.kind == SMASH_WINDOW { return key_letter(p,&C_CAP,x+5,y+6); }
    if p.kind == SHOP_DELI { return key_letter(p, &E, x + 4, y + 5); }
    if p.kind == HELD_DROP_E {
        // The next capture reads the native cap's corners to detect availability.
        if x.abs() >= 6 && ((y + 6).abs() <= 1 || (y - 5).abs() <= 1) { return 0; }
        return key_letter(p, &E, x + 4, y + 6);
    }
    if p.kind == SHOP_RETURN { return key_letter(p, &CTRL, x + 10, y + 4); }
    if p.kind==0{
        if y >= 6 { return 0; }
        return key_letter(p, &G, x + 5, y + 6);
    }
    // Keep the native mouse silhouette and center divider visible. Replace
    // the button highlights with a neutral cap and an explicit scroll arrow.
    if y< -4 {
        let width=if y<=-12{3}else if y<=-10{5}else{7};
        if x.abs()>width{return 0}
        if x.abs()<=1 && y>=-10{return 0xff599bb3}
        return 0xff000000|p.bg
    }
    if y< -2 || y>10 || x.abs()>5{return 0}
    let ay=if p.kind==1{y-4}else{4-y};
    let arrow=(x.abs()<=1 && (-5..=3).contains(&ay)) || ((0..=4).contains(&ay) && (x.abs()-(4-ay)).abs()<=1);
    if arrow{blend(p.bg,p.fg,16)}else{0xff000000|p.bg}
}
fn draw(win:HWND,p:Patch,geo:&Geometry)->bool{unsafe{
    let(w,h)=size(p);let(ww,hh)=(geo.pix(w).max(1),geo.pix(h).max(1));
    let screen=GetDC(null_mut());if screen.is_null(){return false}
    let mut ok=false;
    if let Some(d)=Dib::new(screen,ww,hh) {
        let out=std::slice::from_raw_parts_mut(d.bits,(ww*hh) as usize);
        for iy in 0..hh{for ix in 0..ww{
            out[(iy*ww+ix) as usize]=paint(p,(2*ix+1)*w/(2*ww)-w/2,(2*iy+1)*h/(2*hh)-h/2)
        }}
        let pos=POINT{x:geo.x+geo.pix(p.x)-ww/2,y:geo.y+geo.pix(p.y)-hh/2};
        let blend=BLENDFUNCTION{BlendOp:AC_SRC_OVER as u8,BlendFlags:0,SourceConstantAlpha:255,AlphaFormat:AC_SRC_ALPHA as u8};
        ok=UpdateLayeredWindow(win,screen,&pos,&SIZE{cx:ww,cy:hh},d.dc,&POINT::default(),0,&blend,ULW_ALPHA)!=0;
    }
    ReleaseDC(null_mut(),screen);ok
}}

type Target = Arc<Mutex<Option<(usize, Layer)>>>;
struct Worker{target:Target,stop:Arc<AtomicBool>,thread:thread::JoinHandle<()>}
static WORKER:Mutex<Option<Worker>>=Mutex::new(None);
pub(super) fn update(hwnd:usize,layer:Option<Layer>){
    let mut slot=WORKER.lock().unwrap_or_else(|err|err.into_inner());
    if hwnd==0{if let Some(w)=slot.take(){w.stop.store(true,Ordering::Release);let _=w.thread.join();}return}
    let target=layer.map(|layer|(hwnd,layer));
    if let Some(w)=slot.as_ref(){*w.target.lock().unwrap_or_else(|e|e.into_inner())=target;return}
    if target.is_none(){return}
    let t=Arc::new(Mutex::new(target));let s=Arc::new(AtomicBool::new(false));
    let(t2,s2)=(t.clone(),s.clone());
    if let Ok(h)=thread::Builder::new().name("context-keycaps".into()).spawn(move||run(t2,s2)){
        *slot=Some(Worker{target:t,stop:s,thread:h})
    }
}
fn run(t:Target,s:Arc<AtomicBool>){unsafe{
    let class=[83u16,84,65,84,73,67,0];
    let windows:[HWND;PATCH_COUNT]=std::array::from_fn(|_|CreateWindowExW(WS_EX_NOACTIVATE|WS_EX_TOOLWINDOW|WS_EX_LAYERED|WS_EX_TRANSPARENT|WS_EX_TOPMOST,
        class.as_ptr(),null(),WS_POPUP,0,0,1,1,null_mut(),null_mut(),null_mut(),null()));
    let screen=GetDC(null_mut());
    let (bmp, world) = if screen.is_null() { (None, None) } else {
        let bmp = Dib::new(screen, BOTTOM_W as i32, H as i32);
        let world = Dib::new(screen, WORLD_WIDTH, WORLD_HEIGHT);
        ReleaseDC(null_mut(),screen);
        (bmp,world)
    };
    let mut old=[None;PATCH_COUNT];let mut last_target=None;let mut previous=[None;PATCH_COUNT];
    if let Some(bmp)=bmp{while !s.load(Ordering::Acquire){
        let target=*t.lock().unwrap_or_else(|e|e.into_inner());
        if target!=last_target{old=[None;PATCH_COUNT];last_target=target;}
        let result=target.and_then(|(hwnd,layer)|detect(hwnd as HWND,&bmp,world.as_ref(),&old,layer));
        let foot = result.as_ref().and_then(|(_, _, prompts)| {
            target.filter(|(_, layer)| matches!(layer, Layer::OnFoot | Layer::WorldThrow))
                .map(|(hwnd, layer)| (hwnd, layer, std::time::Instant::now(), *prompts))
        });
        *FOOT_PROMPTS.lock().unwrap_or_else(|e| e.into_inner()) = foot;
        let mut mask=0u8;
        for (i,&win) in windows.iter().enumerate(){
            if win.is_null(){continue}
            if let Some((geo,patches,_))=&result{if let Some(p)=patches[i]{
                let id=(p,geo.x,geo.y,geo.scale.to_bits());
                if previous[i]!=Some(id) && draw(win,p,geo){
                    SetWindowPos(win,HWND_TOPMOST,0,0,0,0,SWP_NOACTIVATE|SWP_NOSIZE|SWP_NOMOVE|SWP_SHOWWINDOW);previous[i]=Some(id)
                }
                if previous[i]==Some(id){old[i]=Some(p);if p.kind<=2{mask|=1<<i;}continue}
            }}
            if previous[i].take().is_some(){ShowWindow(win,SW_HIDE);}old[i]=None;
        }
        PAINTED.store(mask,Ordering::Release);
        let mut msg=MSG::default();
        while PeekMessageW(&mut msg,null_mut(),0,0,PM_REMOVE)!=0{TranslateMessage(&msg);DispatchMessageW(&msg);}
        thread::sleep(Duration::from_millis(32));
    }}
    for w in windows{if !w.is_null(){DestroyWindow(w);}}
    *FOOT_PROMPTS.lock().unwrap_or_else(|e| e.into_inner()) = None;
    PAINTED.store(OFF,Ordering::Release);
}}
