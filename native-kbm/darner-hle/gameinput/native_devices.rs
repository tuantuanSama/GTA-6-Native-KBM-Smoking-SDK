//! Preserve physical device edges independently of the title's frame rate.
use super::{Hub, KeyState, MouseState, Value, KEYBOARD, MOUSE, host, lock, native_audit, now};
use std::collections::VecDeque;
use std::sync::{LazyLock, Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use darner_core::{context_hotkey as picker, context_ui as picker_ui};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows_sys::Win32::UI::Input::{
    GetRawInputData, RegisterRawInputDevices, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER,
    RID_INPUT, RIM_TYPEKEYBOARD, RIM_TYPEMOUSE,
};
use windows_sys::Win32::UI::WindowsAndMessaging as wm;

static HUB: OnceLock<&'static Hub> = OnceLock::new();
static RAW_INPUT_SEEN: AtomicBool = AtomicBool::new(false);
static DEVICES: LazyLock<Mutex<Physical>> = LazyLock::new(|| Mutex::new(Physical::default()));
// Watch for title-owned menu transitions even when the physical mouse is still.
const CURSOR_TIMER: usize = 0x564b_4350;
const CURSOR_INTERVAL_MS: u32 = 75;
const MOUSE_BUTTONS: usize = 5;
const DEFAULT_LOOK_GAIN: f32 = 0.20;
const MAX_PENDING_EDGES: usize = 256;
const WHEEL_X: u32 = 0x2009;
const WHEEL_Y: u32 = 0x200a;
pub(super) const RADIO_BUTTON: u32 = 0x200b;
const ON_FOOT_MELEE: u32 = 0x200f;
const REGULAR_FIRE: u32 = 0x2010;
const RADIO_PRESS_TTL: Duration = Duration::from_millis(350);

#[derive(Default)]
struct RadioButton {
    pending: Option<Instant>,
    cancel: bool,
    requested: Option<Instant>,
    visible: bool,
    hidden_since: Option<Instant>,
    frame: Option<u64>,
    value: (f32, u32),
}

impl RadioButton {
    fn press(&mut self, now: Instant, layer: Option<bool>) {
        if self.cancel || !(layer == Some(false) || self.requested.is_some() && layer.is_some()) {
            return;
        }
        let duplicate = self.pending.take().is_some_and(|at| now.saturating_duration_since(at) <= RADIO_PRESS_TTL);
        self.pending = (!duplicate).then_some(now);
    }

    fn yield_to_wheel(&mut self) {
        self.pending = None;
        self.cancel = self.requested.is_some();
    }

    fn read(&mut self, frame: u64, now: Instant, layer: impl FnOnce() -> Option<bool>) -> (f32, u32) {
        if self.frame == Some(frame) {
            return self.value;
        }
        self.frame = Some(frame);
        let pressed = self.pending.take().is_some_and(|at| now.saturating_duration_since(at) <= RADIO_PRESS_TTL);
        let was_held = self.requested.is_some();
        if std::mem::take(&mut self.cancel) {
            self.requested = None;
        } else if was_held || pressed {
            match (self.requested, layer()) {
                (None, Some(false)) if pressed => {
                    self.requested = Some(now);
                    self.visible = false;
                    self.hidden_since = None;
                }
                (Some(_), _) if pressed => self.requested = None,
                (Some(_), Some(true)) => {
                    self.visible = true;
                    self.hidden_since = None;
                }
                (Some(_), Some(false)) if self.visible => {
                    let first = *self.hidden_since.get_or_insert(now);
                    if now.saturating_duration_since(first) >= Duration::from_millis(220) {
                        self.requested = None;
                    }
                }
                (Some(start), Some(false)) => {
                    if now.saturating_duration_since(start) >= Duration::from_secs(2) {
                        self.requested = None;
                    }
                }
                (Some(_), None) => self.requested = None,
                _ => {}
            }
        }
        let held = self.requested.is_some();
        let edge = match (was_held, held) {
            (false, true) => 4,
            (true, false) => 8,
            _ => 0,
        };
        self.value = (f32::from(held), edge);
        self.value
    }
}

#[derive(Default)]
struct WheelPointer {
    frame: Option<u64>,
    previous: Option<(i64, i64)>,
    offset: (f32, f32),
}

impl WheelPointer {
    fn read(&mut self, code: u32, frame: u64, position: (i64, i64), is_open: impl FnOnce() -> bool) -> f32 {
        if self.frame != Some(frame) {
            let continuous = self.frame.is_some_and(|last| last.wrapping_add(1) == frame);
            self.frame = Some(frame);
            if !is_open() {
                self.previous = None;
                self.offset = (0.0, 0.0);
            } else if let Some(previous) = self.previous.replace(position).filter(|_| continuous) {
                // The radial actions expect a persistent vector in [-1, 1].
                const RADIUS: f32 = 100.0;
                let x = self.offset.0 + (position.0 - previous.0) as f32 / RADIUS;
                let y = self.offset.1 + (position.1 - previous.1) as f32 / RADIUS;
                let length = x.hypot(y).max(1.0);
                self.offset = (x / length, y / length);
            } else {
                self.offset = (0.0, 0.0);
            }
        }
        if code == WHEEL_X { self.offset.0 } else { self.offset.1 }
    }
}

#[derive(Default)]
struct Physical {
    window: usize,
    clip: Option<[i32; 4]>,
    keyboard: Vec<KeyState>,
    mouse: MouseState,
    absolute: Option<(i32, i32)>,
    button_edges: [VecDeque<bool>; MOUSE_BUTTONS],
    title_buttons: u32,
    wheel_remainder: i32,
    wheel_steps: VecDeque<bool>,
    frame: Option<u64>,
    previous_position: (i64,i64),
    account_press: Option<(u8, usize)>,
    last_wheel: Option<bool>,
    paused: bool,
    wheel_pointer: WheelPointer,
    radio: RadioButton,
    controls: [(f32,u32);12],
    left_press: LeftPress,
    context_keys: [u64; 4],
    context_mouse: u16,
    picker_click_down: bool,
    picker_nav_held: u8,
}

#[derive(Default)]
struct LeftPress {
    melee: bool,
    fire: bool,
}

impl LeftPress {
    fn begin(&mut self, armed: bool, modifiers: bool) {
        self.melee = !armed || modifiers;
        self.fire = !(armed && modifiers);
    }

    fn sample(&self, source: u32, physical: (f32, u32)) -> (f32, u32) {
        let enabled = if source == ON_FOOT_MELEE { self.melee } else { self.fire };
        if enabled { physical } else { (0.0, 0) }
    }
}

impl Physical {
    // Capture owns a key through its release even if navigation becomes active meanwhile.
    fn picker_key(&mut self, vk: u8, scan: u32, released: bool, repeat: bool, enabled: bool) -> bool {
        let word = &mut self.context_keys[usize::from(vk) / 64];
        let bit = 1_u64 << (vk % 64);
        if *word & bit != 0 {
            if released { *word &= !bit; }
            return true;
        }
        self.picker_navigation(vk, scan, released, repeat, enabled)
    }

    fn picker_navigation(&mut self, vk: u8, scan: u32, released: bool, repeat: bool, enabled: bool) -> bool {
        let cmd = picker_ui::navigation_command(vk, scan);
        if cmd == 0 { return false; }
        let held = self.picker_nav_held & (1 << (cmd - 1)) != 0;
        if released || enabled {
            if picker_ui::nav_edge(&mut self.picker_nav_held, cmd, released, repeat) { picker::navigate(cmd); }
        }
        held || enabled
    }

    fn key(&mut self, vk: u8, scan: u32, released: bool) -> bool {
        let index = self.keyboard.iter().position(|k| k.virtual_key == vk && k.scan_code == scan);
        match (index, released) {
            (Some(index), true) => { self.keyboard.remove(index); }
            (None, false) => self.keyboard.push(KeyState { scan_code: scan, virtual_key: vk, ..Default::default() }),
            _ => return false,
        }
        true
    }

    fn radio_key_down(&mut self, vk: u8, at: Instant, layer: impl FnOnce() -> Option<bool>) {
        match vk {
            0xc0 if !self.keyboard.iter().any(|key| key.virtual_key == 0x09) => self.radio.press(at, layer()),
            0x09 => self.radio.yield_to_wheel(),
            _ => {}
        }
    }

    fn mouse_event(&mut self, flags: u16, data: u16, dx: i32, dy: i32, absolute: bool) {
        let (dx, dy) = if absolute {
            self.absolute.replace((dx, dy)).map_or((0,0), |(x,y)| (dx-x, dy-y))
        } else { self.absolute = None; (dx, dy) };
        self.mouse.position_x += i64::from(dx);
        self.mouse.position_y += i64::from(dy);
        // RAWMOUSE uses a down/up pair per button, then vertical and horizontal scroll.
        for (button, edges) in self.button_edges.iter_mut().enumerate() {
            let bit = 1 << button;
            for (offset, down) in [(0, true), (1, false)] {
                if flags & (1 << (2 * button + offset)) == 0 || down == (self.mouse.buttons & bit != 0) {
                    continue;
                }
                self.mouse.buttons ^= bit;
                if edges.len() == MAX_PENDING_EDGES {
                    // Coalesce stale input and retain the latest physical state.
                    edges.clear();
                }
                edges.push_back(down);
            }
        }
        if flags & 0x400 != 0 {
            let delta=i32::from(data as i16);
            self.mouse.wheel_y += i64::from(delta);
            self.wheel_remainder += delta;
            let count = self.wheel_remainder / 120;
            self.wheel_remainder %= 120;
            self.wheel_steps.extend(std::iter::repeat_n(count > 0,
                (count.unsigned_abs() as usize).min(MAX_PENDING_EDGES - self.wheel_steps.len())));
        }
        if flags & 0x800 != 0 { self.mouse.wheel_x += i64::from(data as i16); }
    }

    fn control(&mut self, code:u32, frame:u64) -> (f32,u32) {
        let Some(index) = code.checked_sub(0x1000).filter(|&i| i<12) else {return (0.,0)};
        if self.frame != Some(frame) {
            self.frame=Some(frame);
            self.controls.fill((0.,0));
            for (i, (item, edges)) in self.controls.iter_mut().zip(&mut self.button_edges).enumerate() {
                let bit = 1 << i;
                let was_down = self.title_buttons & bit != 0;
                let is_down = edges.pop_front().unwrap_or(was_down);
                self.title_buttons = (self.title_buttons & !bit) | (u32::from(is_down) * bit);
                let edge = match (was_down, is_down) {
                    (false, true) => 4,
                    (true, false) => 8,
                    _ => 0,
                };
                *item = (f32::from(is_down), edge);
            }
            if self.controls[0].1 == 4 {
                let shift = self.keyboard.iter().any(|key| matches!(key.virtual_key, 0xa0 | 0xa1));
                let modifiers = shift && self.title_buttons & 2 != 0;
                self.left_press.begin(native_audit::standard_armed_on_foot(), modifiers);
            }
            if let Some(up) = self.last_wheel.take() {
                self.controls[if up {8} else {9}]=(0.,8);
            } else if let Some(up) = self.wheel_steps.pop_front() {
                self.controls[if up {8} else {9}]=(1.,4);
                self.last_wheel=Some(up);
            }
            let (x,y)=(self.mouse.position_x,self.mouse.position_y);
            // Keep cumulative raw counts for GameInput and the wheel selector.
            // Only the game's relative look axes use the existing sensitivity setting.
            let gain = DEFAULT_LOOK_GAIN * (super::mouse_sensitivity() / super::DEFAULT_MOUSE_SENS);
            let y_gain = if super::mouse_invert_y() { -gain } else { gain };
            self.controls[10].0 = (x - self.previous_position.0) as f32 * gain;
            self.controls[11].0 = (y - self.previous_position.1) as f32 * y_gain;
            self.previous_position=(x,y);
        }
        self.controls[index as usize]
    }

    fn publish(&self, hub: &Hub, index: usize) {
        let value = if index == KEYBOARD { Value::Keys(self.keyboard.clone()) } else { Value::Mouse(self.mouse) };
        // Both devices are connected at startup. No device callbacks originate on the window thread.
        hub.state().update(&hub.devices,index,Some(value),now(),&mut Vec::new());
    }

    fn release(&mut self, hub: &Hub) {
        self.keyboard.clear();
        self.publish(hub, KEYBOARD);
        self.release_mouse(hub);
    }

    fn release_mouse(&mut self, hub: &Hub) {
        for (button, edges) in self.button_edges.iter_mut().enumerate() {
            edges.clear();
            if self.title_buttons & (1 << button) != 0 {
                edges.push_back(false);
            }
        }
        self.wheel_remainder = 0;
        self.wheel_steps.clear();
        self.last_wheel = None;
        self.previous_position = (self.mouse.position_x,self.mouse.position_y);
        self.frame = None;
        self.wheel_pointer = WheelPointer::default();
        self.radio = RadioButton::default();
        self.account_press = None;
        self.mouse.buttons = 0;
        self.absolute = None;
        self.publish(hub, MOUSE);
    }
}

pub(super) fn raw_input_seen() -> bool {
    RAW_INPUT_SEEN.load(Ordering::Relaxed)
}

pub(super) fn take_account_press() -> Option<u8> {
    let mut state = lock(&DEVICES);
    let (key, page) = state.account_press.take()?;
    if (!offscreen_keys() && (state.window == 0 || unsafe { wm::GetForegroundWindow() } as usize != state.window))
        || darner_gpu::SETTINGS_MENU_OPEN.load(std::sync::atomic::Ordering::Relaxed)
        || native_audit::account_screen() != Some(page)
    {
        return None;
    }
    if offscreen_keys() {
        tracing::info!(key, "offscreen native account input consumed");
    }
    native_audit::account_input(key);
    Some(key)
}

pub(super) fn title_mouse_control(code:u32) -> (f32,u32) {
    let offscreen = offscreen_window();
    let mut p=lock(&DEVICES);
    if (offscreen && !offscreen_keys())
        || (!offscreen && (p.window == 0 || unsafe {wm::GetForegroundWindow()} as usize != p.window))
        || darner_gpu::SETTINGS_MENU_OPEN.load(std::sync::atomic::Ordering::Relaxed) {
        return (0.,0);
    }
    let frame = darner_gpu::frame::current();
    let (value, edges) = if code == RADIO_BUTTON {
        p.radio.read(frame, Instant::now(), native_audit::vehicle_radio_layer)
    } else if matches!(code, WHEEL_X | WHEEL_Y) {
        let position = (p.mouse.position_x, p.mouse.position_y);
        let value = p.wheel_pointer.read(code, frame, position, native_audit::wheel_is_open);
        (value, 0)
    } else if matches!(code, ON_FOOT_MELEE | REGULAR_FIRE) {
        let physical = p.control(0x1000, frame);
        p.left_press.sample(code, physical)
    } else {
        p.control(code, frame)
    };
    drop(p);
    if offscreen && (edges != 0 || value != 0.0 && matches!(code, 0x100a | 0x100b | WHEEL_X | WHEEL_Y)) {
        static READS: Mutex<[Option<u64>; 16]> = Mutex::new([None; 16]);
        let index = match code {
            WHEEL_X => 12,
            WHEEL_Y => 13,
            ON_FOOT_MELEE => 14,
            REGULAR_FIRE => 15,
            0x1000..=0x100b => (code - 0x1000) as usize,
            _ => return (value, edges),
        };
        if lock(&READS)[index].replace(frame) != Some(frame) {
            tracing::info!(code, value, edges, frame, "offscreen native mouse input read");
        }
    }
    (value, edges)
}

pub(super) fn start(hub: &'static Hub) {
    let _ = HUB.set(hub);
    let state = lock(&DEVICES);
    state.publish(hub, KEYBOARD);
    state.publish(hub, MOUSE);
    let _ = darner_gpu::INPUT_WINDOW_HANDLER.set(message);
}

pub(super) fn offscreen_keys() -> bool {
    static ENABLED: LazyLock<bool> = LazyLock::new(|| {
        offscreen_window()
            && (std::env::var_os("DARNER_KEYS_FILE").is_some() || std::env::var_os("DARNER_KEYS").is_some())
    });
    *ENABLED
}

fn offscreen_window() -> bool {
    static ENABLED: LazyLock<bool> = LazyLock::new(|| {
        std::env::var_os("DARNER_WINDOW_OFFSCREEN").is_some_and(|value| value == "1")
    });
    *ENABLED
}

fn scripted_scan_code(vk: u8) -> u32 {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VK_TO_VSC_EX, MapVirtualKeyW};
    // Specify the separate navigation cluster when Windows supplies its numpad scan code.
    match vk {
        0x21 => 0xe049, // Page Up
        0x22 => 0xe051, // Page Down
        0x23 => 0xe04f, // End
        0x24 => 0xe047, // Home
        0x25 => 0xe04b, // Left
        0x26 => 0xe048, // Up
        0x27 => 0xe04d, // Right
        0x28 => 0xe050, // Down
        0x2d => 0xe052, // Insert
        0x2e => 0xe053, // Delete
        _ => super::letter_position(vk).unwrap_or_else(|| {
            // SAFETY: maps a virtual key without reading any keyboard state.
            unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC_EX) }
        }),
    }
}

