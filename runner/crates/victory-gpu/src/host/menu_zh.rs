//! F1 display text. Identifiers, saved values and input processing stay unchanged.

use windows::Win32::{Foundation::{COLORREF, RECT}, Graphics::Gdi::*};
use windows::core::{PCWSTR, w};

pub(super) const CELL: (u32, u32) = (8, 18);

// Only our text is rasterised on the CPU. The existing menu upload still sends one picture
// on a repaint; there is no title-memory read, extra upload, or per-frame rasterisation.
pub(in crate::host) fn paint(lines: &[String], (width, height): (u32, u32), rim: u32, scale: u32,
                    colours: [&[u8]; 2], pitch: usize) -> Option<Vec<u8>> {
    paint_text(lines, (width, height), rim, scale, colours, pitch, (CELL.0, CELL.1, 16), false)
}

pub(in crate::host) fn paint_picker(lines: &[String], size: (u32, u32), rim: u32, scale: u32,
                    colours: [&[u8]; 2], pitch: usize, smooth: bool) -> Option<Vec<u8>> {
    // Rasterize at output pixels instead of scaling the small settings bitmap.
    paint_text(lines, size, rim, 1, colours, pitch, (12 * scale, victory_core::context_hotkey::LINE_H * scale, 24 * scale), smooth)
}

fn paint_text(lines: &[String], (width, height): (u32, u32), rim: u32, scale: u32,
              colours: [&[u8]; 2], pitch: usize, (cell_w, cell_h, font_px): (u32, u32, u32), smooth: bool) -> Option<Vec<u8>> {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32, biHeight: -(height as i32), biPlanes: 1,
            biBitCount: 32, biCompression: BI_RGB.0, ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: GDI objects belong to this repaint. The DIB and the string/advance arrays outlive
    // the drawing calls. GdiFlush makes the DIB readable, and the DC is released before its objects.
    unsafe {
        let dc = CreateCompatibleDC(None);
        if dc.is_invalid() { return None; }
        let mut bits = std::ptr::null_mut();
        let Ok(dib) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(dc);
            return None;
        };
        let font = CreateFontW(-(font_px as i32), 0, 0, 0, if smooth { 600 } else { 400 }, 0, 0, 0, GB2312_CHARSET,
            OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, if smooth { ANTIALIASED_QUALITY } else { NONANTIALIASED_QUALITY }, 0, w!("Microsoft YaHei"));
        let result = (|| {
            if bits.is_null() || font.is_invalid() || SelectObject(dc, dib.into()).is_invalid()
                || SelectObject(dc, font.into()).is_invalid() { return None; }
            let mut indices = [0u16; 3];
            if GetGlyphIndicesW(dc, w!("设置键"), 3, indices.as_mut_ptr(), GGI_MARK_NONEXISTING_GLYPHS) != 3
                || indices.contains(&0xffff) { return None; }
            let _ = SetBkMode(dc, TRANSPARENT);
            let _ = SetTextColor(dc, COLORREF(0x00ff_ffff));
            if !PatBlt(dc, 0, 0, width as i32, height as i32, BLACKNESS).as_bool() { return None; }
            let cols = (width - 2 * rim) / cell_w;
            for (row, line) in lines.iter().take(((height - 2 * rim) / cell_h) as usize).enumerate() {
                let line = clip(line, cols as usize);
                if line.is_empty() { continue; }
                let y = rim + row as u32 * cell_h;
                let mut text = Vec::with_capacity(line.len());
                let mut advance = Vec::with_capacity(line.len());
                for ch in line.chars() {
                    let advance_px = cell_w as i32 * if ch.is_ascii() { 1 } else { 2 };
                    text.push(if ch.len_utf16() == 1 { ch as u16 } else { b'?' as u16 });
                    advance.push(advance_px);
                }
                let rect = RECT { left: rim as i32, top: y as i32, right: (width - rim) as i32, bottom: (y + cell_h) as i32 };
                if !ExtTextOutW(dc, rim as i32, y as i32, ETO_CLIPPED, Some(&rect),
                    PCWSTR(text.as_ptr()), text.len() as u32, Some(advance.as_ptr())).as_bool() { return None; }
            }
            if !GdiFlush().as_bool() { return None; }
            let mask = std::slice::from_raw_parts(bits.cast::<u8>(), width as usize * height as usize * 4);
            let bytes = colours[0].len();
            let scale = scale as usize;
            let mut out = vec![0; pitch * height as usize * scale];
            for (y, row) in mask.chunks_exact(width as usize * 4).enumerate() {
                let start = y * pitch * scale;
                for (x, bgra) in row.chunks_exact(4).enumerate() {
                    let at = start + x * bytes * scale;
                    if smooth {
                        let alpha = u32::from(bgra[0]);
                        for (i, byte) in out[at..at+bytes].iter_mut().enumerate() {
                            *byte = ((u32::from(colours[0][i]) * (255-alpha) + u32::from(colours[1][i]) * alpha + 127) / 255) as u8;
                        }
                    } else {
                        let colour = colours[usize::from(bgra[0] >= 128)];
                        for cell in out[at..at + bytes * scale].chunks_exact_mut(bytes) { cell.copy_from_slice(colour); }
                    }
                }
                for i in 1..scale { out.copy_within(start..start + pitch, start + pitch * i); }
            }
            Some(out)
        })();
        let _ = DeleteDC(dc);
        let _ = DeleteObject(dib.into());
        if !font.is_invalid() { let _ = DeleteObject(font.into()); }
        result
    }
}

