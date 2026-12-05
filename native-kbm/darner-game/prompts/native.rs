//! Resolve native action names and archive glyph numbers without adding a gamepad binding.

use std::collections::{BTreeMap, HashSet};
use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use darner_loader::{LoadedImage, SlotError, callhook::{self, Regs}};

const BUILD: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";
// The title installs this vtable in its prompt provider at 0x5b3a6a7.
// The same entry supplies the inline icon and its text layout.
const RESOLVER_SLOT: u32 = 0x62f3370;
const ORIGINAL_RESOLVER: u32 = 0x1d87150;
const MAX_TOKEN_BYTES: usize = 512;
const MAX_LOGGED_PROMPTS: usize = 768;
const CONTEXT_PROMPT: u32 = 0xbb75b0;
const WORLD_PROMPT_CALLER: u32 = 0xbb714e;
// The symbol and direct-action branches format the same context record.
const WORLD_TOKEN_CALLERS: [u32; 2] = [0xbb76ab, 0xbb7706];
const WORLD_PROMPT_USE: u16 = 627;
const WORLD_ACTION: u32 = 0xf2bb78bb;
const EXAMINE_ACTION: u32 = 0x465e9946;
const WORLD_PROMPT_CLOSE_ACTION: u32 = 3;
const SYMBOL_LOOKUP: u32 = 0xbb77e0;
const TOKEN_FORMATTER: u32 = 0xbb7810;
const PROMPT_RENDERER: u32 = 0x2a52d80;
const METER_ICON_RESOLVER: u32 = 0x2271cb0;
const METER_ICON_CALLS: [u32; 2] = [0x57271d0, 0x57271f8];
const INPUT_SYMBOLS_SLOT: u32 = 0xab77bd8;
const INPUT_SYMBOLS_TYPE: u32 = 0xab7a315;
const FRONTEND_ACCEPT: u32 = 0xc7b5340a;
const FRONTEND_Y: u32 = 0x7c0162c0;
const GAME_MENU_LSTICK_ALL: u32 = 0xba10d06d;
const GAME_MENU_RSTICK_ALL: u32 = 0x91621d99;
const GAME_MENU_TAB_LR_SECONDARY: u32 = 0xf5139d55;

// Only the initial glyph array and its count belong to this hook. The caller
// initializes the remaining fields, which control style and animation.
#[repr(C)]
struct PromptIcons {
    glyphs: [u32; 6],
    count: i32,
}

type Resolver = unsafe extern "system" fn(
    *mut c_void, *const u8, usize, *mut PromptIcons, u32, u8, u8, u16, u8,
) -> i32;
type MeterResolver = unsafe extern "system" fn(*const MeterPrompt) -> u32;
type SymbolLookup = unsafe extern "system" fn(*const c_void, u8, *mut u32, u16, u8);

// The numeric MeterMicrogame icon path carries the same input descriptors as
// the title's text token path, with its signed descriptor count at offset 0x18.
#[repr(C)]
struct InputSymbol {
    id: u16,
    kind: u8,
    reserved: u8,
}

#[repr(C)]
struct MeterPrompt {
    symbols: [InputSymbol; 6],
    count: i32,
}

struct MeterResolvers {
    original: MeterResolver,
    symbol_lookup: SymbolLookup,
}

pub struct PromptContext {
    pub menu_key: fn(u32) -> u8,
    pub account_screen: fn() -> bool,
    pub layout: fn() -> Option<usize>,
    pub button_option: fn() -> Option<usize>,
    pub armed_melee: fn() -> bool,
    pub gameplay: fn() -> bool,
}

struct State {
    original: Resolver,
    context: PromptContext,
    log: bool,
    base: usize,
    bindings: BTreeMap<u32, u32>,
    layout_bindings: BTreeMap<u32, Variants>,
    meter: MeterResolvers,
}

struct Variants {
    codes: [Vec<u32>; 3],
    by_button_option: bool,
    group: bool,
}

static STATE: OnceLock<State> = OnceLock::new();
type LogKey = (String, [u32; 6], i32);
static LOGGED: OnceLock<Mutex<HashSet<LogKey>>> = OnceLock::new();
static ROUTES: Mutex<Vec<(u32, u32, u32, u32)>> = Mutex::new(Vec::new());

#[derive(Debug, thiserror::Error)]
pub enum Refused {
    #[error("the native prompt resolver does not match the title executable")]
    Signature,
    #[error("the native prompt resolver is already installed")]
    AlreadyPlaced,
    #[error("invalid native prompt action table")]
    Bindings,
    #[error(transparent)]
    Slot(#[from] SlotError),
}

// Binding metadata is supplied by the locally verified runtime package.
// No title-derived binding table is embedded in the source add-on.
fn binding_index(index: Option<&str>) -> Result<&str, Refused> {
    index.filter(|text| !text.trim().is_empty()).ok_or(Refused::Bindings)
}

/// Install the named-action renderer for the exact Scarlett build.
///
/// # Safety
/// The image is mapped, its relocations are applied, and no title thread runs yet.
pub unsafe fn install(
    image: &LoadedImage, original_hash: &str, index: Option<&str>, context: PromptContext,
) -> Result<(), Refused> {
    if original_hash != BUILD {
        return Err(Refused::Signature);
    }
    let address = image.code_address(ORIGINAL_RESOLVER)?;
    if unsafe { image.read_pointer(RESOLVER_SLOT)? } != address {
        return Err(Refused::Signature);
    }
    let mut bindings = BTreeMap::new();
    let mut layout_bindings = BTreeMap::new();
    let index = binding_index(index)?;
    for line in index.lines() {
        let (hash, columns) = indexed_action(line)?;
        let group = columns.strip_prefix("group\t");
        if bindings.contains_key(&hash) || layout_bindings.contains_key(&hash) {
            return Err(Refused::Bindings);
        }
        let option = columns.strip_prefix("option\t");
        let chains = option.or(group).unwrap_or(columns).split('\t').map(|column| {
            if column == "-" { return Ok(Vec::new()) }
            column.split(',').map(|code| u32::from_str_radix(code, 16).map_err(|_| Refused::Bindings)).collect()
        }).collect::<Result<Vec<Vec<u32>>, _>>()?;
        match chains.as_slice() {
            [chain] if option.is_none() && group.is_none() && chain.len() == 1 => { bindings.insert(hash, chain[0]); }
            [chain] if option.is_none() && (2..=6).contains(&chain.len()) => {
                layout_bindings.insert(hash, Variants {
                    codes: std::array::from_fn(|_| chain.clone()), by_button_option: false, group: group.is_some(),
                });
            }
            [a, b, c] if group.is_none() && [a, b, c].iter().all(|chain| chain.len() <= 6) => {
                layout_bindings.insert(hash, Variants {
                    codes: [a.clone(), b.clone(), c.clone()], by_button_option: option.is_some(), group: false,
                });
            }
            _ => return Err(Refused::Bindings),
        }
    }
    if darner_core::reviewed_keys::enabled() && !reviewed_profile(&layout_bindings) {
        return Err(Refused::Bindings);
    }
    if darner_core::wheel_keys::enabled() && !wheel_profile(&layout_bindings) {
        return Err(Refused::Bindings);
    }
    // SAFETY: the verified pointer is the original title entry with this ABI.
    let original = unsafe { std::mem::transmute::<usize, Resolver>(address) };
    let meter_address = image.code_address(METER_ICON_RESOLVER)?;
    let symbol_address = image.code_address(SYMBOL_LOOKUP)?;
    // SAFETY: the exact title build and code locations establish both signatures.
    let meter = unsafe { MeterResolvers {
        original: std::mem::transmute::<usize, MeterResolver>(meter_address),
        symbol_lookup: std::mem::transmute::<usize, SymbolLookup>(symbol_address),
    } };
    let log = std::env::var_os("DARNER_NATIVE_PROMPT_LOG").as_deref() == Some("1".as_ref());
    STATE.set(State { original, context, log, base: image.base(), bindings, layout_bindings, meter })
        .map_err(|_| Refused::AlreadyPlaced)?;
    // SAFETY: no title thread has started, and the slot belongs to this build.
    unsafe { image.write_pointer(RESOLVER_SLOT, resolve as Resolver as usize)? };
    for rva in METER_ICON_CALLS {
        let site = image.code_address(rva)?;
        // SAFETY: the loader checks each original call and the title is idle.
        if let Err(error) = unsafe { callhook::replace_call(site, meter_address, resolve_meter as MeterResolver as usize) } {
            tracing::warn!(rva, %error, "native meter prompt resolver was not installed");
        }
    }
    if log {
        for (rva, prologue, before) in [
            (SYMBOL_LOOKUP, &[0x56, 0x48, 0x83, 0xec, 0x20][..],
                trace_symbol_lookup as callhook::Before),
            (PROMPT_RENDERER, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55][..],
                trace_render as callhook::Before),
        ] {
            let entry = image.code_address(rva)?;
            // SAFETY: the signature is checked before replacing the whole instructions.
            if let Err(error) = unsafe { callhook::hook_entry(entry, prologue, before) } {
                tracing::warn!(rva, %error, "native prompt route audit was not installed");
            }
        }
    }
    if log || darner_core::context_hotkey::active() {
        let entry = image.code_address(TOKEN_FORMATTER)?;
        let signature = [0x48, 0x83, 0xec, 0x28, 0x89, 0x54, 0x24, 0x20];
        // SAFETY: the hook verifies the whole instruction prefix before replacing it.
        if let Err(error) = unsafe { callhook::hook_entry(entry, &signature, trace_token_format) } {
            tracing::warn!(%error, "world prompt action metadata observer was not installed");
        }
    }
    if darner_core::context_hotkey::active()
        || (log && std::env::var_os("DARNER_NATIVE_CONTEXT_PROMPT_LOG").as_deref() == Some("1".as_ref()))
    {
        let entry = image.code_address(CONTEXT_PROMPT)?;
        let signature = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55];
        // SAFETY: exact build, whole instructions checked, title threads not yet started.
        if let Err(error) = unsafe { callhook::hook_entry(entry, &signature, trace_context_prompt) } {
            tracing::warn!(%error, "native context prompt observer was not installed");
        }
    }
    Ok(())
}