pub(super) fn poll_offscreen_keys(hub: &Hub) {
    if !offscreen_keys() {
        return;
    }
    native_audit::offscreen_frontend();
    let keys = host::scripted();
    let (buttons, mouse_events) = host::scripted_mouse();
    static SAMPLE: Mutex<Option<Instant>> = Mutex::new(None);
    let mut sample = lock(&SAMPLE);
    if keys.is_empty() {
        *sample = None;
    } else if sample.is_none_or(|last| last.elapsed() >= Duration::from_millis(150)) {
        *sample = Some(Instant::now());
        for &vk in &keys {
            native_audit::offscreen_key_sample(vk);
        }
    }
    drop(sample);
    let mut state = lock(&DEVICES);
    let mut changed = false;
    state.keyboard.retain(|key| {
        let held = keys.contains(&key.virtual_key);
        changed |= !held;
        held
    });
    for vk in keys {
        let scan = scripted_scan_code(vk);
        if state.key(vk, scan, false) {
            changed = true;
            RAW_INPUT_SEEN.store(true, Ordering::Relaxed);
            if matches!(vk, 0x0d | b' ' | b'F') && let Some(page) = native_audit::account_screen() {
                state.account_press = Some((vk, page));
            }
            tracing::info!(vk, "offscreen native key pressed");
        }
    }
    if changed {
        state.publish(hub, KEYBOARD);
    }
    let mut flags = 0;
    for button in 0..MOUSE_BUTTONS {
        let bit = 1 << button;
        if (state.mouse.buttons ^ buttons) & bit != 0 {
            let released = buttons & bit == 0;
            flags |= 1 << (2 * button + usize::from(released));
        }
    }
    if flags == 0 && mouse_events.is_empty() {
        return;
    }
    if flags != 0 {
        state.mouse_event(flags, 0, 0, 0, false);
        tracing::info!(buttons, "offscreen scripted mouse button state");
    }
    for event in mouse_events {
        match event {
            host::ScriptedMouseEvent::Move(dx, dy) => state.mouse_event(0, 0, dx, dy, false),
            host::ScriptedMouseEvent::Wheel(delta) => state.mouse_event(0x400, delta as u16, 0, 0, false),
        }
        tracing::info!(?event, "offscreen scripted mouse event");
    }
    state.publish(hub, MOUSE);
    RAW_INPUT_SEEN.store(true, Ordering::Relaxed);
}

