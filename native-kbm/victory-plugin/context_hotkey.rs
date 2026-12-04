//! Context picker: observe quietly, open on a side button, edit only after a row click.
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

const EDIT_MS: u64 = 10_000;
const PANEL: u32 = 0x400;
const EXAMINE: u32 = 0x800;

#[derive(Default)]
struct State {
    seen: [Option<u64>; 5],
    open: bool,
    edit: Option<(usize, u64)>,
    result: Option<(usize, u8, u64)>,
}

impl State {
    fn close(&mut self) {
        self.open = false;
        self.edit = None;
        self.result = None;
    }

    fn mask(&mut self, now: u64) -> u32 {
        let visible = self.seen.iter().enumerate().fold(0, |bits, (i, time)| {
            let age = if i == 3 { 750 } else { 420 };
            bits | (u32::from(time.is_some_and(|t| now.saturating_sub(t) <= age)) << i)
        });
        if self.edit.is_some_and(|(i, until)| visible & (1 << i) == 0 || now > until) { self.edit = None; }
        if self.result.is_some_and(|(i, _, until)| visible & (1 << i) == 0 || now > until) { self.result = None; }
        visible
    }

    fn event(&mut self, event: u32, arg: u32, now: u64) -> u32 {
        match event {
            1 => { if let Some(time) = self.seen.get_mut(arg as usize) { *time = Some(now); } 0 }
            // v4 snapshot: live offers in bits 0..3, edit 4..6, result 8..9, panel open 10.
            2 => {
                let offers = self.mask(now);
                (offers & 15) | if offers & 16 != 0 { EXAMINE } else { 0 } | if self.open {
                PANEL | self.edit.map_or(0, |(i, _)| ((i + 1) as u32) << 4)
                    | self.result.map_or(0, |(_, status, _)| u32::from(status) << 8)
                } else { 0 }
            },
            3 => {
                if self.open { self.close(); return 1; }
                self.open = true;
                1
            }
            4 => {
                if !self.open { return 0; }
                self.mask(now);
                if arg == 0x1b {
                    if self.edit.take().is_none() { self.close(); }
                    self.result = None;
                    return 6;
                }
                self.edit.map_or(0, |(i, _)| (i + 1) as u32)
            }
            5 => {
                if let Some((i, _)) = self.edit {
                    if arg == 1 { self.edit = None; }
                    self.result = Some((i, arg as u8, now + 1_600));
                }
                0
            }
            6 => { *self = Self::default(); 0 }
            7 => {
                if self.open && arg < 5 && self.mask(now) & (1 << arg) != 0 {
                    self.edit = Some((arg as usize, now + EDIT_MS));
                    self.result = None;
                    1
                } else { 0 }
            }
            8 => { self.close(); 0 }
            9 => { self.edit = None; self.result = None; 0 }
            _ => 0,
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn victory_context_hotkey_v5(event: u32, arg: u32) -> u32 {
    static START: OnceLock<Instant> = OnceLock::new();
    static STATE: Mutex<State> = Mutex::new(State { seen: [None; 5], open: false, edit: None, result: None });
    let now = START.get_or_init(Instant::now).elapsed().as_millis() as u64;
    STATE.lock().unwrap_or_else(|e| e.into_inner()).event(event, arg, now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn observe_silently_then_open_without_capturing_and_click_a_row_to_edit() {
        let mut s = State::default();
        assert_eq!(s.event(3, 0, 0), 1);
        assert_eq!(s.event(2, 0, 0), PANEL);
        s.event(8, 0, 0);
        s.event(1, 3, 0);
        assert_eq!(s.event(2, 0, 1), 8);
        assert_eq!(s.event(3, 0, 2), 1);
        assert_eq!(s.event(2, 0, 3), PANEL | 8);
        assert_eq!(s.event(4, b'W'.into(), 3), 0);
        assert_eq!(s.event(7, 3, 4), 1);
        assert_eq!(s.event(4, b'E'.into(), 5), 4);
        s.event(5, 1, 5);
        assert_eq!(s.event(2, 0, 6), PANEL | 8 | 0x100);
        assert_eq!(s.event(4, b'E'.into(), 6), 0);
        s.event(8, 0, 7);
        assert_eq!(s.event(4, b'E'.into(), 8), 0);
    }

    #[test]
    fn the_clicked_action_is_pinned_and_expiration_cancels_it() {
        let mut s = State::default();
        s.event(1, 0, 0);
        s.event(1, 3, 0);
        s.event(3, 0, 1);
        assert_eq!(s.event(7, 0, 2), 1);
        assert_eq!(s.event(4, b'E'.into(), 3), 1);
        assert_eq!(s.event(4, b'E'.into(), 500), 0);
        assert_eq!(s.event(7, 0, 500), 0);
        assert_eq!(s.event(2, 0, 500), PANEL | 8);
        assert_eq!(s.event(2, 0, 800), PANEL);
    }

    #[test]
    fn escape_cancels_edit_before_closing_and_reset_clears_offers() {
        let mut s = State::default();
        s.event(1, 1, 0);
        s.event(3, 0, 1);
        s.event(7, 1, 1);
        assert_eq!(s.event(4, 0x1b, 2), 6);
        assert_eq!(s.event(2, 0, 2), PANEL | 2);
        assert_eq!(s.event(4, 0x1b, 3), 6);
        assert_eq!(s.event(2, 0, 3), 2);
        s.event(3, 0, 4);
        s.event(6, 0, 5);
        assert_eq!(s.event(2, 0, 6), 0);
    }
}
