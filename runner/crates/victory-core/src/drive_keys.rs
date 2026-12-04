//! Independent digital controls for the verified road-vehicle action records.
use std::sync::{OnceLock, mpsc, atomic::{AtomicU32, Ordering::Relaxed}};
use crate::context_ui::{self, Seat};

pub const SOURCES: [u32; 4] = [0x2017, 0x2018, 0x2019, 0x201a];
pub const DEFAULTS: [u8; 4] = [b'W', b'S', b' ', 0xa2];
pub const NAMES: [&str; 4] = ["加速", "刹车 / 倒车", "手刹", "鸣笛"];
const ALTERNATES: &[u8] = b"EGJKLNU";

pub fn action_slot(hash: u32) -> Option<u8> {
    Some(match hash {
        0x5b9fd4e2 | 0xb9f544b0 => 0,
        0x6e1f639b | 0xd1887b3f => 1,
        0x65d24c98 => 2,
        0x63a0d258 => 3,
        _ => return None,
    })
}
pub fn cap(vk: u8) -> String {
    match vk { b' ' => "Space".into(), 0xa2 => "Ctrl".into(), _ => char::from(vk).to_string() }
}
fn path() -> Option<std::path::PathBuf> {
    let path = std::path::PathBuf::from(std::env::var_os("VICTORY_HOME")?).join("native-context-road-keys.txt");
    crate::ensure_outside_repo(&path).ok()?;
    Some(path)
}

fn valid(row: usize, key: u8) -> bool { DEFAULTS.get(row).is_some_and(|&base| key == base || ALTERNATES.contains(&key)) }
fn parse(text: &str) -> Option<[u8; 4]> {
    let keys: [u8; 4] = text.split_whitespace().map(|word| u8::from_str_radix(word, 16)).collect::<Result<Vec<_>, _>>().ok()?.try_into().ok()?;
    for (i, &key) in keys.iter().enumerate() {
        if !valid(i, key) || keys[..i].contains(&key) { return None; }
    }
    Some(keys)
}
struct Keys { requested: AtomicU32, active: AtomicU32, writer: Option<mpsc::Sender<[u8; 4]>> }
fn state() -> &'static Keys {
    static KEYS: OnceLock<Keys> = OnceLock::new();
    KEYS.get_or_init(|| {
        let path = path().filter(|_| crate::context_hotkey::active());
        let values = path.as_ref().and_then(|path| std::fs::read_to_string(path).ok()).and_then(|text| parse(&text)).unwrap_or(DEFAULTS);
        let writer = path.and_then(|path| {
            let (tx, rx) = mpsc::channel::<[u8; 4]>();
            std::thread::Builder::new().name("road control settings".into()).spawn(move || {
                while let Ok([a,b,c,d]) = rx.recv() {
                    let tmp = path.with_extension(format!("{}.pending", std::process::id()));
                    let data = format!("{a:02x} {b:02x} {c:02x} {d:02x}\n");
                    if let Err(error) = std::fs::write(&tmp,data).and_then(|()| std::fs::rename(&tmp,&path)) {
                        eprintln!("road control settings: {error}");
                    }
                }
            }).ok()?;
            Some(tx)
        });
        let bits = u32::from_le_bytes(values);
        Keys { requested: AtomicU32::new(bits), active: AtomicU32::new(bits), writer }
    })
}
pub fn prepare() { let _ = state(); }
pub fn current() -> [u8; 4] { state().active.load(Relaxed).to_le_bytes() }
pub fn source(code: u32) -> Option<u8> {
    let index = SOURCES.iter().position(|s| *s == code)?;
    Some(current()[index])
}

/// Press capture is only enabled from a confirmed driver seat. Stock values and
/// linked aliases are never changed while the old or new key has live edges.
pub fn request(row: u8, key: u8) -> u8 {
    let row = row as usize;
    if context_ui::seat() != Seat::Driver || !valid(row,key) { return 2; }
    if crate::native_keys::reserves(key) || crate::reviewed_keys::reserves(key) || crate::wheel_keys::reserves(key) { return 3; }
    let state = state();
    let changed = state.requested.fetch_update(Relaxed, Relaxed, |bits| {
        let mut next = bits.to_le_bytes();
        if next.iter().enumerate().any(|(i, &old)| i != row && old == key) { return None; }
        next[row] = key;
        Some(u32::from_le_bytes(next))
    });
    if changed.is_err() { return 3; }
    if let Some(writer) = &state.writer { let _ = writer.send(state.requested.load(Relaxed).to_le_bytes()); }
    1
}
pub fn reserves(key: u8) -> bool {
    state().requested.load(Relaxed).to_le_bytes().contains(&key)
        || state().active.load(Relaxed).to_le_bytes().contains(&key)
}

pub fn pending() -> bool { state().requested.load(Relaxed) != state().active.load(Relaxed) }
pub fn settle(mut idle: impl FnMut(u8) -> bool) {
    let state = state();
    let old = state.active.load(Relaxed);
    let new = state.requested.load(Relaxed);
    if old != new && old.to_le_bytes().into_iter().zip(new.to_le_bytes()).all(|(a,b)| a == b || (idle(a) && idle(b))) {
        state.active.store(new, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_driving_keys_do_not_alias_other_controls() {
        assert_eq!(parse("57 53 20 a2"), Some(DEFAULTS));
        assert_eq!(parse("47 53 20 a2"), Some([b'G',b'S',b' ',0xa2]));
        assert_eq!(parse("47 47 20 a2"), None);
        assert_eq!(parse("46 53 20 a2"), None);
    }
}
