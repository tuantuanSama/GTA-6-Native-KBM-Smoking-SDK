//! Host-side bridge for the optional, adjacent context hotkey plugin.
use crate::{context_ui::{self, Target}, native_keys};
use std::sync::{Mutex, OnceLock, atomic::{AtomicBool, AtomicU64, Ordering::Relaxed}};
use std::time::Instant;
use std::collections::BTreeMap;

pub(crate) fn package_root() -> Option<std::path::PathBuf> {
    if let Some(path) = std::env::var_os("DARNER_NATIVE_KBM_DIR") {
        return Some(path.into());
    }
    let exe = std::env::current_exe().ok()?;
    let adjacent = exe.parent()?.join("native-kbm");
    if adjacent.is_dir() { Some(adjacent) } else { Some(exe.parent()?.parent()?.to_owned()) }
}

type Event = extern "system" fn(u32, u32) -> u32;
static EVENT: OnceLock<Option<Event>> = OnceLock::new();

pub fn initialize() -> bool {
    EVENT.get_or_init(|| {
        // Only this launcher opt-in and a DLL at the installed package path enable the plugin.
        (native_keys::enabled() && std::env::var_os("DARNER_NATIVE_CONTEXT_PLUGIN").is_some_and(|v| v == "1"))
            .then(load).flatten()
    }).is_some_and(|_| {
        let _ = ACTIONS.get_or_init(read_actions);
        crate::script_hud::init();
        true
    })
}

#[cfg(windows)]
fn load() -> Option<Event> {
    use std::{ffi::c_void, os::windows::ffi::OsStrExt};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryExW(path: *const u16, reserved: *mut c_void, flags: u32) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, symbol: *const u8) -> *const c_void;
    }
    let path = package_root()?.join("plugins").join("darner-context-hotkey.dll");
    let path: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: absolute UTF-16 path; dependency search is restricted to System32.
    let module = unsafe { LoadLibraryExW(path.as_ptr(), std::ptr::null_mut(), 0x800) };
    if module.is_null() { return None; }
    // SAFETY: the loaded image stays loaded; this export's name versions its C ABI.
    let addr = unsafe { GetProcAddress(module, c"victory_context_hotkey_v5".as_ptr().cast()) };
    if addr.is_null() { return None; }
    // SAFETY: see the v5 export declaration in the separately built plugin.
    Some(unsafe { std::mem::transmute::<*const c_void, Event>(addr) })
}

#[cfg(not(windows))]
fn load() -> Option<Event> { None }

pub fn active() -> bool { EVENT.get().is_some_and(Option::is_some) }

fn event(op: u32, arg: u32) -> u32 {
    EVENT.get().and_then(|entry| *entry).map_or(0, |call| call(op, arg))
}

static WORLD_SEEN: AtomicU64 = AtomicU64::new(0);
static EXAMINE_SEEN: AtomicU64 = AtomicU64::new(0);
pub(crate) fn clock() -> u64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    ORIGIN.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

pub fn observe(action: u32) {
    if action == 3 { WORLD_SEEN.store(clock(), Relaxed); }
    if action == 4 { EXAMINE_SEEN.store(clock(), Relaxed); }
    event(1, action);
}

/// Read only the recent, exact world offer from the device query paths.
pub fn world_offered() -> bool {
    let last = WORLD_SEEN.load(Relaxed);
    last > 0 && clock().saturating_sub(last) <= 750
}
// This catalog is display metadata, not proof that a listed action was offered or is remappable.
#[derive(Debug)]
pub struct ActionInfo { pub name: String, pub category: String, pub caps: Vec<String> }
static ACTIONS: OnceLock<BTreeMap<u32, ActionInfo>> = OnceLock::new();
fn read_actions() -> BTreeMap<u32, ActionInfo> {
    let Some(file) = package_root().map(|p| p.join("plugins/context-actions.tsv")) else { return BTreeMap::new() };
    let Ok(text) = std::fs::read_to_string(file) else { return BTreeMap::new() };
    text.lines().take(1024).filter_map(|line| {
        let mut cells = line.splitn(4, '\t');
        let action = u32::from_str_radix(cells.next()?, 16).ok()?;
        let name = cells.next()?.to_owned();
        let category = cells.next()?.to_owned();
        let caps = cells.next().unwrap_or("").split('|').filter(|s| !s.is_empty()).take(8).map(String::from).collect();
        Some((action, ActionInfo { name, category, caps }))
    }).collect()
}

