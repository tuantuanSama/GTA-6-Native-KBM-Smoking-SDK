//! Bounded input-context lookup for the mapped build supported by driver_seat.
//! The caller supplies its verified image base. This does not resolve HUD text.

// Diagnostic labels compile only into a test harness. Normal builds evaluate
// the same predicates in the same order, without tracing, allocation or logging.
macro_rules! context_valid {
    ($condition:expr, $reason:literal) => {{
        let valid = $condition;
        #[cfg(test)]
        if !valid { diagnostic::reject($reason); }
        valid
    }};
}
macro_rules! context_some {
    ($value:expr, $reason:literal) => {{
        let value = $value;
        #[cfg(test)]
        if value.is_none() { diagnostic::reject($reason); }
        value
    }};
}
macro_rules! context_phase {
    ($phase:literal) => { #[cfg(test)] diagnostic::phase($phase); };
}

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
        let in_range = readable(address, bytes);
        #[cfg(test)]
        if !in_range { diagnostic::read(address, bytes, None, false); }
        context_valid!(in_range, "read.address_range").then_some(())?;
        let value = (self.read)(address, bytes);
        #[cfg(test)]
        diagnostic::read(address, bytes, value, true);
        context_some!(value, "read.unavailable")
    }

    fn global(&self, rva: usize, bytes: usize) -> Option<usize> {
        self.word(context_some!(self.image.checked_add(rva), "address.global_overflow")?, bytes)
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
        (context_valid!(r.count != 0, "header.empty_registry")
            && context_valid!(r.count <= r.capacity, "header.count_capacity")
            && context_valid!(r.capacity as usize <= MAX_CONTEXTS, "header.context_limit")
            && context_valid!(r.lookup_count == r.count, "header.lookup_count")
            && context_valid!(r.groups.is_power_of_two(), "header.group_power_of_two")
            && context_valid!(r.groups as usize <= MAX_GROUPS, "header.group_limit")
            && context_valid!(header.generation != 0, "header.zero_generation")
            && context_valid!(header.generation <= 255, "header.generation_width")
            && context_valid!((1..=MAX_CHANNELS).contains(&header.states), "header.state_limit")
            && context_valid!(header.order_count <= MAX_CHANNELS, "header.order_limit")
            && context_valid!(readable(r.records, r.count as usize * CONTEXT_STRIDE), "header.records_range")
            && context_valid!(readable(r.buckets, r.groups as usize * 0x90), "header.buckets_range"))
            .then_some(header)
    }

    fn descriptor(&self, address: usize) -> Option<Descriptor> {
        let first = self.word(address, 8)?;
        let second = self.word(context_some!(address.checked_add(8), "address.descriptor_overflow")?, 8)?;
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
        (context_valid!(queue.count <= queue.capacity, "queue.count_capacity")
            && context_valid!(queue.capacity as usize <= MAX_DESCRIPTORS, "queue.descriptor_limit")
            && (queue.count == 0 || context_valid!(readable(queue.entries, queue.count as usize * 0x10), "queue.entries_range")))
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
        Some(context_valid!(mem.word(self.bucket, 8)? == self.controls[0], "stable.lookup_controls_low")
            && context_valid!(mem.word(self.bucket + 8, 8)? == self.controls[1], "stable.lookup_controls_high")
            && context_valid!(mem.word(self.entry(), 8)? == self.value, "stable.lookup_entry"))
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
                return context_valid!(found.index() < r.count as usize, "lookup.index_range").then_some(found);
            }
        }
        if empty {
            context_valid!(false, "lookup.empty_group");
            return None;
        }
    }
    context_valid!(false, "lookup.probe_budget");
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
    context_phase!("header.initial");
    let header = mem.header()?;
    context_phase!("lookup.initial");
    let found = lookup(&mem, header.registry)?;
    context_phase!("identity.initial");
    let record = header.registry.records + found.index() * CONTEXT_STRIDE;
    // These words start at the context's default channel and hash, then its
    // constructor index and flags. No action table or icon bytes are sampled.
    let identity = [mem.word(record + 0x80, 8)?, mem.word(record + 0x88, 8)?];
    let generation = identity[0] & 255;
    let selector = (identity[0] >> 8) & 255;
    if !context_valid!(identity[0] >> 32 == GYM as usize, "identity.hash")
        || !context_valid!(identity[1] & 0xffff == found.index(), "identity.index")
        || !context_valid!(generation == header.generation, "identity.generation")
        || !context_valid!(selector < header.states, "identity.selector") { return None; }

    context_phase!("order.initial");
    let mut order = [0_usize; MAX_CHANNELS / 4];
    let words = header.order_count.div_ceil(4);
    let mut listed = false;
    for (i, word) in order[..words].iter_mut().enumerate() {
        *word = mem.global(ORDER + i * 8, 8)?;
        for pair in 0..4.min(header.order_count - i * 4) {
            let channel = (*word >> (pair * 16)) & 0xffff;
            if !context_valid!(channel & 255 == header.generation, "order.generation")
                || !context_valid!(channel >> 8 < header.states, "order.selector") { return None; }
            if channel == (generation | (selector << 8)) {
                if !context_valid!(!listed, "order.duplicate_default") { return None; }
                listed = true;
            }
        }
    }

    let result = if listed {
        let state = context_some!(image.checked_add(STATES + selector * STATE_STRIDE), "address.state_overflow")?;
        context_phase!("queue.initial");
        let queue = mem.queue(state)?;
        // +0x54 packs generation/selector; +0x56 is the next serial, not the
        // current entry's serial. Push/pop can leave older serials on top.
        context_phase!("token.initial");
        let token = mem.word(state + 0x54, 4)?;
        if !context_valid!(token & 0xffff == (generation | (selector << 8)), "state.channel_token") { return None; }
        context_phase!("applied.initial");
        let applied = mem.descriptor(state)?;
        let (top_address, top) = if queue.count == 0 {
            (None, None)
        } else {
            let address = queue.entries + (queue.count as usize - 1) * 0x10;
            context_phase!("tail.initial");
            (Some(address), Some(mem.descriptor(address)?))
        };
        context_phase!("descriptor.compare");
        let active = match top {
            None if context_valid!(applied.index == 0xffff, "descriptor.empty_applied") => false,
            Some(top) if context_valid!(top == applied, "descriptor.applied_tail")
                && context_valid!(top.generation as usize == generation, "descriptor.generation")
                && context_valid!(top.selector as usize == selector, "descriptor.selector")
                && context_valid!((top.index as u32) < header.registry.count, "descriptor.index_range") => {
                    top.index as usize == found.index()
                }
            _ => return None,
        };
        context_phase!("state.revalidate");
        if !context_valid!(mem.queue(state)? == queue, "stable.queue")
            || !context_valid!(mem.word(state + 0x54, 4)? == token, "stable.channel_token")
            || !context_valid!(mem.descriptor(state)? == applied, "stable.applied") { return None; }
        if let (Some(address), Some(top)) = (top_address, top) {
            context_phase!("tail.revalidate");
            if !context_valid!(mem.descriptor(address)? == top, "stable.tail") { return None; }
        }
        active
    } else { false };

    context_phase!("order.revalidate");
    for (i, word) in order[..words].iter().enumerate() {
        if !context_valid!(mem.global(ORDER + i * 8, 8)? == *word, "stable.order") { return None; }
    }
    context_phase!("identity.revalidate");
    if !context_valid!(mem.word(record + 0x80, 8)? == identity[0], "stable.identity_channel_hash")
        || !context_valid!(mem.word(record + 0x88, 8)? == identity[1], "stable.identity_index_flags") { return None; }
    context_phase!("lookup.revalidate");
    if !found.stable(&mem)? { return None; }
    context_phase!("header.revalidate");
    if !context_valid!(mem.header()? == header, "stable.header") { return None; }
    Some(result)
}


