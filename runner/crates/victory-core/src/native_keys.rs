//! The live native input bindings shared by the settings, input and HUD paths.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

pub const INTERACT: u32 = 0x2011;
pub const VEHICLE: u32 = 0x2012;
pub const SOURCES: [u32; 2] = [INTERACT, VEHICLE];
pub const VARS: [&str; 2] = ["VICTORY_NATIVE_INTERACT_KEY", "VICTORY_NATIVE_VEHICLE_KEY"];
pub const EXAMINE: u32 = 0x2016;
pub const STOCK_EXAMINE: u8 = b'I';
pub const WORLD: [(u32, u32); 3] = [(0x2013, 0x3004), (0x2014, 0x3006), (0x2015, 0x3007)];
pub const DEFAULT: u8 = b'F';

// The first candidate admits only keys backed by both the device and the atlas.
pub const VALUES: &[(&str, &str)] = &[("F", "F"), ("E", "E"), ("G", "G"),
    ("J", "J"), ("K", "K"), ("L", "L"), ("N", "N"), ("U", "U")];

pub fn parse(value: &str) -> Option<u8> {
    VALUES.iter().find(|(key, _)| *key == value).map(|(key, _)| key.as_bytes()[0])
}

struct Keys {
    requested: AtomicU32,
    active: AtomicU32,
}

impl Keys {
    fn new([a, b, world, examine]: [u8; 4]) -> Self {
        let pair = u32::from_le_bytes([a, b, world, examine]);
        Self { requested: AtomicU32::new(pair), active: AtomicU32::new(pair) }
    }

    fn request(&self, row: usize, key: u8) -> bool {
        self.requested.fetch_update(Relaxed, Relaxed, |old| {
            let mut pair = old.to_le_bytes();
            if row >= 4 { return None; }
            // Only the inherited interact/vehicle F/F assignment can be shared.
            if pair.iter().enumerate().any(|(i, &other)|
                i != row && key == other && !(i < 2 && row < 2 && key == DEFAULT))
            { return None; }
            pair[row] = key;
            Some(u32::from_le_bytes(pair))
        }).is_ok()
    }

    fn settle(&self, mut idle: impl FnMut(u8) -> bool) {
        let requested = self.requested.load(Relaxed);
        let active = self.active.load(Relaxed);
        if active != requested && active.to_le_bytes().into_iter()
            .zip(requested.to_le_bytes()).all(|(old, new)| old == new || ((old == 0 || idle(old)) && (new == 0 || idle(new))))
        {
            self.active.store(requested, Relaxed);
        }
    }
}

fn keys() -> &'static Keys {
    static KEYS: OnceLock<Keys> = OnceLock::new();
    KEYS.get_or_init(|| {
        let mut pair = VARS.map(|var| std::env::var(var).ok().and_then(|v| parse(&v)).unwrap_or(DEFAULT));
        if crate::context_hotkey::active() {
            if let Some(saved) = saved_pair() { pair = saved; }
        }
        if pair[0] == pair[1] && pair[0] != DEFAULT { pair[1] = DEFAULT; }
        let world = if crate::context_hotkey::active() {
            saved_path("native-context-world-key.txt").and_then(|path| std::fs::read_to_string(path).ok())
                .and_then(|text| parse(text.trim())).filter(|vk| !pair.contains(vk)).unwrap_or(0)
        } else { 0 };
        let examine = if crate::context_hotkey::active() {
            saved_path("native-context-examine-key.txt").and_then(|p| std::fs::read_to_string(p).ok())
                .and_then(|text| parse_examine(text.trim())).filter(|vk| !pair.contains(vk) && *vk != world).unwrap_or(STOCK_EXAMINE)
        } else { STOCK_EXAMINE };
        Keys::new([pair[0], pair[1], world, examine])
    })
}

/// Opt-in native remapping, used only with the native input profile.
pub fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| ["VICTORY_PC_CONTROLS", "VICTORY_NATIVE_HOT_KEYS"].into_iter()
            .all(|var| std::env::var_os(var).is_some_and(|v| v == "1")))
}

pub fn request(row: usize, value: &str) -> bool {
    parse(value).is_some_and(|key| !crate::reviewed_keys::reserves(key) && !crate::wheel_keys::reserves(key) && keys().request(row, key))
}

fn parse_examine(text: &str) -> Option<u8> { if text == "I" { Some(STOCK_EXAMINE) } else { parse(text) } }

pub fn valid_key(row: usize, key: u8) -> bool {
    (row == 3 && key == STOCK_EXAMINE) || VALUES.iter().any(|(v, _)| v.as_bytes() == [key])
}

pub fn reserves(key: u8) -> bool {
    keys().requested.load(Relaxed).to_le_bytes().contains(&key)
        || keys().active.load(Relaxed).to_le_bytes().contains(&key)
}