fn strip_delimiters(token: &str) -> &str {
    let token = token.strip_prefix('~').unwrap_or(token);
    token.strip_suffix('~').unwrap_or(token)
}

fn is_native_atlas_glyph(number: u32) -> bool {
    matches!(number, 4..=46 | 58..=59 | 80..=99)
        || (number > 99 && super::hook::has_native_atlas_glyph(number))
}

fn joaat(name: &str) -> u32 {
    let mut hash = 0u32;
    for byte in name.bytes() {
        hash = hash.wrapping_add(u32::from(byte.to_ascii_lowercase()));
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash.wrapping_add(hash << 15)
}

fn hashed_action(action: &str) -> Option<u32> {
    if let Some(hexadecimal) = action.strip_prefix("INPUTHC_0x")
        .or_else(|| action.strip_prefix("ACTIONHC_0x"))
    {
        if hexadecimal.len() != 8 {
            return None;
        }
        return u32::from_str_radix(hexadecimal, 16).ok();
    }
    action.strip_prefix("INPUT_").or_else(|| action.strip_prefix("ACTION_"))?;
    Some(joaat(action))
}

fn context_hotkey_action(token: &str) -> Option<(u32, u32, u32)> {
    // Only a single named gameplay prompt can identify one of the remappable actions.
    let (name, _) = token.split_once('|').unwrap_or((token, ""));
    let hash = hashed_action(name)?;
    const ACTIONS: [&str; 3] = ["INPUT_CONTEXT", "INPUT_ENTER", "INPUT_VEH_EXIT"];
    ACTIONS.iter().position(|action| joaat(action) == hash).map(|i| {
        (i as u32, hash, darner_core::native_keys::SOURCES[usize::from(i != 0)])
    })
}

fn indexed_action(line: &str) -> Result<(u32, &str), Refused> {
    let (name, columns) = line.split_once('\t').ok_or(Refused::Bindings)?;
    let hash = hashed_action(name).ok_or(Refused::Bindings)?;
    Ok((hash, columns))
}

fn reviewed_profile(bindings: &BTreeMap<u32, Variants>) -> bool {
    use darner_core::reviewed_keys;
    reviewed_keys::ACTIONS.iter().zip(reviewed_keys::SOURCES).all(|(action, source)| {
        bindings.get(action).is_some_and(|row| !row.group && !row.by_button_option
            && row.codes[0].is_empty() && row.codes[1] == [source] && row.codes[2].is_empty())
    })
}

fn wheel_profile(bindings: &BTreeMap<u32, Variants>) -> bool {
    use darner_core::wheel_keys;
    wheel_keys::ACTIONS.iter().zip(wheel_keys::SOURCES).all(|(action, source)| {
        bindings.get(action).is_some_and(|row| !row.group && !row.by_button_option
            && row.codes[0].is_empty() && row.codes[1] == [source] && row.codes[2].is_empty())
    })
}

// The serialized front-end message routes list each group's individual
// actions. Require those exact native sources before drawing a combined cap.
fn group_glyphs(group: &str, bindings: &BTreeMap<u32, u32>) -> Option<&'static [u32]> {
    let sources_match = |sources: &[(&str, u32)]| {
        sources.iter().all(|&(action, code)| bindings.get(&joaat(action)) == Some(&code))
    };
    let wasd = |x, y| sources_match(&[(x, 0x2004), (y, 0x2005)]);
    let mouse = |x, y| sources_match(&[(x, 0x100a), (y, 0x100b)]);
    let menu = |left, right| sources_match(&[(left, 0x25), (right, 0x27)]);
    let vertical = |up, down| sources_match(&[(up, 0x26), (down, 0x28)]);
    let menu_lr = || menu("INPUT_GAME_MENU_LEFT", "INPUT_GAME_MENU_RIGHT");
    let menu_ud = || vertical("INPUT_GAME_MENU_UP", "INPUT_GAME_MENU_DOWN");
    let frontend_lr = || menu("INPUT_FRONTEND_NAV_LEFT", "INPUT_FRONTEND_NAV_RIGHT");
    let frontend_ud = || vertical("INPUT_FRONTEND_NAV_UP", "INPUT_FRONTEND_NAV_DOWN");
    Some(match group {
        "INPUTGROUP_MOVE" if wasd("INPUT_MOVE_LR", "INPUT_MOVE_UD") => &[17],
        "INPUTGROUP_LOOK" if mouse("INPUT_LOOK_LR", "INPUT_LOOK_UD") => &[29],
        "INPUTGROUP_GAME_MENU_LSTICK_ALL"
            if wasd("INPUT_GAME_MENU_LEFT_AXIS_X", "INPUT_GAME_MENU_LEFT_AXIS_Y") => &[17],
        "INPUTGROUP_GAME_MENU_RSTICK_ALL"
            if mouse("INPUT_GAME_MENU_RIGHT_AXIS_X", "INPUT_GAME_MENU_RIGHT_AXIS_Y") => &[29],
        "INPUTGROUP_GAME_MENU_TAB_LR_SECONDARY"
            if sources_match(&[("INPUT_GAME_MENU_TAB_LEFT_SECONDARY", 0x5a),
                ("INPUT_GAME_MENU_TAB_RIGHT_SECONDARY", 0x43)]) => &[98, 44],
        "INPUTGROUP_FRONTEND_MAP_ROTATE_ALL"
            if mouse("INPUT_FRONTEND_MAP_ROTATE_LR", "INPUT_FRONTEND_MAP_ROTATE_UD") => &[29],
        "INPUTGROUP_GAME_MENU_LR" if menu_lr() => &[10],
        "INPUTGROUP_GAME_MENU_UD" if menu_ud() => &[11],
        "INPUTGROUP_GAME_MENU_ALL" if menu_lr() && menu_ud() => &[8],
        "INPUTGROUP_FRONTEND_NAV_LR" if frontend_lr() => &[10],
        "INPUTGROUP_FRONTEND_NAV_UD" if frontend_ud() => &[11],
        "INPUTGROUP_FRONTEND_NAV_ALL" if frontend_lr() && frontend_ud() => &[8],
        _ => return None,
    })
}

