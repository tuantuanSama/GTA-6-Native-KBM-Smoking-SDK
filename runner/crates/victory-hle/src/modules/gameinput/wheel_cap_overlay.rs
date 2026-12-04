use std::ptr::{null,null_mut};
use std::sync::{Arc,Mutex};
use std::sync::atomic::{AtomicBool,AtomicUsize,Ordering};
use std::thread;
use std::time::Duration;
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const MASK:[[u8;16];16]=[
    *b"0000000000000000",
    *b"0000037999500000",
    *b"0001affffffd4000",
    *b"000bfffedffff400",
    *b"008ffe40019ffe00",
    *b"00eff300000bff40",
    *b"04ffa00000035100",
    *b"06ff700000000000",
    *b"06ff700000000000",
    *b"04ffa00000023000",
    *b"00eff200000bfe40",
    *b"008ffd30008ffe00",
    *b"001cfffcbefff500",
    *b"0001affffffe5000",
    *b"00000389a9610000",
    *b"0000000000000000",
];

struct Worker { target: Arc<AtomicUsize>, stop: Arc<AtomicBool>, join:thread::JoinHandle<()> }
static WORKER:Mutex<Option<Worker>>=Mutex::new(None);
static PAINTED:AtomicBool=AtomicBool::new(false);
#[allow(dead_code)]
pub(super) fn painted()->bool { PAINTED.load(Ordering::Relaxed) }

pub(super) fn update(window:usize, open:bool) {
    let mut current=WORKER.lock().unwrap_or_else(|e|e.into_inner());
    if window==0 {
        if let Some(worker)=current.take() {
            worker.stop.store(true,Ordering::Release);
            let _=worker.join.join();
        }
        return;
    }
    let target=if open {window} else {0};
    if let Some(worker)=current.as_ref() {
        worker.target.store(target,Ordering::Release);
    } else if open {
        let window=Arc::new(AtomicUsize::new(target));
        let stop=Arc::new(AtomicBool::new(false));
        let (w,s)=(window.clone(),stop.clone());
        if let Ok(join)=thread::Builder::new().name("wheel-keycap".into()).spawn(move||render_loop(w,s)) {
            *current=Some(Worker{target:window,stop,join});
        }
    }
}

fn lum(rgb:u32)->i32 { (((rgb&255)+((rgb>>8)&255)*2+((rgb>>16)&255))/4) as i32 }
fn spread(a:u32,b:u32)->u32 {
    [0,8,16].into_iter().map(|s|((a>>s)&255).abs_diff((b>>s)&255)).max().unwrap_or(0)
}
fn ink_at(x:usize,y:usize)->u32 {
    let c=MASK[y][x];
    if c<=b'9' {(c-b'0') as u32} else {(c-b'a'+10) as u32}
}
fn mix(bg:u32,fg:u32,weight:u32)->u32 {
    let mut result=0xff000000;
    for s in [0,8,16] {
        let component=(((bg>>s)&255)*(15-weight)+((fg>>s)&255)*weight+7)/15;
        result|=component<<s;
    }
    result
}

