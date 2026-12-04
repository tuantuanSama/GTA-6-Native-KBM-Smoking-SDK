//! Recognize the paired stick glyphs above the car, in the foreground client only.
use super::{CONTROLS, lock};
use std::sync::Once;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetForegroundWindow};

const WIDTH: usize = 256;
const HEIGHT: usize = 144;

fn car_lock(pixels: &[u32]) -> bool {
    // Locations in a circle of radius 12, normalized after sampling the client.
    const PAPER: [(i32, i32); 10] = [
        (-7, 0),
        (7, 0),
        (0, -8),
        (0, 8),
        (-6, -5),
        (6, -5),
        (-6, 5),
        (6, 5),
        (-5, 1),
        (5, 1),
    ];
    const L_INK: [(i32, i32); 5] = [(-2, -4), (-2, 0), (-2, 3), (0, 4), (2, 4)];
    const R_INK: [(i32, i32); 6] = [(-2, -3), (-2, 0), (-2, 3), (0, -4), (2, -2), (0, 0)];
    let bright = |p: u32| (p & 255).min((p >> 8) & 255).min((p >> 16) & 255) > 170;
    let dark = |p: u32| (p & 255).max((p >> 8) & 255).max((p >> 16) & 255) < 100;
    let glyph = |x: usize, y: usize, r: i32, right: bool| {
        let at = |dx: i32, dy: i32| {
            let offset = |d: i32| (d * r + 6 * d.signum()) / 12;
            pixels[(y as i32 + offset(dy)) as usize * WIDTH + (x as i32 + offset(dx)) as usize]
        };
        if !dark(at(-2, 0)) || !bright(at(-7, 0)) || !bright(at(7, 0)) {
            return false;
        }
        if PAPER.iter().any(|&(dx, dy)| !bright(at(dx, dy))) {
            return false;
        }
        let ink: &[_] = if right { &R_INK } else { &L_INK };
        if ink.iter().filter(|&&(dx, dy)| dark(at(dx, dy))).count() + 1 < ink.len() {
            return false;
        }
        let hole = if right { (0, -2) } else { (1, -2) };
        if !bright(at(hole.0, hole.1)) || (!right && !bright(at(1, 0))) {
            return false;
        }
        // A black circular outline distinguishes the white discs from printed text.
        [(0, -1), (0, 1), (-1, 0), (1, 0)]
            .iter()
            .filter(|&&(dx, dy)| (11..=14).any(|d| dark(at(d * dx, d * dy))))
            .count()
            >= 3
    };
    for r in [12, 11, 13, 10, 14] {
        for ly in 18..HEIGHT - 18 {
            for lx in 18..WIDTH / 2 {
                if !glyph(lx, ly, r, false) {
                    continue;
                }
                for ry in ly.saturating_sub(64).max(18)..=(ly + 64).min(HEIGHT - 19) {
                    for rx in (lx + 18).max(WIDTH / 2)..=(lx + 160).min(WIDTH - 19) {
                        if glyph(rx, ry, r, true) {
                            return true;
                        }
                    }
                }
            }
        }
    }
    false
}

fn visible(hwnd: HWND) -> bool {
    let mut client = RECT::default();
    let mut origin = POINT::default();
    // Sample only the small area around the two prompts. Copy once per probe,
    // outside the input mutex; no screen pixels are retained after classification.
    unsafe {
        if GetClientRect(hwnd, &mut client) == 0
            || ClientToScreen(hwnd, &mut origin) == 0
            || client.right < 200
            || client.bottom < 150
        {
            return false;
        }
        let scale = (client.bottom as f32 / 1368.0).min(client.right as f32 / 2432.0);
        let w = (2.0 * WIDTH as f32 * scale).round() as i32;
        let h = (2.0 * HEIGHT as f32 * scale).round() as i32;
        let screen = GetDC(std::ptr::null_mut());
        if screen.is_null() {
            return false;
        }
        let mem = CreateCompatibleDC(screen);
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = WIDTH as i32;
        info.bmiHeader.biHeight = -(HEIGHT as i32);
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let mut bits = std::ptr::null_mut();
        let bmp = CreateDIBSection(
            screen,
            &info,
            DIB_RGB_COLORS,
            &mut bits,
            std::ptr::null_mut(),
            0,
        );
        let mut detected = false;
        if !mem.is_null() && !bmp.is_null() && !bits.is_null() {
            let previous = SelectObject(mem, bmp);
            if !previous.is_null() && previous as isize != -1 {
                SetStretchBltMode(mem, COLORONCOLOR);
                if StretchBlt(
                    mem,
                    0,
                    0,
                    WIDTH as i32,
                    HEIGHT as i32,
                    screen,
                    origin.x + (client.right - w) / 2,
                    origin.y + (client.bottom - h) / 2,
                    w,
                    h,
                    SRCCOPY,
                ) != 0
                    && GdiFlush() != 0
                {
                    detected = car_lock(std::slice::from_raw_parts(
                        bits.cast::<u32>(),
                        WIDTH * HEIGHT,
                    ));
                }
                SelectObject(mem, previous);
            }
        }
        if !bmp.is_null() {
            DeleteObject(bmp);
        }
        if !mem.is_null() {
            DeleteDC(mem);
        }
        ReleaseDC(std::ptr::null_mut(), screen);
        detected
    }
}

pub(super) fn start() {
    static START: Once = Once::new();
    START.call_once(|| {
        std::thread::spawn(|| {
            let mut misses = 0_u8;
            loop {
                std::thread::sleep(Duration::from_millis(140));
                let window = lock(&CONTROLS).window;
                if window == 0 || unsafe { GetForegroundWindow() } as usize != window {
                    misses = 0;
                    continue;
                }
                let found = visible(window as HWND);
                misses = if found { 0 } else { misses.saturating_add(1) };
                let mut state = lock(&CONTROLS);
                if state.window == window
                    && unsafe { GetForegroundWindow() } as usize == window
                    && (found || misses >= 2)
                {
                    state.set_lock_hud(found, Instant::now());
                }
            }
        });
    });
}
