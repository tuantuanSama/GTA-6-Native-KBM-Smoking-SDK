use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetForegroundWindow};
use super::driver_seat::word;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WheelState { Closed, Weapons, Items, Open, Unknown }

const WIDTH: usize = 256;
const HEIGHT: usize = 104;
const WEAPONS: [u32;13] = [0x0000100,0x1e78d7c,0x1248900,0x1e79ffe,0x1e79ffe,0x0cc0330,0x3ffc334,0x06303f4,0x3e7c334,0x3e7d234,0x1259efc,0x1e79e3e,0x0208800];
const ITEMS: [u32;13] = [0x0000088,0x0ff008a,0x0c31fca,0x0c31fde,0x0ff1d6a,0x0ff1faa,0x0001eb8,0x3f7dafe,0x334cb6a,0x334c908,0x3f7c988,0x3f7cec8,0x120c008];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Tray { Closed, Equipment, Trunk, Radio }

pub(super) fn active_tray(base: usize) -> Option<Tray> { layer_tray(base, word) }

fn layer_open(base: usize, read: impl Fn(usize,usize)->Option<usize>) -> Option<bool> {
    layer_tray(base, read).map(|tray| tray != Tray::Closed)
}

fn layer_tray(base: usize, read: impl Fn(usize,usize)->Option<usize>) -> Option<Tray> {
    const WHEEL: usize = 0x2c790e9c;
    const HOST_PAGE: usize = 0x8d96deb4; // hud_quick_select_host
    const EQUIPMENT_PAGE: usize = 0x8a0c3ae7; // inventory_tray_combat_cross
    const TRUNK_PAGE: usize = 0x36dd2479; // inventory_tray_combat_cross_trunk
    const TRUNK_TRANSFER: usize = 0x8d2553ab; // inventory_tray_combat_cross_trunk_transfer_menu_open
    const RADIO_PAGE: usize = 0x9a00ef05; // inventory_audio_menu
    const RADIO_TRACKS: usize = 0x392e6ccb; // audio_menu_tracklist_subscreen
    let ptr = |at| read(at,8).filter(|p| (0x10000..=0x7fff_ffff_ffff).contains(p));
    let manager=ptr(base.checked_add(0x999abd8)?)?;
    let entries=ptr(manager+0x20)?;
    let mut high=read(manager+0x28,2)?;
    if high>2048 {return None}
    let mut low=0;
    while low<high {
        let mid=low+(high-low)/2;
        let entry=entries+mid*16;
        match read(entry,4)?.cmp(&WHEEL) {
            std::cmp::Ordering::Less=>low=mid+1,
            std::cmp::Ordering::Greater=>high=mid,
            std::cmp::Ordering::Equal=>{
                let layer=ptr(entry+8)?;
                if read(ptr(layer)?+0x28,8)? != base.checked_add(0x4df8430)? {return None}
                if read(layer+0x3a,1)? < 2 { return Some(Tray::Closed); }
                // The HUD layer stays active after the wheel closes. Examine
                // the stack's selected page, as the title does for other menus.
                let stack = ptr(layer + 0x20)?;
                let count = read(stack + 4, 4).filter(|n| (1..=64).contains(n))?;
                let entries = ptr(stack + 8)?;
                let active = ptr(entries + 8 * (count - 1))?;
                let page = read(active + 8, 4)?;
                if read(stack + 4, 4)? != count { return None; }
                return match page {
                    HOST_PAGE => Some(Tray::Closed),
                    EQUIPMENT_PAGE => Some(Tray::Equipment),
                    TRUNK_PAGE | TRUNK_TRANSFER => Some(Tray::Trunk),
                    RADIO_PAGE | RADIO_TRACKS => Some(Tray::Radio),
                    _ => None,
                };
            }
        }
    }
    Some(Tray::Closed)
}

pub(super) fn is_open(image: usize) -> bool {
    open_state(image) == Some(true)
}

pub(super) fn open_state(image: usize) -> Option<bool> {
    layer_open(image, word)
}

fn recognize(pixels: &[u32]) -> WheelState {
    if pixels.len()!=WIDTH*HEIGHT {return WheelState::Unknown}
    let mut ambiguous=false;
    for scale in [100, 96, 104, 92, 108, 88, 112] {
        for dy in -6..=6 {
            for dx in -3..=3 {
                let pixel = |x:i32,y:i32| {
                    let x=128+dx+x*scale/100;
                    let y=68+dy+y*scale/100;
                    let p=pixels[y as usize*WIDTH+x as usize];
                    ((p&255)+((p>>8)&255)*2+((p>>16)&255))/4
                };
                let left=pixel(-79,-13);
                let right=pixel(80,-13);
                let selected_left=left>175 && right<115;
                let selected_right=right>175 && left<115;
                if !selected_left && !selected_right {continue}
                let side=if selected_left{-1}else{1};
                // Flat corners of the active tab, with the adjacent inactive tab
                // and the empty strip immediately below both captions.
                if [(-76,-11),(-9,-10),(-77,12),(-10,13)].iter().any(|&(x,y)| {
                    pixel(-side*x,y)<165 || pixel(side*x,y)>125
                }) || pixel(side*74,20)>145 {continue}
                ambiguous=true;
                let score=|start:i32,pattern:&[u32;13],dark_ink:bool| {
                    let mut same=0;
                    let mut ink=0;
                    let mut found=0;
                    for (row,&bits) in pattern.iter().enumerate() {
                        for column in 0..26 {
                            let l=pixel(start+2*column, -11+2*row as i32);
                            let mark=if dark_ink {l<125} else {l>145};
                            let expected=bits & (1<<column)!=0;
                            same+=u32::from(mark==expected);
                            ink+=u32::from(expected);
                            found+=u32::from(mark && expected);
                        }
                    }
                    same*100 >= 338*76 && found*100>=ink*61
                };
                if score(-73,&WEAPONS,selected_left) && score(17,&ITEMS,selected_right) {
                    return if selected_left {WheelState::Weapons}else{WheelState::Items}
                }
            }
        }
    }
    if ambiguous {WheelState::Unknown} else {WheelState::Closed}
}

