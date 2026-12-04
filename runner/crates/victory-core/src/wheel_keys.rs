//! Host-owned bindings for the suppressor and detailed-stats wheel actions.
use std::io::Read;
use std::sync::{Arc, OnceLock, mpsc, atomic::{AtomicU16, AtomicU64, Ordering::Relaxed}};

pub const ACTIONS: [u32; 2] = [0xff9d2e42, 0x148f6fd6];
pub const SOURCES: [u32; 2] = [0x201d, 0x201e];
pub const DEFAULTS: [u8; 2] = [b'U', b'V'];
const ALTERNATES: [&[u8]; 2] = [b"JKLN", b"MNTZ"];
static OFFERED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

pub fn enabled() -> bool {
    // opt in only with the matching archive, which assigns these private sources.
    static SWITCH: OnceLock<bool> = OnceLock::new();
    *SWITCH.get_or_init(|| std::env::var_os("VICTORY_NATIVE_WHEEL_KEYS").is_some_and(|v| v == "1"))
        && crate::native_keys::enabled() && crate::context_hotkey::active() && state().available
}

pub fn action_slot(hash: u32) -> Option<u8> { ACTIONS.iter().position(|&h| h == hash).map(|i| i as u8) }
pub fn source_slot(code: u32) -> Option<usize> { SOURCES.iter().position(|&s| s == code) }

/// Called only for an actual native prompt for this slot, never catalog metadata.
pub fn observe(slot: u8) {
    if enabled() && let Some(last) = OFFERED.get(usize::from(slot)) {
        last.store(crate::context_hotkey::clock(), Relaxed);
    }
}
fn fresh(last: u64, now: u64, layer: crate::context_ui::Layer) -> bool {
    layer == crate::context_ui::Layer::Wheel && last != 0 && last <= now && now - last <= 950
}
pub fn offered(slot: u8) -> bool {
    enabled() && OFFERED.get(usize::from(slot)).is_some_and(|last|
        fresh(last.load(Relaxed), crate::context_hotkey::clock(), crate::context_ui::layer()))
}
pub fn clear() { for last in &OFFERED { last.store(0, Relaxed); } }

fn valid(slot: usize, key: u8) -> bool {
    DEFAULTS.get(slot).is_some_and(|&default| key == default || ALTERNATES[slot].contains(&key))
}
fn parse(text: &str, reserved: impl Fn(u8) -> bool) -> Option<[u8; 2]> {
    if text.len() > 64 { return None; }
    let mut words = text.split_ascii_whitespace();
    let keys = [u8::from_str_radix(words.next()?, 16).ok()?, u8::from_str_radix(words.next()?, 16).ok()?];
    (words.next().is_none() && keys[0] != keys[1]
        && keys.iter().enumerate().all(|(i, &key)| valid(i, key) && !reserved(key))).then_some(keys)
}
fn old_binding(key: u8) -> bool {
    // initialization reads older families only; reciprocal checks belong in request paths.
    crate::native_keys::reserves(key) || crate::drive_keys::reserves(key) || crate::reviewed_keys::reserves(key)
}

// Defaults need the same ownership checks as a saved profile; older player bindings win.
fn vacant_defaults(reserved: impl Fn(u8) -> bool) -> Option<[u8; 2]> {
    for first in std::iter::once(DEFAULTS[0]).chain(ALTERNATES[0].iter().copied()) {
        if reserved(first) { continue; }
        if let Some(second) = std::iter::once(DEFAULTS[1]).chain(ALTERNATES[1].iter().copied())
            .find(|&key| key != first && !reserved(key)) { return Some([first, second]); }
    }
    None
}

/// Persistence of the latest accepted wheel edit, independently of release/settle.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum SaveStatus { #[default] Unchanged, Saving, Saved, Failed }