fn should_clip(focused: bool, minimized: bool, overlay_open: bool, gameplay: bool) -> bool {
    focused && !minimized && !overlay_open && gameplay
}

fn cursor_clip_enabled() -> bool {
    // Opt-in for the raw-input runner; it never warps the cursor or scales deltas.
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("DARNER_NATIVE_CURSOR_CLIP").is_some_and(|v| v == "1"))
}

fn release_clip(state: &mut Physical) {
    if state.clip.take().is_some() {
        // SAFETY: release only the clip last set by this foreground window.
        unsafe { wm::ClipCursor(std::ptr::null()); }
    }
}

// Called on the raw input window's message thread, never from a render or title callback.
fn update_clip(hwnd: HWND, state: &mut Physical, overlay_open: bool) {
    // SAFETY: hwnd belongs to the active window procedure; output storage is local.
    unsafe {
        if !should_clip(wm::GetForegroundWindow() == hwnd, wm::IsIconic(hwnd) != 0,
            overlay_open, native_audit::prompt_gameplay())
        {
            release_clip(state);
            return;
        }
        let mut area = RECT::default();
        let mut origin = POINT::default();
        if wm::GetClientRect(hwnd, &mut area) == 0 || ClientToScreen(hwnd, &mut origin) == 0
            || area.right <= area.left || area.bottom <= area.top
        {
            release_clip(state);
            return;
        }
        let bounds = [origin.x + area.left, origin.y + area.top, origin.x + area.right, origin.y + area.bottom];
        if state.clip != Some(bounds) {
            let area = RECT { left: bounds[0], top: bounds[1], right: bounds[2], bottom: bounds[3] };
            if wm::ClipCursor(&area) != 0 {
                state.clip = Some(bounds);
            }
        }
    }
}

