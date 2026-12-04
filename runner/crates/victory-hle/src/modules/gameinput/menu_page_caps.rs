use super::{E, PATCH_COUNT, Patch, WORLD_HEIGHT, WORLD_WIDTH, key_letter, lum};

const PREV: u8 = 32;
const NEXT: u8 = 40;
const SCALES: [i32; 5] = [100, 85, 75, 115, 135];
const TAB_MASK: [u32; 10] = [0xc07e,0xc03c,0x3c618,0x7cf18,0x6c918,
    0x64c18,0x64f18,0x6c918,0x6c998,0x7cf18];
const Q_MASK: [u32; 15] = [0x3f0,0xffc,0xf1e,0x1c0e,0x1c0e,0x1c07,0x1807,
    0x1c0e,0x1c0e,0xe1e,0xffc,0x7f8,0xf80,0xf80,0xe00];
const Q: [[u8; 11]; 13] = [
    *b"003dfffd300", *b"03ffdcddff3", *b"3ff300003ff", *b"9f90000009f",
    *b"cf50000006f", *b"ef30000004f", *b"cf40000006f", *b"9f90000009f",
    *b"3ff300004ff", *b"03ffdcdfff3", *b"003dfffe900", *b"0000003ef90",
    *b"00000003ef9",
];
const VEHICLE: [u32; 12] = [0,0x1fc57c0,0x18c5180,0x1fc7fe0,0x18c1080,0x10c57e0,
    0x1fc3140,0x38c37c0,0x7fe1100,0x38c79e0,0x24900,0];
const ON_DEMAND: [u32; 12] = [0,0x3f40600,0x2a60600,0x7f60600,0x3e43fc0,0x2e42040,
    0x49e20c0,0x2e43fc0,0x3e42040,0x2844940,0x2224120,0];

pub(super) fn vehicle_menu(pixel: &impl Fn(i32,i32)->u32) -> bool {
    // The three media pages share the category rail, including when a slider is absent.
    let rail = [(592,48),(592,89),(592,132)];
    for dx in -3..=3 {
        for dy in -3..=3 {
            if rail.iter().filter(|&&(x,y)| lum(pixel(x+dx,y+dy)) > 175).count() < 2 { continue; }
            for (top, mask) in [(38,VEHICLE),(121,ON_DEMAND)] {
                let mut difference = 0;
                for (row, target) in mask.iter().enumerate() {
                    let mut bits = 0;
                    for column in 0..28 {
                        if lum(pixel(503+column*2+dx,top+row as i32*2+dy)) > 170 { bits |= 1 << column; }
                    }
                    difference += (bits ^ target).count_ones();
                }
                if difference <= 39 { return true; }
            }
        }
    }
    false
}

fn scaled(v: i32, scale: i32) -> i32 { (v * scale + v.signum()*50) / 100 }

fn style(kind: u8) -> Option<(bool,i32)> {
    let next = kind >= NEXT;
    let index = kind.checked_sub(if next { NEXT } else { PREV })? as usize;
    Some((next, *SCALES.get(index)?))
}

pub(super) fn size(kind: u8) -> Option<(i32,i32)> {
    let (next,s) = style(kind)?;
    Some((scaled(if next { 23 } else { 26 },s),scaled(if next { 20 } else { 16 },s)))
}

pub(super) fn paint(p: Patch, x: i32, y: i32) -> Option<u32> {
    let (next,s) = style(p.kind)?;
    let (x,y) = (scaled(x,10000/s), scaled(y,10000/s));
    Some(if next { key_letter(p,&E,x+4,y+5) } else { key_letter(p,&Q,x+5,y+6) })
}

fn read_cap(pixel: &impl Fn(i32,i32)->u32, x:i32, y:i32, kind:u8, old:Option<Patch>) -> Option<Patch> {
    let (next,s) = style(kind)?;
    let get = |dx,dy| pixel(x+scaled(dx,s), y+scaled(dy,s));
    let bg = get(-13,-4);
    if lum(bg) < 172 { return None; }
    let edge = if next { 17 } else { 19 };
    if lum(get(-edge,-4)) > lum(bg)-54 || lum(get(edge,-4)) > lum(bg)-54
        || [(13,-4),(-13,4),(13,4)].iter().any(|&(dx,dy)| lum(get(dx,dy)).abs_diff(lum(bg))>34) { return None; }
    let threshold = lum(bg) * 58 / 100;
    let (rows, left, top, cols) = if next { (Q_MASK.as_slice(),-6,-7,15) }
        else { (TAB_MASK.as_slice(),-10,-6,20) };
    let is_previous = old.is_some_and(|p| (p.x,p.y,p.kind)==(x,y,kind));
    let candidate = Patch { x,y,kind,bg,fg:0x151b20 };
    let mut native_errors = 0;
    let mut painted_errors = 0;
    for (row,bits) in rows.iter().enumerate() {
        for col in 0..cols {
            let dx=left+col;
            let dy=top+row as i32;
            let ink=lum(get(dx,dy)) < threshold;
            native_errors += i32::from(ink != (bits & (1 << col) != 0));
            if is_previous {
                let color=paint(candidate,scaled(dx,s),scaled(dy,s))?;
                painted_errors += i32::from(ink != (lum(color) < threshold));
            }
        }
    }
    if native_errors <= (rows.len() as i32 * cols * 17 / 100)
        || (is_previous && painted_errors < rows.len() as i32 * cols / 10) { Some(candidate) } else { None }
}

