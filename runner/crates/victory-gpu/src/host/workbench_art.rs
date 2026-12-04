//! Output-pixel workbench chrome and keycaps. Only this host-owned panel is rasterized.
use super::context_panel::{Row, Style};
use victory_core::context_hotkey::{LINE_H, PANEL_RIM};
use windows::Win32::{Foundation::{COLORREF, RECT}, Graphics::Gdi::*};
use windows::core::{PCWSTR, w};

// All colors are ordinary SDR RGB; the caller handles swap-chain channel order.
const BG: u32 = 0x101923;
const BORDER: u32 = 0x263646;
const ROW: u32 = 0x182634;
const SELECT: u32 = 0x254239;
const MINT: u32 = 0x93f2ce;
const WHITE: u32 = 0xeaf3fa;
const MUTED: u32 = 0xa4b7c9;
const DARK: u32 = 0x10281f;

fn rgb(value: u32) -> COLORREF {
    COLORREF(((value & 0xff) << 16) | (value & 0xff00) | (value >> 16))
}

// GDI handles never leave this synchronous repaint.
unsafe fn rect(dc: HDC, left: i32, top: i32, right: i32, bottom: i32, color: u32) {
    // SAFETY: the DC is attached to our local DIB and the rectangle is a stack value.
    unsafe {
        let brush = CreateSolidBrush(rgb(color));
        if !brush.is_invalid() {
            let _ = FillRect(dc, &RECT {left, top, right, bottom}, brush);
            let _ = DeleteObject(brush.into());
        }
    }
}

unsafe fn text(dc: HDC, value: &str, area: RECT, color: u32, scale: i32, align_right: bool) {
    let char_px = 11 * scale;
    let width = (area.right - area.left).max(0);
    let mut utf16 = Vec::with_capacity(48);
    let mut advances = Vec::with_capacity(48);
    let mut used = 0;
    for ch in value.chars() {
        let n = if ch.is_ascii() { char_px } else { char_px * 2 };
        if used + n > width { break; }
        used += n;
        utf16.push(if ch.len_utf16() == 1 { ch as u16 } else { b'?' as u16 });
        advances.push(n);
    }
    if utf16.is_empty() { return; }
    let x = if align_right { area.right - used } else { area.left };
    // SAFETY: UTF-16 and advance slices have identical live lengths; this DC belongs to the repaint.
    unsafe {
        let _ = SetTextColor(dc, rgb(color));
        let _ = ExtTextOutW(dc, x, area.top, ETO_CLIPPED, Some(&area), PCWSTR(utf16.as_ptr()), utf16.len() as u32, Some(advances.as_ptr()));
    }
}