fn set_client_cursor(menu_open: bool) {
    // SAFETY: called on the game window thread for its foreground client area.
    unsafe {
        let cursor = if menu_open { wm::LoadCursorW(std::ptr::null_mut(), wm::IDC_ARROW) } else { std::ptr::null_mut() };
        wm::SetCursor(cursor);
    }
}

fn pointer_over_client(hwnd: HWND) -> bool {
    let mut point = POINT::default();
    let mut area = RECT::default();
    // SAFETY: these queries fill stack storage and use the live window from its procedure.
    unsafe {
        wm::GetCursorPos(&mut point) != 0
            && wm::WindowFromPoint(point) == hwnd
            && ScreenToClient(hwnd, &mut point) != 0
            && wm::GetClientRect(hwnd, &mut area) != 0
            && (area.left..area.right).contains(&point.x)
            && (area.top..area.bottom).contains(&point.y)
    }
}

pub(crate) fn message(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    if offscreen_window() {
        return None;
    }
    let hub = *HUB.get()?;
    let lost = matches!(msg, wm::WM_KILLFOCUS | wm::WM_NCDESTROY)
        || (msg == wm::WM_ACTIVATEAPP && wp == 0)
        || (msg == wm::WM_ACTIVATE && wp as u16 == 0);
    if lost {
        let mut state = lock(&DEVICES);
        if state.window == hwnd as usize {
            release_clip(&mut state);
            if cursor_clip_enabled() || picker::active() {
                // SAFETY: this window owns the timer registered for raw input below.
                unsafe { wm::KillTimer(hwnd, CURSOR_TIMER); }
            }
            darner_core::context_hotkey::clear();
            state.context_keys = [0; 4];
            state.context_mouse = 0;
            state.picker_click_down = false;
            state.picker_nav_held = 0;
            native_audit::set_game_window(0);
            state.release(hub);
            state.window = 0;
        }
        return None;
    }
    let clip = cursor_clip_enabled();
    let input_timer = (clip || picker::active()) && msg == wm::WM_TIMER && wp == CURSOR_TIMER;
    let geometry = clip && matches!(msg, wm::WM_MOVE | wm::WM_SIZE | wm::WM_EXITSIZEMOVE);
    let picker_input = picker::active() && matches!(msg, wm::WM_MOUSEFIRST..=wm::WM_MOUSELAST | wm::WM_KEYFIRST..=wm::WM_KEYLAST);
    if !input_timer && !geometry && !picker_input
        && !matches!(msg,wm::WM_INPUT|wm::WM_SETFOCUS|wm::WM_ACTIVATE|wm::WM_MOUSEMOVE|wm::WM_KEYDOWN|wm::WM_SETCURSOR|wm::WM_PAINT)
    {
        return None;
    }
    let menu_open = darner_gpu::SETTINGS_MENU_OPEN.load(Ordering::Relaxed);
    if input_timer || geometry {
        let mut state = lock(&DEVICES);
        if state.window == hwnd as usize {
            let panel_open = picker::panel_open();
            if panel_open && input_timer {
                let layer = native_audit::picker_layer();
                picker_ui::set_layer(layer);
                picker_ui::set_seat(if matches!(layer, picker_ui::Layer::Play | picker_ui::Layer::Wheel | picker_ui::Layer::Radio) {
                    native_audit::picker_seat()
                } else { picker_ui::Seat::Unknown });
            }
            if clip { update_clip(hwnd, &mut state, menu_open || panel_open); }
        }
        return input_timer.then_some(0);
    }
    // SAFETY: a foreground-window query, no input injection.
    if unsafe { wm::GetForegroundWindow() } != hwnd { return None; }
    if matches!(msg, wm::WM_SETFOCUS | wm::WM_ACTIVATE) && pointer_over_client(hwnd) {
        set_client_cursor(menu_open || picker::panel_open());
    }
    let mut state = lock(&DEVICES);
    if state.window != hwnd as usize {
        let devices = [2,6].map(|usage| RAWINPUTDEVICE {
            usUsagePage: 1, usUsage: usage, dwFlags: 0, hwndTarget: hwnd,
        });
        if unsafe { RegisterRawInputDevices(devices.as_ptr(),2,size_of::<RAWINPUTDEVICE>() as u32) } == 0 {
            return None;
        }
        tracing::info!(window = hwnd as usize, "native keyboard/mouse raw input registered on foreground window");
        state.window = hwnd as usize;
        native_audit::set_game_window(state.window);
        if clip || picker::active() {
            // SAFETY: refresh picker state on the window thread even when cursor clipping is off.
            let timer = unsafe { wm::SetTimer(hwnd, CURSOR_TIMER, CURSOR_INTERVAL_MS, None) };
            if timer == 0 { tracing::warn!("raw input refresh timer unavailable"); }
            else if clip { update_clip(hwnd, &mut state, menu_open); }
        }
    }
    if menu_open && !state.paused {
        darner_core::context_hotkey::clear();
        state.release(hub);
    }
    state.paused = menu_open;
    let panel_open = picker::panel_open();
    if msg == wm::WM_SETCURSOR && lp as u16 == wm::HTCLIENT as u16 {
        drop(state);
        set_client_cursor(menu_open || panel_open || (clip && !native_audit::prompt_gameplay()));
        return Some(1);
    }
    // Legacy client coordinates select a displayed row. Raw deltas and buttons remain gameplay input only.
    if msg == wm::WM_LBUTTONUP && std::mem::take(&mut state.picker_click_down) { return Some(0); }
    if panel_open && picker_input && matches!(msg, wm::WM_MOUSEFIRST..=wm::WM_MOUSELAST) {
        if msg == wm::WM_LBUTTONDOWN {
            state.picker_click_down = true;
            let mut area = RECT::default();
            // SAFETY: this is the foreground input window and area is local storage.
            if unsafe { wm::GetClientRect(hwnd, &mut area) } != 0 && area.right > 0 && area.bottom > 0 {
                picker::click((lp as i16 as i32, (lp >> 16) as i16 as i32), (area.right as u32, area.bottom as u32));
                if !picker::panel_open() {
                    if clip { update_clip(hwnd, &mut state, menu_open); }
                    set_client_cursor(menu_open);
                }
            }
        }
        return Some(if matches!(msg, wm::WM_XBUTTONDOWN | wm::WM_XBUTTONUP | wm::WM_XBUTTONDBLCLK) { 1 } else { 0 });
    }
    // The native queue normally delivers raw input, but some title frontend windows
    // deliver ordinary window key messages first. Route both through one edge latch.
    if picker::active() && matches!(msg, wm::WM_KEYDOWN | wm::WM_KEYUP | wm::WM_SYSKEYDOWN | wm::WM_SYSKEYUP) {
        let vk = wp as u8;
        let scan = ((lp >> 16) & 0xff) as u32 | if lp & (1 << 24) != 0 { 0xe000 } else { 0 };
        let released = matches!(msg, wm::WM_KEYUP | wm::WM_SYSKEYUP);
        let capture = (picker::snapshot() >> 4) & 7 != 0 || picker_ui::local_capture(native_audit::prompt_layout() == Some(1));
        if state.picker_key(vk, scan, released, lp & (1 << 30) != 0, panel_open && !capture) { return Some(0); }
    }
    if menu_open || msg != wm::WM_INPUT { return None; }
    let mut raw = RAWINPUT::default();
    let mut bytes = size_of::<RAWINPUT>() as u32;
    let copied = unsafe { GetRawInputData(lp as _, RID_INPUT, (&mut raw as *mut RAWINPUT).cast(), &mut bytes,
                                        size_of::<RAWINPUTHEADER>() as u32) };
    if copied == u32::MAX || copied < size_of::<RAWINPUTHEADER>() as u32 { return None; }
    match raw.header.dwType {
        RIM_TYPEKEYBOARD => {
            let k = unsafe {raw.data.keyboard};
            if k.VKey < 255 && k.MakeCode != 255 {
                let prefix = if k.Flags & 2 != 0 { 0xe000 } else if k.Flags & 4 != 0 { 0xe100 } else { 0 };
                let scan = prefix | u32::from(k.MakeCode);
                let vk = match k.VKey {
                    0x10 => if k.MakeCode == 0x36 { 0xa1 } else { 0xa0 },
                    0x11 => if prefix == 0xe000 { 0xa3 } else { 0xa2 },
                    0x12 => if prefix == 0xe000 { 0xa5 } else { 0xa4 },
                    vk => vk as u8,
                };
                let released = k.Flags & 1 != 0;
                if picker::active() {
                    let capture = (picker::snapshot() >> 4) & 7 != 0 || picker_ui::local_capture(native_audit::prompt_layout() == Some(1));
                    if state.picker_key(vk, scan, released, false, panel_open && !capture) {
                        // SAFETY: raw input owned by capture or navigation needs foreground cleanup.
                        return Some(unsafe { wm::DefWindowProcW(hwnd,msg,wp,lp) });
                    }
                    let index = usize::from(vk) / 64;
                    let bit = 1_u64 << (vk % 64);
                    if panel_open && !released && !state.keyboard.iter().any(|key| key.virtual_key == vk) {
                        let capture = (picker::snapshot() >> 4) & 7;
                        let standard = native_audit::prompt_layout() == Some(1);
                        let eligible = matches!(capture, 4 | 5) || (capture != 0 && standard);
                        let routed = (picker_ui::local_capture(native_audit::prompt_layout() == Some(1)) || eligible || vk == 0x1b) && picker::key(vk, standard);
                        if routed {
                            state.context_keys[index] |= bit;
                            if !picker::panel_open() {
                                if clip { update_clip(hwnd, &mut state, menu_open); }
                                set_client_cursor(menu_open);
                            }
                            // SAFETY: release this raw-input packet without passing the captured key to the title.
                            return Some(unsafe { wm::DefWindowProcW(hwnd,msg,wp,lp) });
                        }
                    }
                }
                if state.key(vk,scan,released) {
                    RAW_INPUT_SEEN.store(true, Ordering::Relaxed);
                    if !released && matches!(vk, 0x0d | b' ' | b'F')
                        && let Some(page) = native_audit::account_screen()
                    {
                        // The account view can update less than once a second while loading.
                        state.account_press = Some((vk, page));
                    }
                    if !released && matches!(vk, 0xc0 | 0x09) {
                        state.radio_key_down(vk, Instant::now(), native_audit::vehicle_radio_layer);
                    }
                    state.publish(hub,KEYBOARD);
                    native_audit::source_key(vk,!released);
                }
            }
        }
        RIM_TYPEMOUSE => {
            let m = unsafe {raw.data.mouse};
            RAW_INPUT_SEEN.store(true, Ordering::Relaxed);
            let buttons = unsafe {m.Anonymous.Anonymous};
            let before = state.mouse.buttons;
            let mut flags = buttons.usButtonFlags;
            if picker::active() {
                const BUTTON_FLAGS: u16 = 0x155;
                let mut toggled = false;
                for (button, down) in [(0, 0x40_u16), (1, 0x100)] {
                    if !toggled && flags & down != 0 && state.context_mouse & down == 0 && state.mouse.buttons & (8 << button) == 0 {
                        if panel_open || native_audit::picker_layer() != picker_ui::Layer::Unknown {
                            toggled = picker::side(button);
                        }
                    }
                }
                if toggled {
                    let opened = picker::panel_open();
                    if opened {
                        let layer = native_audit::picker_layer();
                        picker_ui::set_layer(layer);
                        picker_ui::set_seat(if matches!(layer, picker_ui::Layer::Play | picker_ui::Layer::Wheel | picker_ui::Layer::Radio) {
                            native_audit::picker_seat()
                        } else { picker_ui::Seat::Unknown });
                        // Keep existing keyboard state; mouse buttons belong to the picker now.
                        for i in 0..MOUSE_BUTTONS {
                            if state.mouse.buttons & (1 << i) != 0 { state.context_mouse |= 1 << (2 * i); }
                        }
                        state.release_mouse(hub);
                    }
                    if clip { update_clip(hwnd, &mut state, menu_open || opened); }
                    set_client_cursor(menu_open || opened);
                }
                if panel_open || toggled {
                    state.context_mouse |= flags & BUTTON_FLAGS;
                    state.context_mouse &= !((flags >> 1) & BUTTON_FLAGS);
                    // SAFETY: no raw movement, wheel or mouse-button action while operating the picker.
                    return Some(unsafe { wm::DefWindowProcW(hwnd,msg,wp,lp) });
                }
                flags &= !(state.context_mouse | (state.context_mouse << 1));
                state.context_mouse &= !((buttons.usButtonFlags >> 1) & BUTTON_FLAGS);
            }
            state.mouse_event(flags,buttons.usButtonData,m.lLastX,m.lLastY,m.usFlags&1 != 0);
            state.publish(hub,MOUSE);
            let wheel = if buttons.usButtonFlags & 0x400 != 0 { buttons.usButtonData as i16 } else { 0 };
            if before != state.mouse.buttons || wheel != 0 {
                native_audit::source_mouse(before,state.mouse.buttons,wheel);
            }
        }
        _ => {}
    }
    drop(state);
    // The renderer and title can share a subclassed window. Process each RAWINPUT handle once.
    Some(unsafe {wm::DefWindowProcW(hwnd,msg,wp,lp)})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captured_navigation_release_clears_ownership_before_navigation_can_resume() {
        for (vk, scan) in [(0x26, 0xe048), (0x28, 0xe050), (0x25, 0xe04b), (0x27, 0xe04d), (0x0d, 0x1c)] {
            let mut state = Physical::default();
            let index = usize::from(vk) / 64;
            let bit = 1_u64 << (vk % 64);
            state.context_keys[index] |= bit;
            // A rejected captured key remains owned while held. The offer then expires.
            assert!(state.picker_key(vk, scan, false, true, false));
            assert!(state.picker_key(vk, scan, true, false, true));
            assert_eq!(state.context_keys[index] & bit, 0);
            // The other input channel's duplicate up must not restore ownership.
            assert!(state.picker_key(vk, scan, true, false, true));
            assert_eq!(state.picker_nav_held, 0);
            assert!(state.picker_key(vk, scan, false, false, true));
            assert_ne!(state.picker_nav_held, 0);
            assert!(state.picker_key(vk, scan, true, false, true));
            assert_eq!(state.picker_nav_held, 0);
            // Closing the panel leaves the next ordinary key available to the title.
            assert!(!state.picker_key(vk, scan, false, false, false));
            assert!(state.key(vk, scan, false));
            assert!(state.key(vk, scan, true));
        }
    }

    #[test]
    fn cursor_is_confined_only_in_focused_gameplay() {
        assert!(should_clip(true, false, false, true));
        assert!(!should_clip(false, false, false, true));
        assert!(!should_clip(true, true, false, true));
        assert!(!should_clip(true, false, true, true));
        assert!(!should_clip(true, false, false, false));
    }

    #[test]
    fn left_press_keeps_armed_fire_and_melee_separate_through_release() {
        let mut press = LeftPress::default();
        for (armed, modifiers, melee, fire) in [
            (false, false, true, true),
            (false, true, true, true),
            (true, false, false, true),
            (true, true, true, false),
        ] {
            press.begin(armed, modifiers);
            for physical in [(1.0, 4), (1.0, 0), (0.0, 8)] {
                assert_eq!(press.sample(ON_FOOT_MELEE, physical), if melee { physical } else { (0.0, 0) });
                assert_eq!(press.sample(REGULAR_FIRE, physical), if fire { physical } else { (0.0, 0) });
            }
        }
    }

    #[test]
    fn radio_stays_open_after_grave_release_and_closes_on_second_press() {
        let mut devices = Physical::default();
        let begin = Instant::now();
        assert!(devices.key(0xc0, 0x29, false));
        devices.radio_key_down(0xc0, begin, || Some(false));
        assert!(!devices.key(0xc0, 0x29, false));
        assert!(devices.key(0xc0, 0x29, true));
        assert_eq!(devices.radio.read(1, begin, || Some(false)), (1.0, 4));
        assert_eq!(devices.radio.read(1, begin, || unreachable!()), (1.0, 4));
        assert_eq!(devices.radio.read(2, begin + Duration::from_millis(150), || Some(true)), (1.0, 0));
        assert_eq!(devices.radio.read(3, begin + Duration::from_secs(8), || Some(true)), (1.0, 0));
        assert!(devices.key(0xc0, 0x29, false));
        devices.radio_key_down(0xc0, begin + Duration::from_secs(9), || Some(true));
        assert_eq!(devices.radio.read(4, begin + Duration::from_secs(9), || Some(true)), (0.0, 8));
    }

    #[test]
    fn radio_requires_vehicle_and_does_not_own_an_existing_wheel() {
        let mut radio = RadioButton::default();
        let begin = Instant::now();
        radio.press(begin, None);
        assert_eq!(radio.read(1, begin, || Some(false)), (0.0, 0));
        radio.press(begin, Some(true));
        assert_eq!(radio.read(2, begin, || Some(false)), (0.0, 0));
        radio.press(begin, Some(false));
        assert_eq!(radio.read(3, begin, || Some(false)), (1.0, 4));
        assert_eq!(radio.read(4, begin, || Some(true)), (1.0, 0));
        assert_eq!(radio.read(5, begin, || Some(false)), (1.0, 0));
        assert_eq!(radio.read(6, begin + Duration::from_millis(50), || Some(true)), (1.0, 0));
        assert_eq!(radio.read(7, begin + Duration::from_millis(60), || None), (0.0, 8));
    }

    #[test]
    fn radio_expires_unconsumed_presses_and_yields_to_equipment_tab() {
        let mut devices = Physical::default();
        let begin = Instant::now();
        let later = begin + RADIO_PRESS_TTL + Duration::from_millis(1);
        devices.radio_key_down(0xc0, begin, || Some(false));
        assert_eq!(devices.radio.read(1, later, || Some(false)), (0.0, 0));
        devices.radio_key_down(0xc0, later, || Some(false));
        assert_eq!(devices.radio.read(2, later, || Some(false)), (1.0, 4));
        assert!(devices.key(0x09, 0x0f, false));
        devices.radio_key_down(0x09, later, || unreachable!());
        devices.radio_key_down(0xc0, later, || unreachable!());
        assert_eq!(devices.radio.read(3, later, || Some(true)), (0.0, 8));
        assert_eq!(devices.radio.read(4, later, || Some(true)), (0.0, 0));
    }

    #[test]
    fn radial_pointer_is_scoped_and_preserves_the_last_direction() {
        let mut wheel = WheelPointer::default();
        assert_eq!(wheel.read(WHEEL_X, 1, (10_000, 20_000), || false), 0.0);
        assert_eq!(wheel.read(WHEEL_X, 2, (12_000, 21_000), || true), 0.0);
        assert_eq!(wheel.read(WHEEL_Y, 3, (12_000, 20_800), || true), -1.0);
        assert_eq!(wheel.read(WHEEL_X, 3, (12_100, 20_800), || unreachable!()), 0.0);
        assert_eq!(wheel.read(WHEEL_Y, 4, (12_000, 20_800), || true), -1.0);
        assert_eq!(wheel.read(WHEEL_Y, 5, (12_000, 20_800), || false), 0.0);
        assert_eq!(wheel.read(WHEEL_Y, 6, (11_000, 25_000), || true), 0.0);
        assert_eq!(wheel.read(WHEEL_X, 7, (11_500, 25_000), || true), 1.0);
        assert_eq!(wheel.read(WHEEL_X, 10, (11_600, 25_000), || true), 0.0);
    }

    #[test]
    fn title_reads_one_detent_once_per_edge_across_render_frames() {
        let mut p=Physical::default();
        p.mouse_event(0x401,60,3,-2,false);
        assert_eq!(p.control(0x1008,3),(0.,0));
        assert_eq!(p.control(0x1000,3),(1.,4));
        p.mouse_event(0x402,180,6,-2,false);
        assert_eq!(p.control(0x1008,3),(0.,0));
        for (frame,expected) in [(4,(1.,4)),(5,(0.,8)),(6,(1.,4)),(7,(0.,8)),(8,(0.,0))] {
            assert_eq!(p.control(0x1008,frame),expected);
            assert_eq!(p.control(0x1008,frame),expected);
        }
        p.mouse_event(0x400,(-120i16) as u16,0,0,false);
        assert_eq!(p.control(0x1009,9),(1.,4));
    }
    #[test]
    fn native_devices_keep_quick_edges_and_signed_wheel_steps() {
        let mut p=Physical::default();
        assert!(p.key(9,15,false));
        assert!(!p.key(9,15,false));
        assert_eq!(p.keyboard[0].scan_code,15);
        assert!(p.key(9,15,true));
        assert!(p.keyboard.is_empty());
        p.mouse_event(0x401,120,5,-7,false);
        assert_eq!((p.mouse.buttons,p.mouse.wheel_y,p.mouse.position_y),(1,120,-7));
        p.mouse_event(0x402,(-240i16) as u16,0,0,false);
        assert_eq!((p.mouse.buttons,p.mouse.wheel_y,p.mouse.wheel_x),(0,-120,0));
        // The physical reading is already up, but the title still sees the click.
        assert_eq!(p.control(0x1000,10),(1.,4));
        assert_eq!(p.control(0x1000,10),(1.,4));
        assert_eq!(p.control(0x1000,11),(0.,8));
        assert_eq!(p.control(0x1000,12),(0.,0));
    }

    #[test]
    fn native_look_scales_deltas_and_preserves_raw_position() {
        let mut p = Physical::default();
        p.mouse_event(0, 0, 25, -10, false);
        let scale = super::super::mouse_sensitivity() / super::super::DEFAULT_MOUSE_SENS;
        let y_sign = if super::super::mouse_invert_y() { -1.0 } else { 1.0 };
        let look_x = p.control(0x100a, 1).0;
        let look_y = p.control(0x100b, 1).0;
        assert!((look_x - 5.0 * scale).abs() < 0.0001);
        assert!((look_y + 2.0 * scale * y_sign).abs() < 0.0001);
        assert_eq!((p.mouse.position_x, p.mouse.position_y), (25, -10));
        assert_eq!(p.control(0x100a, 2), (0.0, 0));
    }
}
