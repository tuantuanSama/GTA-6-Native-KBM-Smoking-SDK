//! Compatibility for the missing mouse reads in the Scarlett input device.
use super::LoadedImage;
use anyhow::{Result, ensure};
use std::ffi::c_void;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use victory_core::{native_keys, reviewed_keys, wheel_keys};
use windows_sys::Win32::System::{
    Diagnostics::Debug::FlushInstructionCache,
    Memory::{MEM_RELEASE, PAGE_EXECUTE_READWRITE, VirtualFree, VirtualProtect},
    Threading::GetCurrentProcess,
};

const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
const DEVICE_UPDATE_SLOT: u32 = 0x65f2110;
const ORIGINAL_UPDATE: usize = 0x5457890;
const DEVICE_SLOT_ZERO: usize = 0x9ab14c8;
const SUBSCRIBE_DEVICE: usize = 0x41c9310;
const PUBLISH_VALUE: usize = 0xa75a50;
const DEVICE_QUERY_SLOT: u32 = 0x65f2148;
const ORIGINAL_QUERY: usize = 0x52399b0;
const ACCOUNT_UPDATE_SLOT: u32 = 0x62ec430;
const ACCOUNT_EVENT_SLOT: u32 = 0x62ec4a0;
const ORIGINAL_ACCOUNT_UPDATE: usize = 0x27ed280;
const ORIGINAL_ACCOUNT_EVENT: usize = 0x27ed5f0;
const SCRIPT_EVENT_VTABLE: u32 = 0x61ca340;
const NAMED_MESSAGE_VTABLE: u32 = 0x61cdcf0;
// The title checks the same warning when updating the dialog and the simulation pause.
const CONTROLLER_WARNING_CALLS: [usize; 2] = [0x85e8a3, 0x8788af];
const CONTROLLER_WARNING_KIND: usize = 0x2234800;
const CONTROLLER_DISCONNECTED: u32 = 0xf12ffbe6;
const KEYBOARD_MOVE_LR: u32 = 0x2004;
const KEYBOARD_MOVE_UD: u32 = 0x2005;
const KEYBOARD_FLIGHT_PITCH: u32 = 0x2006;
const MENU_CONFIRM: u32 = 0x2007;
const MENU_BACK: u32 = 0x2008;
const WHEEL_HOLD: u32 = 0x200c;
const MENU_OPTION: u32 = 0x200d;
const MENU_EXTRA_OPTION: u32 = 0x200e;
const ON_FOOT_MELEE: u32 = 0x200f;
const REGULAR_FIRE: u32 = 0x2010;
const NATIVE_EVENTS: [u32; 32] = [
    0x1000, 0x1001, 0x1002, 0x1003, 0x1004, 0x1008, 0x1009, 0x100a, 0x100b,
    KEYBOARD_MOVE_LR, KEYBOARD_MOVE_UD, KEYBOARD_FLIGHT_PITCH, MENU_CONFIRM, MENU_BACK,
    0x2009, 0x200a, 0x200b, WHEEL_HOLD, MENU_OPTION, MENU_EXTRA_OPTION, ON_FOOT_MELEE, REGULAR_FIRE,
    native_keys::INTERACT, native_keys::VEHICLE,
    native_keys::WORLD[0].0, native_keys::WORLD[1].0, native_keys::WORLD[2].0, native_keys::EXAMINE,
    victory_core::drive_keys::SOURCES[0], victory_core::drive_keys::SOURCES[1],
    victory_core::drive_keys::SOURCES[2], victory_core::drive_keys::SOURCES[3],
];
static REVIEWED_VALUES: Mutex<[f32; reviewed_keys::SOURCES.len()]> = Mutex::new([0.; reviewed_keys::SOURCES.len()]);
static WHEEL_VALUES: Mutex<[f32; wheel_keys::SOURCES.len()]> = Mutex::new([0.; wheel_keys::SOURCES.len()]);
type GuestQuery = unsafe extern "system" fn(*const c_void, u32, *mut u32) -> f32;
type GuestPublish = unsafe extern "system" fn(*mut u8, *mut f32, u32, *const u32, f32);
type MouseControl = fn(u32) -> (f32, u32);
type MenuKeys = fn(u32) -> ([u8; 2], u64);
type MenuRead = fn(u32, bool, u32, u64);
type AccountPress = fn() -> Option<u8>;

#[derive(Clone, Copy)]
struct Device {
    image: usize,
    original: GuestQuery,
    physical: MouseControl,
    menu_keys: MenuKeys,
    menu_read: MenuRead,
    account_press: AccountPress,
    raw_input_seen: fn() -> bool,
    standard_layout: fn() -> bool,
    warning_stub: usize,
}

static DEVICE: Mutex<Option<Device>> = Mutex::new(None);
static MENU_EDGES: Mutex<[MenuEdge; 4]> = Mutex::new([MenuEdge::EMPTY; 4]);
static EVENT_VALUES: Mutex<[f32; NATIVE_EVENTS.len()]> = Mutex::new([0.; NATIVE_EVENTS.len()]);
static TAB_WHEEL: Mutex<WheelHold> = Mutex::new(WheelHold::EMPTY);