// Only standalone test/diagnostic harnesses can observe these labels. Each
// sample calls gym_with once and retains at most 256 scalar attempts (2 KiB
// of values); it never retries a failed read or asks for additional fields.
#[cfg(test)]
pub(super) mod diagnostic {
    use std::cell::RefCell;

    pub const MAX_READS: usize = 256;

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Read {
        pub phase: &'static str,
        pub address: usize,
        pub bytes: usize,
        pub value: Option<usize>,
        pub attempted: bool,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Rejection {
        pub phase: &'static str,
        pub reason: &'static str,
        pub after_read: usize,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Report {
        pub result: Option<bool>,
        pub rejection: Option<Rejection>,
        pub reads: Vec<Read>,
        pub attempts: usize,
        pub complete: bool,
        phase: &'static str,
    }

    thread_local! {
        static CURRENT: RefCell<Option<Report>> = const { RefCell::new(None) };
    }

    pub(super) fn phase(phase: &'static str) {
        CURRENT.with_borrow_mut(|current| {
            if let Some(report) = current { report.phase = phase; }
        });
    }

    pub(super) fn reject(reason: &'static str) {
        CURRENT.with_borrow_mut(|current| {
            if let Some(report) = current {
                if report.rejection.is_none() {
                    report.rejection = Some(Rejection {
                        phase: report.phase, reason, after_read: report.attempts,
                    });
                }
            }
        });
    }

    pub(super) fn read(address: usize, bytes: usize, value: Option<usize>, attempted: bool) {
        CURRENT.with_borrow_mut(|current| {
            if let Some(report) = current {
                report.attempts += 1;
                if report.reads.len() < MAX_READS {
                    report.reads.push(Read { phase: report.phase, address, bytes, value, attempted });
                } else { report.complete = false; }
            }
        });
    }

    pub fn explain(image: usize, read: &impl Fn(usize, usize) -> Option<usize>) -> Report {
        struct Clear;
        impl Drop for Clear {
            fn drop(&mut self) { CURRENT.with_borrow_mut(|current| *current = None); }
        }
        CURRENT.with_borrow_mut(|current| {
            assert!(current.is_none(), "nested context diagnostic");
            *current = Some(Report {
                result: None, rejection: None, reads: Vec::new(), attempts: 0,
                complete: true, phase: "start",
            });
        });
        let _clear = Clear;
        let result = super::gym_with(image, read);
        let mut report = CURRENT.with_borrow_mut(|current| current.take().unwrap());
        report.result = result;
        report.complete &= result.is_some() || report.rejection.is_some();
        report
    }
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

    #[test]
    fn matching_indices_do_not_hide_a_different_applied_descriptor() {
        for (offset, bit) in [(0, 16), (0, 24), (0, 32), (8, 0), (8, 32)] {
            let mut fields = fixture();
            let key = (STATE + offset, 8);
            fields.insert(key, fields[&key] ^ (1 << bit));
            assert_eq!(check(&fields), None, "applied field {offset} bit {bit}");
        }
        for bit in [16, 24] {
            let mut fields = fixture();
            for at in [STATE, ENTRIES] {
                fields.insert((at, 8), fields[&(at, 8)] ^ (1 << bit));
            }
            assert_eq!(check(&fields), None, "invalid matching channel bit {bit}");
        }
    }

    #[test]
    fn an_unlisted_channel_does_not_confirm_a_leftover_applied_context() {
        for count in [0, 1] {
            let mut fields = fixture();
            fields.insert((IMAGE + ORDER_COUNT, 4), count);
            fields.insert((IMAGE + ORDER, 8), KIND | (2 << 8));
            assert_eq!(gym_with(IMAGE, &|at, bytes| {
                assert!(!(STATE..STATE + STATE_STRIDE).contains(&at));
                assert!(!(ENTRIES..ENTRIES + 0x10).contains(&at));
                fields.get(&(at, bytes)).copied()
            }), Some(false));
        }
    }

    #[test]
    fn validates_order_entries_across_word_boundaries() {
        let mut fields = fixture();
        let mut order = 0;
        for selector in 0..4 {
            order |= (KIND | (selector << 8)) << (selector * 16);
        }
        fields.insert((IMAGE + ORDER_COUNT, 4), 5);
        fields.insert((IMAGE + ORDER, 8), order);
        fields.insert((IMAGE + ORDER + 8, 8), KIND | (4 << 8));
        assert_eq!(check(&fields), Some(true));
        for invalid in [KIND | (SELECTOR << 8), (KIND + 1) | (4 << 8), KIND | (5 << 8)] {
            fields.insert((IMAGE + ORDER + 8, 8), invalid);
            assert_eq!(check(&fields), None, "invalid order token {invalid}");
        }
    }

    #[test]
    fn a_buried_gym_descriptor_is_not_active_and_the_queue_is_not_scanned() {
        let mut fields = fixture();
        let tail = ENTRIES + (MAX_DESCRIPTORS - 1) * 0x10;
        let other = (fields[&(ENTRIES, 8)] & !0xffff) | 4;
        fields.insert((STATE + 0x20, 8), MAX_DESCRIPTORS | (MAX_DESCRIPTORS << 32));
        fields.insert((STATE, 8), other);
        fields.insert((tail, 8), other);
        fields.insert((tail + 8, 8), fields[&(ENTRIES + 8, 8)]);
        let reads = Cell::new(0);
        let tail_reads = Cell::new(0);
        assert_eq!(gym_with(IMAGE, &|at, bytes| {
            reads.set(reads.get() + 1);
            assert!(!(ENTRIES..tail).contains(&at), "read below queue tail");
            if (tail..tail + 0x10).contains(&at) { tail_reads.set(tail_reads.get() + 1); }
            fields.get(&(at, bytes)).copied()
        }), Some(false));
        assert_eq!(tail_reads.get(), 4);
        assert!(reads.get() < 64);
    }

    #[test]
    fn changed_or_unreadable_revalidation_fields_never_confirm_gym() {
        for key in [
            (IMAGE + REGISTRY + 0x10, 8), (IMAGE + REGISTRY + 0x18, 8),
            (IMAGE + STATE_COUNT, 4), (IMAGE + ORDER, 8),
            (RECORDS + INDEX * CONTEXT_STRIDE + 0x80, 8),
            (RECORDS + INDEX * CONTEXT_STRIDE + 0x88, 8),
            (BUCKET, 8), (BUCKET + 8, 8), (STATE, 8), (STATE + 8, 8),
            (ENTRIES + 8, 8),
        ] {
            for unreadable in [false, true] {
                let fields = fixture();
                let hits = Cell::new(0);
                assert_eq!(gym_with(IMAGE, &|at, bytes| {
                    let value = fields.get(&(at, bytes)).copied()?;
                    if (at, bytes) == key {
                        hits.set(hits.get() + 1);
                        if hits.get() > 1 {
                            return if unreadable { None } else { Some(value ^ 1) };
                        }
                    }
                    Some(value)
                }), None, "revalidation field {key:?}, unreadable={unreadable}");
                assert_eq!(hits.get(), 2);
            }
        }
    }

    #[test]
    fn an_unavailable_sample_does_not_reuse_a_previous_positive() {
        let mut fields = fixture();
        let mut samples = vec![check(&fields)];
        fields.remove(&(STATE + 8, 8));
        samples.push(check(&fields));
        fields = fixture();
        for at in [STATE, ENTRIES] {
            fields.insert((at, 8), (fields[&(at, 8)] & !0xffff) | 4);
        }
        samples.push(check(&fields));
        samples.push(check(&fixture()));
        samples.push(gym_with(IMAGE, &|_, _| None));
        assert_eq!(samples, [Some(true), None, Some(false), Some(true), None]);
        // native_audit publishes each sample with unwrap_or(false).
        let published: Vec<_> = samples.into_iter().map(|value| value.unwrap_or(false)).collect();
        assert_eq!(published, [true, false, false, true, false]);
    }
    #[test]
    fn diagnostics_name_header_identity_order_queue_and_descriptor_rejections() {
        let identity = RECORDS + INDEX * CONTEXT_STRIDE;
        for (key, value, reason) in [
            ((IMAGE + REGISTRY, 8), 24, "header.empty_registry"),
            ((IMAGE + REGISTRY, 8), 1 | (16 << 32), "header.count_capacity"),
            ((IMAGE + REGISTRY, 8), MAX_CONTEXTS + 1 | (16 << 32), "header.context_limit"),
            ((IMAGE + REGISTRY + 0x10, 8), 1 | (15 << 32), "header.lookup_count"),
            ((IMAGE + REGISTRY + 0x10, 8), 3 | (16 << 32), "header.group_power_of_two"),
            ((IMAGE + REGISTRY + 0x10, 8), MAX_GROUPS * 2 | (16 << 32), "header.group_limit"),
            ((IMAGE + GENERATION, 1), 0, "header.zero_generation"),
            ((IMAGE + GENERATION, 1), 256, "header.generation_width"),
            ((IMAGE + STATE_COUNT, 4), 0, "header.state_limit"),
            ((IMAGE + ORDER_COUNT, 4), MAX_CHANNELS + 1, "header.order_limit"),
            ((IMAGE + REGISTRY + 8, 8), 0, "header.records_range"),
            ((IMAGE + REGISTRY + 0x18, 8), usize::MAX, "header.buckets_range"),
            ((BUCKET + 0x10, 8), GYM as usize | (16 << 32), "lookup.index_range"),
            ((identity + 0x80, 8), 0, "identity.hash"),
            ((identity + 0x88, 8), INDEX + 1, "identity.index"),
            ((IMAGE + GENERATION, 1), KIND + 1, "identity.generation"),
            ((IMAGE + STATE_COUNT, 4), SELECTOR, "identity.selector"),
            ((IMAGE + ORDER, 8), KIND + 1, "order.generation"),
            ((IMAGE + ORDER, 8), KIND | (5 << 8), "order.selector"),
            ((IMAGE + ORDER_COUNT, 4), 2, "order.generation"),
            ((STATE + 0x20, 8), 1 | (2 << 32), "queue.count_capacity"),
            ((STATE + 0x20, 8), MAX_DESCRIPTORS + 1 | (1 << 32), "queue.descriptor_limit"),
            ((STATE + 0x28, 8), 0, "queue.entries_range"),
            ((STATE + 0x54, 4), 0, "state.channel_token"),
            ((STATE, 8), 0xffff, "descriptor.applied_tail"),
            ((STATE + 0x20, 8), 1, "descriptor.empty_applied"),
        ] {
            let mut fields = fixture();
            fields.insert(key, value);
            let report = diagnostic::explain(IMAGE, &|at, bytes| fields.get(&(at, bytes)).copied());
            assert_eq!(report.result, None, "{reason}");
            assert_eq!(report.rejection.unwrap().reason, reason);
            assert!(report.complete);
        }
        let report = diagnostic::explain(usize::MAX, &|_, _| panic!("overflow read"));
        assert_eq!(report.rejection.unwrap().reason, "address.global_overflow");
        assert!(report.reads.is_empty());
        let report = diagnostic::explain(LAST_USER_ADDRESS, &|_, _| panic!("out of range read"));
        assert_eq!(report.rejection.unwrap().reason, "read.address_range");
        assert_eq!(report.reads.len(), 1);
        assert!(!report.reads[0].attempted);
    }

    #[test]
    fn diagnostics_replay_each_actual_read_and_identify_every_injected_read_failure() {
        let fields = fixture();
        let report = diagnostic::explain(IMAGE, &|at, bytes| fields.get(&(at, bytes)).copied());
        assert_eq!(report.result, Some(true));
        assert!(report.complete && report.rejection.is_none());
        let cursor = Cell::new(0);
        let replay = diagnostic::explain(IMAGE, &|at, bytes| {
            let row = &report.reads[cursor.get()];
            assert_eq!((at, bytes), (row.address, row.bytes));
            cursor.set(cursor.get() + 1);
            row.value
        });
        assert_eq!(replay, report);
        for fail in 0..report.reads.len() {
            let cursor = Cell::new(0);
            let failed = diagnostic::explain(IMAGE, &|at, bytes| {
                let i = cursor.get();
                cursor.set(i + 1);
                assert_eq!((at, bytes), (report.reads[i].address, report.reads[i].bytes));
                if i == fail { None } else { report.reads[i].value }
            });
            assert_eq!(failed.result, None);
            assert_eq!(cursor.get(), fail + 1);
            let refusal = failed.rejection.unwrap();
            assert_eq!(refusal.reason, "read.unavailable");
            assert_eq!(refusal.phase, report.reads[fail].phase);
            assert_eq!(refusal.after_read, fail + 1);
        }
    }

    #[test]
    fn diagnostics_distinguish_mutation_from_invalid_initial_fields() {
        for (key, reason) in [
            ((STATE + 0x20, 8), "stable.queue"),
            ((STATE + 0x54, 4), "stable.channel_token"),
            ((STATE, 8), "stable.applied"),
            ((ENTRIES, 8), "stable.tail"),
            ((IMAGE + ORDER, 8), "stable.order"),
            ((RECORDS + INDEX * CONTEXT_STRIDE + 0x80, 8), "stable.identity_channel_hash"),
            ((RECORDS + INDEX * CONTEXT_STRIDE + 0x88, 8), "stable.identity_index_flags"),
            ((BUCKET, 8), "stable.lookup_controls_low"),
            ((BUCKET + 8, 8), "stable.lookup_controls_high"),
            ((BUCKET + 0x10, 8), "stable.lookup_entry"),
            ((IMAGE + REGISTRY + 8, 8), "stable.header"),
        ] {
            let fields = fixture();
            let hits = Cell::new(0);
            let report = diagnostic::explain(IMAGE, &|at, bytes| {
                let value = fields.get(&(at, bytes)).copied()?;
                if (at, bytes) != key { return Some(value); }
                hits.set(hits.get() + 1);
                let bit = if key == (STATE + 0x20, 8) { 2 } else { 1 };
                Some(if hits.get() > 1 { value ^ bit } else { value })
            });
            assert_eq!(report.result, None);
            assert_eq!(report.rejection.unwrap().reason, reason);
            assert_eq!(hits.get(), 2);
        }
    }

    #[test]
    fn diagnostics_bound_worst_case_collisions_order_and_queue_to_211_reads() {
        let mut fields = fixture();
        fields.insert((IMAGE + STATE_COUNT, 4), MAX_CHANNELS);
        fields.insert((IMAGE + ORDER_COUNT, 4), MAX_CHANNELS);
        for i in 0..MAX_CHANNELS / 4 {
            let mut word = 0;
            for pair in 0..4 { word |= (KIND | ((i * 4 + pair) << 8)) << (pair * 16); }
            fields.insert((IMAGE + ORDER + i * 8, 8), word);
        }
        fields.insert((IMAGE + REGISTRY + 0x10, 8), MAX_GROUPS | (16 << 32));
        let mask = MAX_GROUPS - 1;
        let tag_word = (GYM as usize & 0x7f) * 0x0101_0101_0101_0101;
        for probe in 0..MAX_PROBES {
            let bucket = BUCKET + (((GYM as usize >> 7) + probe) & mask) * 0x90;
            fields.insert((bucket, 8), tag_word);
            fields.insert((bucket + 8, 8), tag_word);
            for slot in 0..16 {
                let hash = if probe == MAX_PROBES - 1 && slot == 15 { GYM } else { GYM ^ 0x100 };
                fields.insert((bucket + 0x10 + slot * 8, 8), hash as usize | (INDEX << 32));
            }
        }
        let tail = ENTRIES + (MAX_DESCRIPTORS - 1) * 0x10;
        fields.insert((STATE + 0x20, 8), MAX_DESCRIPTORS | (MAX_DESCRIPTORS << 32));
        fields.insert((tail, 8), fields[&(ENTRIES, 8)]);
        fields.insert((tail + 8, 8), fields[&(ENTRIES + 8, 8)]);
        let report = diagnostic::explain(IMAGE, &|at, bytes| fields.get(&(at, bytes)).copied());
        assert_eq!(report.result, Some(true));
        assert!(report.complete);
        assert_eq!(report.attempts, 211);
        assert_eq!(report.reads.len(), report.attempts);
        assert!(report.reads.iter().map(|read| read.bytes).sum::<usize>() <= 211 * 8);
        assert!(report.reads.iter().all(|read| !(ENTRIES..tail).contains(&read.address)));
    }

    #[test]
    fn diagnostics_leave_no_previous_rejection_on_a_new_sample_or_after_unwinding() {
        let failed = diagnostic::explain(IMAGE, &|_, _| None);
        assert_eq!(failed.rejection.unwrap().reason, "read.unavailable");
        let fields = fixture();
        let passed = diagnostic::explain(IMAGE, &|at, bytes| fields.get(&(at, bytes)).copied());
        assert_eq!(passed.result, Some(true));
        assert!(passed.rejection.is_none());
        assert!(std::panic::catch_unwind(|| diagnostic::explain(IMAGE, &|_, _| panic!("synthetic reader"))).is_err());
        assert_eq!(diagnostic::explain(IMAGE, &|at, bytes| fields.get(&(at, bytes)).copied()), passed);
    }

    #[test]
    fn diagnostics_cover_probe_exhaustion_duplicate_order_and_matching_invalid_descriptors() {
        let mut fields = fixture();
        fields.insert((BUCKET + 0x10, 8), (GYM as usize ^ 0x100) | (INDEX << 32));
        let explain = |fields: &Fields| diagnostic::explain(IMAGE, &|at, bytes| fields.get(&(at, bytes)).copied());
        assert_eq!(explain(&fields).rejection.unwrap().reason, "lookup.empty_group");
        fields.insert((BUCKET, 8), 0);
        fields.insert((BUCKET + 8, 8), 0);
        assert_eq!(explain(&fields).rejection.unwrap().reason, "lookup.probe_budget");
        fields = fixture();
        let channel = KIND | (SELECTOR << 8);
        fields.insert((IMAGE + ORDER_COUNT, 4), 2);
        fields.insert((IMAGE + ORDER, 8), channel | (channel << 16));
        assert_eq!(explain(&fields).rejection.unwrap().reason, "order.duplicate_default");
        for (mask, replacement, reason) in [
            (255 << 16, (KIND + 1) << 16, "descriptor.generation"),
            (255 << 24, (SELECTOR + 1) << 24, "descriptor.selector"),
            (0xffff, 16, "descriptor.index_range"),
        ] {
            fields = fixture();
            for at in [STATE, ENTRIES] {
                fields.insert((at, 8), (fields[&(at, 8)] & !mask) | replacement);
            }
            assert_eq!(explain(&fields).rejection.unwrap().reason, reason);
        }
        fields = fixture();
        fields.insert((IMAGE + ORDER_COUNT, 4), 0);
        let report = explain(&fields);
        assert_eq!(report.result, Some(false));
        assert!(report.complete && report.rejection.is_none());
        let state_reads = report.reads.iter().filter(|read| (STATE..STATE + STATE_STRIDE).contains(&read.address)).count();
        assert_eq!(state_reads, 0);
    }

}
