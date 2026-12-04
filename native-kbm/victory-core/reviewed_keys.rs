//! Separate native sources for reviewed scene actions.
use std::sync::{OnceLock, mpsc, atomic::{AtomicU16, AtomicU64, Ordering::Relaxed}};

pub const SOURCES: [u32; 2] = [0x201b, 0x201c];
pub const DEFAULTS: [u8; 2] = [b'B', b'P'];
pub const ACTIONS: [u32; 2] = [0xc231bb0f, 0x28ca46bf];
const ALTERNATES: &[u8] = b"JKL";
static OFFERED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

pub fn enabled() -> bool {
    // opt in only with the matching archive, which assigns these private sources.
    static SWITCH: OnceLock<bool> = OnceLock::new();
    *SWITCH.get_or_init(|| std::env::var_os("VICTORY_NATIVE_REVIEWED_KEYS").is_some_and(|v| v == "1"))
        && crate::native_keys::enabled() && crate::context_hotkey::active()
}

pub fn action_slot(hash: u32) -> Option<u8> { ACTIONS.iter().position(|&h| h == hash).map(|i| i as u8) }
pub fn source_slot(code: u32) -> Option<usize> { SOURCES.iter().position(|&s| s == code) }

pub fn observe(slot: u8) {
    if enabled() && let Some(last) = OFFERED.get(usize::from(slot)) {
        last.store(crate::context_hotkey::clock(), Relaxed);
    }
}
fn fresh(last: u64, now: u64) -> bool { last != 0 && now.saturating_sub(last) <= 950 }
pub fn offered(slot: u8) -> bool {
    enabled() && OFFERED.get(usize::from(slot)).is_some_and(|last| fresh(last.load(Relaxed), crate::context_hotkey::clock()))
        && matches!(crate::context_ui::layer(), crate::context_ui::Layer::Play | crate::context_ui::Layer::Unknown | crate::context_ui::Layer::Trunk)
}
pub fn clear() { for last in &OFFERED { last.store(0, Relaxed); } }

fn valid(slot: usize, key: u8) -> bool {
    DEFAULTS.get(slot).is_some_and(|&default| key == default || ALTERNATES.contains(&key))
}
fn parse(text: &str, reserved: impl Fn(u8) -> bool) -> Option<[u8; 2]> {
    let mut words = text.split_ascii_whitespace();
    let keys = [u8::from_str_radix(words.next()?, 16).ok()?, u8::from_str_radix(words.next()?, 16).ok()?];
    (words.next().is_none() && keys[0] != keys[1]
        && keys.iter().enumerate().all(|(i, &key)| valid(i, key) && !reserved(key))).then_some(keys)
}
fn old_binding(key: u8) -> bool { crate::native_keys::reserves(key) || crate::drive_keys::reserves(key) }

struct Keys { requested: AtomicU16, active: AtomicU16, writer: Option<mpsc::Sender<[u8; 2]>> }
impl Keys {
    fn new(keys: [u8; 2], writer: Option<mpsc::Sender<[u8; 2]>>) -> Self {
        let bits = u16::from_le_bytes(keys);
        Self { requested: AtomicU16::new(bits), active: AtomicU16::new(bits), writer }
    }
    fn request(&self, slot: usize, key: u8) -> bool {
        let mut old = self.requested.load(Relaxed);
        loop {
            let mut keys = old.to_le_bytes();
            if keys[1 - slot] == key || self.active.load(Relaxed).to_le_bytes()[1 - slot] == key { return false; }
            keys[slot] = key;
            match self.requested.compare_exchange_weak(old, u16::from_le_bytes(keys), Relaxed, Relaxed) {
                Ok(_) => return true,
                Err(current) => old = current,
            }
        }
    }
    fn settle(&self, mut idle: impl FnMut(u8) -> bool) {
        let old = self.active.load(Relaxed);
        let new = self.requested.load(Relaxed);
        if old != new && old.to_le_bytes().into_iter().zip(new.to_le_bytes())
            .all(|(a, b)| a == b || (idle(a) && idle(b))) {
            self.active.store(new, Relaxed);
        }
    }
}

fn state() -> &'static Keys {
    static KEYS: OnceLock<Keys> = OnceLock::new();
    KEYS.get_or_init(|| {
        let path = std::env::var_os("VICTORY_HOME").map(std::path::PathBuf::from)
            .map(|home| home.join("native-context-reviewed-keys.txt"))
            .filter(|path| crate::ensure_outside_repo(path).is_ok());
        let keys = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| parse(&s, old_binding)).unwrap_or(DEFAULTS);
        let writer = path.and_then(|path| {
            let (send, recv) = mpsc::channel::<[u8; 2]>();
            std::thread::Builder::new().name("reviewed scene bindings".into()).spawn(move || {
                while let Ok([close, store]) = recv.recv() {
                    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
                    let result = std::fs::write(&tmp, format!("{close:02x} {store:02x}\n"))
                        .and_then(|()| std::fs::rename(&tmp, &path));
                    if let Err(error) = result { eprintln!("reviewed scene bindings: {error}"); }
                }
            }).ok()?;
            Some(send)
        });
        Keys::new(keys, writer)
    })
}

pub fn prepare() { if enabled() { let _ = state(); } }
pub fn key(slot: usize, standard: bool) -> u8 {
    if standard && enabled() { state().active.load(Relaxed).to_le_bytes()[slot] } else { DEFAULTS[slot] }
}
pub fn reserves(key: u8) -> bool {
    enabled() && (state().requested.load(Relaxed).to_le_bytes().contains(&key)
        || state().active.load(Relaxed).to_le_bytes().contains(&key))
}
pub fn request(slot: u8, key: u8) -> u8 {
    if !offered(slot) || !valid(usize::from(slot), key) { return 2; }
    let keys = state();
    if old_binding(key) || crate::wheel_keys::reserves(key) || !keys.request(usize::from(slot), key) { return 3; }
    if let Some(writer) = &keys.writer { let _ = writer.send(keys.requested.load(Relaxed).to_le_bytes()); }
    1
}
pub fn pending() -> bool { enabled() && state().requested.load(Relaxed) != state().active.load(Relaxed) }
pub fn settle(idle: impl FnMut(u8) -> bool) { if enabled() { state().settle(idle); } }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_edges_and_pending_assignments_do_not_create_shared_buttons() {
        let keys = Keys::new(DEFAULTS, None);
        assert!(keys.request(0, b'J'));
        assert!(!keys.request(1, b'J'));
        for busy in [b'B', b'J'] {
            keys.settle(|key| busy != key);
            assert_eq!(keys.active.load(Relaxed).to_le_bytes(), DEFAULTS);
        }
        keys.settle(|_| true);
        assert_eq!(keys.active.load(Relaxed).to_le_bytes(), [b'J', b'P']);
        assert!(keys.request(0, b'K'));
        assert!(!keys.request(1, b'J'));
        keys.settle(|_| true);
        assert!(keys.request(1, b'J'));
    }

    #[test]
    fn save_validation_preserves_reserved_bindings_and_offers_expire() {
        assert_eq!(parse("42 50\n", |_| false), Some(DEFAULTS));
        assert_eq!(parse("4a 50", |key| key == b'J'), None);
        assert_eq!(parse("4a 4a", |_| false), None);
        assert_eq!(parse("50 42", |_| false), None);
        assert_eq!(key(0, false), b'B');
        assert!(!fresh(0, 1));
        assert!(fresh(1, 951));
        assert!(!fresh(1, 952));
    }
}
