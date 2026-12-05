//! Small bounded stream of script prompt descriptors. A prompt is not a confirmed gameplay state.
use std::{collections::BTreeMap, sync::{Mutex, OnceLock}};
use crate::context_hotkey::clock;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Route { Text, Meter }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Prompt { pub id: u32, pub route: Route, pub glyphs: [u16; 6] }
pub struct Action { pub name: String, pub family: String }
static ACTIONS: OnceLock<BTreeMap<u32, Action>> = OnceLock::new();
const SHOWN: usize = 8;
const TTL_MS: u64 = 1_400;
static ITEMS: Mutex<[Option<(Prompt,u64)>; SHOWN]> = Mutex::new([None; SHOWN]);

fn prompt_actions(catalog: Option<&BTreeMap<u32, crate::context_hotkey::ActionInfo>>, text: &str) -> BTreeMap<u32, Action> {
    let mut actions = BTreeMap::new();
    if let Some(catalog) = catalog {
        for (&id, info) in catalog {
            actions.insert(id, Action { name: info.name.clone(), family: info.category.clone() });
        }
    }
    actions.extend(text.lines().take(256).filter_map(|line| {
        let mut cells = line.splitn(3, '\t');
        let id = u32::from_str_radix(cells.next()?,16).ok()?;
        Some((id, Action { family: cells.next()?.to_owned(), name: cells.next()?.to_owned() }))
    }));
    actions
}

pub(crate) fn init() {
    let _ = ACTIONS.get_or_init(|| {
        // Ordinary item/drop prompts also carry live native keycaps. The
        // optional script list enriches metadata without restricting coverage.
        let text = crate::context_hotkey::package_root()
            .and_then(|p| std::fs::read_to_string(p.join("plugins/script-hud.tsv")).ok())
            .unwrap_or_default();
        prompt_actions(crate::context_hotkey::catalog(), &text)
    });
}
pub fn action(id: u32) -> Option<&'static Action> { ACTIONS.get()?.get(&id) }
pub fn observe(id: u32, route: Route, glyphs: &[u32]) {
    if id == 0 || (route == Route::Text && action(id).is_none()) { return; }
    let mut value = Prompt { id, route, glyphs: [0; 6] };
    for (to, &from) in value.glyphs.iter_mut().zip(glyphs) { *to = u16::try_from(from).unwrap_or(0); }
    let now = clock();
    // Only normalized IDs and resolved glyph IDs cross from the HUD thread. No game buffers are copied.
    let mut items = ITEMS.lock().unwrap_or_else(|e| e.into_inner());
    update(&mut items[..], value, now);
}
fn update(items: &mut [Option<(Prompt,u64)>], value: Prompt, now: u64) {
    let index = items.iter().position(|entry| entry.is_some_and(|(p,_)| p.id == value.id && p.route == value.route))
        .or_else(|| items.iter().enumerate().min_by_key(|(_, entry)| entry.map_or(0,|(_,last)|last)).map(|(i,_)|i));
    if let Some(i) = index { items[i] = Some((value,now)); }
}
fn recent<const N: usize>(items: [Option<(Prompt,u64)>;N], now: u64) -> [Option<Prompt>;N] {
    items.map(|entry| entry.filter(|(_, last)|now.saturating_sub(*last) <= TTL_MS).map(|(p,_)|p))
}
pub fn snapshot() -> [Option<Prompt>; SHOWN] { recent(*ITEMS.lock().unwrap_or_else(|e| e.into_inner()), clock()) }
pub(crate) fn clear() { *ITEMS.lock().unwrap_or_else(|e| e.into_inner()) = [None; SHOWN]; }

/// Only atlas IDs already resolved by the title-specific native keyboard path.
pub fn cap(id: u16) -> Option<&'static str> {
    Some(match id {
        4=>"Up",5=>"Down",6=>"Left",7=>"Right",8=>"Arrows",10=>"Left/Right",11=>"Up/Down",
        14=>"A",15=>"D",17=>"WASD",18=>"A/D",19=>"W/S",21=>"Wheel↑",22=>"Wheel↓",25=>"Mouse3",27=>"Mouse Y",28=>"Mouse X",29=>"Mouse",39=>"M",40=>"Ctrl",41=>"E",43=>"Enter",44=>"C",46=>"`",80=>"F",81=>"Space",82=>"R",83=>"X",84=>"Tab",87=>"G",90=>"Mouse1",91=>"Mouse2",92=>"W",93=>"S",94=>"Shift",96=>"L",97=>"Q",98=>"Z",99=>"Esc",100=>"Backspace",101=>"Delete",102=>"B",103=>"H",104=>"J",105=>"K",106=>"N",107=>"P",108=>"T",109=>"U",110=>"V",111=>"Y",112=>"Alt",113=>"I", _=>return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn item_metadata_is_kept_without_a_script_row_and_script_labels_take_priority() {
        let catalog = BTreeMap::from([
            (0xa9f2f468, crate::context_hotkey::ActionInfo {
                name: "放下".into(), category: "物品与环境互动".into(), caps: vec!["X".into()],
            }),
            (123, crate::context_hotkey::ActionInfo {
                name: "互动".into(), category: "环境".into(), caps: vec![],
            }),
        ]);
        let actions = prompt_actions(Some(&catalog), "0000007b\t器材\t开始一组\n");
        assert_eq!(actions[&0xa9f2f468].name, "放下");
        assert_eq!(actions[&0xa9f2f468].family, "物品与环境互动");
        assert_eq!(actions[&123].name, "开始一组");
        assert!(!actions.contains_key(&0x35fe20e3));
        let fallback = prompt_actions(Some(&catalog), "");
        assert_eq!(fallback[&0xa9f2f468].name, "放下");
        assert!(prompt_actions(None, "").is_empty());
    }

    #[test]
    fn observations_refresh_replace_and_expire_without_inventing_keys() {
        let mut items = [None; 2];
        let p = Prompt { id: 123, route: Route::Meter, glyphs: [90,91,0,0,0,0] };
        update(&mut items,p,2); update(&mut items,p,6);
        assert_eq!(recent(items,5), [Some(p),None]);
        assert_eq!(recent(items,1_407), [None,None]);
        assert_eq!(cap(90),Some("Mouse1"));
        assert_eq!(cap(65535),None);
    }
}
