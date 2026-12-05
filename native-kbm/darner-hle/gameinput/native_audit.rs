//! Bounded, game-window-only diagnostics. A physical edge, a device read and a
//! title action query are different observations. None proves an in-game outcome.
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

#[path = "driver_seat.rs"] mod driver_seat;
#[path = "frontend.rs"] mod frontend;
#[path = "wheel_state.rs"] mod wheel_state;
#[path = "native_contexts.rs"] mod native_contexts;
use frontend::Frontend;

/// Bind scene reads to the same original build already verified by the native prompt hooks.
pub fn bind_image(base: usize, original_hash: &str) -> bool {
    driver_seat::bind_image(base, original_hash)
}

pub(super) fn account_screen() -> Option<usize> {
    driver_seat::image().and_then(frontend::account_screen)
}

pub fn prompt_account_screen() -> bool {
    account_screen().is_some()
}

pub fn prompt_gameplay() -> bool {
    driver_seat::image().is_some_and(|base| frontend::current(base) == Frontend::Gameplay)
}

pub(super) fn picker_layer() -> darner_core::context_ui::Layer {
    use darner_core::context_ui::Layer;
    let Some(base) = driver_seat::image() else {
        darner_core::context_hotkey::set_workout_context(false);
        return Layer::Unknown;
    };
    if darner_core::context_hotkey::active() {
        darner_core::context_hotkey::set_workout_context(native_contexts::gym_active(base).unwrap_or(false));
    }
    match frontend::current(base) {
        Frontend::PauseHome | Frontend::Pause | Frontend::Settings if frontend::save_load_open(base) => Layer::Saves,
        Frontend::Pause if frontend::photo_open(base) => Layer::Photo,
        Frontend::PauseHome | Frontend::Pause => Layer::Pause,
        Frontend::Map => Layer::Map,
        Frontend::Settings => Layer::Settings,
        Frontend::Shop => Layer::Shop,
        Frontend::Phone => Layer::Phone,
        Frontend::Scanner => Layer::Scanner,
        Frontend::Gameplay => match wheel_state::active_tray(base) {
            Some(wheel_state::Tray::Equipment) => Layer::Wheel,
            Some(wheel_state::Tray::Trunk) => Layer::Trunk,
            Some(wheel_state::Tray::Radio) => Layer::Radio,
            _ => Layer::Play,
        },
        _ => Layer::Unknown,
    }
}

pub(super) fn picker_seat() -> darner_core::context_ui::Seat {
    use driver_seat::DriverSeat;
    use darner_core::context_ui::Seat;
    match driver_seat::image().map(driver_seat::occupied_by_player).unwrap_or_default() {
        DriverSeat::OnFoot => Seat::Foot,
        DriverSeat::Vehicle => Seat::Driver,
        DriverSeat::Bicycle => Seat::Cycle,
        DriverSeat::Passenger => Seat::Passenger,
        DriverSeat::Aircraft => Seat::Air,
        DriverSeat::Parachute => Seat::Parachute,
        DriverSeat::Swimming => Seat::Swim,
        DriverSeat::Unknown => Seat::Unknown,
    }
}

pub fn prompt_layout() -> Option<usize> {
    use driver_seat::BicycleLayout;
    Some(match driver_seat::bicycle_layout(driver_seat::image()?)? {
        BicycleLayout::Experimental => 0,
        BicycleLayout::Standard => 1,
        BicycleLayout::LeftHanded => 2,
    })
}

pub fn prompt_button_option() -> Option<usize> {
    let image = driver_seat::image()?;
    // The same title settings object selects both the layout and the action group variant.
    driver_seat::word(image + 0xab77b64, 4).filter(|&option| option < 3)
}

