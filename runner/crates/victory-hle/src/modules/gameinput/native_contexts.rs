//! Bounded input-context lookup for the mapped build supported by driver_seat.
//! The caller supplies its verified image base. This does not resolve HUD text.

const GYM: u32 = 0x27d8df74;
const REGISTRY: usize = 0xab7a0a0;
const STATE_COUNT: usize = 0xab78814;
const STATES: usize = 0xab78818;
const GENERATION: usize = 0xab7a315;
const ORDER_COUNT: usize = 0xab7a01c;
const ORDER: usize = 0xab7a020;
const CONTEXT_STRIDE: usize = 0x98;
const STATE_STRIDE: usize = 0x60;
const MAX_CONTEXTS: usize = 4096;
const MAX_GROUPS: usize = 256;
const MAX_PROBES: usize = 8;
const MAX_CHANNELS: usize = 64;
const MAX_DESCRIPTORS: usize = 256;
const LAST_USER_ADDRESS: usize = 0x7fff_ffff_ffff;

// The title's CPU owns these bytes in host memory. word copies only bounded
// scalar fields to our stack; there is no heap, GPU transfer, title call or
// write. The caller may hold the device lock: no retries, sleeps or full
// registry scan are allowed. A lookup probes at most eight sixteen-slot groups
// and the channel order takes at most sixteen word reads per pass.
//
// Offline constructor/consumer trace: 0x160bca0 normalizes context definitions;
// 0x41ca110 resolves their hashes. 0x225140 copies the stack tail to state+0,
// saving the previous descriptor at +0x10. 0x20b6170 -> 0x1d63c0 consumes those
// indices as action lists and child contexts. These layouts came from that
// static trace, corroborated by a 2026-12-04 read-only observation. Stack and
// applied descriptors must agree before the helper returns a positive result.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Registry {
    capacity: u32,
    count: u32,
    records: usize,
    groups: u32,
    lookup_count: u32,
    buckets: usize,
}
const _: () = assert!(std::mem::size_of::<Registry>() == 0x20);

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Queue {
    capacity: u32,
    count: u32,
    entries: usize,
}
const _: () = assert!(std::mem::size_of::<Queue>() == 0x10);

// The two padding bytes before flags are not initialized by the constructor
// and are not copied by the consumer. Compare fields, never padding bytes.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct Descriptor {
    index: u16,
    generation: u8,
    selector: u8,
    serial: u16,
    flags: u32,
    priority: u32,
}
const _: () = assert!(std::mem::size_of::<Descriptor>() == 0x10);
const _: () = assert!(std::mem::offset_of!(Descriptor, flags) == 8);

#[derive(Clone, Copy, PartialEq, Eq)]
struct Header {
    registry: Registry,
    states: usize,
    generation: usize,
    order_count: usize,
}

struct Memory<'a, F> { image: usize, read: &'a F }
impl<F: Fn(usize, usize) -> Option<usize>> Memory<'_, F> {
    fn word(&self, address: usize, bytes: usize) -> Option<usize> {
        readable(address, bytes).then_some(())?;
        (self.read)(address, bytes)
    }

    fn global(&self, rva: usize, bytes: usize) -> Option<usize> {
        self.word(self.image.checked_add(rva)?, bytes)
    }

    fn header(&self) -> Option<Header> {
        let sizes = self.global(REGISTRY, 8)?;
        let groups = self.global(REGISTRY + 0x10, 8)?;
        let header = Header {
            registry: Registry {
                capacity: sizes as u32, count: (sizes >> 32) as u32,
                records: self.global(REGISTRY + 8, 8)?,
                groups: groups as u32, lookup_count: (groups >> 32) as u32,
                buckets: self.global(REGISTRY + 0x18, 8)?,
            },
            states: self.global(STATE_COUNT, 4)?,
            generation: self.global(GENERATION, 1)?,
            order_count: self.global(ORDER_COUNT, 4)?,
        };
        let r = header.registry;
        (r.count != 0 && r.count <= r.capacity && r.capacity as usize <= MAX_CONTEXTS
            && r.lookup_count == r.count && r.groups.is_power_of_two()
            && r.groups as usize <= MAX_GROUPS && header.generation != 0
            && header.generation <= 255 && (1..=MAX_CHANNELS).contains(&header.states)
            && header.order_count <= MAX_CHANNELS
            && readable(r.records, r.count as usize * CONTEXT_STRIDE)
            && readable(r.buckets, r.groups as usize * 0x90)).then_some(header)
    }

    fn descriptor(&self, address: usize) -> Option<Descriptor> {
        let first = self.word(address, 8)?;
        let second = self.word(address.checked_add(8)?, 8)?;
        Some(Descriptor {
            index: first as u16, generation: (first >> 16) as u8,
            selector: (first >> 24) as u8, serial: (first >> 32) as u16,
            flags: second as u32, priority: (second >> 32) as u32,
        })
    }

    fn queue(&self, state: usize) -> Option<Queue> {
        let sizes = self.word(state + 0x20, 8)?;
        let queue = Queue {
            capacity: sizes as u32, count: (sizes >> 32) as u32,
            entries: self.word(state + 0x28, 8)?,
        };
        (queue.count <= queue.capacity && queue.capacity as usize <= MAX_DESCRIPTORS
            && (queue.count == 0 || readable(queue.entries, queue.count as usize * 0x10)))
            .then_some(queue)
    }
}