fn search(pixel:&impl Fn(i32,i32)->u32, next:bool, bounds:(i32,i32,i32,i32)) -> Option<Patch> {
    let (x1,y1,x2,y2) = bounds;
    // Locate the bright left edge of a cap before comparing the glyph mask.
    for cy in y1..=y2 {
        for edge in (x1-20).max(2)..=x2 {
            if lum(pixel(edge,cy))<172 || lum(pixel(edge-1,cy))>145 { continue; }
            for (i,s) in SCALES.into_iter().enumerate() {
                for shift in -1..=1 {
                    let x = edge+scaled(if next { 15 } else { 16 },s)+shift;
                    if x<x1 || x>x2 { continue; }
                    let kind = (if next { NEXT } else { PREV }) + i as u8;
                    let y = cy+scaled(4,s);
                    if let Some(cap) = read_cap(pixel,x,y,kind,None) { return Some(cap); }
                }
            }
        }
    }
    None
}

pub(super) fn find(pixel: &impl Fn(i32,i32)->u32, old:&[Option<Patch>;PATCH_COUNT], settings:bool) -> [Option<Patch>;PATCH_COUNT] {
    let keep = |slot:usize| {
        let p=old[slot]?;
        read_cap(pixel,p.x,p.y,p.kind,Some(p))
    };
    let previous=keep(0).or_else(|| search(pixel,false,if settings {
        (32,24,WORLD_WIDTH-35,WORLD_HEIGHT-28)
    } else { (770,140,866,215) }));
    if let Some(prev) = previous {
        let next=keep(1).or_else(|| search(pixel,true,(
            prev.x+24,(prev.y-15).max(24),if settings {WORLD_WIDTH-35} else {1140},(prev.y+8).min(WORLD_HEIGHT-28))));
        if next.is_some() { return [Some(prev),next,None]; }
    }
    [None;PATCH_COUNT]
}

#[test]
fn vehicle_menu_replay_recognizes_the_rail_and_replaces_each_shoulder() {
    let Some(path) = std::env::var_os("VICTORY_TEST_VEHICLE_MENU_FRAME") else { return; };
    let frame = std::fs::read(path).unwrap();
    assert_eq!(frame.len(), (3*WORLD_WIDTH*WORLD_HEIGHT) as usize);
    let pixel = |x:i32,y:i32| {
        let pos = ((y*WORLD_WIDTH+x)*3) as usize;
        u32::from_le_bytes([frame[pos],frame[pos+1],frame[pos+2],0])
    };
    assert!(vehicle_menu(&pixel));
    assert!(!vehicle_menu(&|x,y| if x<650 { 0 } else {pixel(x,y)}));
    let caps = find(&pixel,&[None;PATCH_COUNT],false);
    let [Some(prev),Some(next),None]=caps else { panic!("native shoulder caps {caps:?}"); };
    assert!((prev.x-823).abs()<=2 && (prev.y-179).abs()<=2, "{prev:?}");
    assert!((next.x-1096).abs()<=2 && (next.y-179).abs()<=2, "{next:?}");
    let composite = |x,y| {
        for p in [prev,next] {
            let (w,h)=size(p.kind).unwrap();
            let (dx,dy)=(x-p.x,y-p.y);
            if (0..w).contains(&(dx+w/2)) && (0..h).contains(&(dy+h/2)) {
                return paint(p,dx,dy).unwrap() & 0xffffff;
            }
        }
        pixel(x,y)
    };
    assert_eq!(find(&composite,&caps,false),caps);
    // Settings screens position their shoulder tips independently of the in-car carousel.
    let relocated = |x,y| {
        if (280..350).contains(&x) && (820..870).contains(&y) {
            pixel(x+510,y-665)
        } else if (1430..1500).contains(&x) && (820..870).contains(&y) {
            pixel(x-368,y-665)
        } else { 0x174057 }
    };
    let settings = find(&relocated,&[None;PATCH_COUNT],true);
    assert_eq!(settings[0].map(|p| (p.x,p.y)),Some((prev.x-510,prev.y+665)));
    assert_eq!(settings[1].map(|p| (p.x,p.y)),Some((next.x+368,next.y+665)));
}