fn action_glyphs(
    hash: u32, bindings: &BTreeMap<u32, u32>, menu_key: impl Fn(u32) -> u8, in_account_screen: bool,
    armed_melee: impl Fn() -> bool,
) -> Option<&'static [u32]> {
    if in_account_screen {
        match hash {
            FRONTEND_ACCEPT => return Some(&[81]),
            FRONTEND_Y => return Some(&[80]),
            _ => {}
        }
    }
    physical_glyphs(*bindings.get(&hash)?, menu_key, armed_melee)
}

fn physical_glyphs(code: u32, menu_key: impl Fn(u32) -> u8, armed_melee: impl Fn() -> bool) -> Option<&'static [u32]> {
    let code = if darner_core::native_keys::SOURCES.contains(&code) { u32::from(menu_key(code)) } else { code };
    let code = if let Some(slot) = darner_core::wheel_keys::source_slot(code) {
        u32::from(darner_core::wheel_keys::key(slot, true))
    } else if let Some(slot) = darner_core::reviewed_keys::source_slot(code) {
        u32::from(darner_core::reviewed_keys::key(slot, true))
    } else { code };
    let glyphs: &[u32] = match code {
        0x08 => &[100],
        0x09 | 0x200c => &[84],
        0x0d => &[43],
        0x1b => &[99],
        0x20 => &[81],
        0x25 => &[6],
        0x26 => &[4],
        0x27 => &[7],
        0x28 => &[5],
        0x2e => &[101],
        0x41 => &[14],
        0x42 => &[102],
        0x43 => &[44],
        0x44 => &[15],
        0x45 => &[41],
        0x46 => &[80],
        0x47 => &[87],
        0x48 => &[103],
        0x49 => &[113],
        0x4a => &[104],
        0x4b => &[105],
        0x4c => &[96],
        0x4d => &[39],
        0x4e => &[106],
        0x50 => &[107],
        0x51 => &[97],
        0x52 => &[82],
        0x53 => &[93],
        0x54 => &[108],
        0x55 => &[109],
        0x56 => &[110],
        0x57 => &[92],
        0x58 => &[83],
        0x59 => &[111],
        0x5a => &[98],
        0xa0 => &[94],
        0xa2 | 0xa3 | 0x2008 => &[40],
        0xa4 | 0xa5 => &[112],
        0xc0 | 0x200b => &[46],
        0x200f if armed_melee() => &[94, 91, 90],
        0x1000 | 0x200f | 0x2010 => &[90],
        0x1001 => &[91],
        0x1002 => &[25],
        0x1008 => &[21],
        0x1009 => &[22],
        0x100a | 0x2009 => &[28],
        0x100b | 0x200a => &[27],
        0x2004 => &[18],
        0x2005 => &[19],
        0x2006 => &[81, 40],
        0x2007 | 0x200d | 0x200e => match menu_key(code) {
            0x0d => &[43],
            0x20 => &[81],
            0x52 => &[82],
            0x58 => &[83],
            _ => return None,
        },
        _ => return None,
    };
    glyphs.iter().all(|&glyph| is_native_atlas_glyph(glyph)).then_some(glyphs)
}

fn token_glyphs(
    token: &str, bindings: &BTreeMap<u32, u32>, menu_key: impl Fn(u32) -> u8, in_account_screen: bool,
    armed_melee: impl Fn() -> bool, layout_codes: impl Fn(u32) -> Option<([u32; 6], bool)>,
) -> Option<PromptIcons> {
    let mut icons = PromptIcons { glyphs: [0; 6], count: 0 };
    let token = strip_delimiters(token);
    let (names, _) = token.split_once('|').unwrap_or((token, ""));
    for action in names.split(',') {
        if let Some(number) = action.strip_prefix("INPUT_").and_then(|suffix| suffix.parse().ok()) {
            if !is_native_atlas_glyph(number) {
                return None;
            }
            *icons.glyphs.get_mut(icons.count as usize)? = number;
            icons.count += 1;
        } else {
            let named_group = action.starts_with("INPUTGROUP_");
            let hash = if named_group { joaat(action) } else { hashed_action(action)? };
            let glyphs = if let Some((codes, is_group)) = layout_codes(hash) {
                let length = codes.iter().position(|&code| code == 0).unwrap_or(codes.len());
                if length == 0 {
                    return None;
                }
                let combined = if is_group { group_source_glyphs(&codes[..length]) } else { None };
                if let Some(glyphs) = combined {
                    for &glyph in glyphs {
                        *icons.glyphs.get_mut(icons.count as usize)? = glyph;
                        icons.count += 1;
                    }
                } else {
                    for &code in &codes[..length] {
                        for &glyph in physical_glyphs(code, &menu_key, &armed_melee)? {
                            *icons.glyphs.get_mut(icons.count as usize)? = glyph;
                            icons.count += 1;
                        }
                    }
                }
                continue;
            } else if named_group {
                group_glyphs(action, bindings)
            } else {
                match hash {
                    GAME_MENU_LSTICK_ALL => Some("INPUTGROUP_GAME_MENU_LSTICK_ALL"),
                    GAME_MENU_RSTICK_ALL => Some("INPUTGROUP_GAME_MENU_RSTICK_ALL"),
                    GAME_MENU_TAB_LR_SECONDARY => Some("INPUTGROUP_GAME_MENU_TAB_LR_SECONDARY"),
                    _ => None,
                }
                .and_then(|group| group_glyphs(group, bindings))
                .or_else(|| action_glyphs(hash, bindings, &menu_key, in_account_screen, &armed_melee))
            };
            for &glyph in glyphs? {
                *icons.glyphs.get_mut(icons.count as usize)? = glyph;
                icons.count += 1;
            }
        }
    }
    Some(icons)
}