pub(super) fn text(s: &str) -> &str {
    match s {
        "WHAT LIMITS FPS (F2)" => "帧率瓶颈 (F2)",
        "FRAME GENERATION" => "帧生成倍率",
        "FRAME GEN TYPE" => "帧生成方式",
        "FRAME GEN PAUSED IN MOVIES" => "影片中暂停帧生成",
        "MFG UNLOCKER (MOD, RTX 20/30)" => "RTX 20/30 帧生成插件",
        "FORCE 3X ON RTX 40 (MOD)" => "RTX 40 强制 3 倍（插件）",
        "FRAME RATE CAP" => "帧率上限",
        "FPS AT THE TOP" => "左上角显示帧率",
        "STATS PANEL (F3)" => "性能面板 (F3)",
        "FULLSCREEN (NO BORDER)" => "无边框全屏",
        "CONTROLS" => "输入设备",
        "MOUSE CAPTURE" => "锁定鼠标",
        "MOUSE AND KEYBOARD" => "键鼠模拟手柄",
        "KEY BINDINGS" => "键鼠映射",
        "NATIVE KEY INTERACT" => "默认布局：通用互动",
        "NATIVE KEY VEHICLE" => "默认布局：上下车",
        "NATIVE KEY ALREADY IN USE" => "已被另一个热改动作使用",
        "NATIVE KEY SAVED" => "键位已保存",
        "VEHICLE AUTO-CENTER" => "载具镜头自动回中",
        "ENGLISH KEYBOARD" => "英文输入模式",
        "CONSOLE" => "主机模式",
        "SERIES X PICTURE" => "Series X 分辨率",
        "SERIES S PICTURE" => "Series S 分辨率",
        "STAGE TIMES (MS)" => "各阶段耗时 (ms)",
        "HDR10 OUTPUT" => "HDR10 输出",
        "HDR PAPER WHITE (NITS)" => "HDR 参考白亮度（尼特）",
        "HDR PICTURE" => "HDR 画面来源",
        "INTERFACE ON A WIDE PICTURE" => "超宽屏界面比例",
        "DLSS MODEL" => "DLSS 模型预设",
        "RAY RECONSTRUCTION" => "光线重建",
        "NEURAL RENDERING (OPTIONS PRIVATE)" => "神经渲染（试验）",
        "RAY RECONSTRUCTION MODEL" => "光线重建模型",
        "LIGHT ESTIMATE" => "间接光照估算",
        "GRAY SHADOW LIFT" => "暗部提亮",
        "NEUTRAL PROBE LIGHT" => "中性探针光照",
        "REFLECTION ESTIMATE" => "反射估算",
        "FOG CAP" => "雾效上限",
        "RAY TRACING (SLOW, BROKEN)" => "光追（慢且有缺陷）",
        "RAY TRACING NATIVE" => "原生光追",
        "RAY TRACING HARDWARE (RTX)" => "RTX 硬件光追",
        "RAY TRACING NATIVE: WALK MASK" => "原生光追遍历掩码",
        "RAY TRACING NATIVE: INSTANCE PLACES" => "原生光追实例布局",
        "REFLEX SLEEP AT FRAME START" => "Reflex 帧开始时等待",
        "WATER LIGHT" => "水面光照",
        "FACE RELOCATION AND HEAT HAZE" => "面部重定位和热浪特效",
        "EARLY DEPTH TEST" => "提前深度测试",
        "SKIP BIG COPY-BACKS" => "跳过大块数据回读",
        "SOFT VIEWS (NO CUT FREEZES)" => "软映射（防转场卡顿）",
        "TEXTURE NO WAIT" => "纹理免等待",
        "ALL TEXTURES BEFORE A BAKE" => "烘焙前等待全部纹理",
        "REPAINTED TEXTURES" => "重绘纹理",
        "RELAY (SPEED, TRIANGLES)" => "中继加速（可能错面）",
        "CARD STEPS" => "显卡处理阶段",
        "CARD STEPS MOST" => "显卡处理阶段上限",
        "PLACED READS (UNTESTED)" => "放置资源读取（未测试）",
        "PLACED ORDER (UNTESTED)" => "放置资源顺序（未测试）",
        "REFRESH SPANS" => "按范围刷新",
        "CONSTANTS AFTER PLACED COPIES" => "复制放置资源后更新常量",
        "NARROW GPU BARRIERS" => "缩小 GPU 同步范围",
        "INDIRECT BATCH" => "间接指令批处理",
        "TRIM LIST MEMORY (LONG PLAY)" => "回收命令列表内存",
        "TARGETS ONCE" => "每列表仅绑定一次目标",
        "CARD COMPARES FROM (KB)" => "显卡缓冲区比较下限 (KB)",
        "CONSTANTS HEAP IN PLACE" => "原位读取常量堆",
        "THIN LISTS" => "精简命令列表",
        "JOIN PARTS" => "合并命令段",
        "ASYNC SUBMIT (FRAME GEN WITHOUT THIN)" => "异步提交（不精简时的帧生成）",
        _ => values(s),
    }
}