struct WheelHold {
    pressed: Option<Instant>,
    held: bool,
    edges: u32,
}

impl WheelHold {
    const EMPTY: Self = Self { pressed: None, held: false, edges: 0 };

    fn update(&mut self, tab_down: bool, now: Instant) {
        let held = if tab_down {
            let pressed = *self.pressed.get_or_insert(now);
            now.saturating_duration_since(pressed) >= Duration::from_millis(200)
        } else {
            self.pressed = None;
            false
        };
        self.edges = match (self.held, held) {
            (false, true) => 4,
            (true, false) => 8,
            _ => 0,
        };
        self.held = held;
    }
}

#[derive(Clone, Copy)]
struct MenuEdge {
    keys: [u8; 2],
    blocked: u8,
    changed_frame: u64,
    initialized: bool,
}

impl MenuEdge {
    const EMPTY: Self = Self { keys: [0; 2], blocked: 0, changed_frame: 0, initialized: false };

    fn sample(&mut self, keys: [u8; 2], frame: u64, mut read: impl FnMut(u8) -> (f32, u32)) -> (f32, u32) {
        let changed = self.initialized && self.keys != keys;
        if changed {
            self.blocked = 0;
            self.changed_frame = frame;
        }
        self.initialized = true;
        self.keys = keys;

        let mut previous = false;
        let mut current = false;
        for (index, key) in keys.into_iter().enumerate().filter(|&(_, key)| key != 0) {
            let bit = 1 << index;
            let (value, edges) = read(key);
            let down = value != 0.0;
            if changed && down {
                // The same press may have opened the incoming menu.
                self.blocked |= bit;
            }
            if self.blocked & bit != 0 {
                let fresh_press = frame != self.changed_frame && down && edges & 4 != 0;
                if !fresh_press {
                    if !down && edges & 8 == 0 {
                        self.blocked &= !bit;
                    }
                    continue;
                }
                self.blocked &= !bit;
            }
            current |= down;
            previous |= edges & 8 != 0 || (down && edges & 4 == 0);
        }
        (f32::from(current), match (previous, current) {
            (false, true) => 4,
            (true, false) => 8,
            _ => 0,
        })
    }
}

impl LoadedImage {
    /// Bind the verified input and account-view methods before title TLS and entry.
    ///
    /// # Safety
    /// No code from this image may be running while its compatibility services are bound.
    pub unsafe fn bind_scarlett_mouse(
        &self,
        physical: MouseControl,
        menu_keys: MenuKeys,
        menu_read: MenuRead,
        account_press: AccountPress,
        raw_input_seen: fn() -> bool,
        standard_layout: fn() -> bool,
    ) -> Result<bool> {
        if self.original_hash.to_hex().as_str() != BUILD {
            return Ok(false);
        }
        let slot = DEVICE_QUERY_SLOT as usize;
        ensure!(slot + 16 <= self.info().size_of_image as usize, "Scarlett input device outside image");
        let base = self.base();
        for (offset, rva) in [
            (DEVICE_UPDATE_SLOT as usize, ORIGINAL_UPDATE),
            (slot - 8, 0x43a1610usize), (slot, ORIGINAL_QUERY), (slot + 8, 0x43a16c0),
        ] {
            // The three adjacent entries are in the verified title's relocated device table.
            let target = unsafe { ((base + offset) as *const usize).read() };
            ensure!(target == base + rva, "Scarlett input device signature mismatch");
        }
        for (slot, rva) in [
            (ACCOUNT_UPDATE_SLOT, ORIGINAL_ACCOUNT_UPDATE),
            (ACCOUNT_EVENT_SLOT, ORIGINAL_ACCOUNT_EVENT),
            (SCRIPT_EVENT_VTABLE, 0x23c1e90),
            (NAMED_MESSAGE_VTABLE, 0x237a010),
        ] {
            ensure!(slot as usize + 8 <= self.info().size_of_image as usize, "Scarlett account view outside image");
            let target = unsafe { ((base + slot as usize) as *const usize).read() };
            ensure!(target == base + rva, "Scarlett account view signature mismatch");
        }
        let mut active = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
        ensure!(active.is_none(), "Scarlett input device is already in use");
        // The verified entry uses the same device ABI for keyboard and mouse queries.
        let original = unsafe { std::mem::transmute::<usize, GuestQuery>(base + ORIGINAL_QUERY) };
        self.write_slots(&[
            (DEVICE_UPDATE_SLOT, update_input as *const () as usize),
            (DEVICE_QUERY_SLOT, query as *const () as usize),
            (ACCOUNT_UPDATE_SLOT, update_account as *const () as usize),
        ])?;
        let warning_stub = unsafe { bind_controller_warning(base, self.info().size_of_image as usize) }?;
        *MENU_EDGES.lock().unwrap_or_else(|e| e.into_inner()) = [MenuEdge::EMPTY; 4];
        *EVENT_VALUES.lock().unwrap_or_else(|e| e.into_inner()) = [0.; NATIVE_EVENTS.len()];
        *TAB_WHEEL.lock().unwrap_or_else(|e| e.into_inner()) = WheelHold::EMPTY;
        *active = Some(Device { image: base, original, physical, menu_keys, menu_read, account_press, raw_input_seen, standard_layout, warning_stub });
        Ok(true)
    }
}