fn group_source_glyphs(codes: &[u32]) -> Option<&'static [u32]> {
    let mut sorted = [0; 6];
    let members = sorted.get_mut(..codes.len())?;
    members.copy_from_slice(codes);
    members.sort_unstable();
    match members {
        [0x25, 0x26, 0x27, 0x28, 0x2004, 0x2005] => Some(&[8, 17]),
        [0x25, 0x27, 0x2004] => Some(&[10, 18]),
        [0x26, 0x28, 0x2005] => Some(&[11, 19]),
        [0x25, 0x26, 0x27, 0x28] => Some(&[8]),
        [0x25, 0x27] => Some(&[10]),
        [0x26, 0x28] => Some(&[11]),
        [0x100a, 0x100b] | [0x2009, 0x200a] => Some(&[29]),
        [0x2004, 0x2005] => Some(&[17]),
        _ => None,
    }
}

impl State {
    fn layout_codes(&self, hash: u32) -> Option<(&[u32], bool)> {
        let variants = self.layout_bindings.get(&hash)?;
        let column = if variants.codes.windows(2).all(|pair| pair[0] == pair[1]) {
            0
        } else {
            let selector = if variants.by_button_option { self.context.button_option } else { self.context.layout };
            selector()?
        };
        Some((variants.codes.get(column)?, variants.group))
    }

    fn action_codes(&self, hash: u32) -> Option<&[u32]> {
        if let Some((codes, false)) = self.layout_codes(hash) {
            Some(codes)
        } else {
            self.bindings.get(&hash).map(std::slice::from_ref)
        }
    }

    fn observe_wheel(&self, action: u32) {
        use darner_core::wheel_keys;
        if !wheel_keys::enabled() || (self.context.layout)() != Some(1) { return; }
        if let Some(slot) = wheel_keys::action_slot(action)
            && self.action_codes(action) == Some(&[wheel_keys::SOURCES[usize::from(slot)]])
            && (self.context.gameplay)()
        {
            wheel_keys::observe(slot);
        }
    }

    fn observe_reviewed(&self, action: u32) {
        use darner_core::reviewed_keys;
        if !reviewed_keys::enabled() { return; }
        if let Some(slot) = reviewed_keys::action_slot(action)
            && self.action_codes(action) == Some(&[reviewed_keys::SOURCES[usize::from(slot)]])
            && (self.context.gameplay)()
        {
            reviewed_keys::observe(slot);
        }
    }
}

fn meter_glyph(
    hashes: &[u32], actions: impl Fn(u32) -> Option<u32>, menu_key: impl Fn(u32) -> u8, armed_melee: impl Fn() -> bool,
) -> Option<u32> {
    let mut codes = [0; 6];
    let codes = codes.get_mut(..hashes.len())?;
    for (code, &hash) in codes.iter_mut().zip(hashes) {
        *code = actions(hash)?;
    }
    let glyphs = match *codes {
        [code] => physical_glyphs(code, menu_key, armed_melee)?,
        _ => group_source_glyphs(codes)?,
    };
    match *glyphs {
        [glyph] => Some(glyph),
        _ => None,
    }
}

unsafe extern "system" fn resolve_meter(prompt: *const MeterPrompt) -> u32 {
    let Some(state) = STATE.get() else { return 0 };
    // SAFETY: each verified call passes one initialized descriptor list. The
    // original retains ownership of the default glyph and all UI state.
    let original = unsafe { (state.meter.original)(prompt) };
    // SAFETY: the title initialized both globals in the same path used by its
    // text publisher. Check the symbol table pointer before using it.
    let (manager, manager_kind) = unsafe {
        (((state.base + INPUT_SYMBOLS_SLOT as usize) as *const *const c_void).read(),
         ((state.base + INPUT_SYMBOLS_TYPE as usize) as *const u8).read())
    };
    if manager.is_null() { return original; }
    // SAFETY: each verified call passes the address of the list in its widget.
    let prompt = unsafe { &*prompt };
    let Some(symbols) = prompt.symbols.get(..prompt.count as usize) else { return original };
    let mut hashes = [0; 6];
    let hashes = &mut hashes[..symbols.len()];
    for (hash, symbol) in hashes.iter_mut().zip(symbols) {
        if symbol.id == 0 || symbol.kind == 0 { return original; }
        // SAFETY: use the same symbol lookup arguments as the native text publisher.
        unsafe { (state.meter.symbol_lookup)(manager, manager_kind, hash, symbol.id, symbol.kind) };
        if *hash == 0 { return original; }
    }
    let glyph = meter_glyph(hashes, |hash| match state.action_codes(hash)? {
        [code] => Some(*code),
        _ => None,
    }, state.context.menu_key, state.context.armed_melee);
    if darner_core::context_hotkey::active() {
        for &hash in &*hashes {
            darner_core::context_hotkey::note_workout_prompt("", hash);
            state.observe_wheel(hash);
            darner_core::script_hud::observe(hash, darner_core::script_hud::Route::Meter, glyph.as_slice());
        }
    }
    if state.log && !hashes.is_empty() {
        let token = format!("MeterMicrogame {hashes:x?}");
        log(&token, [glyph.unwrap_or(0), 0, 0, 0, 0, 0], original as i32, glyph.is_some());
    }
    glyph.unwrap_or(original)
}

#[cfg(test)]
fn native_glyphs(
    token: &str, bindings: &BTreeMap<u32, u32>, confirm: impl Fn() -> u8, in_account_screen: bool,
) -> Option<PromptIcons> {
    token_glyphs(token, bindings, |_| confirm(), in_account_screen, || false, |_| None)
}