pub(super) fn offscreen_frontend() {
    static PREVIOUS: Mutex<Option<(Frontend, bool, bool, bool)>> = Mutex::new(None);
    let Some(image) = driver_seat::image() else { return };
    let layer = frontend::current(image);
    let account = frontend::account_screen(image).is_some();
    let world = darner_gpu::world_since().is_some();
    let wheel = wheel_state::is_open(image);
    let current = (layer, account, world, wheel);
    let mut previous = PREVIOUS.lock().unwrap_or_else(|error| error.into_inner());
    if previous.replace(current) != Some(current) {
        tracing::info!(?layer, account, world, wheel, "offscreen native frontend");
    }
    drop(previous);
    static PREVIOUS_PAUSE: Mutex<(Option<usize>, bool)> = Mutex::new((None, false));
    let pause = if matches!(layer, Frontend::PauseHome | Frontend::Pause | Frontend::Settings) {
        (frontend::pause_page(image), frontend::save_load_open(image))
    } else {
        (None, false)
    };
    let mut previous_pause = PREVIOUS_PAUSE.lock().unwrap_or_else(|error| error.into_inner());
    if *previous_pause != pause {
        *previous_pause = pause;
        let (page, save_load) = pause;
        tracing::info!(?layer, page = format_args!("{page:x?}"), save_load, "offscreen native pause page");
    }
    drop(previous_pause);
    if world && matches!(layer, Frontend::Gameplay | Frontend::Scanner) {
        offscreen_gameplay(image, layer);
    }
}

fn offscreen_gameplay(image: usize, layer: Frontend) {
    static ACTIONS: LazyLock<Vec<(String, usize)>> = LazyLock::new(|| {
        std::env::var("DARNER_NATIVE_WATCH_ACTIONS").unwrap_or_default().split(',')
            .map(str::trim)
            .filter_map(|name| {
                if let Some(value) = name.strip_prefix("INPUTHC_0x") {
                    return u32::from_str_radix(value, 16).ok().map(|hash| (name.to_owned(), hash as usize));
                }
                if !name.starts_with("INPUT_") || !name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_') {
                    return None;
                }
                let mut hash = 0u32;
                for byte in name.bytes() {
                    hash = hash.wrapping_add(u32::from(byte.to_ascii_lowercase())).wrapping_mul(1025);
                    hash ^= hash >> 6;
                }
                hash = hash.wrapping_mul(9);
                hash ^= hash >> 11;
                Some((name.to_owned(), hash.wrapping_mul(32769) as usize))
            })
            .take(64)
            .collect()
    });
    if ACTIONS.is_empty() {
        return;
    }
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|error| error.into_inner());
    let now = Instant::now();
    if last.is_some_and(|then| now.duration_since(then) < Duration::from_millis(65)) {
        return;
    }
    *last = Some(now);
    drop(last);

    let read = driver_seat::word;
    let frame = darner_gpu::frame::current();
    let seat = driver_seat::occupied_by_player(image);
    let layout = prompt_layout();
    let armed = driver_seat::reload_available();
    let unarmed = driver_seat::unarmed_available();
    let position = (|| {
        let player = read(image + 0xab56e38, 8).filter(|p| *p >= 0x10000)?;
        if read(player + 0x30, 1)? != 3 { return None; }
        let local = |offset| read(player + offset, 4).map(|bits| f32::from_bits(bits as u32));
        let tile = |offset| read(player + offset, 2).map(|bits| f32::from(bits as i16) * 32.0);
        Some([local(0x70)? + tile(0x7c)?, local(0x74)? + tile(0x7e)?, local(0x78)?])
    })();
    tracing::info!(frame, ?seat, ?layout, armed, ?unarmed, ?position, ?layer, "offscreen native gameplay sample");
    for (action, hash) in ACTIONS.iter() {
        let Some((_, _, address)) = action_record(image, *hash) else { continue };
        let count = read(address + 0xd4, 4).unwrap_or_default().min(8);
        let Some(records) = read(address + 0xd8, 8).filter(|p| *p >= 0x10000) else { continue };
        for i in 0..count {
            for j in 0..3 {
                let slot = records + 0x30 * i + 8 * j;
                let (Some(code), Some(bits)) = (read(slot, 4), read(slot + 4, 4)) else { continue };
                let value = f32::from_bits(bits as u32);
                if code != 0 && value.is_finite() && value != 0.0 {
                    tracing::info!(frame, action, code, value, ?layer, "offscreen native gameplay action");
                }
            }
        }
    }
}