fn values(s: &str) -> &str {
    match s {
        "OFF" => "关", "ON" => "开", "AUTO" => "自动", "NONE" => "无", "DEFAULT" => "默认",
        "QUALITY" => "质量", "BALANCED" => "均衡", "PERFORMANCE" => "性能", "ULTRA PERFORMANCE" => "极致性能",
        "DLAA (NATIVE)" => "DLAA（原生）", "6X (MOST)" => "6 倍（最高）",
        "FSR 3 (OLDER CARDS)" => "FSR 3（旧显卡）", "FSR 4 (EXPERIMENTAL)" => "FSR 4（试验）",
        "30 (THE GAME)" => "30（原设）", "KEYBOARD" => "键盘", "GAMEPAD" => "手柄",
        "DUALSENSE (NATIVE)" => "DualSense（原生）", "ENTER OPENS" => "回车打开", "PRESS A KEY" => "请按新键",
        "SERIES S (FASTER)" => "Series S（较快）", "1080P TO 1440P" => "1080p 升至 1440p",
        "1280X720 (THE GAME)" => "1280×720（原设）", "640X360 (FASTEST)" => "640×360（最快）",
        "COMPACT" => "简洁", "FULL" => "完整", "THE GAME RENDERS HDR" => "游戏渲染 HDR",
        "SDR PLACED IN HDR10" => "SDR 映射到 HDR10", "16:9 IN THE MIDDLE" => "居中 16:9", "STRETCHED" => "拉伸",
        "AUTO (BY MODE)" => "按档位自动", "F (NEWEST)" => "F（最新）", "0% (OFF)" => "0%（关）",
        "0 OFF" => "0（关）", "100% (MAX)" => "100%（最高）", "ON + BOOST" => "开 + 增强",
        "LEFT OUT" => "跳过", "RUN (SLOWER, SMEARS)" => "运行（较慢，可能残影）", "ON (HITCHES)" => "开（可能卡顿）",
        "EVERY FRAME" => "每帧", "EVERY 4 FRAMES" => "每 4 帧", "1 (OFF)" => "1（关）",
        "SAVE AND RESTART NOW" => "保存并立即重启", "SAVE FOR NEXT START" => "保存，下次启动生效",
        "PRELOAD SHADERS (RESTARTS THE GAME)" => "预加载着色器（会重启游戏）",
        "CLEAR SHADER CACHE (RESTARTS THE GAME)" => "清理着色器缓存（会重启游戏）",
        "RESET ALL TO PLAY DEFAULTS" => "恢复启动默认设置",
        "EXPORT SAVE (TO SAVES IN THE GAME FOLDER)" => "导出存档（游戏目录的 Saves）",
        "IMPORT SAVE (PICK FROM SAVES)" => "从 Saves 导入存档",
        "CLOSE" => "关闭菜单", "BACK TO THE SETTINGS" => "返回设置",
        "MOVE FORWARD" => "向前移动", "MOVE BACK" => "向后移动", "MOVE LEFT" => "向左移动", "MOVE RIGHT" => "向右移动",
        "RT (SHOOT, ACCELERATE)" => "RT（射击、加速）", "LT (AIM, BRAKE)" => "LT（瞄准、刹车）",
        "A (CONFIRM)" => "A（确认）", "B (BACK)" => "B（返回）", "Y (CAR IN OR OUT)" => "Y（上下车）",
        "LEFT STICK CLICK" => "按下左摇杆", "RIGHT STICK CLICK" => "按下右摇杆", "MENU" => "菜单键", "VIEW" => "视图键",
        "D-PAD UP" => "十字键上", "D-PAD DOWN" => "十字键下", "D-PAD LEFT" => "十字键左", "D-PAD RIGHT" => "十字键右",
        "MOUSE SENSITIVITY" => "鼠标灵敏度",
        "KEY: MENU (START)" => "按键：菜单", "KEY: VIEW (BACK)" => "按键：视图",
        "KEY: A" => "按键：A", "KEY: B" => "按键：B", "KEY: X" => "按键：X", "KEY: Y" => "按键：Y",
        "KEY: D-PAD UP" => "按键：十字键上", "KEY: D-PAD DOWN" => "按键：十字键下",
        "KEY: D-PAD LEFT" => "按键：十字键左", "KEY: D-PAD RIGHT" => "按键：十字键右",
        "KEY: LEFT BUMPER" => "按键：LB 左肩键", "KEY: RIGHT BUMPER" => "按键：RB 右肩键",
        "KEY: LEFT STICK PRESS" => "按键：按下左摇杆", "KEY: RIGHT STICK PRESS" => "按键：按下右摇杆",
        "KEY: LEFT TRIGGER" => "按键：LT 左扳机", "KEY: RIGHT TRIGGER" => "按键：RT 右扳机",
        "KEY: LEFT STICK UP" => "左摇杆向上", "KEY: LEFT STICK DOWN" => "左摇杆向下",
        "KEY: LEFT STICK LEFT" => "左摇杆向左", "KEY: LEFT STICK RIGHT" => "左摇杆向右",
        "KEY: RIGHT STICK UP" => "右摇杆向上", "KEY: RIGHT STICK DOWN" => "右摇杆向下",
        "KEY: RIGHT STICK LEFT" => "右摇杆向左", "KEY: RIGHT STICK RIGHT" => "右摇杆向右",
        _ => hints(s),
    }
}