pub fn catalog() -> Option<&'static BTreeMap<u32, ActionInfo>> { ACTIONS.get() }
pub fn action_info(hash: u32) -> Option<&'static ActionInfo> { catalog()?.get(&hash) }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SeenPrompt {
    text: [u8; 80],
    length: u8,
    action: u32,
}
impl SeenPrompt {
    pub fn new(label: &str, action: u32) -> Self {
        let mut text = [0; 80];
        let mut end = label.len().min(text.len());
        while !label.is_char_boundary(end) { end -= 1; }
        text[..end].copy_from_slice(&label.as_bytes()[..end]);
        Self {text, length: end as u8, action}
    }
    pub fn label(&self) -> &str {
        std::str::from_utf8(&self.text[..self.length as usize]).unwrap_or("")
    }
    pub fn action_hash(&self) -> u32 { self.action }
    pub fn description(&self) -> Option<&'static str> {
        Some(&ACTIONS.get()?.get(&self.action)?.name)
    }
    pub fn category(&self) -> Option<&'static str> {
        Some(&ACTIONS.get()?.get(&self.action)?.category)
    }
}
const SHOWN_PROMPTS: usize = 4;
static SEEN: Mutex<[Option<(SeenPrompt, u64)>; SHOWN_PROMPTS]> = Mutex::new([None; SHOWN_PROMPTS]);
pub fn note_prompt(label: &str, action: u32) {
    if label.is_empty() && (action == 0 || !ACTIONS.get().is_some_and(|names| names.contains_key(&action))) { return; }
    let prompt = SeenPrompt::new(label, action);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let now = clock();
    for entry in seen.iter_mut() {
        if entry.is_some_and(|(previous, _)| previous.label() == prompt.label()
            && (previous.action == 0 || action == 0 || previous.action == action)) {
            let previous = entry.unwrap().0;
            *entry = Some((if action == 0 { previous } else { prompt }, now));
            return;
        }
    }
    if let Some(entry) = seen.iter_mut().min_by_key(|s| s.map_or(0, |(_, last)| last)) {
        *entry = Some((prompt, now));
    }
}
const WORKOUT_MS: u64 = 1_100;
// Only the checked native context reader sets this; shared prompt buttons do not.
static WORKOUT_CONTEXT: AtomicBool = AtomicBool::new(false);
pub fn set_workout_context(active: bool) { WORKOUT_CONTEXT.store(active, Relaxed); }
static ACTIVITY: Mutex<Activity> = Mutex::new(Activity { named: 0, left: 0, right: 0, quit: 0 });
#[derive(Default)]
struct Activity { named: u64, left: u64, right: u64, quit: u64 }
impl Activity {
    fn workout(&self, now: u64) -> u8 {
        let recent = |t| t != 0 && now.saturating_sub(t) <= WORKOUT_MS;
        if recent(self.named) { 2 }
        else if recent(self.left) && recent(self.right) && recent(self.quit) { 1 }
        else { 0 }
    }
}
pub fn note_workout_prompt(label: &str, hash: u32) {
    let named = matches!(label, "卧推" | "Bench Press" | "肩部推举" | "Shoulder Press" | "力量训练" | "Strength Workout");
    if !named && !matches!(hash, 0x2b314a1e | 0x26e9cd17 | 0xe9094ba0) { return; }
    let mut activity = ACTIVITY.lock().unwrap_or_else(|e| e.into_inner());
    let now = clock();
    if named { activity.named = now; }
    match hash {
        0x2b314a1e => activity.left = now,
        0x26e9cd17 => activity.right = now,
        0xe9094ba0 => activity.quit = now,
        _ => {},
    }
}
/// A named HUD label is stronger than the shared script/quit prompts.
pub fn workout_state() -> u8 {
    workout_evidence(WORKOUT_CONTEXT.load(Relaxed),
        ACTIVITY.lock().unwrap_or_else(|e| e.into_inner()).workout(clock()))
}
fn workout_evidence(native: bool, prompt: u8) -> u8 { if native { 3 } else { prompt } }