pub(super) fn offscreen_key_sample(vk: u8) {
    let Some(image) = driver_seat::image() else { return };
    let word = |rva, size| driver_seat::word(image + rva, size);
    let scan = (vk as usize) & 0xff;
    let banks = [0x9ab17e8, 0x9ab18e8, 0x9ab19e8].map(|bank| word(bank + scan, 1));
    let devices = word(0x9ab1b8c, 4);
    let sim = word(0xa94376c, 4);
    let paused = word(0xabbe2e1, 1);
    tracing::info!(vk, ?banks, ?devices, ?sim, ?paused, "offscreen native title input sample");
    static ACTION_LOG: LazyLock<bool> = LazyLock::new(|| {
        std::env::var_os("DARNER_NATIVE_ACTION_LOG").is_some_and(|value| value == "1")
    });
    if !*ACTION_LOG {
        return;
    }
    if vk == 0x26 {
        let (phone_layer, phone_submode, scanner_layer) = frontend::phone_layer_states(image);
        tracing::info!(?phone_layer, ?phone_submode, ?scanner_layer, "offscreen native phone layers");
    }
    const CANCEL: [(&str, usize); 3] = [
        ("INPUT_FRONTEND_CANCEL", 0x156f7119),
        ("INPUT_GAME_MENU_CANCEL", 0x308588e6),
        ("INPUT_MAP_MENU_CANCEL", 0xb28245d7),
    ];
    const MENU_OPTION: [(&str, usize); 2] = [
        ("INPUT_GAME_MENU_OPTION", 0xfbd7b3e6),
        ("INPUT_GAME_MENU_EXTRA_OPTION", 0xd596cfb0),
    ];
    const PHOTO: [(&str, usize); 1] = [("INPUT_FRONTEND_PHOTO_MODE", 0x44cd301b)];
    const PHONE: [(&str, usize); 2] = [
        ("INPUT_PHONE", 0x4cf871d0),
        ("INPUT_PHONE_CAMERA", 0xbd38566b),
    ];
    let layer = frontend::current(image);
    let actions: &[(&str, usize)] = match vk {
        0xa2 | 0xa3 => &CANCEL,
        b'X' | b'R' if layer == Frontend::Phone => &MENU_OPTION,
        b'X' => &PHOTO,
        0x26 => &PHONE,
        _ => return,
    };
    for &(action, hash) in actions {
        let Some((index, selector, address)) = action_record(image, hash) else {
            tracing::info!(?layer, action, "offscreen native action unavailable");
            continue;
        };
        let callbacks = driver_seat::word(address + 0x84, 4);
        let mut callback_code = None;
        let mut callback_slots = [None; 4];
        if hash == 0xbd38566b && callbacks == Some(1) {
            let raw = driver_seat::word(address + 0x88, 8)
                .filter(|p| (0x10000..=0x7fff_ffff_ffff).contains(p));
            if let Some(raw) = raw {
                for (i, piece) in callback_slots.iter_mut().enumerate() {
                    *piece = driver_seat::word(raw + 8 * i, 8);
                }
                callback_code = callback_slots.map(|piece| {
                    piece.and_then(|address| address.checked_sub(image)).filter(|&rva| rva < 0x5f41000)
                }).into_iter().flatten().next();
            }
        }
        let ready = driver_seat::word(address + 0x158, 1);
        let count = driver_seat::word(address + 0xd4, 4).unwrap_or_default();
        let records = driver_seat::word(address + 0xd8, 8)
            .filter(|records| (0x10000..=0x7fff_ffff_ffff).contains(records));
        let mut sources = [[None; 3]; 4];
        if let Some(records) = records {
            for (row, fields) in sources.iter_mut().take(count).enumerate() {
                for (source, field) in fields.iter_mut().enumerate() {
                    let slot = records + 0x30 * row + 8 * source;
                    let code = driver_seat::word(slot, 4);
                    let value = driver_seat::word(slot + 4, 4);
                    *field = code.zip(value).map(|(code, value)| (code, f32::from_bits(value as u32)));
                }
            }
        }
        let sources = &sources[..count.min(sources.len())];
        tracing::info!(?layer, action, index, selector, ?ready, ?callbacks, count, ?sources,
            "offscreen native title action sample");
        if hash == 0xbd38566b {
            let state = driver_seat::word(address + 0x114, 4);
            tracing::info!(?state, ?callback_slots, callback_code = format_args!("{callback_code:x?}"),
                "offscreen native phone camera callback registration");
        }
    }
}

