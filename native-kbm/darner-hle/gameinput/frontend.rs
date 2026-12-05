//! The Scarlett UI manager tracks map, pause, and phone as separate layers.
use super::driver_seat::word;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Frontend {
    #[default]
    Gameplay,
    Unknown,
    BootFlow,
    PauseHome,
    Map,
    Pause,
    Settings,
    Shop,
    Phone,
    Scanner,
}

const MANAGER: usize = 0x999abd8;
const LAYER_STATE_GETTER: usize = 0x4df8430;
const BOOT_FLOW: usize = 0xbaab6434;
const ACCOUNT_SCREEN: usize = 0x45116851;
const MAP: usize = 0x8646b488;
const PAUSE_MENU: usize = 0x01c46ad2;
const SHOP_MENU: usize = 0x4ce02008;
const PHOTO_MODE: usize = 0x440059d3;
const SETTINGS_MENU: usize = 0x72417e17;
const SAVELOAD_MENU: usize = 0xb16658e1;
const PHONE: usize = 0xc44a10d7;
const SCANNER_OVERLAY: usize = 0x85f484de;

pub(super) fn current(base: usize) -> Frontend {
    inspect(base, word).unwrap_or(Frontend::Unknown)
}

pub(super) fn phone_layer_states(base: usize) -> (Option<usize>, Option<usize>, Option<usize>) {
    let phone = find_layer(base, PHONE, &word).filter(|&layer| layer != 0);
    let scanner = find_layer(base, SCANNER_OVERLAY, &word).filter(|&layer| layer != 0);
    (
        phone.and_then(|layer| word(layer + 0x3a, 1)),
        phone.and_then(|layer| word(layer + 0x38, 1)),
        scanner.and_then(|layer| word(layer + 0x3a, 1)),
    )
}

pub(super) fn account_screen(base: usize) -> Option<usize> {
    let read = word;
    let Some(layer) = find_layer(base, BOOT_FLOW, &read).filter(|&layer| layer != 0) else {
        return None;
    };
    if read(layer + 0x3a, 1) != Some(2) {
        return None;
    }
    let (active, page) = active_page(layer, &read)?;
    (page == ACCOUNT_SCREEN).then_some(active)
}

pub(super) fn pause_page(base: usize) -> Option<usize> {
    let layer = find_layer(base, PAUSE_MENU, &word).filter(|&layer| layer != 0)?;
    active_page(layer, &word).map(|(_, page)| page)
}

pub(super) fn photo_open(base: usize) -> bool {
    find_layer(base, PHOTO_MODE, &word).filter(|&layer| layer != 0)
        .is_some_and(|layer| word(layer + 0x3a, 1).is_some_and(|state| state >= 2))
}

pub(super) fn save_load_open(base: usize) -> bool {
    find_layer(base, SAVELOAD_MENU, &word).filter(|&layer| layer != 0)
        .is_some_and(|layer| word(layer + 0x3a, 1).is_some_and(|state| state >= 2))
}

fn active_page(layer: usize, read: &impl Fn(usize, usize) -> Option<usize>) -> Option<(usize, usize)> {
    if read(layer + 0x3a, 1)? < 2 { return None; }
    // The title's current-state accessor (0x131c350) uses the last stack entry.
    let stack = pointer(layer + 0x20, read)?;
    let count = read(stack + 4, 4).filter(|count| (1..=64).contains(count))?;
    let entries = pointer(stack + 8, read)?;
    let active = pointer(entries + (count - 1) * 8, read)?;
    let page = read(active + 8, 4)?;
    (read(stack + 4, 4) == Some(count)).then_some((active, page))
}

fn pointer(address: usize, read: &impl Fn(usize, usize) -> Option<usize>) -> Option<usize> {
    read(address, 8).filter(|v| (0x10000..=0x7fff_ffff_ffff).contains(v))
}

fn find_layer(base: usize, key: usize, read: &impl Fn(usize, usize) -> Option<usize>) -> Option<usize> {
    let manager = pointer(base.checked_add(MANAGER)?, read)?;
    let entries = pointer(manager + 0x20, read)?;
    let mut lo = 0;
    let mut hi = read(manager + 0x28, 2)?;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let entry = entries + mid * 16;
        match read(entry, 4)?.cmp(&key) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => {
                let layer = pointer(entry + 8, read)?;
                let vtable = pointer(layer, read)?;
                return (read(vtable + 0x28, 8)? == base.checked_add(LAYER_STATE_GETTER)?).then_some(layer);
            }
        }
    }
    Some(0)
}

