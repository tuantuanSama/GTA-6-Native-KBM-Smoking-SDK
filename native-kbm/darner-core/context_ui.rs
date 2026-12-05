//! Navigation for the game-window keybinding workbench. No title pointers enter this module.
use crate::context_hotkey::{self as hot, SeenPrompt};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

pub const LIST_ROWS: usize = 6;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Layer { #[default] Unknown, Play, Pause, Map, Settings, Saves, Photo, Shop, Phone, Scanner, Wheel, Radio, Trunk }
static LAYER: AtomicU8 = AtomicU8::new(0);
pub fn set_layer(layer: Layer) {
    if LAYER.swap(layer as u8, Relaxed) != layer as u8 {
        hot::invalidate_scene_prompts();
        hot::cancel_edit();
        clear_edit();
    }
    if layer != Layer::Wheel { crate::wheel_keys::clear(); }
    if wheel_capture().is_some_and(|slot| !crate::wheel_keys::offered(slot)) {
        WHEEL_EDIT.store(0, Relaxed);
        WHEEL_RESULT.store(0, Relaxed);
    }
}
pub fn layer() -> Layer {
    [Layer::Unknown, Layer::Play, Layer::Pause, Layer::Map, Layer::Settings, Layer::Saves,
        Layer::Photo, Layer::Shop, Layer::Phone, Layer::Scanner, Layer::Wheel, Layer::Radio, Layer::Trunk]
        .get(LAYER.load(Relaxed) as usize).copied().unwrap_or_default()
}

/// Physical keypad scans, including Num Lock off; also support the ordinary arrows and Enter.
pub fn navigation_command(vk: u8, scan: u32) -> u8 {
    match (vk, scan) {
        (0x0d, _) | (0x65, _) => 3,
        (0x1b, _) => 8,
        (0x68 | 0x26, _) => 1,
        (0x62 | 0x28, _) => 2,
        (0x64 | 0x25, _) => 4,
        (0x66 | 0x27, _) => 5,
        (0x60 | 0x08, _) => 6,
        (0x67 | 0x09, _) => 7,
        (_, 0x48) => 1, (_, 0x50) => 2, (_, 0x4c) => 3,
        (_, 0x4b) => 4, (_, 0x4d) => 5, (_, 0x52) => 6, (_, 0x47) => 7,
        _ => 0,
    }
}

/// Only the first key down across the raw and legacy window channels advances the picker.
pub fn nav_edge(held: &mut u8, command: u8, released: bool, repeat: bool) -> bool {
    let bit = 1 << (command - 1);
    if released { *held &= !bit; return false; }
    if repeat || *held & bit != 0 { return false; }
    *held |= bit;
    true
}


#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Seat { #[default] Unknown, Foot, Driver, Cycle, Passenger, Air, Parachute, Swim }
static SEAT: AtomicU8 = AtomicU8::new(0);
pub fn set_seat(seat: Seat) {
    if SEAT.swap(seat as u8, Relaxed) != seat as u8 {
        hot::invalidate_scene_prompts();
        hot::cancel_edit();
        clear_edit();
    }
    if seat != Seat::Driver { DRIVE_EDIT.store(0, Relaxed); }
}
pub fn seat() -> Seat {
    [Seat::Unknown, Seat::Foot, Seat::Driver, Seat::Cycle, Seat::Passenger, Seat::Air, Seat::Parachute, Seat::Swim]
        .get(SEAT.load(Relaxed) as usize).copied().unwrap_or_default()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Entry { Live(u8), Drive(u8), Guide(u8), Hud(crate::script_hud::Prompt), Seen(SeenPrompt), Catalog(u32) }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Page { Live, Categories, Category(u16) }
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Target {
    #[default] None, Live, Library, Category(u16), Detail(Entry), Edit(u8), DriveEdit(u8), ReviewedEdit(u8), WheelEdit(u8), Back, Close, Prev, Next,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Nav { pub page: Page, pub detail: Option<Entry>, pub offset: usize, pub row: usize }
impl Nav {
    const fn new() -> Self { Self { page: Page::Live, detail: None, offset: 0, row: 3 } }
    fn go(&mut self, target: Target) {
        match target {
            Target::Live => *self = Self::new(),
            Target::Library => *self = Self {page: Page::Categories, ..Self::new()},
            Target::Category(n) => *self = Self {page: Page::Category(n), ..Self::new()},
            Target::Detail(item) => { self.detail = Some(item); self.row = 6; }
            Target::Back => {
                if self.detail.take().is_some() { self.row = 3; }
                else if matches!(self.page, Page::Category(_)) { self.go(Target::Library); }
                else { self.go(Target::Live); }
            }
            Target::Prev => { self.offset = self.offset.saturating_sub(LIST_ROWS); self.row = 3; }
            Target::Next => { self.offset = self.offset.saturating_add(LIST_ROWS); self.row = 3; }
            _ => {}
        }
    }
}
static NAV: Mutex<Nav> = Mutex::new(Nav::new());
pub fn nav() -> Nav { *NAV.lock().unwrap_or_else(|err| err.into_inner()) }
pub fn reset() { *NAV.lock().unwrap_or_else(|err| err.into_inner()) = Nav::new(); clear_edit(); }
static DRIVE_EDIT: AtomicU8 = AtomicU8::new(0);
static DRIVE_RESULT: AtomicU8 = AtomicU8::new(0);
static REVIEWED_EDIT: AtomicU8 = AtomicU8::new(0);
static REVIEWED_RESULT: AtomicU8 = AtomicU8::new(0);
static WHEEL_EDIT: AtomicU8 = AtomicU8::new(0);
static WHEEL_RESULT: AtomicU8 = AtomicU8::new(0);
fn clear_edit() {
    DRIVE_EDIT.store(0, Relaxed);
    DRIVE_RESULT.store(0, Relaxed);
    REVIEWED_EDIT.store(0, Relaxed);
    REVIEWED_RESULT.store(0, Relaxed);
    WHEEL_EDIT.store(0, Relaxed);
    WHEEL_RESULT.store(0, Relaxed);
}
pub fn drive_capture() -> Option<u8> { DRIVE_EDIT.load(Relaxed).checked_sub(1) }
pub fn drive_result() -> u8 { DRIVE_RESULT.load(Relaxed) }
pub fn reviewed_capture() -> Option<u8> { REVIEWED_EDIT.load(Relaxed).checked_sub(1) }
pub fn reviewed_result() -> u8 { REVIEWED_RESULT.load(Relaxed) }
pub fn wheel_capture() -> Option<u8> { WHEEL_EDIT.load(Relaxed).checked_sub(1) }
pub fn wheel_result() -> u8 { WHEEL_RESULT.load(Relaxed) }
// The window thread prunes expired capture before deciding whether navigation owns a key.
fn refresh_wheel_edit(edit: &AtomicU8, result: &AtomicU8, standard: bool, offered: impl FnOnce(u8) -> bool) -> Option<u8> {
    let slot = edit.load(Relaxed).checked_sub(1)?;
    if standard && offered(slot) { return Some(slot); }
    edit.store(0, Relaxed);
    result.store(0, Relaxed);
    None
}
pub fn local_capture(standard: bool) -> bool {
    let wheel = refresh_wheel_edit(&WHEEL_EDIT, &WHEEL_RESULT, standard, crate::wheel_keys::offered);
    drive_capture().is_some() || reviewed_capture().is_some() || wheel.is_some()
}
pub fn local_key(vk: u8, standard: bool) -> bool {
    if let Some(slot) = refresh_wheel_edit(&WHEEL_EDIT, &WHEEL_RESULT, standard, crate::wheel_keys::offered) {
        if vk == 0x1b { clear_edit(); return true; }
        let result = crate::wheel_keys::request(slot, vk);
        if result == 1 { WHEEL_EDIT.store(0, Relaxed); }
        WHEEL_RESULT.store(result, Relaxed);
        return true;
    }
    if let Some(slot) = reviewed_capture() {
        if vk == 0x1b || !standard || !crate::reviewed_keys::offered(slot) { clear_edit(); return true; }
        let result = crate::reviewed_keys::request(slot, vk);
        if result == 1 { REVIEWED_EDIT.store(0, Relaxed); }
        REVIEWED_RESULT.store(result, Relaxed);
        return true;
    }
    let Some(slot) = drive_capture() else { return false; };
    if vk == 0x1b { clear_edit(); return true; }
    let result = crate::drive_keys::request(slot,vk);
    if result == 1 { DRIVE_EDIT.store(0, Relaxed); }
    DRIVE_RESULT.store(result, Relaxed);
    true
}

pub fn activate(target: Target) {
    match target {
        Target::Edit(i) => { clear_edit(); hot::begin_edit(i); }
        Target::DriveEdit(i) if seat() == Seat::Driver => {
            hot::cancel_edit();
            clear_edit();
            DRIVE_EDIT.store(i + 1, Relaxed);
        }
        Target::DriveEdit(_) => {},
        Target::ReviewedEdit(i) if crate::reviewed_keys::offered(i) => {
            hot::cancel_edit();
            clear_edit();
            REVIEWED_EDIT.store(i + 1, Relaxed);
        }
        Target::ReviewedEdit(_) => {},
        Target::WheelEdit(i) if crate::wheel_keys::offered(i) => {
            hot::cancel_edit();
            clear_edit();
            WHEEL_EDIT.store(i + 1, Relaxed);
        }
        Target::WheelEdit(_) => {},
        Target::Close => hot::close_panel(),
        Target::None => {},
        _ => { hot::cancel_edit(); clear_edit(); NAV.lock().unwrap_or_else(|err| err.into_inner()).go(target); hot::set_layout(None); }
    }
}

fn selected_target(targets: &[Target], row: usize) -> usize {
    if targets.get(row).is_some_and(|t| *t != Target::None) { return row; }
    targets.iter().enumerate().skip(3).find(|(_, t)| **t != Target::None).map_or(1, |(i, _)| i)
}

pub fn horizontal(nav: Nav, row: usize, right: bool, prev: bool, next: bool) -> Target {
    if nav.detail.is_some() && row != 1 {
        return if right { Target::None } else { Target::Back };
    }
    if row == 1 {
        return if right { Target::Library } else { Target::Live };
    }
    if right && next { return Target::Next; }
    if !right && prev { return Target::Prev; }
    match (nav.page, right) {
        (Page::Live, true) => Target::Library,
        (Page::Categories, false) => Target::Live,
        (Page::Category(_), false) => Target::Back,
        _ => Target::None,
    }
}

fn active_row(targets: &[Target], row: usize, dir: i32) -> usize {
    let steps = 1..=targets.len();
    steps.map(|step| (row as i32 + dir * step as i32).rem_euclid(targets.len() as i32) as usize)
        .find(|&i| targets[i] != Target::None).unwrap_or(row)
}

/// Normal movement keys are not consumed while browsing.
pub fn navigate(cmd: u8, layout: Option<hot::PanelLayout>) {
    if cmd == 8 { activate(Target::Close); return; }
    if cmd == 6 { activate(Target::Back); return; }
    if cmd == 7 {
        activate(if nav().page == Page::Live { Target::Library } else { Target::Live });
        return;
    }
    let Some(layout) = layout else { return; };
    let mut n = NAV.lock().unwrap_or_else(|err| err.into_inner());
    let row = selected_target(&layout.targets, n.row);
    let target = match cmd {
        1 | 2 => { n.row = active_row(&layout.targets, row, if cmd == 1 { -1 } else { 1 }); Target::None }
        3 if row == 1 && n.page != Page::Live => Target::Library,
        3 => layout.targets.get(row).copied().unwrap_or_default(),
        4 | 5 => horizontal(*n, row, cmd == 5, layout.targets.contains(&Target::Prev), layout.page_next.is_some()),
        _ => Target::None,
    };
    drop(n);
    activate(target);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_layer_or_seat_change_expires_live_prompts_but_a_refresh_does_not() {
        set_layer(Layer::Play);
        set_seat(Seat::Foot);
        hot::note_prompt("放下", 0xa9f2f468);
        hot::observe(3);
        crate::script_hud::observe(123, crate::script_hud::Route::Meter, &[83]);
        set_layer(Layer::Play);
        set_seat(Seat::Foot);
        assert!(hot::world_offered());
        assert!(hot::observed_prompts().iter().any(Option::is_some));
        assert!(crate::script_hud::snapshot().iter().any(Option::is_some));
        set_layer(Layer::Pause);
        assert!(!hot::world_offered());
        assert!(hot::observed_prompts().iter().all(Option::is_none));
        assert!(crate::script_hud::snapshot().iter().all(Option::is_none));
        set_layer(Layer::Play);
        hot::note_prompt("放下", 0xa9f2f468);
        hot::observe(3);
        set_seat(Seat::Driver);
        assert!(!hot::world_offered());
        assert!(hot::observed_prompts().iter().all(Option::is_none));
        set_seat(Seat::Unknown);
        set_layer(Layer::Unknown);
    }

    #[test]
    fn detail_back_keeps_the_category_page() {
        let mut n = Nav::new();
        n.go(Target::Category(3));
        n.go(Target::Next);
        n.go(Target::Detail(Entry::Catalog(0x123)));
        n.go(Target::Back);
        assert_eq!(n.page, Page::Category(3));
        assert_eq!(n.offset, 6);
        assert!(n.detail.is_none());
        n.go(Target::Back);
        assert_eq!(n.page, Page::Categories);
    }
    #[test]
    fn regular_enter_and_both_keypad_forms_are_supported() {
        for scan in [0x1c, 0xe01c] { assert_eq!(navigation_command(0x0d, scan), 3); }
        assert_eq!(navigation_command(0x68, 0x48), 1);
        assert_eq!(navigation_command(0x26, 0xe048), 1);
        assert_eq!(navigation_command(0x0c, 0x4c), 3);
        assert_eq!(navigation_command(0x2d, 0x52), 6);
        assert_eq!(navigation_command(b'W', 0x11), 0);
        let mut held = 0;
        assert!(nav_edge(&mut held, 3, false, false));
        assert!(!nav_edge(&mut held, 3, false, false));
        assert!(!nav_edge(&mut held, 3, true, false));
        assert!(nav_edge(&mut held, 3, false, false));
    }
    #[test]
    fn ordinary_arrows_cover_tabs_pages_and_back() {
        for (vk, cmd) in [(0x26,1),(0x28,2),(0x25,4),(0x27,5),(0x0d,3)] {
            assert_eq!(navigation_command(vk,0),cmd);
        }
        let mut nav = Nav::new();
        assert_eq!(horizontal(nav,1,true,false,false), Target::Library);
        assert_eq!(horizontal(nav,3,true,false,true), Target::Next);
        nav.go(Target::Category(2));
        assert_eq!(horizontal(nav,3,false,false,true), Target::Back);
        nav.go(Target::Detail(Entry::Live(4)));
        assert_eq!(horizontal(nav,6,false,false,false), Target::Back);
    }
    #[test]
    fn expired_capture_releases_navigation_and_does_not_reappear_with_a_new_prompt() {
        let edit = AtomicU8::new(1);
        let result = AtomicU8::new(3);
        assert_eq!(refresh_wheel_edit(&edit, &result, true, |slot| slot == 0), Some(0));
        assert_eq!(refresh_wheel_edit(&edit, &result, true, |_| false), None);
        assert_eq!(edit.load(Relaxed), 0);
        assert_eq!(result.load(Relaxed), 0);
        assert_eq!(refresh_wheel_edit(&edit, &result, true, |_| true), None);
        // A new explicit edit is required even if the native prompt returns.
        edit.store(2, Relaxed);
        assert_eq!(refresh_wheel_edit(&edit, &result, true, |slot| slot == 1), Some(1));
        assert_eq!(refresh_wheel_edit(&edit, &result, false, |_| true), None);
        assert_eq!(edit.load(Relaxed), 0);
    }

    #[test]
    fn keyboard_selection_skips_labels() {
        let rows = [Target::None, Target::Live, Target::None, Target::Edit(4), Target::Close];
        assert_eq!(active_row(&rows, 1, 1), 3);
        assert_eq!(active_row(&rows, 3, -1), 1);
        assert_eq!(active_row(&rows, 4, 1), 1);
    }
}