// Match the title's runtime action dictionary by hash, then follow its index to
// the action record for this loaded build.
fn action_record(image: usize, hash: usize) -> Option<(usize, usize, usize)> {
    let read = driver_seat::word;
    let manager = image + 0xab77b90;
    let groups = read(manager + 0x30, 4)?;
    if !groups.is_power_of_two() || groups > 4096 {
        return None;
    }
    let buckets = read(manager + 0x38, 8).filter(|address| *address != 0)?;
    let table = read(image + 0xab77bd8, 8).filter(|address| *address != 0)?;
    let count = read(image + 0xab77bd4, 4)?;
    for step in 0..groups {
        let group = ((hash >> 7) + step) & (groups - 1);
        let bucket = buckets.checked_add(group * 0x90)?;
        let mut has_empty = false;
        for slot in 0..16 {
            let tag = read(bucket + slot, 1)?;
            has_empty |= tag == 0x80;
            let entry = bucket + 0x10 + slot * 8;
            if tag == hash & 0x7f && read(entry, 4)? == hash {
                let index = read(entry + 4, 2).filter(|index| *index < count)?;
                let selector = read(entry + 6, 1)?;
                return Some((index, selector, table.checked_add(0x160 * index)?));
            }
        }
        if has_empty {
            break;
        }
    }
    None
}

pub(super) fn wheel_is_open() -> bool {
    driver_seat::image().is_some_and(wheel_state::is_open)
}

pub fn standard_armed_on_foot() -> bool {
    prompt_layout() == Some(1) && driver_seat::reload_available() && !wheel_is_open()
}

pub(super) fn vehicle_radio_layer() -> Option<bool> {
    let image = driver_seat::image()?;
    let seat = driver_seat::occupied_by_player(image);
    if !matches!(seat, driver_seat::DriverSeat::Vehicle | driver_seat::DriverSeat::Passenger)
        || frontend::current(image) != Frontend::Gameplay
    {
        return None;
    }
    wheel_state::open_state(image)
}

static WINDOW: AtomicUsize = AtomicUsize::new(0);
static SENDER: OnceLock<Option<SyncSender<Record>>> = OnceLock::new();
static LOST: AtomicU64 = AtomicU64::new(0);
static GAME_KEYS: AtomicU64 = AtomicU64::new(0);
static KEY_POLLS: AtomicU64 = AtomicU64::new(0);
static MOUSE_POLLS: AtomicU64 = AtomicU64::new(0);
static ACTIONS: LazyLock<Mutex<HashMap<u32, bool>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static MOUSE_READS: Mutex<[Option<u64>; 12]> = Mutex::new([None; 12]);
const POLL: Duration = Duration::from_millis(220);
const REPORT: Duration = Duration::from_secs(2);
const FILE_LIMIT: u64 = 2*1024*1024;