#[derive(Default)]
struct SaveFeedback(AtomicU64);
impl SaveFeedback {
    fn status(&self) -> SaveStatus {
        match self.0.load(Relaxed) & 3 {
            0 => SaveStatus::Unchanged, 1 => SaveStatus::Saving,
            2 => SaveStatus::Saved, _ => SaveStatus::Failed,
        }
    }
    fn begin(&self) -> u64 {
        let mut old = self.0.load(Relaxed);
        loop {
            let ticket = (old & !3).wrapping_add(4) | SaveStatus::Saving as u64;
            match self.0.compare_exchange_weak(old, ticket, Relaxed, Relaxed) {
                Ok(_) => return ticket,
                Err(current) => old = current,
            }
        }
    }
    fn finish(&self, ticket: u64, success: bool) {
        let status = if success { SaveStatus::Saved } else { SaveStatus::Failed };
        // the worker may finish an older edit after the window has queued another.
        let _ = self.0.compare_exchange(ticket, (ticket & !3) | status as u64, Relaxed, Relaxed);
    }
}
struct SaveRequest { ticket: u64, keys: [u8; 2] }

struct Keys {
    requested: AtomicU16, active: AtomicU16, writer: Option<mpsc::Sender<SaveRequest>>,
    save: Arc<SaveFeedback>, available: bool,
}
impl Keys {
    fn new(keys: [u8; 2], writer: Option<mpsc::Sender<SaveRequest>>) -> Self {
        let bits = u16::from_le_bytes(keys);
        Self { requested: AtomicU16::new(bits), active: AtomicU16::new(bits), writer,
            save: Arc::new(SaveFeedback::default()), available: true }
    }
    fn queue_save(&self, keys: [u8; 2]) {
        let ticket = self.save.begin();
        if self.writer.as_ref().is_none_or(|writer| writer.send(SaveRequest { ticket, keys }).is_err()) {
            self.save.finish(ticket, false);
        }
    }
    fn current(&self) -> [u8; 2] { self.active.load(Relaxed).to_le_bytes() }
    fn reserves(&self, key: u8) -> bool {
        self.requested.load(Relaxed).to_le_bytes().contains(&key) || self.current().contains(&key)
    }
    fn request(&self, slot: usize, key: u8) -> bool {
        if !valid(slot, key) { return false; }
        let mut old = self.requested.load(Relaxed);
        loop {
            let mut keys = old.to_le_bytes();
            if keys[1 - slot] == key || self.current()[1 - slot] == key { return false; }
            keys[slot] = key;
            match self.requested.compare_exchange_weak(old, u16::from_le_bytes(keys), Relaxed, Relaxed) {
                Ok(_) => { self.queue_save(keys); return true; },
                Err(current) => old = current,
            }
        }
    }
    fn settle(&self, mut idle: impl FnMut(u8) -> bool) {
        let old = self.active.load(Relaxed);
        let new = self.requested.load(Relaxed);
        // the keyboard publisher must finish both old and new release edges before switching.
        if old != new && old.to_le_bytes().into_iter().zip(new.to_le_bytes())
            .all(|(a, b)| a == b || (idle(a) && idle(b))) {
            self.active.store(new, Relaxed);
        }
    }
}

fn saved(path: &std::path::Path) -> Option<[u8; 2]> {
    let mut text = String::new();
    std::fs::File::open(path).ok()?.take(65).read_to_string(&mut text).ok()?;
    parse(&text, old_binding)
}
// only the profile worker calls this in production; no input or render thread does file io.
fn save_request(path: &std::path::Path, request: SaveRequest, feedback: &SaveFeedback) {
    let [suppressor, stats] = request.keys;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let result = std::fs::write(&tmp, format!("{suppressor:02x} {stats:02x}\n"))
        .and_then(|()| std::fs::rename(&tmp, path));
    feedback.finish(request.ticket, result.is_ok());
    if let Err(error) = result { eprintln!("wheel control bindings: {error}"); }
}
fn state() -> &'static Keys {
    static KEYS: OnceLock<Keys> = OnceLock::new();
    KEYS.get_or_init(|| {
        let path = std::env::var_os("VICTORY_HOME").map(std::path::PathBuf::from)
            .map(|home| home.join("native-context-wheel-keys.txt"))
            .filter(|path| crate::ensure_outside_repo(path).is_ok());
        let selected = path.as_ref().and_then(|path| saved(path)).or_else(|| vacant_defaults(old_binding));
        let Some(keys) = selected else {
            eprintln!("wheel control bindings unavailable: all permitted keys are reserved");
            let mut keys = Keys::new(DEFAULTS, None);
            keys.available = false;
            return keys;
        };
        let mut bindings = Keys::new(keys, None);
        bindings.writer = path.and_then(|path| {
            let (send, recv) = mpsc::channel::<SaveRequest>();
            let feedback = Arc::clone(&bindings.save);
            // the worker owns file io; the window queues two host key bytes and a ticket.
            std::thread::Builder::new().name("wheel control bindings".into()).spawn(move || {
                while let Ok(request) = recv.recv() { save_request(&path, request, &feedback); }
            }).ok()?;
            Some(send)
        });
        bindings
    })
}