fn capture(hwnd: HWND) -> WheelState {
    let mut client=RECT::default();
    let mut origin=POINT::default();
    unsafe {
        if GetForegroundWindow()!=hwnd || GetClientRect(hwnd,&mut client)==0 ||
           ClientToScreen(hwnd,&mut origin)==0 || client.right<640 || client.bottom<360 {
            return WheelState::Unknown
        }
        let scale=(client.right as f32/1920.0).min(client.bottom as f32/1080.0);
        let w=(WIDTH as f32*scale).round() as i32;
        let h=(HEIGHT as f32*scale).round() as i32;
        let y=(client.bottom-(1080.0*scale).round() as i32)/2+(44.0*scale).round() as i32;
        let screen=GetDC(std::ptr::null_mut());
        if screen.is_null() {return WheelState::Unknown}
        let mem=CreateCompatibleDC(screen);
        let mut info=BITMAPINFO::default();
        info.bmiHeader.biSize=size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth=WIDTH as i32;
        info.bmiHeader.biHeight=-(HEIGHT as i32);
        info.bmiHeader.biPlanes=1;
        info.bmiHeader.biBitCount=32;
        let mut bits=std::ptr::null_mut();
        let bmp=CreateDIBSection(screen,&info,DIB_RGB_COLORS,&mut bits,std::ptr::null_mut(),0);
        let mut result=WheelState::Unknown;
        if !mem.is_null() && !bmp.is_null() && !bits.is_null() {
            let previous=SelectObject(mem,bmp);
            if !previous.is_null() && previous as isize != -1 {
                SetStretchBltMode(mem,COLORONCOLOR);
                if StretchBlt(mem,0,0,WIDTH as i32,HEIGHT as i32,screen,origin.x+(client.right-w)/2,origin.y+y,w,h,SRCCOPY)!=0
                   && GdiFlush()!=0 && GetForegroundWindow()==hwnd {
                    let pixels=std::slice::from_raw_parts(bits.cast::<u32>(),WIDTH*HEIGHT);
                    if pixels.iter().any(|p| p&0xffffff!=0) {result=recognize(pixels)}
                }
                SelectObject(mem,previous);
            }
        }
        if !bmp.is_null(){DeleteObject(bmp);}
        if !mem.is_null(){DeleteDC(mem);}
        ReleaseDC(std::ptr::null_mut(),screen);
        result
    }
}

pub(super) fn current(image:usize,window:usize)->WheelState {
    static CACHE:Mutex<Option<(usize,usize,Instant,WheelState)>>=Mutex::new(None);
    let mut cache=CACHE.lock().unwrap_or_else(|err|err.into_inner());
    if window==0 || unsafe{GetForegroundWindow()} as usize!=window{
        *cache=None;return WheelState::Unknown
    }
    let now=Instant::now();
    if let Some((base,hwnd,time,state))=*cache {
        if base==image && hwnd==window && now.duration_since(time)<Duration::from_millis(24) {return state}
    }
    let state=match open_state(image) {
        Some(false)=>WheelState::Closed,
        Some(true)=>match capture(window as HWND) {
            WheelState::Weapons => WheelState::Weapons,
            WheelState::Items => WheelState::Items,
            _ => WheelState::Open,
        },
        None=>WheelState::Unknown,
    };
    *cache=Some((image,window,now,state));
    state
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wheel_can_close_without_deactivating_its_hud_layer(){
        let pairs=[((0x999abd8,8),0x10000),((0x10020,8),0x20000),((0x10028,2),1),
            ((0x20000,4),0x2c790e9c),((0x20008,8),0x30000),((0x30000,8),0x40000),
            ((0x40028,8),0x4df8430),((0x3003a,1),2),((0x30020,8),0x50000),
            ((0x50004,4),2),((0x50008,8),0x60000),((0x60008,8),0x70000)];
        let state = |page| layer_open(0,|a,n| {
            if (a,n)==(0x70008,4) { page } else {
                pairs.iter().find(|(k,_)|*k==(a,n)).map(|x|x.1)
            }
        });
        assert_eq!(state(Some(0x8d96deb4)),Some(false));
        assert_eq!(state(Some(0x8a0c3ae7)),Some(true));
        assert_eq!(state(Some(0x9a00ef05)),Some(true));
        assert_eq!(state(Some(0x392e6ccb)),Some(true));
        assert_eq!(state(Some(0x12345678)),None);
        assert_eq!(state(None),None);
        assert_eq!(layer_open(0,|_,_|None),None);
        assert_eq!(recognize(&vec![0x203040;WIDTH*HEIGHT]),WheelState::Closed);
        assert_eq!(recognize(&[]),WheelState::Unknown);
    }
}