enum Edge {
    Key(&'static str, bool),
    Mouse(u8, bool),
    Wheel(i16),
    MouseRead(u32, bool, u32),
    MenuRead(&'static str, bool, u32),
    AccountInput(&'static str),
    Query(u32, bool),
}

pub(super) fn account_input(key: u8) {
    let action = if key == b'F' { "choose_account" } else { "continue" };
    post(Edge::AccountInput(action));
}
struct Record { at:u128, edge:Edge }
fn clock_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis()
}

fn focused() -> bool {
    let window=WINDOW.load(Ordering::Acquire);
    window!=0 && !darner_gpu::SETTINGS_MENU_OPEN.load(Ordering::Relaxed)
        && unsafe {GetForegroundWindow()} as usize==window
}

pub fn set_game_window(hwnd:usize) {
    if hwnd!=0 {
        let mut pid=0;
        unsafe {GetWindowThreadProcessId(hwnd as _, &mut pid)};
        if pid!=std::process::id() { return; }
    }
    WINDOW.store(hwnd, Ordering::Release);
    if hwnd==0 {return;}
    SENDER.get_or_init(|| {
        let (send,recv)=sync_channel(256);
        std::thread::Builder::new().name("native-input-audit".into()).spawn(move || {
            if let Err(err)=writer(recv) {tracing::warn!(%err,"native input audit stopped");}
        }).ok().map(|_|send)
    });
}

fn post(edge:Edge) {
    if !focused(){return;}
    if let Some(Some(tx))=SENDER.get()
        && let Err(TrySendError::Full(_))=tx.try_send(Record{at:clock_ms(),edge}) {
        LOST.fetch_add(1,Ordering::Relaxed);
    }
}

#[derive(PartialEq,Eq,Debug)]
enum Key { Named(&'static str), Anonymous, Ignore }
fn key_class(vk:u8)->Key {
    match vk {
        0x08=>Key::Named("backspace"),0x09=>Key::Named("tab"),0x0d=>Key::Named("enter"),
        0x10|0xa0|0xa1=>Key::Named("shift"),0x11|0xa2|0xa3=>Key::Named("ctrl"),0x1b=>Key::Named("esc"),
        0x25=>Key::Named("left"),0x26=>Key::Named("up"),0x27=>Key::Named("right"),0x28=>Key::Named("down"),
        b' '|b'A'|b'C'|b'D'|b'E'|b'F'|b'G'|b'M'|b'P'|b'Q'|b'R'|b'S'|b'W'|b'X'|b'Z'|0xc0 => Key::Anonymous,
        _=>Key::Ignore,
    }
}

pub fn source_key(vk:u8,down:bool) {
    if !focused(){return;}
    match key_class(vk) {
        Key::Named(name)=>post(Edge::Key(name,down)),
        Key::Anonymous if down => { GAME_KEYS.fetch_add(1,Ordering::Relaxed); }
        _=>{}
    }
}

pub fn source_mouse(before:u32,after:u32,wheel_delta:i16){
    if !focused(){return;}
    for n in 0..3 {
        let bit=1<<n;
        if (before^after)&bit!=0 {post(Edge::Mouse(n+1,after&bit!=0));}
    }
    if wheel_delta!=0 {post(Edge::Wheel(wheel_delta));}
}

pub fn device_query(kind:u32) {
    if !focused(){return;}
    if kind&super::KEYBOARD_KIND!=0 {KEY_POLLS.fetch_add(1,Ordering::Relaxed);}
    if kind&super::MOUSE_KIND!=0 {MOUSE_POLLS.fetch_add(1,Ordering::Relaxed);}
}

pub fn mouse_control_read(code: u32, held: bool, edges: u32) {
    if !focused() {
        return;
    }
    let Some(index) = code.checked_sub(0x1000).filter(|&i| i < 12) else {
        return;
    };
    let frame = darner_gpu::frame::current();
    let mut reads = MOUSE_READS.lock().unwrap_or_else(|e| e.into_inner());
    if reads[index as usize].replace(frame) != Some(frame) {
        post(Edge::MouseRead(code, held, edges));
    }
}

pub fn menu_control_read(code: u32, held: bool, edges: u32, frame: u64) {
    let offscreen = super::native_devices::offscreen_keys();
    if !offscreen && !focused() {
        return;
    }
    static READS: Mutex<[Option<(u64, u32)>; 5]> = Mutex::new([None; 5]);
    let (index, source) = match code {
        0x2007 => (0, "confirm"),
        0x2008 => (1, "back"),
        super::native_devices::RADIO_BUTTON => (2, "vehicle_radio"),
        0x200d => (3, "option"),
        0x200e => (4, "extra_option"),
        _ => return,
    };
    let mut reads = READS.lock().unwrap_or_else(|e| e.into_inner());
    let reading = (frame, edges);
    if reads[index].replace(reading) != Some(reading) {
        if offscreen {
            tracing::info!(source, held, edges, frame, "offscreen native menu input read");
        } else {
            post(Edge::MenuRead(source, held, edges));
        }
    }
}

/// Shared game-menu actions choose keys using the active native front-end layer.
pub fn menu_key_selection(code: u32) -> ([u8; 2], u64) {
    let frame = darner_gpu::frame::current();
    if super::native_devices::offscreen_keys() {
        let layer = driver_seat::image().map(frontend::current).unwrap_or(Frontend::Unknown);
        return (menu_keys(layer, code), frame);
    }
    if !focused() {
        return ([0; 2], frame);
    }
    // The title's own action contexts decide which Back command is active.
    // All three used the same physical B button in the console configuration.
    if code == 0x2008 {
        return (menu_keys(Frontend::Unknown, code), frame);
    }
    (menu_keys(sampled_frontend(frame), code), frame)
}

/// Resolve the prompt from the same context and key selection as the live action.
pub fn prompt_menu_key(code: u32) -> u8 {
    if darner_core::native_keys::SOURCES.contains(&code) {
        return darner_core::native_keys::resolve(code, prompt_layout() == Some(1)).unwrap_or(0);
    }
    menu_keys(sampled_frontend(darner_gpu::frame::current()), code)[0]
}

fn sampled_frontend(frame: u64) -> Frontend {
    static LAYER: Mutex<Option<(usize, u64, Frontend)>> = Mutex::new(None);
    let window = WINDOW.load(Ordering::Acquire);
    let mut cached = LAYER.lock().unwrap_or_else(|e| e.into_inner());
    match *cached {
        Some((hwnd, sampled, layer)) if hwnd == window && sampled == frame => layer,
        _ => {
            let layer = driver_seat::image().map(frontend::current).unwrap_or(Frontend::Unknown);
            *cached = Some((window, frame, layer));
            layer
        }
    }
}

fn menu_keys(layer: Frontend, source: u32) -> [u8; 2] {
    const CONFIRM: u32 = 0x2007;
    const BACK: u32 = 0x2008;
    match (layer, source) {
        (Frontend::Phone, 0x200d) => [b'X', 0],
        (Frontend::Phone, 0x200e) | (_, 0x200d) => [b'R', 0],
        (_, 0x200e) => [b'X', 0],
        (Frontend::Phone | Frontend::Shop, CONFIRM) => [0x20, 0],
        (_, BACK) => [0xa2, 0xa3],
        (Frontend::PauseHome | Frontend::Pause | Frontend::Settings | Frontend::Gameplay | Frontend::BootFlow, CONFIRM) => [0x0d, 0],
        // The map subscribes to its own confirm/cancel actions.
        _ => [0; 2],
    }
}

/// Call only after an actual title-side query has returned. Device masks and
/// physical events must never be promoted into action queries.
pub fn action_query(action:u32,active:bool) {
    if !focused(){return;}
    let mut states=ACTIONS.lock().unwrap_or_else(|e|e.into_inner());
    if !states.contains_key(&action) && states.len()>=512 {return;}
    if states.insert(action,active)!=Some(active) {post(Edge::Query(action,active));}
}

struct Ring {dir:PathBuf, file:Option<File>, bytes:u64, max:u64}
impl Ring {
    fn new(dir:&Path,max:u64)->io::Result<Self> {
        let f=OpenOptions::new().create(true).append(true).open(dir.join("events.jsonl"))?;
        let bytes=f.metadata()?.len();
        Ok(Self{dir:dir.to_path_buf(), file:Some(f),bytes,max})
    }
    fn write(&mut self,at:u128,event:&str,fields:&str)->io::Result<()> {
        let line=format!("{{\"unix_ms\":{at},\"pid\":{},\"event\":\"{event}\"{fields}}}\n",std::process::id());
        if self.bytes>0 && self.bytes+line.len() as u64>self.max {
            drop(self.file.take());
            let backup=self.dir.join("events.1.jsonl");
            match std::fs::remove_file(&backup){Err(e) if e.kind()!=io::ErrorKind::NotFound=>return Err(e),_=>{}}
            let live=self.dir.join("events.jsonl");
            std::fs::rename(&live,backup)?;
            self.file=Some(File::create(live)?);
            self.bytes=0;
        }
        self.file.as_mut().unwrap().write_all(line.as_bytes())?;
        self.bytes+=line.len() as u64;
        Ok(())
    }
    fn edge(&mut self,msg:Record)->io::Result<()>{
        let (kind,fields)=match msg.edge {
            Edge::Key(name,down)=>("source_key",format!(",\"key\":\"{name}\",\"down\":{down}")),
            Edge::Mouse(button,down)=>("source_mouse",format!(",\"button\":{button},\"down\":{down}")),
            Edge::Wheel(delta)=>("source_wheel",format!(",\"delta\":{delta}")),
            Edge::MouseRead(code,held,edges)=>("game_mouse_read",format!(",\"hardware_code\":\"{code:04x}\",\"held\":{held},\"edges\":{edges}")),
            Edge::MenuRead(name,held,edges)=>("game_menu_input_read",format!(",\"input\":\"{name}\",\"held\":{held},\"edges\":{edges}")),
            Edge::AccountInput(action)=>("game_account_input",format!(",\"action\":\"{action}\"")),
            Edge::Query(action,value)=>("game_action_query",format!(",\"action_hash\":\"{action:08x}\",\"active\":{value}"))
        };
        self.write(msg.at,kind,&fields)
    }
}

#[derive(Debug,PartialEq,Eq)]
struct State {seat:driver_seat::DriverSeat, frontend:Frontend, wheel:Option<wheel_state::WheelState>}
fn sample(window:usize)->Option<State>{
    let base=driver_seat::image()?;
    let seat=driver_seat::occupied_by_player(base);
    let frontend=frontend::current(base);
    let wheel=(seat.allows_wheel() && frontend==Frontend::Gameplay).then(||wheel_state::current(base,window));
    Some(State{seat,frontend,wheel})
}

fn writer(rx:Receiver<Record>)->io::Result<()>{
    let dir=PathBuf::from(std::env::var_os("LOCALAPPDATA")
        .ok_or_else(||io::Error::new(io::ErrorKind::NotFound,"LOCALAPPDATA"))?)
        .join("Darner").join("native-input");
    std::fs::create_dir_all(&dir)?;
    // Multiple runtimes must not rotate or append over one another.
    let lock=OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("writer.lock"))?;
    lock.try_lock()?;
    let mut output=Ring::new(&dir,FILE_LIMIT)?;
    output.write(clock_ms(),"session_start",",\"source\":\"game_window\",\"baseline\":null")?;
    let mut previous=None;
    let mut next=Instant::now();
    let mut report=next+REPORT;
    loop {
        let now=Instant::now();
        if now>=next {
            next=now+POLL;
            if focused() {
                let current=sample(WINDOW.load(Ordering::Acquire));
                if current!=previous && focused(){
                    if let Some(s)=current.as_ref() {
                        let wheel=s.wheel.map_or("null".to_owned(),|w|format!("\"{w:?}\""));
                        output.write(clock_ms(),"game_state",&format!(",\"seat\":\"{:?}\",\"frontend\":\"{:?}\",\"wheel\":{wheel}",s.seat,s.frontend))?;
                    } else {
                        output.write(clock_ms(),"state_unavailable","")?;
                    }
                    previous=current;
                }
            } else {
                previous=None;
                ACTIONS.lock().unwrap_or_else(|e|e.into_inner()).clear();
            }
        }
        if now>=report{
            report=now+REPORT;
            let counters=[&GAME_KEYS,&KEY_POLLS,&MOUSE_POLLS,&LOST].map(|c|c.swap(0,Ordering::Relaxed));
            if counters!=[0;4] {
                output.write(clock_ms(),"counts",&format!(",\"anonymous_configured_key_down\":{},\"keyboard_device_queries\":{},\"mouse_device_queries\":{},\"queue_overflow\":{}",
                    counters[0],counters[1],counters[2],counters[3]))?;
            }
        }
        match rx.recv_timeout(next.saturating_duration_since(Instant::now())){
            Ok(msg)=>output.edge(msg)?,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)=>break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)=>{}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_menu_input_uses_keys_for_the_active_page() {
        for (scene, confirm) in [
            (Frontend::PauseHome, [13, 0]),
            (Frontend::Settings, [13, 0]),
            (Frontend::Phone, [32, 0]),
            (Frontend::Shop, [32, 0]),
            (Frontend::Scanner, [0; 2]),
            (Frontend::Map, [0; 2]),
            (Frontend::Unknown, [0; 2]),
            (Frontend::Gameplay, [13, 0]),
            (Frontend::BootFlow, [13, 0]),
        ] {
            assert_eq!(menu_keys(scene, 0x2007), confirm);
            assert_eq!(menu_keys(scene, 0x2008), [0xa2, 0xa3]);
            let (option, extra_option) = if scene == Frontend::Phone { (b'X', b'R') } else { (b'R', b'X') };
            assert_eq!(menu_keys(scene, 0x200d), [option, 0]);
            assert_eq!(menu_keys(scene, 0x200e), [extra_option, 0]);
        }
    }

    #[test]
    fn text_and_unmapped_keys_cannot_write_character_sequences() {
        for vk in 0x20..=0x7e {
            assert!(!matches!(key_class(vk),Key::Named(_)) || (0x25..=0x28).contains(&vk));
        }
        assert_eq!(key_class(b'W'),Key::Anonymous);
        assert_eq!(key_class(b'V'),Key::Ignore);
        assert_eq!(key_class(0xa2),Key::Named("ctrl"));
    }

    #[test]
    fn bounded_writer_keeps_physical_edges_and_game_queries_distinct() {
        let tmp=tempfile::tempdir().unwrap();
        let mut ring=Ring::new(tmp.path(),280).unwrap();
        for i in 0..20 {ring.edge(Record{at:i,edge:Edge::Wheel(120)}).unwrap();}
        ring.edge(Record{at:20,edge:Edge::Key("tab",true)}).unwrap();
        ring.edge(Record{at:21,edge:Edge::Query(0x12345678,false)}).unwrap();
        drop(ring);
        let files=std::fs::read_dir(tmp.path()).unwrap().collect::<io::Result<Vec<_>>>().unwrap();
        assert_eq!(files.len(),2);
        let mut merged=String::new();
        for entry in files {
            let s=std::fs::read_to_string(entry.path()).unwrap();
            assert!(s.len()<=280);
            merged.push_str(&s);
        }
        assert!(merged.contains("\"event\":\"source_key\",\"key\":\"tab\""));
        assert!(merged.contains("\"event\":\"game_action_query\",\"action_hash\":\"12345678\""));
    }
}