fn readable(address: usize, bytes: usize) -> bool {
    address >= 0x10000 && bytes != 0
        && address.checked_add(bytes - 1).is_some_and(|last| last <= LAST_USER_ADDRESS)
}

struct Lookup { bucket: usize, controls: [usize; 2], slot: usize, value: usize }
impl Lookup {
    fn index(&self) -> usize { (self.value >> 32) & 0xffff }
    fn entry(&self) -> usize { self.bucket + 0x10 + self.slot * 8 }
    fn stable(&self, mem: &Memory<'_, impl Fn(usize, usize) -> Option<usize>>) -> Option<bool> {
        Some(mem.word(self.bucket, 8)? == self.controls[0]
            && mem.word(self.bucket + 8, 8)? == self.controls[1]
            && mem.word(self.entry(), 8)? == self.value)
    }
}

fn lookup(mem: &Memory<'_, impl Fn(usize, usize) -> Option<usize>>, r: Registry) -> Option<Lookup> {
    let mask = r.groups as usize - 1;
    for probe in 0..MAX_PROBES.min(r.groups as usize) {
        let group = ((GYM as usize >> 7) + probe) & mask;
        let bucket = r.buckets + group * 0x90;
        let controls = [mem.word(bucket, 8)?, mem.word(bucket + 8, 8)?];
        let mut empty = false;
        for slot in 0..16 {
            let tag = ((controls[slot / 8] >> (8 * (slot % 8))) & 255) as u8;
            empty |= tag == 0x80;
            if tag != (GYM & 0x7f) as u8 { continue; }
            let value = mem.word(bucket + 0x10 + slot * 8, 8)?;
            if value as u32 == GYM {
                let found = Lookup { bucket, controls, slot, value };
                return (found.index() < r.count as usize).then_some(found);
            }
        }
        if empty { return None; }
    }
    None
}

/// Returns the selected gym context on its default input channel.
/// None means unavailable, unsupported or changing; callers must clear any
/// previous positive result. Use only with the verified driver_seat image.
/// This is a bounded CPU read for the input/timer thread, not a title call.
pub(super) fn gym_active(image: usize) -> Option<bool> {
    gym_with(image, &super::driver_seat::word)
}