fn hints(s: &str) -> &str {
    match s {
        "SETTINGS                       F1 OR ESC CLOSES" => "设置                     F1 / Esc 关闭",
        "SETTINGS       F1/ESC OR L3+R3 OR B/CIRCLE CLOSES" => "设置          F1 / Esc / L3+R3 / B / 圆圈关闭",
        "SETTINGS       F1/ESC OR B/CIRCLE CLOSES" => "设置                  F1 / Esc / B / 圆圈关闭",
        "UP/DOWN PICK  LEFT/RIGHT CHANGE  ENTER DOES IT" => "上下选择    左右调整    回车确认",
        "D-PAD/ARROWS PICK OR CHANGE   A/CROSS OR ENTER SELECTS" => "十字键或方向键调整    A / 叉键 / 回车确认",
        "KEY BINDINGS                      ESC GOES BACK" => "键鼠映射                      Esc 返回",
        "UP/DOWN PICK  ENTER, THEN A KEY OR MOUSE BUTTON" => "上下选择，回车后按键盘或鼠标按钮",
        "THE KEY OR MOUSE BUTTON PRESSED REPLACES THE LINE KEYS." => "按下的按键会替换当前映射。",
        "ESC CANCELS. LEFT/RIGHT CHANGES THE SENSITIVITY." => "Esc 取消，左右键调整灵敏度。",
        "SAVED TO BINDINGS.INI AND USED AT ONCE." => "写入 bindings.ini，立即生效。",
        "TURN ON MOUSE AND KEYBOARD AND RESTART FIRST" => "请先开启键鼠模拟手柄，再重启游戏。",
        "PRESS THE NEW KEY. ESC KEEPS THE OLD ONE" => "按下新键，Esc 保留原键。",
        "THAT KEY CANNOT BE USED" => "这个按键不可用。", "KEY NOT CHANGED" => "按键未改。",
        "COULD NOT SAVE BINDINGS.INI" => "无法保存 bindings.ini。",
        "* = CHANGED: APPLIES AT THE NEXT START UNLESS LIVE" => "* 表示已修改；未标即时的设置在下次启动生效。",
        "RESTART REQUIRED TO ENABLE FRAME GENERATION" => "需要重启才能开启帧生成。",
        "SAVED. APPLIES AT THE NEXT START" => "已保存，下次启动生效。",
        "SAVED. APPLIES WHEN VICTORY.EXE STARTS THE GAME" => "已保存，由 Victory 启动游戏时生效。",
        "SAVED. ON NOW" => "已保存，立即生效。", "SAVED, BUT THE RESTART FAILED" => "已保存，但自动重启失败。",
        "SAVED. START THE LAUNCHER AGAIN YOURSELF" => "已保存，请手动重新启动。",
        "NO FOLDER FOR THE SETTINGS FILE" => "找不到设置目录。", "COULD NOT SAVE THE SETTINGS FILE" => "无法保存设置文件。",
        "RESET. PLAY DEFAULTS AT THE NEXT START" => "已重置，下次启动使用默认设置。",
        "ENTER AGAIN: SAVE, CLOSE THE GAME AND PRELOAD" => "再按回车：保存设置，退出并预加载着色器。",
        "ENTER AGAIN: SAVE, CLOSE THE GAME AND CLEAR SHADERS" => "再按回车：保存设置，退出并清理着色器。",
        "ENTER AGAIN: IMPORT IT AND RESTART THE GAME" => "再按回车：导入存档并重启游戏。",
        "MAKES EVERY SHADER AHEAD, THEN STARTS THE GAME AGAIN." => "先预编译着色器，然后重新启动游戏。",
        "TAKES A WHILE: MAYBE A LONG TIME, DEPENDING ON HARDWARE." => "耗时取决于机器性能。",
        "A LATER UPDATE OF THIS BUILD MAY NEED A NEW PRELOAD." => "更新运行器后可能需要再次预加载。",
        "DELETES THE SHADERS AND PIPELINES MADE SO FAR AND RESTARTS." => "删除着色器和渲染管线缓存后重启。",
        "THE FIRST START AFTER IT MAY MISS PARTS OF THE PICTURE:" => "清理后的第一次运行可能缺一部分画面。",
        "START ONCE MORE, OR PRELOAD SHADERS. SAVES ARE KEPT." => "可再次启动或预加载着色器；存档不受影响。",
        "SAVES THESE SETTINGS AND STARTS THE GAME AGAIN WITH THEM." => "保存设置并使用这些设置重启。",
        "PROGRESS SINCE YOUR LAST GAME SAVE IS LOST." => "重启会丢失上次存档之后的进度。",
        "SAVES THESE SETTINGS FOR THE NEXT START. EACH CHANGE IS" => "保存设置供下次启动使用。",
        "SAVED AS YOU MAKE IT TOO: THIS ONLY MAKES SURE." => "每次调整也会自动保存。",
        "DELETES YOUR SAVED SETTINGS: THE LAUNCHER DEFAULTS COME" => "删除已保存的运行器设置。",
        "BACK AT THE NEXT START. YOUR GAME SAVES ARE KEPT." => "下次启动恢复默认值，游戏存档会保留。",
        "CLOSES THIS MENU. CHANGES ARE SAVED AS YOU MAKE THEM." => "关闭菜单，修改过的设置已自动保存。",
        "IMPORT SAVE                       ESC GOES BACK" => "导入存档                   Esc 返回",
        "IMPORT SAVE                 ESC OR B/CIRCLE GOES BACK" => "导入存档             Esc / B / 圆圈返回",
        "UP/DOWN PICK  ENTER TWICE IMPORTS IT" => "上下选择，按两次回车导入。",
        "UP/DOWN PICK   ENTER OR A/CROSS TWICE TO IMPORT" => "上下选择，按两次回车或确认键导入。",
        "NONE YET: PUT A SAVE ZIP INTO SAVES IN THE GAME FOLDER" => "暂无存档包，请把 ZIP 放到游戏目录的 Saves。",
        "THE SAVE ZIPS IN SAVES, IN THE GAME FOLDER, NEWEST FIRST." => "按时间倒序显示 Saves 中的存档压缩包。",
        "ENTER TWICE: THE GAME RESTARTS WITH THE SAVE PICKED." => "按两次回车，使用所选存档重启游戏。",
        "YOUR OLD SAVE IS ZIPPED INTO SAVES FIRST, SO IT IS KEPT." => "旧存档会先备份到 Saves。",
        "NOW: OFF" => "当前输出：HDR 关闭",
        "NOW: SDR. THIS DISPLAY IS NOT IN HDR (WINDOWS HDR OFF?)" => "当前输出 SDR；显示器未启用 Windows HDR。",
        "NOW: SDR. THE SWAP CHAIN REFUSED HDR10" => "当前输出 SDR；交换链拒绝 HDR10。",
        "NOW: SDR. THE WINDOW IS ON A DISPLAY NOT IN HDR" => "当前输出 SDR；窗口所在显示器未开 HDR。",
        "NOW: SDR, KEPT SO BY VICTORY_HDR_OUTPUT=SDR" => "当前输出 SDR；输出模式被指定为 SDR。",
        "ON: HDR10 FROM THE NEXT START, WITH WINDOWS HDR ON" => "打开 Windows HDR 后，HDR10 在下次启动生效。",
        "THE GAME RENDERS HDR ITSELF. WHITE IS FOR SDR PARTS" => "游戏渲染 HDR；参考白影响 SDR 元素。",
        "THE GAME RENDERS HDR, CONVERTED DOWN: WHITE IS SDR WHITE" => "游戏渲染 HDR，再转换输出为 SDR。",
        "THE GAME RENDERS SDR, PLACED AT WHITE" => "游戏渲染 SDR，按参考白亮度输出。",
        "THE GAME RENDERS SDR. WINDOWS HDR ON, THEN RESTART" => "游戏渲染 SDR；打开 Windows HDR 后请重启。",
        "THE GAME RENDERS SDR" => "游戏渲染 SDR。",
        "HDR10+ NEEDS PER-SCENE METADATA THE GAME DOES NOT MAKE" => "未提供 HDR10+ 所需的逐场景元数据。",
        _ => s,
    }
}

