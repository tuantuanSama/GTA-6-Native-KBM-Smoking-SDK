//! Discover the adjacent native-input package, without choosing display or renderer settings.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub(crate) fn package(here: &Path) -> Option<PathBuf> {
    let path = here.join("native-kbm");
    (path.join("phone-ui/native-kbm.blake3").is_file()
        && path.join("plugins/darner-context-hotkey.dll").is_file()).then_some(path)
}

pub(crate) fn apply(s: &mut BTreeMap<String, String>, here: &Path, home: &Path) {
    let Some(path) = package(here) else { return };
    s.entry("DARNER_NATIVE_KBM_DIR".into()).or_insert_with(|| path.to_string_lossy().into_owned());
    // The normal Darner home also owns the player's native key files.
    s.entry("DARNER_HOME".into()).or_insert_with(|| home.to_string_lossy().into_owned());
    for name in ["DARNER_PC_CONTROLS", "DARNER_NATIVE_HOT_KEYS", "DARNER_NATIVE_CONTEXT_PLUGIN",
        "DARNER_NATIVE_REVIEWED_KEYS", "DARNER_NATIVE_WHEEL_KEYS", "DARNER_NATIVE_CURSOR_CLIP"] {
        s.entry(name.into()).or_insert_with(|| "1".into());
    }
}

/// Pick the adjacent standard config only if the caller did not already pick one.
///
/// # Safety
/// Called before other threads start, because it can set DARNER_CONFIG.
pub(crate) unsafe fn config_beside() {
    if std::env::var_os("DARNER_CONFIG").is_some() || Path::new("darner.toml").exists() { return; }
    let Some(path) = std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.join("darner.toml"))) else { return };
    if path.is_file() {
        // SAFETY: the caller guarantees that the process is still single-threaded.
        unsafe { std::env::set_var("DARNER_CONFIG", path) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_adjacent_package_enables_only_input_and_preserves_player_choices() {
        let root = tempfile::tempdir().unwrap();
        let p = root.path().join("native-kbm");
        std::fs::create_dir_all(p.join("phone-ui")).unwrap();
        std::fs::create_dir_all(p.join("plugins")).unwrap();
        std::fs::write(p.join("phone-ui/native-kbm.blake3"), b"fixture").unwrap();
        std::fs::write(p.join("plugins/darner-context-hotkey.dll"), b"fixture").unwrap();
        let mut s = BTreeMap::from([
            ("DARNER_MENU_FRAMEGEN".into(), "0".into()),
            ("DARNER_DLSS".into(), "quality".into()),
            ("DARNER_NATIVE_WHEEL_KEYS".into(), "0".into()),
        ]);
        apply(&mut s, root.path(), &root.path().join("user"));
        assert_eq!(s["DARNER_PC_CONTROLS"], "1");
        assert_eq!(s["DARNER_NATIVE_WHEEL_KEYS"], "0");
        assert_eq!(s["DARNER_MENU_FRAMEGEN"], "0");
        assert_eq!(s["DARNER_DLSS"], "quality");
        assert!(!s.contains_key("DARNER_HDR"));
        assert!(!s.contains_key("DARNER_MOUSE_SENS"));
        assert!(!s.contains_key("DARNER_NATIVE_1440P"));
        assert_eq!(Path::new(&s["DARNER_NATIVE_KBM_DIR"]), p);
    }
    #[test]
    fn no_package_keeps_the_original_darner_settings() {
        let root = tempfile::tempdir().unwrap();
        let mut s = BTreeMap::from([("DARNER_DLSS".into(), "off".into())]);
        let before = s.clone();
        apply(&mut s, root.path(), root.path());
        assert_eq!(s, before);
    }
}