unsafe extern "system" fn resolve(
    this: *mut c_void, token: *const u8, len: usize, out: *mut PromptIcons,
    player: u32, keep_style: u8, device: u8, context: u16, mode: u8,
) -> i32 {
    let Some(state) = STATE.get() else { return 0 };
    // SAFETY: forward the original caller's arguments unchanged.
    let original = unsafe { (state.original)(this, token, len, out, player, keep_style, device, context, mode) };
    if token.is_null() || out.is_null() || !(8..=MAX_TOKEN_BYTES).contains(&len) {
        return original;
    }
    // SAFETY: the title passes the readable token span and writable result
    // to the original method, and we write only its documented initial fields.
    let bytes = unsafe { std::slice::from_raw_parts(token, len) };
    let bytes = bytes.split(|byte| *byte == 0).next().unwrap_or_default();
    let Ok(text) = std::str::from_utf8(bytes) else { return original };
    let name = strip_delimiters(text);
    if darner_core::context_hotkey::active() {
        let head = name.split('|').next().unwrap_or(name);
        for part in head.split(',').take(6) {
            let Some(hash) = hashed_action(strip_delimiters(part.trim())) else { continue };
            if matches!(hash, 0x2b314a1e | 0x26e9cd17 | 0xe9094ba0) {
                darner_core::context_hotkey::note_workout_prompt("", hash);
                darner_core::context_hotkey::note_prompt("", hash);
            }
        }
    }
    let road = if darner_core::context_hotkey::active() {
        hashed_action(name).and_then(darner_core::drive_keys::action_slot).map(|i| darner_core::drive_keys::current()[i as usize])
    } else { None };
    let action_key = if road.is_some() { road }
    else if darner_core::context_hotkey::active() && hashed_action(name) == Some(EXAMINE_ACTION)
        && state.action_codes(EXAMINE_ACTION) == Some(&[u32::from(darner_core::native_keys::STOCK_EXAMINE)])
        && (state.context.gameplay)()
    {
        darner_core::context_hotkey::observe(4);
        Some(darner_core::native_keys::examine_key())
    } else if darner_core::context_hotkey::world_offered() && hashed_action(name) == Some(WORLD_ACTION) {
        darner_core::native_keys::world_key()
    } else { None };
    if let Some(key) = action_key
        && let Some([glyph]) = physical_glyphs(u32::from(key), |_| 0, || false)
    {
        // SAFETY: the title's result has the same six-slot prefix used by other native glyphs.
        unsafe { out.write(PromptIcons { glyphs: [*glyph, 0, 0, 0, 0, 0], count: 1 }); }
        return 1;
    }
    let is_hash = name.starts_with("INPUTHC_0x") || name.starts_with("ACTIONHC_0x");
    let relevant = is_hash || name.starts_with("INPUT_") || name.starts_with("INPUTGROUP_") || name.starts_with("ACTION_");
    let in_account = (name.starts_with("INPUT_FRONTEND_") || is_hash) && (state.context.account_screen)();
    let layout_codes = |hash| {
        let (chain, group) = state.layout_codes(hash)?;
        let mut codes = [0; 6];
        codes.get_mut(..chain.len())?.copy_from_slice(chain);
        Some((codes, group))
    };
    let resolved = token_glyphs(text, &state.bindings, state.context.menu_key, in_account, state.context.armed_melee, layout_codes);
    if darner_core::context_hotkey::active() && !in_account && relevant {
        let tokens = name.split('|').next().unwrap_or(name);
        let mut parts = tokens.split(',').take(6).peekable();
        while let Some(part) = parts.next() {
            let part = strip_delimiters(part.trim());
            let hash = if part.starts_with("INPUTGROUP_") { Some(joaat(part)) } else { hashed_action(part) };
            if let Some(id) = hash {
                state.observe_wheel(id);
                // A composite cannot prove which of its keycaps belongs to an individual action.
                let glyphs = if part == tokens && parts.peek().is_none() {
                    resolved.as_ref().and_then(|icons| icons.glyphs.get(..icons.count as usize)).unwrap_or_default()
                } else { &[] };
                darner_core::script_hud::observe(id, darner_core::script_hud::Route::Text, glyphs);
            }
        }
    }
    let Some(icons) = resolved else {
        if !relevant {
            return original;
        }
        if state.log {
            log(text, [0; 6], original, false);
        }
        // A named action without an established native binding cannot borrow
        // the Xbox control pictures. Keep the title's prompt text and flags.
        unsafe { out.write(PromptIcons { glyphs: [0; 6], count: 0 }) };
        return 0;
    };
    let count = icons.count;
    // These are host-owned scalar events; no title bytes follow the prompt to the plugin.
    if count == 1 && darner_core::context_hotkey::active() && !in_account
        && let Some((action, hash, source)) = context_hotkey_action(name)
        && state.action_codes(hash) == Some(&[source])
        && (state.context.layout)() == Some(1) && (state.context.gameplay)()
    {
        darner_core::context_hotkey::observe(action);
    }
    if state.log {
        log(text, icons.glyphs, original, true);
    }
    unsafe { out.write(icons) };
    count
}

fn log(token: &str, glyphs: [u32; 6], original: i32, replaced: bool) {
    static TRACK_CONTEXT: OnceLock<bool> = OnceLock::new();
    let track_context = *TRACK_CONTEXT.get_or_init(|| {
        std::env::var_os("DARNER_WINDOW_OFFSCREEN").is_some_and(|value| value == "1")
            && std::env::var_os("DARNER_NATIVE_CONTEXT_PROMPT_LOG").is_some_and(|value| value == "1")
    });
    if track_context && matches!(token,
        "INPUT_AMBIENT_INSPECT" | "INPUTHC_0x465e9946"
        | "INPUT_MELEE_GRAPPLE_AUTO_GRAB" | "INPUTHC_0x931f4d4d"
        | "INPUT_MELEE_GRAPPLE_ATTACK" | "INPUTHC_0xadeaf48c"
        | "INPUT_HUD_QUICK_SELECT_DROP_TARGET" | "INPUTHC_0xea422238"
        | "INPUT_HUD_QUICK_SELECT_DROP_TARGET_LOOT" | "INPUTHC_0x2c66ca1f"
    ) {
        static LAST_SAMPLE: Mutex<BTreeMap<String, Instant>> = Mutex::new(BTreeMap::new());
        let mut samples = LAST_SAMPLE.lock().unwrap_or_else(|error| error.into_inner());
        let now = Instant::now();
        if samples.get(token).is_none_or(|last| now.duration_since(*last) >= Duration::from_millis(350)) {
            samples.insert(token.to_owned(), now);
            drop(samples);
            tracing::info!(token, ?glyphs, original, replaced, "native prompt resolution");
        }
        return;
    }
    let logged = LOGGED.get_or_init(|| Mutex::new(HashSet::new()));
    let mut logged = logged.lock().unwrap_or_else(|error| error.into_inner());
    if logged.len() < MAX_LOGGED_PROMPTS && logged.insert((token.to_owned(), glyphs, original)) {
        drop(logged);
        tracing::info!(token, ?glyphs, original, replaced, "native prompt resolution");
    }
}

fn log_route(kind: u32, caller: u64, value: u32, flags: u32) {
    let Some(state) = STATE.get() else { return };
    let Some(caller) = (caller as usize).checked_sub(state.base).and_then(|rva| u32::try_from(rva).ok()) else {
        return;
    };
    let mut logged = ROUTES.lock().unwrap_or_else(|error| error.into_inner());
    let record = (kind, caller, value, flags);
    if logged.len() < MAX_LOGGED_PROMPTS && !logged.contains(&record) {
        logged.push(record);
        drop(logged);
        tracing::info!(kind, caller = format_args!("{caller:#x}"), value, flags, "native prompt producer");
    }
}

unsafe extern "C" fn trace_symbol_lookup(regs: *mut Regs) {
    // SAFETY: the code hook passes a saved Win64 register frame, with the
    // fifth argument at the call's return address plus the shadow space.
    let expected_type = unsafe { std::ptr::addr_of!((*regs).ret).cast::<u8>().add(0x28).read() };
    let regs = unsafe { &*regs };
    let flags = ((regs.rdx as u8 as u32) << 8) | u32::from(expected_type);
    log_route(SYMBOL_LOOKUP, regs.ret, regs.r9 as u16 as u32, flags);
}

#[derive(Clone, Copy)]
struct PromptLabel { bytes: [u8; 80], length: usize }
impl PromptLabel {
    fn text(&self) -> &str { std::str::from_utf8(&self.bytes[..self.length]).unwrap_or("") }
}

thread_local! {
    // The formatter is called synchronously on the same thread by the context record producer.
    static ACTIVE_WORLD_LABEL: std::cell::Cell<Option<PromptLabel>> = const { std::cell::Cell::new(None) };
}

fn read_world_label(cell: &[u8; 16]) -> Option<PromptLabel> {
    let mut bytes = [0u8; 80];
    let slice = if cell[15] & 0x80 != 0 { &cell[..15] } else {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn ReadProcessMemory(process: *mut c_void, from: *const c_void, to: *mut c_void, length: usize, read: *mut usize) -> i32;
        }
        let from = usize::from_ne_bytes(cell[..8].try_into().ok()?);
        if from < 0x10000 { return None; }
        let size = bytes.len().min(4096 - from % 4096);
        let mut read = 0;
        // SAFETY: current-process pseudohandle; unreadable title pointers fail safely.
        let ok = unsafe { ReadProcessMemory(-1_isize as *mut c_void, from as *const c_void, bytes.as_mut_ptr().cast(), size, &mut read) };
        if ok == 0 || read != size { return None; }
        &bytes[..read]
    };
    let end = slice.iter().position(|b| *b == 0)?;
    let text = std::str::from_utf8(&slice[..end]).ok()?.trim();
    if text.is_empty() || text.chars().any(char::is_control) { return None; }
    let mut out = PromptLabel { bytes: [0; 80], length: text.len() };
    out.bytes[..text.len()].copy_from_slice(text.as_bytes());
    Some(out)
}