/// Load the small profile and start its writer before the title's input thread runs.
pub fn prepare() { if enabled() { let _ = state(); } }
pub fn current() -> [u8; 2] { if enabled() { state().current() } else { DEFAULTS } }
/// Other layouts keep defaults; an invalid slot has no key (zero).
pub fn key(slot: usize, standard: bool) -> u8 {
    if slot >= DEFAULTS.len() { return 0; }
    if standard { current()[slot] } else { DEFAULTS[slot] }
}
pub fn reserves(key: u8) -> bool { enabled() && state().reserves(key) }
/// Called serially by the window thread; 1 accepts the edit, 2 rejects an unavailable
/// offer/key, 3 rejects a conflict. Persistence is reported separately by save_status.
pub fn request(slot: u8, key: u8) -> u8 {
    if !valid(usize::from(slot), key) || !offered(slot) { return 2; }
    let keys = state();
    if old_binding(key) || !keys.request(usize::from(slot), key) { return 3; }
    1
}
pub fn pending() -> bool { enabled() && state().requested.load(Relaxed) != state().active.load(Relaxed) }
/// Nonblocking snapshot of the latest edit; Saved requires a successful profile rename.
pub fn save_status() -> SaveStatus { if enabled() { state().save.status() } else { SaveStatus::Unchanged } }
/// Called by the keyboard update after publishing releases; idle includes held and edge state.
pub fn settle(idle: impl FnMut(u8) -> bool) { if enabled() { state().settle(idle); } }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context_ui::Layer;

    #[test]
    fn only_the_exact_actions_and_private_sources_resolve() {
        for slot in 0..2 {
            assert_eq!(action_slot(ACTIONS[slot]), Some(slot as u8));
            assert_eq!(source_slot(SOURCES[slot]), Some(slot));
        }
        assert_eq!(action_slot(0), None);
        assert_eq!(source_slot(0x201c), None);
        assert_eq!(source_slot(0x201f), None);
    }

    #[test]
    fn saved_keys_are_bounded_distinct_and_slot_specific() {
        assert_eq!(parse("55 56\n", |_| false), Some(DEFAULTS));
        assert_eq!(parse("4a 5a", |_| false), Some([b'J', b'Z']));
        assert_eq!(parse("4e 4e", |_| false), None);
        for text in ["", "55", "55 56 4a", "gg 56", "100 56", "4d 56", "55 4a", "56 55"] {
            assert_eq!(parse(text, |_| false), None, "{text}");
        }
        assert_eq!(parse(&format!("55 56{}", " ".repeat(60)), |_| false), None);
        for (slot, allowed) in [b"UJKLN".as_slice(), b"VMNTZ".as_slice()].into_iter().enumerate() {
            for key in 0..=u8::MAX { assert_eq!(valid(slot, key), allowed.contains(&key)); }
        }
    }

    #[test]
    fn saved_keys_reject_reservations_from_either_slot() {
        for text in ["55 56", "4a 4d", "4e 54", "4b 5a"] {
            let pair = parse(text, |_| false).unwrap();
            for reserved in pair { assert_eq!(parse(text, |key| key == reserved), None); }
        }
    }

    #[test]
    fn fallback_preserves_older_bindings_and_disables_when_candidates_are_exhausted() {
        assert_eq!(vacant_defaults(|_| false), Some(DEFAULTS));
        assert_eq!(vacant_defaults(|key| key == b'U'), Some([b'J', b'V']));
        assert_eq!(vacant_defaults(|key| key == b'V'), Some([b'U', b'M']));
        assert_eq!(vacant_defaults(|key| b"UJKLVM T".contains(&key)), Some([b'N', b'Z']));
        assert_eq!(vacant_defaults(|key| b"UJKLN".contains(&key)), None);
        assert_eq!(vacant_defaults(|key| b"VMNTZ".contains(&key)), None);
        // Both slots can admit N, but it must never be assigned to both.
        assert_eq!(vacant_defaults(|key| key != b'N'), None);
        assert_eq!(vacant_defaults(|key| key != b'N' && key != b'M'), Some([b'N', b'M']));
    }

    #[test]
    fn offers_need_a_recent_prompt_and_the_wheel_layer() {
        assert!(!fresh(0, 1, Layer::Wheel));
        assert!(fresh(1, 951, Layer::Wheel));
        assert!(!fresh(1, 952, Layer::Wheel));
        assert!(!fresh(2, 1, Layer::Wheel));
        for layer in [Layer::Unknown, Layer::Play, Layer::Pause, Layer::Map, Layer::Settings,
            Layer::Saves, Layer::Photo, Layer::Shop, Layer::Phone, Layer::Scanner, Layer::Radio, Layer::Trunk] {
            assert!(!fresh(1, 2, layer));
        }
        let seen = [10, 0];
        assert!(fresh(seen[0], 11, Layer::Wheel));
        assert!(!fresh(seen[1], 11, Layer::Wheel));
    }

    #[test]
    fn old_and_new_held_or_release_edges_cannot_create_a_phantom_action() {
        let keys = Keys::new(DEFAULTS, None);
        assert!(keys.request(0, b'J'));
        assert!(keys.reserves(b'U') && keys.reserves(b'J'));
        for (busy, held, edges) in [(b'U', true, 0), (b'U', false, 4),
            (b'J', true, 0), (b'J', false, 8)] {
            keys.settle(|key| key != busy || (!held && edges & 12 == 0));
            assert_eq!(keys.current(), DEFAULTS);
            assert_ne!(keys.requested.load(Relaxed), keys.active.load(Relaxed));
        }
        keys.settle(|_| true);
        assert_eq!(keys.current(), [b'J', b'V']);
        assert_eq!(keys.requested.load(Relaxed), keys.active.load(Relaxed));
        assert!(!keys.reserves(b'U'));
    }

    #[test]
    fn both_pending_and_active_keys_prevent_duplicates() {
        let keys = Keys::new(DEFAULTS, None);
        assert!(keys.request(0, b'N'));
        assert!(!keys.request(1, b'N'));
        keys.settle(|_| true);
        assert!(keys.request(0, b'K'));
        assert!(!keys.request(1, b'N'));
        keys.settle(|_| true);
        assert!(keys.request(1, b'N'));
        keys.settle(|_| true);
        assert_eq!(keys.current(), [b'K', b'N']);
        assert!(keys.request(0, b'U'));
        keys.settle(|_| true);
        assert_eq!(keys.current(), [b'U', b'N']);
    }

    #[test]
    fn missing_or_disconnected_writer_never_reports_saved() {
        let (send, recv) = mpsc::channel::<SaveRequest>();
        drop(recv);
        for writer in [None, Some(send)] {
            let keys = Keys::new(DEFAULTS, writer);
            assert_eq!(keys.save.status(), SaveStatus::Unchanged);
            assert!(keys.request(0, b'J'));
            assert_eq!(keys.save.status(), SaveStatus::Failed);
            assert_eq!(keys.current(), DEFAULTS);
            keys.settle(|_| false);
            assert_eq!(keys.current(), DEFAULTS);
            keys.settle(|_| true);
            assert_eq!(keys.current(), [b'J', b'V']);
            assert_eq!(keys.save.status(), SaveStatus::Failed);
        }
        let (send, recv) = mpsc::channel();
        let keys = Keys::new(DEFAULTS, Some(send));
        assert!(keys.request(0, b'J'));
        keys.save.finish(recv.try_recv().unwrap().ticket, true);
        assert_eq!(keys.save.status(), SaveStatus::Saved);
        drop(recv);
        assert!(keys.request(0, b'K'));
        assert_eq!(keys.save.status(), SaveStatus::Failed);
        keys.settle(|_| true);
        assert_eq!(keys.current(), [b'K', b'V']);
    }

    #[test]
    fn serial_requests_keep_latest_save_result_and_recover() {
        let (send, recv) = mpsc::channel();
        let keys = Keys::new(DEFAULTS, Some(send));
        assert!(keys.request(0, b'J'));
        let first = recv.try_recv().unwrap();
        assert!(keys.request(0, b'J'));
        let second = recv.try_recv().unwrap();
        assert_eq!(first.keys, second.keys);
        assert_ne!(first.ticket, second.ticket);
        keys.save.finish(first.ticket, true);
        assert_eq!(keys.save.status(), SaveStatus::Saving);
        keys.save.finish(second.ticket, false);
        assert_eq!(keys.save.status(), SaveStatus::Failed);
        assert!(!keys.request(0, b'M'));
        assert_eq!(keys.save.status(), SaveStatus::Failed);
        assert!(keys.request(0, b'K'));
        let third = recv.try_recv().unwrap();
        keys.save.finish(first.ticket, true);
        assert_eq!(keys.save.status(), SaveStatus::Saving);
        keys.save.finish(third.ticket, true);
        keys.save.finish(second.ticket, false);
        assert_eq!(keys.save.status(), SaveStatus::Saved);
        keys.settle(|_| true);
        assert_eq!(keys.current(), [b'K', b'V']);
    }

    #[test]
    fn write_failure_preserves_profile_and_later_request_recovers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wheel-keys.txt");
        std::fs::write(&path, "55 56\n").unwrap();
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::create_dir(&tmp).unwrap();
        let (send, recv) = mpsc::channel();
        let keys = Keys::new(DEFAULTS, Some(send));
        assert!(keys.request(0, b'J'));
        assert_eq!(keys.save.status(), SaveStatus::Saving);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "55 56\n");
        save_request(&path, recv.try_recv().unwrap(), &keys.save);
        assert_eq!(keys.save.status(), SaveStatus::Failed);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "55 56\n");
        keys.settle(|_| true);
        assert_eq!(keys.current(), [b'J', b'V']);
        std::fs::remove_dir(&tmp).unwrap();
        assert!(keys.request(0, b'K'));
        assert_eq!(keys.save.status(), SaveStatus::Saving);
        save_request(&path, recv.try_recv().unwrap(), &keys.save);
        assert_eq!(keys.save.status(), SaveStatus::Saved);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "4b 56\n");
    }

    #[test]
    fn rename_failure_stays_unsaved_until_retry_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("wheel-keys.txt");
        std::fs::create_dir(&path).unwrap();
        let kept = path.join("keep.txt");
        std::fs::write(&kept, "synthetic previous data").unwrap();
        let (send, recv) = mpsc::channel();
        let keys = Keys::new(DEFAULTS, Some(send));
        assert!(keys.request(0, b'J'));
        save_request(&path, recv.try_recv().unwrap(), &keys.save);
        assert_eq!(keys.save.status(), SaveStatus::Failed);
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "synthetic previous data");
        std::fs::remove_file(&kept).unwrap();
        std::fs::remove_dir(&path).unwrap();
        assert!(keys.request(0, b'K'));
        assert_eq!(keys.save.status(), SaveStatus::Saving);
        save_request(&path, recv.try_recv().unwrap(), &keys.save);
        assert_eq!(keys.save.status(), SaveStatus::Saved);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "4b 56\n");
    }

    #[test]
    fn invalid_slots_do_not_index_or_modify_bindings() {
        let keys = Keys::new(DEFAULTS, None);
        for slot in [2, 255, usize::MAX] {
            assert!(!valid(slot, b'J'));
            assert!(!keys.request(slot, b'J'));
            assert_eq!(key(slot, false), 0);
            assert_eq!(key(slot, true), 0);
        }
        for slot in [2, u8::MAX] {
            observe(slot);
            assert!(!offered(slot));
            assert_eq!(request(slot, b'J'), 2);
        }
        assert_eq!(keys.current(), DEFAULTS);
        assert_eq!(keys.requested.load(Relaxed).to_le_bytes(), DEFAULTS);
        assert_eq!(key(0, false), b'U');
        assert_eq!(key(1, false), b'V');
    }
}