/// Scene changes invalidate observations immediately; catalog rows never renew them.
pub(crate) fn invalidate_scene_prompts() {
    crate::script_hud::clear();
    crate::reviewed_keys::clear();
    crate::wheel_keys::clear();
    WORLD_SEEN.store(0, Relaxed);
    EXAMINE_SEEN.store(0, Relaxed);
    WORKOUT_CONTEXT.store(false, Relaxed);
    *ACTIVITY.lock().unwrap_or_else(|e| e.into_inner()) = Activity::default();
    *SEEN.lock().unwrap_or_else(|e| e.into_inner()) = [None; SHOWN_PROMPTS];
}

pub fn observed_prompts() -> [Option<SeenPrompt>; SHOWN_PROMPTS] {
    let now = clock();
    SEEN.lock().unwrap_or_else(|e| e.into_inner()).map(|entry| {
        entry.filter(|(_, last)| now.saturating_sub(*last) <= 950).map(|(seen, _)| seen)
    })
}

pub fn examine_offered() -> bool {
    let last = EXAMINE_SEEN.load(Relaxed);
    last > 0 && clock().saturating_sub(last) <= 420
}
pub const PANEL_OPEN: u32 = 0x400;
pub const EXAMINE_OFFERED: u32 = 0x800;
pub fn offer_bits(snapshot: u32) -> u32 {
    (snapshot & 15) | if snapshot & EXAMINE_OFFERED != 0 { 16 } else { 0 }
}
pub fn snapshot() -> u32 { event(2, 0) }
pub fn panel_open() -> bool { snapshot() & PANEL_OPEN != 0 }
pub fn side(button: u32) -> bool {
    if event(3, button) == 0 { return false; }
    set_layout(None);
    context_ui::reset();
    true
}
pub fn clear() { crate::script_hud::clear(); crate::reviewed_keys::clear(); crate::wheel_keys::clear(); WORKOUT_CONTEXT.store(false, Relaxed); WORLD_SEEN.store(0, Relaxed); EXAMINE_SEEN.store(0, Relaxed); event(6, 0); set_layout(None); context_ui::reset(); context_ui::set_seat(context_ui::Seat::Unknown); context_ui::set_layer(context_ui::Layer::Unknown); *ACTIVITY.lock().unwrap_or_else(|e| e.into_inner()) = Activity::default(); *SEEN.lock().unwrap_or_else(|e| e.into_inner()) = [None; SHOWN_PROMPTS]; }

pub const LINE_H: u32 = 28;
pub const PANEL_ROWS: usize = 13;
pub const PANEL_RIM: u32 = 10;

/// Output-space coordinates for the last drawn panel, with one hit target per text line.
#[derive(Clone, Copy)]
pub struct PanelLayout {
    pub output: (u32, u32),
    pub origin: (u32, u32),
    pub width: u32,
    pub scale: u32,
    pub targets: [Target; PANEL_ROWS],
    pub split: Option<(u32, Target)>,
    pub page_next: Option<u32>,
}

