//! Driver-seat lookup for the Scarlett build whose original image hash starts
//! with b99f876b74d4a77f. The loader names its mapped image from that hash.
use std::sync::OnceLock;
use windows_sys::Win32::System::{
    Diagnostics::Debug::ReadProcessMemory, LibraryLoader::GetModuleHandleA,
    Threading::GetCurrentProcess,
};

static SUPPORTED: OnceLock<Option<usize>> = OnceLock::new();

// Register the exact original build, independently of the loader's patched-file suffix.
pub(super) fn bind_image(base: usize, hash: &str) -> bool {
    if base == 0 || hash != "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93" {
        return false;
    }
    SUPPORTED.set(Some(base)).is_ok() || SUPPORTED.get().copied().flatten() == Some(base)
}

pub(super) fn image() -> Option<usize> {
    let main = crate::runtime::main_image()?;
    *SUPPORTED.get_or_init(|| {
        let module =
            unsafe { GetModuleHandleA(c"darner-image-b99f876b74d4a77f.dll".as_ptr().cast()) };
        (module as usize == main).then_some(main)
    })
}

pub(super) fn word(address: usize, bytes: usize) -> Option<usize> {
    let mut value = 0_usize;
    // The title may release a component while we sample. Ask Windows to copy
    // the field, so inaccessible pages result in an unavailable reading.
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            address as _,
            (&mut value as *mut usize).cast(),
            bytes,
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(value)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum DriverSeat {
    OnFoot,
    #[default]
    Unknown,
    Vehicle,
    Bicycle,
    Passenger,
    Aircraft,
    Parachute,
    Swimming,
}

impl DriverSeat {
    pub(super) fn driving(self) -> bool {
        matches!(self, Self::Vehicle | Self::Bicycle | Self::Passenger | Self::Aircraft)
    }

    pub(super) fn allows_wheel(self) -> bool { matches!(self, Self::OnFoot | Self::Bicycle | Self::Vehicle) }
}

pub(super) fn occupied_by_player(image: usize) -> DriverSeat {
    driver(image, word).unwrap_or_default()
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum BicycleLayout { Experimental, #[default] Standard, LeftHanded }

pub(super) fn bicycle_layout(base: usize) -> Option<BicycleLayout> {
    // The title's active layout index and its layout-name table on this image.
    let index = word(base.checked_add(0xab77b5c)?, 4)?;
    let (layout, hash) = match index {
        0 => (BicycleLayout::Experimental, 0x0706c5c6),
        1 => (BicycleLayout::Standard, 0xf130222b),
        2 => (BicycleLayout::LeftHanded, 0xc6b9f6e0),
        _ => return None,
    };
    (word(base.checked_add(0x6191fb0 + index * 4)?, 4)? == hash).then_some(layout)
}

const PED_COMPONENTS: usize = 0xabbeeb8;

fn component(
    table: usize, id: usize, slot: usize, min_size: usize,
    read: &impl Fn(usize, usize) -> Option<usize>,
) -> Option<usize> {
    optional_component(table, id, slot, min_size, read).flatten()
}

// Some(None) is the ECS's explicit "component not present" sentinel.
// None means we could not establish what occupies the slot this frame.
fn optional_component(
    table: usize, id: usize, slot: usize, min_size: usize,
    read: &impl Fn(usize, usize) -> Option<usize>,
) -> Option<Option<usize>> {
    let ptr = |at| read(at, 8).filter(|p| (0x10000..=0x7fff_ffff_ffff).contains(p));
    let stride = read(table + 0x14, 4)?;
    if slot >= stride || stride > 4096 {
        return None;
    }
    let row = read(ptr(table + 0x20)? + 2 * ((id & 0x1ffff) * stride + slot), 2)?;
    if row == 0xffff {
        return Some(None);
    }
    let pool = ptr(table + 0x30)? + slot * 16;
    let size = read(pool + 8, 8).filter(|s| (min_size..=0x100000).contains(s))?;
    Some(Some(ptr(pool)? + row * size))
}

// In this image the current weapon name and group are adjacent in local ped
// component 0x2c. On holster the group changes to GROUP_UNARMED even though
// the inventory still contains GROUP_PISTOL.
fn weapon_group(base: usize, seated_allowed: bool, read: impl Fn(usize, usize) -> Option<usize>) -> Option<usize> {
    let local = read(base + 0xab56e38, 8).filter(|p| (0x10000..=0x7fff_ffff_ffff).contains(p))?;
    let id = read(local + 0x9c, 4)?;
    if read(local + 0x30, 1)? != 3 || id & 0x3e0000 != 0x60000 {
        return Some(0);
    }
    let table = base + PED_COMPONENTS;
    let vehicle = component(table, id, 0x47, 0x13, &read)?;
    let unseated = || Some((read(vehicle + 0x10, 1)? | read(vehicle + 0x12, 1)?) & 0x20 == 0);
    if !seated_allowed && !unseated()? {
        return Some(0);
    }
    let equipment = component(table, id, 0x2c, 0x1f80, &read)?;
    let group = read(equipment + 0x1f7c, 4)?;
    if read(base + 0xab56e38, 8)? != local || read(local + 0x9c, 4)? != id {
        return None;
    }
    // The same ped can start entering a vehicle while we read its equipment.
    if !seated_allowed && (component(table, id, 0x47, 0x13, &read)? != vehicle || !unseated()?) {
        return None;
    }
    Some(group)
}

fn firearm_on_foot(base: usize, read: impl Fn(usize, usize) -> Option<usize>) -> Option<bool> {
    let group = weapon_group(base, false, read)?;
    // JOAAT hashes of GROUP_PISTOL, SMG, RIFLE, MG, SHOTGUN, SNIPER, HEAVY.
    let firearm = matches!(group, 0x18d5fa97 | 0xc6e9a5c5 | 0x39d5c192 | 0x451b04bc
        | 0x33431399 | 0xb7bbd827 | 0xa27a4f9f);
    Some(firearm)
}

// Melee/unarmed share the vehicle strike. A vehicle weapon (or an unknown
// group) can use the game's fire button without an on-foot inventory group.
pub(super) fn vehicle_melee_weapon() -> Option<bool> {
    let group = weapon_group(image()?, true, word)?;
    Some(matches!(group, 0xa00fc1e4 | 0xd49321d4))
}

pub(super) fn melee_weapon_on_foot() -> Option<bool> {
    let group = weapon_group(image()?, false, word)?;
    (group != 0).then_some(matches!(group, 0xa00fc1e4 | 0xd49321d4))
}

pub(super) fn unarmed_available() -> Option<bool> {
    let base = image()?;
    if super::frontend::current(base) != super::Frontend::Gameplay {
        return Some(false);
    }
    weapon_group(base, false, word).map(|group| group == 0xa00fc1e4)
}

pub(super) fn throwable_equipped() -> bool {
    // GROUP_THROWN in the current weapon-group field.
    image().is_some_and(|base| weapon_group(base, false, word) == Some(0x5c4c5883))
}

pub(super) fn reload_available() -> bool {
    image().is_some_and(|base| {
        super::frontend::current(base) == super::Frontend::Gameplay
            && firearm_on_foot(base, word) == Some(true)
    })
}

fn driver(base: usize, read: impl Fn(usize, usize) -> Option<usize>) -> Option<DriverSeat> {
    let ptr = |at| read(at, 8).filter(|p| (0x10000..=0x7fff_ffff_ffff).contains(p));
    // The local ped's vehicle component (guest getter 0x4dd7510). The last
    // vehicle pointer can remain populated after exit; its seated flag matters.
    let local = ptr(base + 0xab56e38)?;
    let id = read(local + 0x9c, 4)?;
    if read(local + 0x30, 1)? != 3 || id & 0x3e0000 != 0x60000 || id & 0x1ffff == 0x1ffff {
        return None;
    }
    let ped = component(base + PED_COMPONENTS, id, 0x47, 0x8a0, &read)?;
    let seat_state = || Some((read(ped + 0x10, 1)? & 0x20, read(ped + 0x12, 1)? & 0x20));
    let flags = seat_state()?;
    if flags.1 != 0 {
        return None;
    }
    let scene = if flags.0 == 0 {
        ped_activity(base, id, &read)?
    } else {
        vehicle_seat(base, ped, local, &read)?
    };
    (ptr(base + 0xab56e38)? == local && read(local + 0x9c, 4)? == id
        && read(local + 0x30, 1)? == 3
        && component(base + PED_COMPONENTS, id, 0x47, 0x8a0, &read)? == ped
        && seat_state()? == flags).then_some(scene)
}

fn vehicle_seat(base: usize, ped: usize, local: usize, read: &impl Fn(usize, usize) -> Option<usize>) -> Option<DriverSeat> {
    let ptr = |at| read(at, 8).filter(|p| (0x10000..=0x7fff_ffff_ffff).contains(p));
    let vehicle = ptr(ped + 0x898)?;
    if read(vehicle + 0x30, 1)? != 2 {
        return None;
    }
    let vehicle_id = read(vehicle + 0x9c, 4)?;
    let descriptor = base + 0xabbf3b0 + ((vehicle_id >> 17) & 31) * 0x238;
    let slot = read(descriptor + 0x77, 1)?;
    if slot == 0xff {
        return None;
    }
    let seats = component(descriptor, vehicle_id, slot, 0xc4, &read)?;
    let seat = read(seats + 0x40, 1)?;
    if seat > 15 {
        return None;
    }

    // The occupant is a generation-tagged pool handle, not the ped's ECS id.
    // Resolve it as the title does in 0x4eb37f0 and compare object identity.
    let table = ptr(base + 0xabb6918)?;
    let pool = ptr(table)?;
    let stride = read(table + 8, 4)?;
    if stride == 0 || local < pool || !(local - pool).is_multiple_of(stride) {
        return None;
    }
    let index = (local - pool) / stride;
    if index >= 0x1ffff { return None; }
    let flags = read(ptr(table + 0x28)? + 4 * index, 4)?;
    if read(table + 0x30, 4)? & !flags != 0 || ptr(base + 0xab56e38)? != local {
        return None;
    }
    let expected = (flags & 0x7fe0000) | index;
    let occupant = |seat: usize| read(seats + 0x84 + seat * 4, 4);
    // Fixed-wing vehicle vtable observed on the Dodo in this image.
    const FIXED_WING_VTABLE: usize = 0x65121d0;
    // Observed on the BMX model (0x43779c54) with the player in seat zero.
    const BICYCLE_VTABLE: usize = 0x6510f50;
    let (scene, own_slot) = if occupant(seat)? != expected {
        let passenger = (0..16).find(|&other| other != seat && occupant(other) == Some(expected))?;
        (DriverSeat::Passenger, passenger)
    } else if seat == 0 {
        let kind = match ptr(vehicle)?.checked_sub(base) {
            Some(BICYCLE_VTABLE) => DriverSeat::Bicycle,
            Some(FIXED_WING_VTABLE) => DriverSeat::Aircraft,
            _ => DriverSeat::Vehicle,
        };
        (kind, seat)
    } else {
        (DriverSeat::Vehicle, seat)
    };
    (ptr(ped + 0x898)? == vehicle && read(vehicle + 0x9c, 4)? == vehicle_id
        && read(seats + 0x40, 1)? == seat && occupant(own_slot)? == expected).then_some(scene)
}

// The title's activity classifier at RVA 0x50e18b0 checks swimming before
// PARACHUTE. The latter calls 0x4e238f0 and the flag getter at 0x217750.
fn ped_activity(base: usize, id: usize, read: &impl Fn(usize, usize) -> Option<usize>) -> Option<DriverSeat> {
    let table = base + PED_COMPONENTS;
    let flag = |slot, field, mask| {
        match optional_component(table, id, slot, field + 1, read)? {
            Some(address) => Some(read(address + field, 1)? & mask != 0),
            None => Some(false),
        }
    };
    if flag(0x32, 0x234, 0x40)? {
        return Some(DriverSeat::Swimming);
    }
    let index = id & 0x1ffff;
    let player_flags = read(base + 0x7c331c8, 8).filter(|p| (0x10000..=0x7fff_ffff_ffff).contains(p))?;
    if read(player_flags + index, 1)? & 2 != 0 && flag(0x20, 0x41, 0x40)?
    {
        return Some(DriverSeat::Parachute);
    }
    Some(DriverSeat::OnFoot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn recognizes_active_local_parachute_and_swimming_flags() {
        let mut fields = HashMap::from([
            ((0xab56e38,8),0x100000), ((0x100030,1),3), ((0x10009c,4),0x60000),
            ((0xabbeecc,4),77), ((0xabbeed8,8),0x200000), ((0xabbeee8,8),0x210000),
            ((0x20008e,2),0), ((0x210470,8),0x300000), ((0x210478,8),0x900), ((0x300010,1),0), ((0x300012,1),0),
            ((0x7c331c8,8),0x310000), ((0x310000,1),2),
            ((0x200040,2),2), ((0x210200,8),0x400000), ((0x210208,8),0x100), ((0x400241,1),0x40),
            ((0x200064,2),1), ((0x210320,8),0x500000), ((0x210328,8),0x300), ((0x500534,1),0),
        ]);
        let scene = |f: &HashMap<_,_>| driver(0, |at,n| f.get(&(at,n)).copied());
        assert_eq!(scene(&fields),Some(DriverSeat::Parachute));
        fields.insert((0x500534,1),0x40);
        assert_eq!(scene(&fields),Some(DriverSeat::Swimming));
        fields.insert((0x500534,1),0);
        fields.insert((0x310000,1),0);
        assert_eq!(scene(&fields),Some(DriverSeat::OnFoot));
        fields.insert((0x310000,1),2);
        fields.insert((0x400241,1),0x80);
        assert_eq!(scene(&fields),Some(DriverSeat::OnFoot));
        fields.insert((0x200040,2),0xffff);
        assert_eq!(scene(&fields),Some(DriverSeat::OnFoot));
        fields.remove(&(0x200040,2));
        assert_eq!(scene(&fields),None);
        fields.insert((0x200040,2),0xffff);
        fields.remove(&(0x200064,2));
        assert_eq!(scene(&fields),None);
        fields.insert((0x200064,2),0xffff);
        assert_eq!(scene(&fields),Some(DriverSeat::OnFoot));
        fields.remove(&(0x310000,1));
        assert_eq!(scene(&fields),None);
        assert_eq!(DriverSeat::default(), DriverSeat::Unknown);
    }

    fn armed_ped_fields() -> HashMap<(usize, usize), usize> {
        HashMap::from([
            ((0xab56e38, 8), 0x100000), ((0x100030, 1), 3), ((0x10009c, 4), 0x60000),
            ((0xabbeecc, 4), 77), ((0xabbeed8, 8), 0x200000), ((0xabbeee8, 8), 0x210000),
            ((0x20008e, 2), 0), ((0x210470, 8), 0x300000), ((0x210478, 8), 0x900),
            ((0x300010, 1), 0), ((0x300012, 1), 0),
            ((0x200058, 2), 0), ((0x2102c0, 8), 0x400000), ((0x2102c8, 8), 0x6ef0),
            ((0x401f7c, 4), 0x18d5fa97),
        ])
    }

    #[test]
    fn reload_reads_the_current_group_and_rejects_unknown_or_seated_peds() {
        let mut fields = armed_ped_fields();
        let held = |fields: &HashMap<_, _>| firearm_on_foot(0, |at, n| fields.get(&(at, n)).copied());
        assert_eq!(held(&fields), Some(true));
        for group in [0xa00fc1e4, 0xd49321d4, 0x5c4c5883, 0] {
            fields.insert((0x401f7c, 4), group);
            assert_eq!(held(&fields), Some(false));
        }
        fields.insert((0x401f7c, 4), 0x33431399);
        fields.insert((0x300010, 1), 0x20);
        assert_eq!(held(&fields), Some(false));
        fields.insert((0x300010, 1), 0);
        assert_eq!(held(&fields), Some(true));
        fields.insert((0x200058, 2), 0xffff);
        assert_eq!(held(&fields), None);
    }

    #[test]
    fn on_foot_weapon_sampling_rejects_a_seat_change_during_the_equipment_read() {
        use std::cell::Cell;

        let fields = armed_ped_fields();
        for (seat_field, transition) in [
            ((0x300010, 1), Some(0x20)),
            ((0x300012, 1), Some(0x20)),
            ((0x300012, 1), None),
            ((0x20008e, 2), Some(0xffff)),
        ] {
            let equipment_read = Cell::new(false);
            let result = firearm_on_foot(0, |at, bytes| {
                let field = (at, bytes);
                if field == (0x401f7c, 4) {
                    equipment_read.set(true);
                }
                if field == seat_field && equipment_read.get() {
                    return transition;
                }
                fields.get(&field).copied()
            });
            assert!(equipment_read.get());
            assert_eq!(result, None, "seat evidence changed at {seat_field:#x?}");
        }
    }

    #[test]
    fn checks_the_seat_owner_and_ignores_the_last_vehicle_after_exit() {
        let local = 0x100000;
        let vehicle = 0x200000;
        let ped = 0x300000;
        let seats = 0x400000;
        let descriptor = 0xabbf3b0 + 2 * 0x238;
        let mut fields = HashMap::from([
            ((0xab56e38, 8), local),
            ((local + 0x30, 1), 3),
            ((local + 0x9c, 4), 0x460001),
            ((0xabbeecc, 4), 77),
            ((0xabbeed8, 8), 0x500000),
            ((0xabbeee8, 8), 0x510000),
            ((0x500000 + 2 * (77 + 0x47), 2), 0),
            ((0x510470, 8), ped),
            ((0x510478, 8), 0x900),
            ((ped + 0x10, 1), 0x20),
            ((ped + 0x12, 1), 0),
            ((ped + 0x898, 8), vehicle),
            ((vehicle + 0x30, 1), 2),
            ((vehicle, 8), 0x6100000),
            ((vehicle + 0x9c, 4), 0x40005),
            ((descriptor + 0x14, 4), 8),
            ((descriptor + 0x77, 1), 3),
            ((descriptor + 0x20, 8), 0x520000),
            ((descriptor + 0x30, 8), 0x530000),
            ((0x520000 + 2 * (5 * 8 + 3), 2), 0),
            ((0x530030, 8), seats),
            ((0x530038, 8), 0x100),
            ((seats + 0x40, 1), 0),
            ((seats + 0x84, 4), 0x20001),
            ((0xabb6918, 8), 0x600000),
            ((0x600028, 8), 0x610000),
            ((0x610004, 4), 0x20000),
            ((0x600030, 4), 0),
            ((0x600000, 8), local - 0x100),
            ((0x600008, 4), 0x100),
        ]);
        let driving = |fields: &HashMap<_, _>| driver(0, |a, n| fields.get(&(a, n)).copied());
        assert_eq!(driving(&fields), Some(DriverSeat::Vehicle));
        fields.insert((vehicle, 8), 0x6510f50);
        assert_eq!(driving(&fields), Some(DriverSeat::Bicycle));
        fields.insert((seats + 0x84, 4), 0x1ffff);
        fields.insert((seats + 0x88, 4), 0x20001);
        assert_eq!(driving(&fields), Some(DriverSeat::Passenger));
        fields.remove(&(seats + 0x88, 4));
        fields.insert((seats + 0x84, 4), 0x20001);
        fields.insert((vehicle, 8), 0x65121d0);
        assert_eq!(driving(&fields), Some(DriverSeat::Aircraft));
        fields.insert((seats + 0x40, 1), 1);
        fields.insert((seats + 0x88, 4), 0x20001);
        assert_eq!(driving(&fields), Some(DriverSeat::Vehicle));
        fields.insert((seats + 0x40, 1), 0);
        fields.insert((seats + 0x84, 4), 0x1ffff);
        assert_eq!(driving(&fields), Some(DriverSeat::Passenger));
        fields.remove(&(seats + 0x88, 4));
        fields.insert((seats + 0x84, 4), 0x20001);
        for (field, value) in [
            ((ped + 0x12, 1), 0x20),
            ((seats + 0x84, 4), 0x1ffff),
            ((0x610004, 4), 0x40000),
            ((0x600000, 8), local + 0x300),
        ] {
            let old = fields.insert(field, value).unwrap();
            assert_eq!(driving(&fields), None);
            fields.insert(field, old);
        }
        fields.insert((ped + 0x10,1), 0);
        fields.insert((0x500000 + 2 * (77 + 0x32),2), 0xffff);
        fields.insert((0x7c331c8,8), 0x310000);
        fields.insert((0x310001,1), 0);
        assert_eq!(driving(&fields),Some(DriverSeat::OnFoot));
        fields.insert((ped + 0x10,1), 0x20);
        fields.remove(&(vehicle + 0x30, 1));
        assert_eq!(driving(&fields), None);
    }
}