pub(super) fn width(s: &str) -> usize {
    s.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum()
}

pub(super) fn clip(s: &str, cap: usize) -> &str {
    let mut used = 0;
    for (at, c) in s.char_indices() {
        used += if c.is_ascii() { 1 } else { 2 };
        if used > cap { return &s[..at]; }
    }
    s
}

pub(super) fn phrase(s: &str) -> String {
    if let Some(t) = s.strip_prefix("NOW: HDR10, PEAK ")
        .and_then(|s| s.strip_suffix(" NITS"))
        .and_then(|s| s.split_once(" NITS, WHITE ")) {
        return format!("当前 HDR10：峰值 {} 尼特，参考白 {} 尼特", t.0, t.1);
    }
    if let Some(n) = s.strip_suffix(" IN SAVES").filter(|n| n.bytes().all(|b| b.is_ascii_digit())) {
        return format!("Saves 中有 {n} 个存档包");
    }
    if let Some(key) = s.strip_prefix("PRESS A KEY OR MOUSE BUTTON: ") {
        return format!("请按键盘或鼠标按钮：{}", text(key));
    }
    if let Some(value) = s.strip_prefix("MOUSE SENSITIVITY: ") {
        return format!("鼠标灵敏度：{value}");
    }
    text(s.trim()).to_owned()
}