fn inspect(base: usize, read: impl Fn(usize, usize) -> Option<usize>) -> Option<Frontend> {
    let find_layer = |key| find_layer(base, key, &read);
    let active = |key| {
        let layer = find_layer(key)?;
        if layer == 0 { Some(false) } else { Some(read(layer + 0x3a, 1)? >= 2) }
    };
    if active(BOOT_FLOW) == Some(true) {
        Some(Frontend::BootFlow)
    } else if active(MAP)? {
        Some(Frontend::Map)
    } else if active(PAUSE_MENU)? {
        // Settings layers can stay active during gameplay after dismissal.
        if active(PHOTO_MODE)? {
            Some(Frontend::Pause)
        } else if active(SETTINGS_MENU)? {
            Some(Frontend::Settings)
        } else {
            Some(Frontend::PauseHome)
        }
    } else if active(PHONE)? {
        let phone = find_layer(PHONE)?;
        // The scanner reticle activates its own overlay and sets the phone submode to 1.
        if read(phone + 0x38, 1) == Some(1) && active(SCANNER_OVERLAY) == Some(true) {
            Some(Frontend::Scanner)
        } else {
            Some(Frontend::Phone)
        }
    } else if active(SHOP_MENU)? {
        Some(Frontend::Shop)
    } else {
        Some(Frontend::Gameplay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn identifies_live_layers_and_handles_missing_or_unfamiliar_objects() {
        const WHEEL: usize = 0x2c790e9c;
        let mut fields = HashMap::from([
            ((MANAGER, 8), 0x10000),
            ((0x10020, 8), 0x20000),
            ((0x10028, 2), 5),
            ((0x20000, 4), PAUSE_MENU),
            ((0x20008, 8), 0x30000),
            ((0x20010, 4), WHEEL),
            ((0x20018, 8), 0x90000),
            ((0x20020, 4), SETTINGS_MENU),
            ((0x20028, 8), 0xd0000),
            ((0x20030, 4), MAP),
            ((0x20038, 8), 0x40000),
            ((0x20040, 4), PHONE),
            ((0x20048, 8), 0x70000),
            ((0x30000, 8), 0x50000),
            ((0x40000, 8), 0x60000),
            ((0x50028, 8), LAYER_STATE_GETTER),
            ((0x60028, 8), LAYER_STATE_GETTER),
            ((0x70000, 8), 0x80000),
            ((0x80028, 8), LAYER_STATE_GETTER),
            ((0x90000, 8), 0xa0000),
            ((0xa0028, 8), LAYER_STATE_GETTER),
            ((0x9003a, 1), 1),
            ((0xd0000, 8), 0xe0000),
            ((0xe0028, 8), LAYER_STATE_GETTER),
            ((0xd003a, 1), 1),
        ]);
        let state = |fields: &HashMap<_, _>| {
            inspect(0, |at, n| fields.get(&(at, n)).copied()).unwrap_or(Frontend::Unknown)
        };
        for (map, pause, phone, expected) in [
            (1, 1, 1, Frontend::Gameplay),
            (1, 1, 2, Frontend::Phone),
            (1, 2, 2, Frontend::PauseHome),
            (2, 1, 2, Frontend::Map),
            (2, 2, 1, Frontend::Map),
        ] {
            fields.insert((0x4003a, 1), map);
            fields.insert((0x3003a, 1), pause);
            fields.insert((0x7003a, 1), phone);
            assert_eq!(state(&fields), expected);
        }
        let mut boot = fields.clone();
        boot.extend([
            ((0x10028, 2), 6),
            ((0x20040, 4), BOOT_FLOW),
            ((0x20048, 8), 0xb0000),
            ((0x20050, 4), PHONE),
            ((0x20058, 8), 0x70000),
            ((0xb0000, 8), 0xc0000),
            ((0xc0028, 8), LAYER_STATE_GETTER),
            ((0xb003a, 1), 2),
        ]);
        assert_eq!(state(&boot), Frontend::BootFlow);
        boot.insert((0xb003a, 1), 1);
        assert_eq!(state(&boot), Frontend::Map);
        // Insert the overlay in hash order between settings and map.
        let mut scanner = fields.clone();
        for offset in [0, 8] {
            let size = if offset == 0 { 4 } else { 8 };
            for entry in (3..=4).rev() {
                let at = 0x20000 + entry * 16 + offset;
                let value = scanner[&(at, size)];
                scanner.insert((at + 16, size), value);
            }
        }
        scanner.extend([((0x10028, 2), 6), ((0x20030, 4), SCANNER_OVERLAY),
            ((0x20038, 8), 0xb0000), ((0xb0000, 8), 0xc0000),
            ((0xc0028, 8), LAYER_STATE_GETTER), ((0x4003a, 1), 1),
            ((0x3003a, 1), 1), ((0x7003a, 1), 2)]);
        for (submode, overlay, expected) in [(0, 1, Frontend::Phone), (1, 1, Frontend::Phone),
            (0, 2, Frontend::Phone), (1, 2, Frontend::Scanner)] {
            scanner.insert((0x70038, 1), submode);
            scanner.insert((0xb003a, 1), overlay);
            assert_eq!(state(&scanner), expected);
        }
        fields.insert((0x4003a, 1), 1);
        fields.insert((0x9003a, 1), 2);
        assert_eq!(state(&fields), Frontend::PauseHome);
        fields.insert((0xd003a, 1), 2);
        assert_eq!(state(&fields), Frontend::Settings);
        fields.insert((0x3003a, 1), 1);
        assert_eq!(state(&fields), Frontend::Gameplay);
        fields.insert((0x20010, 4), SHOP_MENU);
        assert_eq!(state(&fields), Frontend::Shop);
        fields.insert((0x20010, 4), WHEEL);
        fields.insert((0x9003a, 1), 1);
        fields.insert((0x60028, 8), 0);
        assert_eq!(state(&fields), Frontend::Unknown);
        fields.insert((0x60028, 8), LAYER_STATE_GETTER);
        fields.remove(&(0x20008, 8));
        assert_eq!(state(&fields), Frontend::Unknown);
        fields.clear();
        assert_eq!(state(&fields), Frontend::Unknown);
    }
}
