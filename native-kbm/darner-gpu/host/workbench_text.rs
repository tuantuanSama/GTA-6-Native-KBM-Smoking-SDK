//! Chinese text rasterisation for the native keyboard/mouse workbench.

use windows::Win32::{Foundation::{COLORREF, RECT}, Graphics::Gdi::*};
use windows::core::{PCWSTR, w};


// Only our text is rasterised on the CPU. The existing menu upload still sends one picture
// on a repaint; there is no title-memory read, extra upload, or per-frame rasterisation.
pub(in crate::host) fn paint_picker(lines: &[String], size: (u32, u32), rim: u32, scale: u32,
                    colours: [&[u8]; 2], pitch: usize, smooth: bool) -> Option<Vec<u8>> {
    // Rasterize at output pixels instead of scaling the small settings bitmap.
    paint_text(lines, size, rim, 1, colours, pitch, (12 * scale, darner_core::context_hotkey::LINE_H * scale, 24 * scale), smooth)
}

fn paint_text(lines: &[String], (width, height): (u32, u32), rim: u32, scale: u32,
              colours: [&[u8]; 2], pitch: usize, (cell_w, cell_h, font_px): (u32, u32, u32), smooth: bool) -> Option<Vec<u8>> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32, biHeight: -(height as i32), biPlanes: 1,
            biBitCount: 32, biCompression: BI_RGB.0, ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: GDI objects belong to this repaint. The DIB and the string/advance arrays outlive
    // the drawing calls. GdiFlush makes the DIB readable, and the DC is released before its objects.
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() { return None; }
        let mut bits = std::ptr::null_mut();
        let Ok(dib) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            return None;
        };
        let font = CreateFontW(-(font_px as i32), 0, 0, 0, if smooth { 600 } else { 400 }, 0, 0, 0, GB2312_CHARSET,
            OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, if smooth { ANTIALIASED_QUALITY } else { NONANTIALIASED_QUALITY }, 0, w!("Microsoft YaHei"));
        let result = (|| {
            if bits.is_null() || font.is_invalid() || SelectObject(dc, dib.into()).is_invalid()
                || SelectObject(dc, font.into()).is_invalid() { return None; }
            let mut indices = [0u16; 3];
            if GetGlyphIndicesW(dc, w!("设置键"), 3, indices.as_mut_ptr(), GGI_MARK_NONEXISTING_GLYPHS) != 3
                || indices.contains(&0xffff) { return None; }
            let _ = SetBkMode(dc, TRANSPARENT);
            let _ = SetTextColor(dc, COLORREF(0x00ff_ffff));
            if !PatBlt(dc, 0, 0, width as i32, height as i32, BLACKNESS).as_bool() { return None; }
            let cols = (width - 2 * rim) / cell_w;
            for (row, line) in lines.iter().take(((height - 2 * rim) / cell_h) as usize).enumerate() {
                let line = clip(line, cols as usize);
                if line.is_empty() { continue; }
                let y = rim + row as u32 * cell_h;
                let mut text = Vec::with_capacity(line.len());
                let mut advance = Vec::with_capacity(line.len());
                for ch in line.chars() {
                    let advance_px = cell_w as i32 * if ch.is_ascii() { 1 } else { 2 };
                    text.push(if ch.len_utf16() == 1 { ch as u16 } else { b'?' as u16 });
                    advance.push(advance_px);
                }
                let rect = RECT { left: rim as i32, top: y as i32, right: (width - rim) as i32, bottom: (y + cell_h) as i32 };
                if !ExtTextOutW(dc, rim as i32, y as i32, ETO_CLIPPED, Some(&rect),
                    PCWSTR(text.as_ptr()), text.len() as u32, Some(advance.as_ptr())).as_bool() { return None; }
            }
            if !GdiFlush().as_bool() { return None; }
            let mask = std::slice::from_raw_parts(bits.cast::<u8>(), width as usize * height as usize * 4);
            let bytes = colours[0].len();
            let scale = scale as usize;
            let mut out = vec![0; pitch * height as usize * scale];
            for (y, row) in mask.chunks_exact(width as usize * 4).enumerate() {
                let start = y * pitch * scale;
                for (x, bgra) in row.chunks_exact(4).enumerate() {
                    let at = start + x * bytes * scale;
                    if smooth {
                        let alpha = u32::from(bgra[0]);
                        for (i, byte) in out[at..at+bytes].iter_mut().enumerate() {
                            *byte = ((u32::from(colours[0][i]) * (255-alpha) + u32::from(colours[1][i]) * alpha + 127) / 255) as u8;
                        }
                    } else {
                        let colour = colours[usize::from(bgra[0] >= 128)];
                        for cell in out[at..at + bytes * scale].chunks_exact_mut(bytes) { cell.copy_from_slice(colour); }
                    }
                }
                for i in 1..scale { out.copy_within(start..start + pitch, start + pitch * i); }
            }
            Some(out)
        })();
        let _ = DeleteDC(dc);
        let _ = DeleteObject(dib.into());
        if !font.is_invalid() { let _ = DeleteObject(font.into()); }
        result
    }
}

pub(super) fn clip(s: &str, cap: usize) -> &str {
    let mut used = 0;
    for (at, c) in s.char_indices() {
        used += if c.is_ascii() { 1 } else { 2 };
        if used > cap { return &s[..at]; }
    }
    s
}