unsafe extern "C" fn trace_context_prompt(regs: *mut Regs) {
    let Some(state) = STATE.get() else { return };
    // The verified original function reads these same fields from its first argument.
    let regs = unsafe { &*regs };
    let record = regs.rcx as *const u8;
    if record.is_null() { return; }
    let Some(caller) = (regs.ret as usize).checked_sub(state.base)
        .and_then(|rva| u32::try_from(rva).ok()) else { return };
    let (action, enum_id, kind, points) = unsafe {
        (record.add(0x68).cast::<u32>().read_unaligned(),
         record.add(0x6c).cast::<u16>().read_unaligned(),
         record.add(0x6e).read(),
         record.add(0x84).cast::<i32>().read_unaligned())
    };
    if caller == WORLD_PROMPT_CALLER { ACTIVE_WORLD_LABEL.with(|label| label.set(None)); }
    if action == 0 && (enum_id == 0 || kind == 0) { return; }
    if darner_core::context_hotkey::active() && caller == WORLD_PROMPT_CALLER && (1..=8).contains(&points)
        && (state.context.gameplay)()
    {
        // SAFETY: the title's world prompt producer owns both 16-byte label cells for this call.
        let first = unsafe { record.add(0x38).cast::<[u8; 16]>().read_unaligned() };
        let second = unsafe { record.add(0x48).cast::<[u8; 16]>().read_unaligned() };
        let label = read_world_label(&first);
        if let Some(value) = label {
            darner_core::context_hotkey::note_prompt(value.text(), action);
            darner_core::context_hotkey::note_workout_prompt(value.text(), action);
            state.observe_reviewed(action);
            state.observe_wheel(action);
        }
        if let Some(value) = read_world_label(&second) {
            darner_core::context_hotkey::note_prompt(value.text(), 0);
            darner_core::context_hotkey::note_workout_prompt(value.text(), 0);
        }
        ACTIVE_WORLD_LABEL.with(|next| next.set(label));
        if action == 0 && enum_id == WORLD_PROMPT_USE && kind == 2 && points == 1
            && label.is_some_and(|label| matches!(label.text(), "关闭" | "Close"))
        {
            darner_core::context_hotkey::observe(WORLD_PROMPT_CLOSE_ACTION);
        }
    }
    static AUDIT: OnceLock<bool> = OnceLock::new();
    if !state.log || !*AUDIT.get_or_init(|| std::env::var_os("DARNER_NATIVE_CONTEXT_PROMPT_LOG").is_some_and(|v| v == "1")) { return; }
    let mut labels = [String::new(), String::new()];
    for (index, offset) in [0x38, 0x48].into_iter().enumerate() {
        let field = unsafe { record.add(offset) };
        let inline = unsafe { field.add(15).cast::<i8>().read() } < 0;
        let address = if inline { field } else { unsafe { field.cast::<*const u8>().read_unaligned() } };
        if address.is_null() { continue; }
        let limit = if inline { 15 } else { 96 };
        let mut bytes = Vec::with_capacity(limit);
        for index in 0..limit {
            let byte = unsafe { address.add(index).read() };
            if byte == 0 { break; }
            bytes.push(byte);
        }
        labels[index] = String::from_utf8_lossy(&bytes).into_owned();
    }
    static SEEN: OnceLock<Mutex<HashSet<(u32, u32, u16, u8, [String; 2])>>> = OnceLock::new();
    let mut seen = SEEN.get_or_init(|| Mutex::new(HashSet::new())).lock().unwrap_or_else(|e| e.into_inner());
    if seen.len() < MAX_LOGGED_PROMPTS && seen.insert((caller, action, enum_id, kind, labels.clone())) {
        tracing::info!(caller = format_args!("{caller:#x}"), action = format_args!("{action:#x}"),
            enum_id, kind, points, ?labels, "native context prompt record");
    }
}

fn is_world_token_return(address: usize, base: usize) -> bool {
    address.checked_sub(base).and_then(|rva| u32::try_from(rva).ok())
        .is_some_and(|rva| WORLD_TOKEN_CALLERS.contains(&rva))
}

unsafe extern "C" fn trace_token_format(regs: *mut Regs) {
    let Some(state) = STATE.get() else { return };
    // SAFETY: the entry hook supplies its own saved register frame.
    let regs = unsafe { &*regs };
    let action = regs.rdx as u32;
    if darner_core::context_hotkey::active() && is_world_token_return(regs.ret as usize, state.base)
        && let Some(label) = ACTIVE_WORLD_LABEL.with(|next| next.take())
    {
        darner_core::context_hotkey::note_prompt(label.text(), action);
        darner_core::context_hotkey::note_workout_prompt(label.text(), action);
        state.observe_reviewed(action);
        state.observe_wheel(action);
        // The same verified action may appear with different scene labels; keep its exact ID.
        if action == WORLD_ACTION { darner_core::context_hotkey::observe(3); }
        if action == EXAMINE_ACTION { darner_core::context_hotkey::observe(4); }
    }
    if state.log { log_route(TOKEN_FORMATTER, regs.ret, action, 0); }
}