// The reference cap is 30 px wide; the 16 px interior excludes every edge.
fn find_cap(sample:&impl Fn(i32,i32)->u32, existing:Option<(i32,i32,u32)>)->Option<(i32,i32,u32,u32)> {
    let verify=|cx:i32,cy:i32,ink:Option<u32>| {
        let p=|x,y|sample(cx+x,cy+y);
        let face=p(-10,-7);
        if face==u32::MAX || lum(face)<45 || spread(face,p(10,-7))>18 ||
           spread(face,p(-10,7))>18 || spread(face,p(10,7))>18 {return None}
        let bottom=p(0,13);
        if bottom==u32::MAX || lum(face)-lum(bottom)<20 {return None}
        if let Some(color)=ink {return Some((cx,cy,face,color))}
        let stroke=p(-3,0);
        let contrast=lum(face)-lum(stroke);
        let bar=|y| (y-1..=y+1).map(|v|lum(p(1,v))).min().unwrap_or(255);
        if contrast<32 || [-4,0,3].into_iter().any(|y|lum(face)-lum(p(-3,y))<contrast/2) ||
           lum(face)-bar(-1)<contrast/2 || lum(face)-bar(-5)<contrast/2 ||
           lum(p(3,3))-lum(stroke)<contrast/2 || lum(p(3,-3))-lum(stroke)<contrast/3 {return None}
        Some((cx,cy,face,stroke))
    };
    if let Some((x,y,color))=existing {
        if let Some(hit)=verify(x,y,Some(color)) {return Some(hit)}
    }
    for radius in 0_i32..=6 {
        for dx in -radius..=radius {for dy in -radius..=radius {
            if dx.abs().max(dy.abs())==radius {
                if let Some(hit)=verify(dx,dy,None) {return Some(hit)}
            }
        }}
    }
    None
}

#[derive(Clone,Copy,PartialEq,Eq)]
struct Patch {x:i32,y:i32,size:i32,bg:u32,fg:u32}

fn locate(hwnd:HWND, locked:Option<(i32,i32,u32)>)->Option<((i32,i32,u32),Patch)> {
    unsafe {
        if GetForegroundWindow()!=hwnd {return None}
        let mut rect=RECT::default();
        let mut origin=POINT::default();
        if GetClientRect(hwnd,&mut rect)==0 || ClientToScreen(hwnd,&mut origin)==0 || rect.right<640 || rect.bottom<360 {return None}
        let scale=(rect.right as f32/1920.0).min(rect.bottom as f32/1080.0);
        let px=|v:i32|(v as f32*scale).round() as i32;
        let center_x=origin.x+(rect.right-px(1920))/2+px(214);
        let center_y=origin.y+(rect.bottom-px(1080))/2+px(1034);
        let side=px(50).max(26);
        let half=side/2;
        let screen=GetDC(null_mut());
        if screen.is_null(){return None}
        let mem=CreateCompatibleDC(screen);
        let mut info=BITMAPINFO::default();
        info.bmiHeader.biSize=size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth=side;info.bmiHeader.biHeight=-side;
        info.bmiHeader.biPlanes=1;info.bmiHeader.biBitCount=32;
        let mut bits=null_mut();
        let bmp=CreateDIBSection(screen,&info,DIB_RGB_COLORS,&mut bits,null_mut(),0);
        let mut hit=None;
        if !mem.is_null() && !bmp.is_null() && !bits.is_null() {
            let old=SelectObject(mem,bmp);
            if !old.is_null() && old as isize != -1 {
                if BitBlt(mem,0,0,side,side,screen,center_x-half,center_y-half,SRCCOPY)!=0 && GdiFlush()!=0 {
                    let buf=std::slice::from_raw_parts(bits.cast::<u32>(),(side*side) as usize);
                    let sample=|x,y| {
                        let (sx,sy)=(half+px(x),half+px(y));
                        if sx<0||sy<0||sx>=side||sy>=side {u32::MAX} else {buf[(sy*side+sx) as usize]&0xffffff}
                    };
                    if let Some((x,y,bg,fg))=find_cap(&sample,locked) {
                        let size=px(16).max(6);
                        hit=Some(((x,y,fg),Patch{x:center_x+px(x)-size/2,y:center_y+px(y)-size/2,size,bg,fg}));
                    }
                }
                SelectObject(mem,old);
            }
        }
        if !bmp.is_null(){DeleteObject(bmp);}
        if !mem.is_null(){DeleteDC(mem);}
        ReleaseDC(null_mut(),screen);
        hit
    }
}