impl PanelLayout {
    fn hit(self, (x, y): (i32, i32), (w, h): (u32, u32)) -> Option<Target> {
        if x < 0 || y < 0 || x as u32 >= w || y as u32 >= h || self.scale == 0 { return None; }
        let x = (x as u64 * u64::from(self.output.0) / u64::from(w)) as u32;
        let y = (y as u64 * u64::from(self.output.1) / u64::from(h)) as u32;
        let (x, y) = (x.checked_sub(self.origin.0)?, y.checked_sub(self.origin.1)?);
        if x < PANEL_RIM * self.scale || x >= self.width.saturating_sub(PANEL_RIM * self.scale) { return None; }
        let row = y.checked_sub(PANEL_RIM * self.scale)? / (LINE_H * self.scale);
        if let Some((at, target)) = self.split && at == row && x >= self.width / 2 { return Some(target); }
        if self.page_next == Some(row) && x >= self.width / 2 { return Some(Target::Next); }
        self.targets.get(row as usize).copied().filter(|&target| target != Target::None)
    }
}

// The renderer publishes the hit map. The window thread copies it before taking the plugin lock.
static LAYOUT: Mutex<Option<PanelLayout>> = Mutex::new(None);
pub fn set_layout(layout: Option<PanelLayout>) {
    *LAYOUT.lock().unwrap_or_else(|e| e.into_inner()) = layout;
}
pub fn click(point: (i32, i32), client: (u32, u32)) {
    let hit = LAYOUT.lock().unwrap_or_else(|e| e.into_inner()).and_then(|layout| layout.hit(point, client));
    if let Some(target) = hit { context_ui::activate(target); }
}
pub fn begin_edit(slot: u8) { event(7, u32::from(slot)); }
pub fn cancel_edit() { event(9, 0); }
pub fn close_panel() { event(8, 0); set_layout(None); context_ui::reset(); }
pub fn navigate(command: u8) {
    let layout = *LAYOUT.lock().unwrap_or_else(|e| e.into_inner());
    context_ui::navigate(command, layout)
}

/// Called before publishing a fresh raw key press. True means hold it back through its release.
pub fn key(vk: u8, standard: bool) -> bool {
    if context_ui::local_key(vk, standard) { return true; }
    match event(4, u32::from(vk)) {
        action @ 1..=5 => {
            let row = match action { 1 => 0, 2 | 3 => 1, 4 => 2, 5 => 3, _ => unreachable!() };
            let status = if !native_keys::valid_key(row, vk) {
                2
            } else if native_keys::request_code(row, vk) {
                1
            } else {
                3
            };
            event(5, status);
            true
        }
        6 => true,
        _ => false,
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checked_context_is_independent_of_missing_prompt_text() {
        assert_eq!(workout_evidence(true, 0), 3);
        assert_eq!(workout_evidence(false, 0), 0);
        assert_eq!(workout_evidence(false, 1), 1);
        assert_eq!(workout_evidence(true, 2), 3);
    }

    #[test]
    fn shared_script_buttons_alone_do_not_prove_workout() {
        let mut a = Activity { left: 100, right: 101, ..Activity::default() };
        assert_eq!(a.workout(120), 0);
        a.quit = 110;
        assert_eq!(a.workout(120), 1);
        a.named = 115;
        assert_eq!(a.workout(120), 2);
        assert_eq!(a.workout(2_000), 0);
    }
    #[test]
    fn hit_map_matches_scaled_client_and_only_the_visible_rows() {
        let mut targets = [Target::None; PANEL_ROWS];
        targets[..5].copy_from_slice(&[Target::None, Target::Edit(3), Target::Edit(0), Target::None, Target::Close]);
        let layout = PanelLayout { output: (1000, 600), origin: (600, 10), width: 350, scale: 1, targets, split: None, page_next: None };
        assert_eq!(layout.hit((350, 27), (500, 300)), Some(Target::Edit(3)));
        assert_eq!(layout.hit((350, 40), (500, 300)), Some(Target::Edit(0)));
        assert_eq!(layout.hit((350, 68), (500, 300)), Some(Target::Close));
        assert_eq!(layout.hit((350, 12), (500, 300)), None);
        assert_eq!(layout.hit((10, 17), (500, 300)), None);
        assert_eq!(layout.hit((350, 17), (0, 0)), None);
    }
}