pub fn request_code(row: usize, key: u8) -> bool {
    if !valid_key(row, key) || crate::drive_keys::reserves(key) || crate::reviewed_keys::reserves(key) || crate::wheel_keys::reserves(key)
        || !keys().request(row, key) { return false; }
    if let Some(writer) = writer() {
        let pair = keys().requested.load(Relaxed).to_le_bytes();
        let _ = writer.send((row, pair));
    }
    true
}

// Resolve the profile path, load its settings and start its writer before the title runs.
pub fn prepare_context_profile() {
    let _ = keys();
    let _ = writer();
}

pub fn pending() -> bool {
    let keys = keys();
    keys.active.load(Relaxed) != keys.requested.load(Relaxed)
}

fn saved_path(name: &str) -> Option<std::path::PathBuf> {
    let path = std::env::var_os("VICTORY_HOME").map(std::path::PathBuf::from)?.join(name);
    crate::ensure_outside_repo(&path).ok()?;
    Some(path)
}

fn saved_pair() -> Option<[u8; 2]> {
    let text = std::fs::read_to_string(saved_path("native-context-keys.txt")?).ok()?;
    let (one, two) = text.trim().split_once(' ')?;
    Some([parse(one)?, parse(two)?])
}

type Save = (usize, [u8; 4]);
fn writer() -> Option<&'static std::sync::mpsc::Sender<Save>> {
    static WRITER: OnceLock<Option<std::sync::mpsc::Sender<Save>>> = OnceLock::new();
    WRITER.get_or_init(|| {
        let path = saved_path("native-context-keys.txt")?;
        let world_path = saved_path("native-context-world-key.txt")?;
        let examine_path = saved_path("native-context-examine-key.txt")?;
        let (send, recv) = std::sync::mpsc::channel::<Save>();
        std::thread::Builder::new().name("context hotkey settings".into()).spawn(move || {
            while let Ok((row, [one, two, world, examine])) = recv.recv() {
                let (target, text) = if row == 2 {
                    (&world_path, format!("{}\n", char::from(world)))
                } else if row == 3 {
                    (&examine_path, format!("{}\n", char::from(examine)))
                } else {
                    (&path, format!("{} {}\n", char::from(one), char::from(two)))
                };
                let tmp = target.with_extension(format!("{}.tmp", std::process::id()));
                if let Err(e) = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, target)) {
                    eprintln!("context hotkey settings: {e}");
                }
            }
        }).ok()?;
        Some(send)
    }).as_ref()
}

pub fn examine_key() -> u8 { keys().active.load(Relaxed).to_le_bytes()[3] }

pub fn world_key() -> Option<u8> {
    let key = keys().active.load(Relaxed).to_le_bytes()[2];
    (key != 0).then_some(key)
}

pub fn resolve(source: u32, standard: bool) -> Option<u8> {
    let row = SOURCES.iter().position(|&item| item == source)?;
    Some(if standard && enabled() { keys().active.load(Relaxed).to_le_bytes()[row] } else { DEFAULT })
}

/// Only the native keyboard update can commit a new mapping after publishing releases.
pub fn settle(idle: impl FnMut(u8) -> bool) {
    if enabled() { keys().settle(idle); }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_old_mapping_until_both_keys_have_no_edges() {
        let keys = Keys::new([b'F', b'F', 0, b'I']);
        assert!(keys.request(0, b'E'));
        for busy in [b'F', b'E'] {
            keys.settle(|vk| vk != busy);
            assert_eq!(keys.active.load(Relaxed).to_le_bytes(), [b'F', b'F', 0, b'I']);
        }
        keys.settle(|_| true);
        assert_eq!(keys.active.load(Relaxed).to_le_bytes(), [b'E', b'F', 0, b'I']);
    }

    #[test]
    fn refuses_a_new_shared_key_and_allows_the_baseline() {
        let keys = Keys::new([b'F', b'F', 0, b'I']);
        assert!(keys.request(1, b'G'));
        assert!(!keys.request(0, b'G'));
        assert!(keys.request(1, b'F'));
        assert!(keys.request(0, b'F'));
        assert!(!keys.request(4, b'E'));
        assert!(!keys.request(2, b'F'));
        assert!(keys.request(2, b'E'));
        assert!(!keys.request(0, b'E'));
        keys.settle(|vk| vk != b'E');
        assert_eq!(keys.active.load(Relaxed).to_le_bytes()[2], 0);
        keys.settle(|vk| vk == b'E' || vk == b'F');
        assert_eq!(keys.active.load(Relaxed).to_le_bytes()[2], b'E');
        assert!(parse("F1").is_none());
    }

    #[test]
    fn other_layouts_keep_the_baseline() {
        for source in SOURCES { assert_eq!(resolve(source, false), Some(DEFAULT)); }
        assert_eq!(resolve(0x22, false), None);
    }
}