/// Use the same disconnect decision for the warning dialog and its simulation pause.
unsafe fn bind_controller_warning(base: usize, size: usize) -> Result<usize> {
    use crate::console_insn::{jump, near};
    let sites = CONTROLLER_WARNING_CALLS.map(|offset| base + offset);
    ensure!(CONTROLLER_WARNING_KIND < size && CONTROLLER_WARNING_CALLS.iter().all(|&offset| offset + 5 <= size),
        "Scarlett controller warning outside image");
    let call = |site, target| jump(site, target).map(|mut bytes| {
        bytes[0] = 0xe8;
        bytes
    });
    for site in sites {
        let original = call(site, base + CONTROLLER_WARNING_KIND).expect("within title image");
        ensure!(unsafe { (site as *const [u8; 5]).read() } == original,
            "Scarlett controller warning signature mismatch at {:#x}", site - base);
    }
    let stub = near(sites[0]).ok_or_else(|| anyhow::anyhow!("no memory near Scarlett controller warning"))?;
    let [Some(dialog), Some(pause)] = sites.map(|site| call(site, stub)) else {
        unsafe { VirtualFree(stub as _, 0, MEM_RELEASE) };
        anyhow::bail!("Scarlett controller warning stub outside relative call range");
    };
    // The CALL preserves the title's return address. The stub tail-jumps to Rust.
    let mut code = [0xff, 0x25, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    code[6..].copy_from_slice(&(select_controller_warning as *const () as usize).to_le_bytes());
    let mut previous = [0; 2];
    for (index, site) in sites.into_iter().enumerate() {
        if unsafe { VirtualProtect(site as _, 5, PAGE_EXECUTE_READWRITE, &mut previous[index]) } == 0 {
            let error = std::io::Error::last_os_error();
            for (&writable, &protection) in sites[..index].iter().zip(&previous) {
                let mut ignored = 0;
                unsafe { VirtualProtect(writable as _, 5, protection, &mut ignored) };
            }
            unsafe { VirtualFree(stub as _, 0, MEM_RELEASE) };
            return Err(error.into());
        }
    }
    unsafe {
        (stub as *mut [u8; 14]).write(code);
        FlushInstructionCache(GetCurrentProcess(), stub as _, code.len());
    }
    for ((site, redirect), protection) in sites.into_iter().zip([dialog, pause]).zip(previous) {
        let mut ignored = 0;
        unsafe {
            (site as *mut [u8; 5]).write(redirect);
            VirtualProtect(site as _, redirect.len(), protection, &mut ignored);
            FlushInstructionCache(GetCurrentProcess(), site as _, redirect.len());
        }
    }
    Ok(stub)
}

unsafe extern "system" fn select_controller_warning(out: *mut u32) {
    let active = *DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(device) = active else { return };
    let select: unsafe extern "system" fn(*mut u32) =
        unsafe { std::mem::transmute(device.image + CONTROLLER_WARNING_KIND) };
    unsafe { select(out) };
    let warning = unsafe { &mut *out };
    // Zero lets the title dismiss the warning and release its pause normally.
    if *warning == CONTROLLER_DISCONNECTED && (device.raw_input_seen)() {
        *warning = 0;
    }
}

#[repr(C)]
struct NamedMessage {
    vtable: usize,
    name: u32,
    padding: u32,
}

#[repr(C)]
struct ScriptEvent {
    vtable: usize,
    prefix: [u64; 2],
    message: *const NamedMessage,
    suffix: [u64; 2],
}

unsafe extern "system" fn update_account(this: *mut u8) {
    let active = *DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(device) = active else { return };
    // The original update owns the account model. It sets the ready flag and
    // resolves the displayed account handle before the UI accepts input.
    let update: unsafe extern "system" fn(*mut u8) =
        unsafe { std::mem::transmute(device.image + ORIGINAL_ACCOUNT_UPDATE) };
    unsafe { update(this) };
    if unsafe { this.add(0x63).read() } != 1 || unsafe { this.add(0x78).cast::<u64>().read() } == 0 {
        return;
    }
    let Some(key) = (device.account_press)() else { return };
    let name = match key {
        b' ' | 0x0d => 0xbba288ab, // AccountSelected.
        b'F' => 0x069b5b5b,          // OpenAccountPicker.
        _ => return,
    };
    // The verified handler only borrows this event and its inline payload. It
    // performs the original account resolution and selects the next UI state.
    let message = NamedMessage { vtable: device.image + NAMED_MESSAGE_VTABLE as usize, name, padding: 0 };
    let event = ScriptEvent {
        vtable: device.image + SCRIPT_EVENT_VTABLE as usize,
        prefix: [0; 2],
        message: &message,
        suffix: [0; 2],
    };
    let dispatch: unsafe extern "system" fn(*mut u8, *const ScriptEvent) =
        unsafe { std::mem::transmute(device.image + ORIGINAL_ACCOUNT_EVENT) };
    unsafe { dispatch(this, &event) };
}

pub(super) fn release(base: usize) {
    let mut active = DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    if active.is_some_and(|device| device.image == base)
        && let Some(device) = active.take()
    {
        unsafe { VirtualFree(device.warning_stub as _, 0, MEM_RELEASE) };
    }
}

unsafe extern "system" fn update_input(this: *mut u8, tick: u32) {
    let active = *DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(device) = active else { return };
    let update: unsafe extern "system" fn(*mut u8, u32) =
        unsafe { std::mem::transmute(device.image + ORIGINAL_UPDATE) };
    // The title subscribes the selected user's pad. Slot zero has its own
    // keyboard and mouse device and needs the same action-manager subscription.
    let keyboard = unsafe { ((device.image + DEVICE_SLOT_ZERO) as *const *mut u8).read() };
    let native_active = keyboard == this && (device.raw_input_seen)();
    if native_active {
        let subscribe: unsafe extern "system" fn(u8) =
            unsafe { std::mem::transmute(device.image + SUBSCRIBE_DEVICE) };
        // Registration checks for an existing subscription under its own lock.
        unsafe { subscribe(0) };
    }
    unsafe { update(this, tick) };
    if !native_active {
        return;
    }

    // The shipped timed gesture emits a brief open pulse, even while Tab is
    // down. Feed the wheel's direct Hold binding after the short holster tap.
    let mut tab_edges = 0;
    let tab_down = unsafe { (device.original)(this.cast(), 0x09, &mut tab_edges) } != 0.0;
    TAB_WHEEL.lock().unwrap_or_else(|e| e.into_inner()).update(tab_down, Instant::now());

    // The stock update has keyboard edges but publishes zero for mouse axes
    // on Scarlett. Send the existing native device readings through its own
    // event publisher so both action subscriptions and direct queries work.
    let publish: GuestPublish = unsafe { std::mem::transmute(device.image + PUBLISH_VALUE) };
    let mut previous = EVENT_VALUES.lock().unwrap_or_else(|e| e.into_inner());
    for (&code, last) in NATIVE_EVENTS.iter().zip(&mut *previous) {
        let mut edges = 0;
        let value = unsafe { read(device, this.cast(), code, &mut edges) };
        let flags = if matches!(code, 0x1000..=0x1004 | 0x1008..=0x1009 | MENU_CONFIRM | MENU_BACK | 0x200b | WHEEL_HOLD | MENU_OPTION | MENU_EXTRA_OPTION | ON_FOOT_MELEE | REGULAR_FIRE | native_keys::INTERACT | native_keys::VEHICLE | native_keys::EXAMINE) || native_keys::WORLD.iter().any(|&(source, _)| source == code) || victory_core::drive_keys::SOURCES.contains(&code) {
            if value == 0.0 { 11 } else { 7 }
        } else {
            3
        };
        unsafe { publish(this, last, code, &flags, value) };
    }
    drop(previous);
    if reviewed_keys::enabled() {
        if !(device.standard_layout)() { reviewed_keys::clear(); }
        // two host-owned scalar slots feed the original publisher; no copied title buffers or gpu traffic.
        let mut previous = REVIEWED_VALUES.lock().unwrap_or_else(|e| e.into_inner());
        for (&code, last) in reviewed_keys::SOURCES.iter().zip(&mut *previous) {
            let mut edges = 0;
            // SAFETY: the active keyboard owns this native source and supplies a writable edge word.
            let value = unsafe { read(device, this.cast(), code, &mut edges) };
            let flags = if value == 0.0 { 11 } else { 7 };
            // SAFETY: same title publisher and owned prior-value slot as the existing digital sources.
            unsafe { publish(this, last, code, &flags, value) };
        }
    }
    if wheel_keys::enabled() {
        if !(device.standard_layout)() { wheel_keys::clear(); }
        // Two host-owned f32 values feed the title CPU's existing publisher.
        // Only these eight host bytes change; no title buffers or GPU transfers are added.
        let mut previous = WHEEL_VALUES.lock().unwrap_or_else(|e| e.into_inner());
        for (&code, last) in wheel_keys::SOURCES.iter().zip(&mut *previous) {
            let mut edges = 0;
            // SAFETY: this live keyboard owns the verified private source and writable edge word.
            let value = unsafe { read(device, this.cast(), code, &mut edges) };
            let flags = if value == 0.0 { 11 } else { 7 };
            // SAFETY: the existing publisher receives its original arguments and our prior-value slot.
            unsafe { publish(this, last, code, &flags, value) };
        }
    }
    // The title's CPU owns the current/previous keyboard banks. Read at most
    // the old and new keys on pending changes, after the old bindings publish releases.
    let idle = |vk| {
        let mut edges = 0;
        // SAFETY: the original query reads the live keyboard and our local edge word.
        let pressure = unsafe { (device.original)(this.cast(), u32::from(vk), &mut edges) };
        pressure == 0.0 && edges & 12 == 0
    };
    native_keys::settle(idle);
    if victory_core::context_hotkey::active() { victory_core::drive_keys::settle(idle); }
    reviewed_keys::settle(idle);
    wheel_keys::settle(idle);
}

unsafe extern "system" fn query(this: *const c_void, code: u32, flags: *mut u32) -> f32 {
    let active = *DEVICE.lock().unwrap_or_else(|e| e.into_inner());
    match active {
        // The title supplies a writable edge-flags output for this method.
        Some(device) if !flags.is_null() => unsafe { read(device, this, code, flags) },
        _ => 0.0,
    }
}

unsafe fn read(device: Device, this: *const c_void, code: u32, flags: *mut u32) -> f32 {
    if let Some(slot) = wheel_keys::source_slot(code) {
        // SAFETY: the verified native slot identifies this title's keyboard device.
        let keyboard = unsafe { ((device.image + DEVICE_SLOT_ZERO) as *const *const c_void).read() };
        if this != keyboard || !wheel_keys::enabled() || !(device.standard_layout)() {
            // SAFETY: flags is the caller's writable edge output.
            unsafe { flags.write(0); }
            return 0.0;
        }
        let key = wheel_keys::key(slot, true);
        // SAFETY: the original device accepts this verified physical virtual key and output word.
        return unsafe { (device.original)(this, u32::from(key), flags) };
    }
    if let Some(slot) = reviewed_keys::source_slot(code) {
        // SAFETY: the verified pointer identifies the keyboard; controllers never consume these sources.
        let keyboard = unsafe { ((device.image + DEVICE_SLOT_ZERO) as *const *const c_void).read() };
        if this != keyboard || !reviewed_keys::enabled() || !(device.standard_layout)() {
            // SAFETY: flags is the writable output supplied by the device query.
            unsafe { flags.write(0); }
            return 0.0;
        }
        let key = reviewed_keys::key(slot, true);
        // SAFETY: the original keyboard query accepts the supported virtual keys and this edge word.
        return unsafe { (device.original)(this, u32::from(key), flags) };
    }
    if let Some(key) = victory_core::drive_keys::source(code) {
        // SAFETY: exact native device slot; the private resource sources belong to the keyboard.
        let keyboard = unsafe { ((device.image + DEVICE_SLOT_ZERO) as *const *const c_void).read() };
        if this != keyboard {
            // SAFETY: flags is the writable output provided to this device query.
            unsafe { flags.write(0); }
            return 0.0;
        }
        // SAFETY: the original query accepts the configured physical key and reports its edges.
        return unsafe { (device.original)(this, u32::from(key), flags) };
    }
    if code == native_keys::EXAMINE {
        // SAFETY: only the native keyboard slot can consume this private source.
        let keyboard = unsafe { ((device.image + DEVICE_SLOT_ZERO) as *const *const c_void).read() };
        if this != keyboard {
            // SAFETY: the caller supplies its writable edge word.
            unsafe { flags.write(0); }
            return 0.0;
        }
        let key = if victory_core::context_hotkey::examine_offered() { native_keys::examine_key() } else { native_keys::STOCK_EXAMINE };
        // SAFETY: the original keyboard query accepts this virtual key.
        return unsafe { (device.original)(this, u32::from(key), flags) };
    }
    if let Some((_, stock)) = native_keys::WORLD.iter().find(|&&(source, _)| source == code) {
        // SAFETY: the image pins the keyboard slot; other devices keep the stock route.
        let keyboard = unsafe { ((device.image + DEVICE_SLOT_ZERO) as *const *const c_void).read() };
        let key = (keyboard == this && victory_core::context_hotkey::world_offered())
            .then(native_keys::world_key).flatten();
        // SAFETY: both the original source and a bound virtual key are valid queries.
        return unsafe { (device.original)(this, key.map_or(*stock, u32::from), flags) };
    }
    if native_keys::SOURCES.contains(&code) {
        // SAFETY: the image pins the keyboard slot; never query a controller as a keyboard.
        let keyboard = unsafe { ((device.image + DEVICE_SLOT_ZERO) as *const *const c_void).read() };
        if keyboard != this {
            // SAFETY: the caller supplies a writable edge word.
            unsafe { flags.write(0) };
            return 0.0;
        }
        let key = native_keys::resolve(code, (device.standard_layout)()).unwrap_or(native_keys::DEFAULT);
        // SAFETY: the bound original accepts virtual keys and this keyboard/edge pair.
        return unsafe { (device.original)(this, u32::from(key), flags) };
    }
    if code == WHEEL_HOLD {
        let wheel = TAB_WHEEL.lock().unwrap_or_else(|e| e.into_inner());
        unsafe { flags.write(wheel.edges) };
        return f32::from(wheel.held);
    }
    let menu_index = match code {
        MENU_CONFIRM => Some(0),
        MENU_BACK => Some(1),
        MENU_OPTION => Some(2),
        MENU_EXTRA_OPTION => Some(3),
        _ => None,
    };
    if let Some(index) = menu_index {
        let (keys, frame) = (device.menu_keys)(code);
        let mut buttons = MENU_EDGES.lock().unwrap_or_else(|e| e.into_inner());
        let (value, edges) = buttons[index].sample(keys, frame, |key| {
            let mut edge = 0;
            let strength = unsafe { (device.original)(this, u32::from(key), &mut edge) };
            (strength, edge)
        });
        drop(buttons);
        if edges != 0 {
            (device.menu_read)(code, value != 0.0, edges, frame);
        }
        unsafe { flags.write(edges) };
        return value;
    }
    let axis_keys = match code {
        KEYBOARD_MOVE_LR => Some([b'D', b'A']),
        KEYBOARD_MOVE_UD => Some([b'S', b'W']),
        KEYBOARD_FLIGHT_PITCH => Some([0xa2, 0x20]), // Left Ctrl and Space.
        _ => None,
    };
    if let Some(keys) = axis_keys {
        // Both readings use the title's own immutable current/previous key banks.
        let mut current = 0.0;
        let mut previous = 0.0;
        for (key, sign) in keys.into_iter().zip([1.0, -1.0]) {
            let mut edges = 0;
            let value = unsafe { (device.original)(this, u32::from(key), &mut edges) };
            current += sign * value;
            previous += sign * match edges {
                4 => 0.0,
                8 => 1.0,
                _ => value,
            };
        }
        let edges = match (previous != 0.0, current != 0.0) {
            (false, true) => 4,
            (true, false) => 8,
            _ => 0,
        };
        unsafe { flags.write(edges) };
        current
    } else if matches!(code, 0x1000..=0x1004 | 0x1008..=0x100b | 0x2009..=0x200b | ON_FOOT_MELEE | REGULAR_FIRE) {
        let (value, edges) = (device.physical)(code);
        unsafe { flags.write(edges) };
        value
    } else {
        // The original retains keyboard handling, special axes and unknown values.
        unsafe { (device.original)(this, code, flags) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_hold_skips_taps_and_stays_active_until_release() {
        let mut wheel = WheelHold::EMPTY;
        let start = Instant::now();
        for (millis, tab, held, edges) in [
            (0, true, false, 0),
            (100, false, false, 0),
            (350, true, false, 0),
            (549, true, false, 0),
            (550, true, true, 4),
            (1250, true, true, 0),
            (1270, false, false, 8),
            (1290, false, false, 0),
        ] {
            wheel.update(tab, start + Duration::from_millis(millis));
            assert_eq!((wheel.held, wheel.edges), (held, edges));
        }
    }

    #[test]
    fn menu_transition_does_not_reuse_the_opening_press() {
        let mut confirm = MenuEdge::EMPTY;
        let pause = [13, 0];
        let phone = [32, 0];
        let key = |(space, flags)| move |vk| if vk == 32 { (space, flags) } else { (0.0, 0) };
        assert_eq!(confirm.sample(pause, 1, key((1.0, 4))), (0.0, 0));
        for _ in 0..2 {
            assert_eq!(confirm.sample(phone, 1, key((1.0, 4))), (0.0, 0));
        }
        assert_eq!(confirm.sample(phone, 2, key((1.0, 0))), (0.0, 0));
        for _ in 0..2 {
            assert_eq!(confirm.sample(phone, 3, key((0.0, 8))), (0.0, 0));
        }
        assert_eq!(confirm.sample(phone, 4, key((1.0, 4))), (1.0, 4));
        assert_eq!(confirm.sample(phone, 5, key((0.0, 8))), (0.0, 8));
    }

    #[test]
    #[ignore = "requires the original Scarlett title EXE"]
    fn scarlett_mouse_reads_through_loaded_title_table() {
        let title = std::env::var_os("VICTORY_SCARLETT_TEST_EXE").expect("title EXE path");
        let original = std::fs::read(title).unwrap();
        let prepared = crate::prepare(&original).unwrap();
        assert_eq!(prepared.original_hash.to_hex().as_str(), BUILD);
        let scratch = tempfile::tempdir().unwrap();
        let image = crate::load(&prepared, scratch.path()).unwrap();
        let get_query = || {
            let slot = (image.base() + DEVICE_QUERY_SLOT as usize) as *const GuestQuery;
            // The exact build is checked above and is mapped by the normal loader.
            unsafe { slot.read() }
        };
        let sample = |query: GuestQuery, code| {
            let mut flags = u32::MAX;
            // This version of the device query reads only its code and flags arguments.
            let value = unsafe { query(std::ptr::null(), code, &mut flags) };
            (value, flags)
        };
        let keyboard = sample(get_query(), 9);
        // Exercise the title's two action catalog accessors. These identify
        // bindings; neither accessor reports whether a player used the action.
        type ActionIndex = unsafe extern "system" fn(u32) -> u32;
        type ActionName = unsafe extern "system" fn(*mut u32, u32);
        let action_index: ActionIndex = unsafe { std::mem::transmute(image.base() + 0x2232aa0) };
        let action_name: ActionName = unsafe { std::mem::transmute(image.base() + 0x2232c40) };
        for (name, index) in [
            (0xb238fe0b, 0x48),  // INPUT_TOGGLE_HOLSTER
            (0xac4bd4f1, 0x4a),  // INPUT_OPEN_WHEEL_MENU
            (0x7bf44e8b, 0x307), // INPUT_HUD_QUICK_SELECT_NEXT_WHEEL
            (0x1dfc62af, 0x308), // INPUT_HUD_QUICK_SELECT_NEXT_ITEM
            (0x038ac8cf, 0x309), // INPUT_HUD_QUICK_SELECT_PREV_ITEM
        ] {
            let mut resolved = 0;
            assert_eq!(unsafe { action_index(name) }, index);
            unsafe { action_name(&mut resolved, index) };
            assert_eq!(resolved, name);
        }
        // Replay two consecutive keyboard reading buffers, as filled by the
        // title at 0x43a1eb6..0x43a1f1d, without opening a game window.
        // The query returns held strength plus separate press/release bits.
        type KeyIndex = unsafe extern "system" fn(u32, u32) -> u32;
        let key_index: KeyIndex = unsafe { std::mem::transmute(image.base() + 0x43a1f60) };
        let banks = (image.base() + 0x9ab17e8) as *mut u8;
        let selector = (image.base() + 0x9ab1ae8) as *mut u32;
        for (scan, vk) in [(0x0f, 9), (0x2e, 0x43), (0x11, 0x57), (0x21, 0x46),
                           (0x29, 0xc0), (0x2a, 0xa0), (0x36, 0xa1),
                           (0x1d, 0xa2), (0xe01d, 0xa3)] {
            let index = unsafe { key_index(scan, vk) };
            assert_eq!(index, vk);
            assert_eq!(unsafe { key_index(scan ^ 1, vk) }, vk);
            for bank in [0usize, 1] {
                for (previous, current, expected) in [
                    (0, 0, (0.0, 0)), (0, 0x80, (1.0, 4)),
                    (0x80, 0x80, (1.0, 0)), (0x80, 0, (0.0, 8)),
                ] {
                    // Both frame buffers belong to this unstarted test image.
                    unsafe {
                        selector.write(bank as u32);
                        banks.add(bank * 256 + index as usize).write(current);
                        banks.add((bank ^ 1) * 256 + index as usize).write(previous);
                    }
                    assert_eq!(sample(get_query(), vk), expected, "VK {vk:#x}");
                    assert_eq!(sample(get_query(), vk), expected, "repeated VK {vk:#x}");
                }
            }
            unsafe {
                banks.add(index as usize).write(0);
                banks.add(256 + index as usize).write(0);
            }
        }
        unsafe { selector.write(0) };
        assert_eq!(sample(get_query(), 0x1008), (0.0, 0));
        let physical = |code| match code {
            0x1000 => (1.0, 4), 0x1001 => (0.0, 8), 0x1008 => (1.0, 4),
            0x2009 => (0.5, 0), 0x200a => (-0.75, 0), 0x200b => (1.0, 4), _ => (0.0, 0),
        };
        // Test stays single-threaded with no title initialization or entry point.
        assert!(unsafe { image.bind_scarlett_mouse(physical, |code| {
            let keys = if code == MENU_CONFIRM { [0x20, 0] } else { [0xa2, 0xa3] };
            (keys, 0)
        }, |_, _, _, _| {}, || None, || false, || false) }.unwrap());
        // Follow the installed call destination through the actual mapped image.
        // The title has no selected input yet, so the selector should return zero.
        let stub = DEVICE.lock().unwrap().unwrap().warning_stub;
        for offset in CONTROLLER_WARNING_CALLS {
            let site = image.base() + offset;
            let call = unsafe { (site as *const [u8; 5]).read() };
            assert_eq!(call[0], 0xe8);
            let target = (site + call.len()).wrapping_add_signed(i32::from_le_bytes(call[1..].try_into().unwrap()) as isize);
            assert_eq!(target, stub);
            let select: unsafe extern "system" fn(*mut u32) = unsafe { std::mem::transmute(target) };
            let mut warning = u32::MAX;
            unsafe { select(&mut warning) };
            assert_eq!(warning, 0);
        }
        type DeviceForControl = unsafe extern "system" fn(*const c_void, u32) -> *const c_void;
        let owner_slot = (image.base() + DEVICE_QUERY_SLOT as usize + 8) as *const DeviceForControl;
        let owner = unsafe { owner_slot.read() };
        let keyboard_device = std::ptr::dangling::<u8>().cast();
        for source in native_keys::SOURCES {
            assert_eq!(unsafe { owner(keyboard_device, source << 8) }, keyboard_device);
            // SAFETY: these are the synthetic banks of the mapped test image.
            unsafe { banks.add(usize::from(native_keys::DEFAULT)).write(0x80) };
            assert_eq!(sample(get_query(), source), (1.0, 4));
            unsafe { banks.add(usize::from(native_keys::DEFAULT)).write(0) };
        }
        for (source, value) in [(0x2009, 0.5), (0x200a, -0.75)] {
            assert_eq!(unsafe { owner(keyboard_device, source << 8) }, keyboard_device);
            assert_eq!(sample(get_query(), source), (value, 0));
        }
        assert_eq!(unsafe { owner(keyboard_device, 0x200b << 8) }, keyboard_device);
        assert_eq!(sample(get_query(), 0x200b), (1.0, 4));
        for (code, key) in [(MENU_CONFIRM, 0x20), (MENU_BACK, 0xa2), (MENU_BACK, 0xa3)] {
            assert_eq!(unsafe { owner(keyboard_device, code << 8) }, keyboard_device);
            unsafe { banks.add(key).write(0x80) };
            assert_eq!(sample(get_query(), code), (1.0, 4));
            assert_eq!(sample(get_query(), code), (1.0, 4));
            unsafe { banks.add(key).write(0) };
        }
        // Holding right Ctrl while left Ctrl releases is still one held Back action.
        unsafe {
            banks.add(256 + 0xa2).write(0x80);
            banks.add(0xa3).write(0x80);
        }
        assert_eq!(sample(get_query(), MENU_BACK), (1.0, 0));
        unsafe {
            banks.add(256 + 0xa2).write(0);
            banks.add(0xa3).write(0);
            banks.add(8).write(0x80);
        }
        assert_eq!(sample(get_query(), MENU_BACK), (0.0, 0));
        unsafe { banks.add(8).write(0) };
        for (axis, positive, negative) in [
            (KEYBOARD_MOVE_LR, b'D', b'A'), (KEYBOARD_MOVE_UD, b'S', b'W'),
            (KEYBOARD_FLIGHT_PITCH, 0xa2, 0x20),
        ] {
            assert_eq!(unsafe { owner(keyboard_device, axis << 8) }, keyboard_device);
            for (before, after, expected) in [
                (0u8, 0u8, (0.0,0)), (0,1,(1.0,4)), (1,1,(1.0,0)),
                (0,2,(-1.0,4)), (2,2,(-1.0,0)), (1,3,(0.0,8)),
                (2,3,(0.0,8)), (3,1,(1.0,4)), (3,2,(-1.0,4)),
                (2,0,(0.0,8)), (1,2,(-1.0,0)),
            ] {
                for (button, bit) in [(positive,1), (negative,2)] {
                    unsafe {
                        banks.add(usize::from(button)).write(if after & bit != 0 { 128 } else { 0 });
                        banks.add(256 + usize::from(button)).write(if before & bit != 0 { 128 } else { 0 });
                    }
                }
                assert_eq!(sample(get_query(), axis), expected);
                assert_eq!(sample(get_query(), axis), expected);
            }
        }
        for _ in 0..2 {
            assert_eq!(sample(get_query(), 0x1000), (1.0, 4));
            assert_eq!(sample(get_query(), 0x1001), (0.0, 8));
            assert_eq!(sample(get_query(), 0x1008), (1.0, 4));
            assert_eq!(sample(get_query(), 9), keyboard);
        }
        unsafe { image.unload() };
        assert!(DEVICE.lock().unwrap().is_none());
    }

    #[test]
    fn scarlett_mouse_dispatch_preserves_other_device_queries() {
        unsafe extern "system" fn original(this: *const c_void, code: u32, flags: *mut u32) -> f32 {
            assert_eq!(this, std::ptr::dangling::<u8>().cast());
            unsafe { flags.write(code) };
            7.0
        }
        let device = Device { image: 0, original, menu_keys: |_| ([0; 2], 0),
            account_press: || None,
            raw_input_seen: || false,
            standard_layout: || false,
            warning_stub: 0,
            menu_read: |_, _, _, _| {}, physical: |code| match code {
            0x1000 => (1.0, 4), 0x1001 => (0.0, 8), 0x1008 => (1.0, 4),
            0x1009 => (0.0, 8), 0x100b => (-12.0, 0), _ => (0.0, 0),
        }};
        for (code, expected) in [
            (0x1000, (1.0, 4)), (0x1001, (0.0, 8)), (0x1008, (1.0, 4)),
            (0x1009, (0.0, 8)), (0x100b, (-12.0, 0)), (9, (7.0, 9)),
            (0x1006, (7.0, 0x1006)), (0x2000, (7.0, 0x2000)),
        ] {
            for _ in 0..2 {
                let mut flags = u32::MAX;
                let value = unsafe { read(device, std::ptr::dangling::<u8>().cast(), code, &mut flags) };
                assert_eq!((value, flags), expected);
            }
        }
    }
}