fn apply(window:HWND,patch:Patch)->bool {
    unsafe {
        let dc=GetDC(null_mut());
        if dc.is_null(){return false}
        let mem=CreateCompatibleDC(dc);
        let n=patch.size;
        let mut info=BITMAPINFO::default();
        info.bmiHeader.biSize=size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth=n;info.bmiHeader.biHeight=-n;
        info.bmiHeader.biPlanes=1;info.bmiHeader.biBitCount=32;
        let mut bits=null_mut();
        let bmp=CreateDIBSection(dc,&info,DIB_RGB_COLORS,&mut bits,null_mut(),0);
        let mut ok=false;
        if !bmp.is_null() && !mem.is_null() && !bits.is_null() {
            let old=SelectObject(mem,bmp);
            if !old.is_null() && old as isize != -1 {
                let pixels=std::slice::from_raw_parts_mut(bits.cast::<u32>(),(n*n) as usize);
                for y in 0..n {for x in 0..n {
                    pixels[(y*n+x) as usize]=mix(patch.bg,patch.fg,ink_at(((2*x+1)*8/n).min(15) as usize,((2*y+1)*8/n).min(15) as usize));
                }}
                let dest=POINT{x:patch.x,y:patch.y};
                let dims=windows_sys::Win32::Foundation::SIZE{cx:n,cy:n};
                let blend=BLENDFUNCTION{BlendOp:AC_SRC_OVER as u8,BlendFlags:0,SourceConstantAlpha:255,AlphaFormat:AC_SRC_ALPHA as u8};
                ok=UpdateLayeredWindow(window,dc,&dest,&dims,mem,&POINT::default(),0,&blend,ULW_ALPHA)!=0;
                SelectObject(mem,old);
            }
        }
        if !bmp.is_null(){DeleteObject(bmp);}
        if !mem.is_null(){DeleteDC(mem);}
        ReleaseDC(null_mut(),dc);
        ok
    }
}

fn render_loop(target:Arc<AtomicUsize>, stop:Arc<AtomicBool>) {
    #[link(name="user32")]
    unsafe extern "system" {fn SetThreadDpiAwarenessContext(context:isize)->isize;}
    // Coordinates returned by the foreground game and desktop capture must use physical pixels.
    unsafe {SetThreadDpiAwarenessContext(-4);}
    let class:[u16;7]=[83,84,65,84,73,67,0];
    let window=unsafe{CreateWindowExW(WS_EX_NOACTIVATE|WS_EX_TOOLWINDOW|WS_EX_LAYERED|WS_EX_TRANSPARENT|WS_EX_TOPMOST,
                                      class.as_ptr(),null(),WS_POPUP,0,0,1,1,null_mut(),null_mut(),null_mut(),null())};
    if window.is_null(){return}
    let mut locked=None;
    let mut previous=None;
    let mut last_target=0;
    while !stop.load(Ordering::Acquire) {
        let visible=target.load(Ordering::Acquire);
        if visible!=last_target {locked=None;last_target=visible;}
        let next=if visible==0 {None} else {locate(visible as HWND,locked)};
        if let Some((key,patch))=next {
            if previous!=Some(patch) && apply(window,patch) {
                unsafe{SetWindowPos(window,HWND_TOPMOST,0,0,0,0,SWP_NOACTIVATE|SWP_NOSIZE|SWP_NOMOVE|SWP_SHOWWINDOW);}
                previous=Some(patch);locked=Some(key);PAINTED.store(true,Ordering::Release);
            }
        } else {
            if previous.take().is_some() {unsafe{ShowWindow(window,SW_HIDE);}}
            PAINTED.store(false,Ordering::Release);locked=None;
        }
        unsafe {
            let mut msg=MSG::default();
            while PeekMessageW(&mut msg,window,0,0,PM_REMOVE)!=0 {TranslateMessage(&msg);DispatchMessageW(&msg);}
        }
        thread::sleep(Duration::from_millis(32));
    }
    unsafe{DestroyWindow(window);}
    PAINTED.store(false,Ordering::Release);
}