pub(super) fn paint(rows: &[Row], (width, height): (u32, u32), scale: u32, pitch: usize, rgba: bool, live_tab: bool) -> Option<Vec<u8>> {
    let w = width as i32;
    let scale = scale as i32;
    let h = height as i32;
    let ri = PANEL_RIM as i32 * scale;
    let lh = LINE_H as i32 * scale;
    let info = BITMAPINFO { bmiHeader: BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h,
        biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default()
    }, ..Default::default() };
    // SAFETY: DIB, DC, and fonts are created and destroyed together. GdiFlush completes text writes before reading pixels.
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() { return None; }
        let mut bits = std::ptr::null_mut();
        let Ok(dib) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc); return None;
        };
        let create = |px: i32, weight: i32| CreateFontW(-px * scale, 0, 0, 0, weight, 0, 0, 0, GB2312_CHARSET,
            OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, w!("Microsoft YaHei"));
        let regular = create(21_i32, 400);
        let bold = create(21_i32, 650);
        let small = create(16_i32, 400);
        let rendered = (|| {
            if bits.is_null() || SelectObject(dc, dib.into()).is_invalid() || regular.is_invalid() || bold.is_invalid() || small.is_invalid() { return None; }
            let _ = SetBkMode(dc, TRANSPARENT);
            let visible = (rows.len() as i32 * lh + 2 * ri).min(h);
            rect(dc, 0, 0, w, h, BG);
            rect(dc, 0, 0, w, 2 * scale, MINT);
            rect(dc, 0, 2 * scale, scale, visible, BORDER);
            rect(dc, w-scale, 2 * scale, w, visible, BORDER);
            rect(dc, 0, visible-scale, w, visible, BORDER);
            for (i, row) in rows.iter().enumerate() {
                let top = ri + i as i32 * lh;
                let end = top + lh;
                let content = |left, right| RECT {left, top: top + 2 * scale, right, bottom: end - scale};
                let mid = w / 2;
                let pad = ri + 9 * scale;
                if row.style == Style::Tabs {
                    let _ = SelectObject(dc, bold.into());
                    let c1 = if live_tab { SELECT } else { ROW };
                    let c2 = if live_tab { ROW } else { SELECT };
                    rect(dc, ri, top, mid - 3 * scale, end - 2 * scale, c1);
                    rect(dc, mid + 3 * scale, top, w-ri, end-2*scale, c2);
                    if row.selected { rect(dc, ri, end-3*scale, mid-3*scale, end-2*scale, MINT); }
                    text(dc, &row.text, content(pad, mid-8*scale), if live_tab {MINT} else {WHITE}, scale, false);
                    text(dc, &row.right, content(mid+12*scale, w-pad), if live_tab {WHITE} else {MINT}, scale, false);
                    continue;
                }
                let bg = match (row.style, row.selected) {
                    (Style::Primary, _) => Some(MINT),
                    (_, true) => Some(SELECT),
                    (Style::Tag | Style::Item | Style::Caps, false) => Some(ROW),
                    _ => None,
                };
                if let Some(bg) = bg { rect(dc, ri, top, w-ri, end-2*scale, bg); }
                if row.selected && row.style != Style::Primary { rect(dc, ri, top, ri+2*scale, end-2*scale, MINT); }
                let primary = row.style == Style::Primary;
                let color = match row.style { Style::Primary => DARK, Style::Quiet | Style::Footer => MUTED, Style::Tag => MINT, _ => WHITE };
                let font = match row.style { Style::Footer => small, Style::Title | Style::Tag | Style::Primary => bold, _ => regular };
                let _ = SelectObject(dc, font.into());
                let right = if !row.caps.is_empty() { mid - 8*scale } else if !row.right.is_empty() { w-pad-146*scale } else { w-pad };
                text(dc, &row.text, content(pad, right), color, scale, false);
                if !row.right.is_empty() {
                    let _ = SelectObject(dc, small.into());
                    text(dc, &row.right, content(mid, w-pad), if primary {DARK} else {MUTED}, scale, true);
                }
                let mut x = mid;
                for cap in row.caps.iter().take(5) {
                    let size = (cap.chars().count() as i32 * 11 + 18).max(28) * scale;
                    if x + size > w-pad- if row.right.is_empty() {0} else {65*scale} { break; }
                    rect(dc, x, top+3*scale, x+size, end-3*scale, BORDER);
                    rect(dc, x+scale, top+4*scale, x+size-scale, end-5*scale, 0x234538);
                    let _ = SelectObject(dc, small.into());
                    text(dc, cap, content(x + 6*scale, x + size - 3*scale), MINT, scale, false);
                    x += size + 5 * scale;
                }
            }
            if !GdiFlush().as_bool() { return None; }
            let from = std::slice::from_raw_parts(bits.cast::<u8>(), width as usize * height as usize * 4);
            let mut out = vec![0; pitch * height as usize];
            for (dest, source) in out.chunks_exact_mut(pitch).zip(from.chunks_exact(width as usize * 4)) {
                for (pixel, bgra) in dest.chunks_exact_mut(4).zip(source.chunks_exact(4)) {
                    let pix = if rgba {[bgra[2],bgra[1],bgra[0],255]} else {[bgra[0],bgra[1],bgra[2],255]};
                    pixel.copy_from_slice(&pix);
                }
            }
            Some(out)
        })();
        let _ = DeleteDC(dc);
        for obj in [regular.into(), bold.into(), small.into(), dib.into()] { let _ = DeleteObject(obj); }
        rendered
    }
}