unsafe extern "C" fn trace_render(regs: *mut Regs) {
    let regs = unsafe { &*regs };
    let input = regs.rdx as *const PromptIcons;
    if input.is_null() {
        return;
    }
    // The title's inline renderer begins by consuming this array and count.
    let icons = unsafe { &*input };
    if let Some(glyphs) = icons.glyphs.get(..icons.count as usize) {
        for &glyph in glyphs {
            log_route(PROMPT_RENDERER, regs.ret, glyph, icons.count as u32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reviewed_profile_requires_default_only_private_sources() {
        use darner_core::reviewed_keys;
        let mut index = reviewed_keys::ACTIONS.into_iter().zip(reviewed_keys::SOURCES)
            .map(|(action, source)| (action, Variants { codes: [vec![], vec![source], vec![]],
                by_button_option: false, group: false })).collect::<BTreeMap<_, _>>();
        assert!(reviewed_profile(&index));
        let row = index.get_mut(&reviewed_keys::ACTIONS[1]).unwrap();
        row.codes[0] = row.codes[1].clone();
        assert!(!reviewed_profile(&index));
    }

    #[test]
    fn wheel_profile_requires_each_private_source_only_in_the_default_layout() {
        use darner_core::wheel_keys;
        let mut index = wheel_keys::ACTIONS.into_iter().zip(wheel_keys::SOURCES)
            .map(|(action, source)| (action, Variants { codes: [vec![], vec![source], vec![]],
                by_button_option: false, group: false })).collect::<BTreeMap<_, _>>();
        assert!(wheel_profile(&index));
        for action in wheel_keys::ACTIONS {
            let old = index.remove(&action).unwrap();
            assert!(!wheel_profile(&index));
            index.insert(action, old);
        }
        let row = index.get_mut(&wheel_keys::ACTIONS[0]).unwrap();
        row.codes[2] = row.codes[1].clone();
        assert!(!wheel_profile(&index));
    }

    #[test]
    fn world_labels_are_not_limited_to_doors() {
        let mut cell = [0u8; 16];
        let text = "其他互动".as_bytes();
        cell[..text.len()].copy_from_slice(text);
        cell[15] = 0x80;
        assert_eq!(read_world_label(&cell).unwrap().text(), "其他互动");
        let mut backing = [0u8; 80];
        backing[..6].copy_from_slice(b"Sample");
        cell = [0; 16];
        cell[..8].copy_from_slice(&(backing.as_ptr() as usize).to_ne_bytes());
        assert_eq!(read_world_label(&cell).unwrap().text(), "Sample");
        cell[..8].copy_from_slice(&1_usize.to_ne_bytes());
        assert!(read_world_label(&cell).is_none());
    }

    #[test]
    fn both_world_formatter_returns_are_routed_without_consuming_other_labels() {
        let base = 0x1_4000_0000;
        assert!(is_world_token_return(base + 0xbb76ab, base));
        assert!(is_world_token_return(base + 0xbb7706, base));
        assert!(!is_world_token_return(base + 0xb1ebcc, base));
        assert!(!is_world_token_return(base - 1, base));
    }

    #[test]
    fn contextual_plugin_classifies_by_action_not_glyph() {
        assert_eq!(context_hotkey_action("INPUT_CONTEXT").map(|v| (v.0, v.2)), Some((0, 0x2011)));
        let hash = joaat("INPUT_VEH_EXIT");
        assert_eq!(context_hotkey_action(&format!("INPUTHC_0x{hash:08x}")).map(|v| (v.0, v.2)), Some((2, 0x2012)));
        assert!(context_hotkey_action("INPUT_CONTEXT,INPUT_ENTER").is_none());
        assert!(context_hotkey_action("INPUT_4").is_none());
    }

    #[test]
    fn extended_glyphs_get_read_without_inventing_unknown_slots() {
        let table = BTreeMap::new();
        let match_icon = |token| native_glyphs(token, &table, || 0, false).map(|icons| icons.glyphs[0]);
        assert_eq!(match_icon("INPUT_21"), Some(21));
        assert_eq!(match_icon("INPUT_40"), Some(40));
        assert_eq!(match_icon("~INPUT_94~"), Some(94));
        assert_eq!(match_icon("~INPUT_99~"), Some(99));
        assert_eq!(match_icon("~INPUT_101~"), None);
        assert_eq!(physical_glyphs(0x2e, |_| 0, || false), None);
        assert_eq!(match_icon("INPUT_77"), None);
        assert_eq!(match_icon("INPUT_99Other"), None);
    }

    #[test]
    fn named_icons_follow_physical_controls_and_preserve_composites() {
        let table = BTreeMap::from([(joaat("INPUT_MAP"), 0x4d), (joaat("INPUT_AIM"), 0x1001),
            (joaat("INPUT_ATTACK"), 0x1000), (FRONTEND_ACCEPT, 0x2007)]);
        let select = |token, key| native_glyphs(token, &table, || key, false)
            .map(|icons| icons.glyphs[..icons.count as usize].to_vec());
        assert_eq!(select("~INPUT_AIM,INPUT_ATTACK|PromptId=TEST~", 0), Some(vec![91, 90]));
        assert_eq!(select("INPUT_FRONTEND_ACCEPT", 0x0d), Some(vec![43]));
        assert_eq!(select("INPUT_FRONTEND_ACCEPT", 0x20), Some(vec![81]));
        assert_eq!(select("INPUT_FRONTEND_ACCEPT", 0), None);
        assert_eq!(select("INPUT_MAP,INPUT_UNKNOWN", 0), None);
    }

    #[test]
    fn the_titles_hashed_tokens_match_named_bindings_and_account_controls() {
        assert_eq!(joaat("INPUT_FRONTEND_ACCEPT"), FRONTEND_ACCEPT);
        assert_eq!(joaat("INPUT_FRONTEND_Y"), FRONTEND_Y);
        let table = BTreeMap::from([(FRONTEND_ACCEPT, 0x2007)]);
        let select = |token, account| native_glyphs(token, &table, || 0x0d, account)
            .map(|icons| icons.glyphs[0]);
        assert_eq!(select("INPUTHC_0xc7b5340a", false), Some(43));
        assert_eq!(select("~INPUTHC_0xc7b5340a|PromptStyle=1~", true), Some(81));
        assert_eq!(select("INPUTHC_0x7c0162c0", true), Some(80));
        assert_eq!(select("INPUTHC_0x7c0162c0", false), None);
        assert_eq!(select("INPUTHC_0xc7b5340az", true), None);
        assert_eq!(select("ACTIONHC_0xc7b5340a", true), Some(81));
        assert_eq!(select("ACTION_PLAYER_ACTION_FALLBACK", true), None);
    }

    #[test]
    fn indexed_hashed_action_uses_the_titles_hash_for_a_single_binding() {
        let (hash, code) = indexed_action("INPUTHC_0x0f39b3d4\t28").unwrap();
        let table = BTreeMap::from([(hash, u32::from_str_radix(code, 16).unwrap())]);
        let icons = native_glyphs("~INPUTHC_0x0f39b3d4|PromptStyle=1~", &table, || 0, false).unwrap();
        assert_eq!((icons.count, icons.glyphs[0]), (1, 5));
        assert!(indexed_action("INPUTHC_0x0f39b3d\t28").is_err());
    }

    #[test]
    fn runtime_binding_metadata_is_required_and_never_embedded() {
        assert!(binding_index(None).is_err());
        assert!(binding_index(Some("  ")).is_err());
        assert_eq!(binding_index(Some("synthetic-index")).unwrap(), "synthetic-index");
    }

    #[test]
    fn composite_groups_require_the_validated_native_sources() {
        // Handwritten interoperability cases, independent of local title data.
        let table = [
            ("INPUT_MOVE_LR", 0x2004), ("INPUT_MOVE_UD", 0x2005),
            ("INPUT_LOOK_LR", 0x100a), ("INPUT_LOOK_UD", 0x100b),
            ("INPUT_GAME_MENU_LEFT_AXIS_X", 0x2004), ("INPUT_GAME_MENU_LEFT_AXIS_Y", 0x2005),
            ("INPUT_GAME_MENU_LEFT", 0x25), ("INPUT_GAME_MENU_RIGHT", 0x27),
            ("INPUT_GAME_MENU_UP", 0x26), ("INPUT_GAME_MENU_DOWN", 0x28),
            ("INPUT_FRONTEND_NAV_LEFT", 0x25), ("INPUT_FRONTEND_NAV_RIGHT", 0x27),
            ("INPUT_FRONTEND_NAV_UP", 0x26), ("INPUT_FRONTEND_NAV_DOWN", 0x28),
        ].into_iter().map(|(name, code)| (joaat(name), code)).collect();
        let select = |token| native_glyphs(token, &table, || 0, false).map(|icons| icons.glyphs[0]);
        assert_eq!(select("~INPUTGROUP_MOVE~"), Some(17));
        assert_eq!(select("INPUTGROUP_LOOK|PromptStyle=1"), Some(29));
        assert_eq!(joaat("INPUTGROUP_GAME_MENU_LSTICK_ALL"), GAME_MENU_LSTICK_ALL);
        assert_eq!(joaat("INPUTGROUP_GAME_MENU_RSTICK_ALL"), GAME_MENU_RSTICK_ALL);
        assert_eq!(joaat("INPUTGROUP_GAME_MENU_TAB_LR_SECONDARY"), GAME_MENU_TAB_LR_SECONDARY);
        assert_eq!(select("INPUTGROUP_GAME_MENU_LSTICK_ALL"), Some(17));
        assert_eq!(select("INPUTHC_0xba10d06d"), Some(17));
        let mut table = table.clone();
        table.insert(joaat("INPUT_GAME_MENU_RIGHT_AXIS_X"), 0x100a);
        table.insert(joaat("INPUT_GAME_MENU_RIGHT_AXIS_Y"), 0x100b);
        let photo = native_glyphs("INPUTHC_0x91621d99", &table, || 0, false).unwrap();
        assert_eq!((photo.count, photo.glyphs[0]), (1, 29));
        table.remove(&joaat("INPUT_GAME_MENU_RIGHT_AXIS_X"));
        assert!(native_glyphs("INPUTHC_0x91621d99", &table, || 0, false).is_none());
        table.insert(joaat("INPUT_GAME_MENU_TAB_LEFT_SECONDARY"), 0x5a);
        table.insert(joaat("INPUT_GAME_MENU_TAB_RIGHT_SECONDARY"), 0x43);
        let zoom = native_glyphs("INPUTHC_0xf5139d55", &table, || 0, false).unwrap();
        assert_eq!((zoom.count, &zoom.glyphs[..2]), (2, &[98, 44][..]));
        assert_eq!(select("INPUTGROUP_GAME_MENU_ALL"), Some(8));
        assert_eq!(select("INPUTGROUP_FRONTEND_NAV_LR"), Some(10));
        assert_eq!(select("INPUTGROUP_FRONTEND_NAV_UD"), Some(11));
        assert_eq!(group_glyphs("INPUTGROUP_GAME_MENU_RSTICK_ALL", &BTreeMap::new()), None);
        assert_eq!(group_glyphs("INPUTGROUP_FRONTEND_MAP_ROTATE_ALL", &BTreeMap::new()), None);
        assert_eq!(select("INPUTGROUP_INVALID"), None);
    }

    #[test]
    fn indexed_prompt_groups_keep_member_order_or_use_a_matching_composite() {
        let table = BTreeMap::new();
        let glyphs = |group, codes| {
            token_glyphs("INPUTHC_0x81c1294d", &table, |_| 0, false, || false,
                |hash| (hash == 0x81c1294d).then_some((codes, group)))
                .map(|icons| icons.glyphs[..icons.count as usize].to_vec())
        };
        assert_eq!(glyphs(true, [0x51, 0x45, 0, 0, 0, 0]), Some(vec![97, 41]));
        assert_eq!(glyphs(true, [0x100b, 0x100a, 0, 0, 0, 0]), Some(vec![29]));
        assert_eq!(glyphs(true, [0x26, 0x28, 0x25, 0x27, 0, 0]), Some(vec![8]));
        assert_eq!(glyphs(false, [0x100b, 0x100a, 0, 0, 0, 0]), Some(vec![27, 28]));
        assert_eq!(glyphs(true, [0x3000, 0x45, 0, 0, 0, 0]), None);
    }

    #[test]
    fn armed_melee_prompt_uses_the_combo_only_in_the_matching_state() {
        let melee = joaat("INPUT_MELEE_ATTACK");
        let melee_hold = joaat("INPUT_MELEE_ATTACK_HOLD_ON");
        let attack = joaat("INPUT_ATTACK");
        let melee_fire = joaat("INPUT_MELEE_FIRE");
        let bindings = BTreeMap::from([(attack, 0x2010), (melee_fire, 0x2010)]);
        let glyphs = |token, standard, armed| {
            token_glyphs(token, &bindings, |_| 0, false, || armed, |hash| {
                let code = match hash {
                    hash if hash == melee => if standard { 0x200f } else { 0x1000 },
                    hash if hash == melee_hold && standard => 0x200f,
                    _ => return None,
                };
                Some(([code, 0, 0, 0, 0, 0], false))
            }).map(|icons| icons.glyphs[..icons.count as usize].to_vec())
        };
        assert_eq!(glyphs("INPUT_MELEE_ATTACK", true, true), Some(vec![94, 91, 90]));
        assert_eq!(glyphs("INPUTHC_0xc70bfbb8", true, true), Some(vec![94, 91, 90]));
        assert_eq!(glyphs("INPUT_MELEE_ATTACK", true, false), Some(vec![90]));
        assert_eq!(glyphs("INPUT_MELEE_ATTACK", false, false), Some(vec![90]));
        assert_eq!(glyphs("INPUT_ATTACK", true, true), Some(vec![90]));
        assert_eq!(glyphs("INPUT_MELEE_FIRE", true, true), Some(vec![90]));
    }

    #[test]
    fn frontend_direction_groups_draw_arrows_and_keyboard_axes() {
        let table = BTreeMap::new();
        let glyphs = |token| {
            token_glyphs(token, &table, |_| 0, false, || false, |hash| {
                let codes = match hash {
                    0x4629421b => [0x25, 0x27, 0x2004, 0, 0, 0],
                    0x5ab1e36c => [0x26, 0x28, 0x2005, 0, 0, 0],
                    0x2f132569 => [0x26, 0x28, 0x25, 0x27, 0x2005, 0x2004],
                    _ => return None,
                };
                Some((codes, true))
            }).map(|icons| icons.glyphs[..icons.count as usize].to_vec())
        };
        assert_eq!(glyphs("INPUTHC_0x4629421b"), Some(vec![10, 18]));
        assert_eq!(glyphs("INPUTHC_0x5ab1e36c"), Some(vec![11, 19]));
        assert_eq!(glyphs("INPUTHC_0x2f132569"), Some(vec![8, 17]));
    }

    #[test]
    fn meter_prompts_require_a_single_glyph_for_the_whole_action() {
        assert_eq!(std::mem::size_of::<InputSymbol>(), 4);
        assert_eq!(std::mem::offset_of!(MeterPrompt, count), 0x18);
        let sources = |hash| match hash {
            1 => Some(0x41),
            2 => Some(0x100a),
            3 => Some(0x100b),
            4 => Some(0x2006),
            5 => Some(0x200d),
            _ => None,
        };
        let glyph = |hashes| meter_glyph(hashes, sources, |_| b'X', || false);
        assert_eq!(glyph(&[1]), Some(14));
        assert_eq!(glyph(&[2, 3]), Some(29));
        assert_eq!(glyph(&[4]), None);
        assert_eq!(glyph(&[5]), Some(83));
        assert_eq!(glyph(&[1, 2]), None);
        assert_eq!(glyph(&[1, 101]), None);
        assert_eq!(glyph(&[]), None);
    }

    #[test]
    fn menu_option_prompt_reads_the_selected_native_key() {
        let bindings = BTreeMap::from([(joaat("INPUT_GAME_MENU_OPTION"), 0x200d)]);
        let glyph = |key| token_glyphs("INPUTHC_0xfbd7b3e6", &bindings,
            |code| { assert_eq!(code, 0x200d); key }, false, || false, |_| None)
            .map(|icons| icons.glyphs[0]);
        assert_eq!(glyph(b'X'), Some(83));
        assert_eq!(glyph(b'R'), Some(82));
    }
}