fn gym_with(image: usize, read: &impl Fn(usize, usize) -> Option<usize>) -> Option<bool> {
    let mem = Memory { image, read };
    let header = mem.header()?;
    let found = lookup(&mem, header.registry)?;
    let record = header.registry.records + found.index() * CONTEXT_STRIDE;
    // These words start at the context's default channel and hash, then its
    // constructor index and flags. No action table or icon bytes are sampled.
    let identity = [mem.word(record + 0x80, 8)?, mem.word(record + 0x88, 8)?];
    let generation = identity[0] & 255;
    let selector = (identity[0] >> 8) & 255;
    if identity[0] >> 32 != GYM as usize || identity[1] & 0xffff != found.index()
        || generation != header.generation || selector >= header.states { return None; }

    let mut order = [0_usize; MAX_CHANNELS / 4];
    let words = header.order_count.div_ceil(4);
    let mut listed = false;
    for (i, word) in order[..words].iter_mut().enumerate() {
        *word = mem.global(ORDER + i * 8, 8)?;
        for pair in 0..4.min(header.order_count - i * 4) {
            let channel = (*word >> (pair * 16)) & 0xffff;
            if channel & 255 != header.generation || channel >> 8 >= header.states { return None; }
            if channel == (generation | (selector << 8)) {
                if listed { return None; }
                listed = true;
            }
        }
    }

    let result = if listed {
        let state = image.checked_add(STATES + selector * STATE_STRIDE)?;
        let queue = mem.queue(state)?;
        // +0x54 packs generation/selector; +0x56 is the next serial, not the
        // current entry's serial. Push/pop can leave older serials on top.
        let token = mem.word(state + 0x54, 4)?;
        if token & 0xffff != (generation | (selector << 8)) { return None; }
        let applied = mem.descriptor(state)?;
        let (top_address, top) = if queue.count == 0 {
            (None, None)
        } else {
            let address = queue.entries + (queue.count as usize - 1) * 0x10;
            (Some(address), Some(mem.descriptor(address)?))
        };
        let active = match top {
            None if applied.index == 0xffff => false,
            Some(top) if top == applied && top.generation as usize == generation
                && top.selector as usize == selector && (top.index as u32) < header.registry.count => {
                    top.index as usize == found.index()
                }
            _ => return None,
        };
        if mem.queue(state)? != queue || mem.word(state + 0x54, 4)? != token
            || mem.descriptor(state)? != applied { return None; }
        if let (Some(address), Some(top)) = (top_address, top) {
            if mem.descriptor(address)? != top { return None; }
        }
        active
    } else { false };

    for (i, word) in order[..words].iter().enumerate() {
        if mem.global(ORDER + i * 8, 8)? != *word { return None; }
    }
    if mem.word(record + 0x80, 8)? != identity[0] || mem.word(record + 0x88, 8)? != identity[1]
        || !found.stable(&mem)? || mem.header()? != header { return None; }
    Some(result)
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::collections::BTreeMap;

    const IMAGE: usize = 0x1000_0000;
    const RECORDS: usize = 0x2000_0000;
    const BUCKET: usize = 0x2100_0000;
    const ENTRIES: usize = 0x2200_0000;
    const INDEX: usize = 7;
    const SELECTOR: usize = 3;
    const KIND: usize = 9;
    const STATE: usize = IMAGE + STATES + SELECTOR * STATE_STRIDE;
    type Fields = BTreeMap<(usize, usize), usize>;

    fn fixture() -> Fields {
        let first = INDEX | (KIND << 16) | (SELECTOR << 24) | (41 << 32);
        BTreeMap::from([
            ((IMAGE + REGISTRY, 8), 24 | (16 << 32)),
            ((IMAGE + REGISTRY + 8, 8), RECORDS),
            ((IMAGE + REGISTRY + 0x10, 8), 1 | (16 << 32)),
            ((IMAGE + REGISTRY + 0x18, 8), BUCKET),
            ((IMAGE + STATE_COUNT, 4), 5), ((IMAGE + GENERATION, 1), KIND),
            ((IMAGE + ORDER_COUNT, 4), 1), ((IMAGE + ORDER, 8), KIND | (SELECTOR << 8)),
            ((BUCKET, 8), 0x8080_8080_8080_8000 | (GYM as usize & 0x7f)),
            ((BUCKET + 8, 8), 0x8080_8080_8080_8080),
            ((BUCKET + 0x10, 8), GYM as usize | (INDEX << 32)),
            ((RECORDS + INDEX * CONTEXT_STRIDE + 0x80, 8), KIND | (SELECTOR << 8) | ((GYM as usize) << 32)),
            ((RECORDS + INDEX * CONTEXT_STRIDE + 0x88, 8), INDEX),
            ((STATE, 8), first), ((STATE + 8, 8), 1 << 32),
            ((STATE + 0x20, 8), 1 | (1 << 32)), ((STATE + 0x28, 8), ENTRIES),
            ((STATE + 0x54, 4), KIND | (SELECTOR << 8) | (42 << 16)),
            ((ENTRIES, 8), first), ((ENTRIES + 8, 8), 1 << 32),
        ])
    }

    fn check(fields: &Fields) -> Option<bool> {
        gym_with(IMAGE, &|at, bytes| fields.get(&(at, bytes)).copied())
    }

    #[test]
    fn recognizes_a_synthetic_applied_gym_context_without_a_fixed_index_or_selector() {
        assert_eq!(check(&fixture()), Some(true));
    }

    #[test]
    fn registration_does_not_make_another_applied_context_gym() {
        let mut fields = fixture();
        for at in [STATE, ENTRIES] {
            let value = fields[&(at, 8)] & !0xffff;
            fields.insert((at, 8), value | 4);
        }
        assert_eq!(check(&fields), Some(false));
        fields.insert((IMAGE + ORDER, 8), KIND | (2 << 8));
        assert_eq!(check(&fields), Some(false));
    }

    #[test]
    fn rejects_a_queued_context_that_has_not_been_applied() {
        let mut fields = fixture();
        fields.insert((STATE, 8), 0xffff);
        assert_eq!(check(&fields), None);
        fields.insert((STATE + 0x20, 8), 1);
        assert_eq!(check(&fields), Some(false));
    }

    #[test]
    fn checks_constructor_identity_generation_and_bounds() {
        for (key, value) in [
            ((RECORDS + INDEX * CONTEXT_STRIDE + 0x88, 8), INDEX + 1),
            ((IMAGE + GENERATION, 1), KIND + 1),
            ((STATE + 0x54, 4), 0),
            ((IMAGE + STATE_COUNT, 4), MAX_CHANNELS + 1),
            ((IMAGE + ORDER_COUNT, 4), MAX_CHANNELS + 1),
            ((STATE + 0x20, 8), 1 | (2 << 32)),
            ((STATE + 0x20, 8), (MAX_DESCRIPTORS + 1) | (1 << 32)),
            ((IMAGE + REGISTRY + 8, 8), usize::MAX),
        ] {
            let mut fields = fixture();
            fields.insert(key, value);
            assert_eq!(check(&fields), None, "field {key:?}");
        }
        let mut fields = fixture();
        fields.remove(&(ENTRIES + 8, 8));
        assert_eq!(check(&fields), None);
    }

    #[test]
    fn ignores_uninitialized_padding_and_does_not_require_the_next_serial() {
        let mut fields = fixture();
        fields.insert((STATE, 8), fields[&(STATE, 8)] | (0x1234 << 48));
        fields.insert((ENTRIES, 8), fields[&(ENTRIES, 8)] | (0x5678 << 48));
        fields.insert((STATE + 0x54, 4), KIND | (SELECTOR << 8) | (90 << 16));
        assert_eq!(check(&fields), Some(true));
    }

    #[test]
    fn rejects_changed_pointers_counts_generation_and_serials() {
        for key in [
            (IMAGE + REGISTRY, 8), (IMAGE + REGISTRY + 8, 8),
            (IMAGE + GENERATION, 1), (IMAGE + ORDER_COUNT, 4),
            (STATE + 0x20, 8), (STATE + 0x28, 8), (STATE + 0x54, 4),
            (BUCKET + 0x10, 8), (ENTRIES, 8),
        ] {
            let fields = fixture();
            let hits = Cell::new(0);
            assert_eq!(gym_with(IMAGE, &|at, bytes| {
                let mut value = fields.get(&(at, bytes)).copied()?;
                if (at, bytes) == key {
                    hits.set(hits.get() + 1);
                    if hits.get() > 1 { value ^= 1; }
                }
                Some(value)
            }), None, "changed field {key:?}");
        }
    }

    #[test]
    fn bounds_collision_probes_and_does_not_accept_a_tag_alone() {
        let mut fields = fixture();
        fields.insert((BUCKET + 0x10, 8), (GYM as usize ^ 0x100) | (INDEX << 32));
        assert_eq!(check(&fields), None);
        fields.insert((IMAGE + REGISTRY + 0x10, 8), MAX_GROUPS | (16 << 32));
        for group in 0..MAX_GROUPS {
            fields.insert((BUCKET + group * 0x90, 8), 0);
            fields.insert((BUCKET + group * 0x90 + 8, 8), 0);
        }
        let calls = Cell::new(0);
        assert_eq!(gym_with(IMAGE, &|at, bytes| {
            calls.set(calls.get() + 1);
            fields.get(&(at, bytes)).copied()
        }), None);
        assert!(calls.get() < 32);
    }
}
