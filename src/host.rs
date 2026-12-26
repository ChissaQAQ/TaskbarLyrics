use crate::{
    config::{Config, home},
    desktop, flyout, menu,
};
use crate::{
    media::{Command, FlyoutLine, FlyoutMeta, Listener},
    view::{LINE_MS, Surface},
};
use std::{
    io::{Error, Result},
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    System::Threading::CreateMutexW,
    UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        Media::{timeBeginPeriod, timeEndPeriod},
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::w,
};

unsafe extern "system" fn procedure(h: HWND, m: u32, a: WPARAM, b: LPARAM) -> LRESULT {
    unsafe {
        match m {
            desktop::ICON_MSG => {
                PostMessageW(h, desktop::ICON_MSG + 1, a, b);
                0
            }
            WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
            WM_CLOSE => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(h, m, a, b),
        }
    }
}

// 复用一张自上而下的预乘 BGRA 位图。仅销毁实验进程创建的对象。
pub(crate) struct Layer {
    pub(crate) hwnd: HWND,
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    data: *mut u32,
    size: SIZE,
}
impl Drop for Layer {
    fn drop(&mut self) {
        unsafe {
            if !self.old.is_null() {
                SelectObject(self.dc, self.old);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            if !self.dc.is_null() {
                DeleteDC(self.dc);
            }
            if IsWindow(self.hwnd) != 0 {
                DestroyWindow(self.hwnd);
            }
        }
    }
}
impl Layer {
    pub(crate) fn new(
        parent: HWND,
        locked: bool,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        popup: bool,
    ) -> Result<Self> {
        let (class, proc): (
            *const u16,
            unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
        ) = if popup {
            (w!("LyricsCpuiMenu"), menu::procedure)
        } else {
            (w!("TaskbarLyricsOverlay"), procedure)
        };
        Self::new_custom(parent, locked, x, y, cx, cy, class, proc, popup)
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new_custom(
        parent: HWND,
        locked: bool,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        class: *const u16,
        proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
        popup: bool,
    ) -> Result<Self> {
        unsafe {
            let module = GetModuleHandleW(null());
            let wc = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: module,
                lpszClassName: class,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                ..Default::default()
            };
            if RegisterClassW(&wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                return Err(Error::last_os_error());
            }
            let ex = WS_EX_LAYERED
                | WS_EX_TOOLWINDOW
                | if popup { 0 } else { WS_EX_NOACTIVATE }
                | if locked { WS_EX_TRANSPARENT } else { 0 };
            let style = if parent.is_null() { WS_POPUP } else { WS_CHILD };
            let hwnd = CreateWindowExW(
                ex,
                class,
                w!("任务栏歌词"),
                style,
                x,
                y,
                cx,
                cy,
                parent,
                null_mut(),
                module,
                null(),
            );
            if hwnd.is_null() {
                return Err(Error::last_os_error());
            }
            let mut layer = Self {
                hwnd,
                dc: CreateCompatibleDC(null_mut()),
                bitmap: null_mut(),
                old: null_mut(),
                data: null_mut(),
                size: SIZE { cx, cy },
            };
            if layer.dc.is_null() {
                return Err(Error::last_os_error());
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as _,
                    biWidth: cx,
                    biHeight: -cy,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut buf = null_mut();
            layer.bitmap =
                CreateDIBSection(layer.dc, &info, DIB_RGB_COLORS, &mut buf, null_mut(), 0);
            if layer.bitmap.is_null() || buf.is_null() {
                return Err(Error::last_os_error());
            }
            layer.data = buf.cast();
            layer.old = SelectObject(layer.dc, layer.bitmap);
            if layer.old.is_null() {
                return Err(Error::last_os_error());
            }
            Ok(layer)
        }
    }
    fn present(&self, pixels: &[u32], width: i32) -> Result<()> {
        self.present_alpha(pixels, width, 255)
    }
    pub(crate) fn present_alpha(&self, pixels: &[u32], width: i32, alpha: u8) -> Result<()> {
        if pixels.len() != (self.size.cx * self.size.cy) as usize {
            return Err(Error::other("CPUI pixel size mismatch"));
        }
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: alpha,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), self.data, pixels.len());
            if UpdateLayeredWindow(
                self.hwnd,
                null_mut(),
                null(),
                &SIZE {
                    cx: width,
                    cy: self.size.cy,
                },
                self.dc,
                &POINT::default(),
                0,
                &blend,
                ULW_ALPHA,
            ) == 0
            {
                return Err(Error::last_os_error());
            }
        }
        Ok(())
    }
}

fn demo_flyout(v: &crate::view::Lyrics, favorite: bool) -> (FlyoutMeta, Vec<FlyoutLine>) {
    let lines_raw = [
        crate::view::TOP,
        crate::view::NEXT,
        "风吹过海面，把远方的光送到你身旁",
        "在清晨相遇",
    ];
    let lyrics: Vec<_> = lines_raw
        .iter()
        .enumerate()
        .map(|(i, &t)| FlyoutLine {
            ms: i as u64 * LINE_MS,
            text: t.into(),
            sub: String::new(),
            words: vec![],
        })
        .collect();
    let active = Some((v.song_position / LINE_MS) as usize % lines_raw.len());
    let meta = FlyoutMeta {
        has_session: true,
        source: "任务栏歌词 · 演示".into(),
        playing: !v.paused,
        title: v.title.clone(),
        artist: v.artist.clone(),
        album: "演示专辑".into(),
        position_ms: v.song_position,
        duration_ms: v.song_duration,
        shuffle: false,
        shuffle_enabled: false,
        repeat: crate::media::RepeatMode::List,
        repeat_enabled: false,
        favorite_enabled: true,
        favorite: Some(favorite),
        active_line: active,
        line_elapsed: v.elapsed,
        lyrics_rev: 1,
        cover_rev: 0,
        online_enabled: false,
    };
    (meta, lyrics)
}
fn hit(x: f32, buttons: Option<(f32, usize)>) -> Option<usize> {
    let (start, count) = buttons?;
    if count == 0 {
        return None;
    }
    let dx = x - start;
    let total = 26. * count as f32;
    (0.0..total)
        .contains(&dx)
        .then_some(((dx / 26.) as usize).min(count - 1))
}
fn hit_progress(px: f32, py: f32, rail: Option<cpui::Rect>, h: f32) -> Option<f32> {
    let r = rail?;
    if r.w <= 1.
        || py < (r.y - 5.).max(h - 9.)
        || py > h + 2.
        || px < r.x - 4.
        || px > r.x + r.w + 4.
    {
        return None;
    }
    Some(((px - r.x) / r.w).clamp(0., 1.))
}
fn anchor(start: i32, end: i32, width: i32, align: &str) -> i32 {
    match align {
        "right" => end - width,
        "center" => start + (end - start - width) / 2,
        _ => start,
    }
}
// 手动模式保留拖动时的锚点，短句改变宽度时避免窗口左右漂移。
fn manual_left(cfg: &Config, bounds: (i32, i32), width: i32) -> i32 {
    let (l, r) = bounds;
    let floating = cfg.mode == "floating";
    let (x, center) = if floating {
        (cfg.float_x, cfg.float_cx)
    } else {
        (cfg.x_offset, cfg.x_center)
    };
    let custom = || {
        if cfg.text_align == "center" || x.is_none() {
            center.map(|v| v.saturating_sub(width / 2)).or(x)
        } else {
            x
        }
    };
    let pos = if floating {
        custom().unwrap_or(l + (r - l - width) / 2)
    } else {
        match cfg.position.as_str() {
            "left" => l,
            "right" => r - width - 8,
            "center" => l + (r - l - width) / 2,
            "custom" => custom().unwrap_or(r - width - 260),
            _ => r - width - 260,
        }
    };
    pos.clamp(l, (r - width).max(l))
}
pub fn check() {
    let mut cfg = Config {
        mode: "taskbar".into(),
        text_align: "center".into(),
        x_center: Some(430),
        ..Config::default()
    };
    for w in [68, 152, 280, 328] {
        assert_eq!(manual_left(&cfg, (0, 1200), w) + w / 2, 430)
    }
    cfg.position = "right".into();
    for w in [80, 280, 420] {
        assert_eq!(manual_left(&cfg, (0, 1920), w) + w, 1912);
    }
    cfg.mode = "floating".into();
    cfg.float_cx = Some(-900);
    assert_eq!(manual_left(&cfg, (-1920, 0), 200), -1000);
    cfg.text_align = "left".into();
    cfg.float_x = Some(-250);
    assert_eq!(manual_left(&cfg, (-1920, 0), 100), -250);
    assert_eq!(anchor(100, 420, 200, "right"), 220);
    assert_eq!(anchor(100, 420, 200, "center"), 160);
    assert_eq!(hit(184., Some((168., 3))), Some(0));
    assert_eq!(hit(246., Some((168., 3))), None);
    assert_eq!(hit(222., Some((168., 3))), Some(2));
    assert_eq!(hit(246., Some((168., 4))), Some(3));
    assert_eq!(hit(272., Some((168., 4))), None);
    let rail = Some(cpui::Rect::new(6., 44.5, 268., 2.));
    assert_eq!(hit_progress(140., 24., rail, 48.), None);
    assert!((hit_progress(140., 45., rail, 48.).unwrap() - 0.5).abs() < 0.01);
    assert_eq!(hit_progress(2., 45., rail, 48.), Some(0.));
    assert_eq!(hit_progress(278., 45., rail, 48.), Some(1.));
    let mut s = Surface::new(280, 48, 1.);
    s.app.light = true;
    s.app.set(
        "んなふうに きみとは終われない",
        "和你不会就这样结束",
        3000,
        vec![],
    );
    s.app.song_duration = 200_000;
    s.app.song_position = 100_000;
    s.draw_at(0);
    let r = s.app.progress_rail.expect("progress rail rendered");
    let frame = s.pixels();
    let row = (r.y + r.h * 0.5) as usize * 280;
    let filled_a = frame[row + 50] >> 24;
    let track_a = frame[row + 220] >> 24;
    assert!(
        filled_a > track_a && track_a >= 75,
        "progress bar alpha {filled_a} vs {track_a}"
    );
    s.app.cfg.progress_track_opacity = 70;
    s.draw_at(8);
    let louder_track_a = s.pixels()[row + 220] >> 24;
    assert!(louder_track_a > track_a);
    s.app.cfg.progress_color_mode = "custom".into();
    s.app.cfg.progress_color = "#0067C0".into();
    s.app.cfg.progress_track_color = "#888888CC".into();
    s.draw_at(12);
    let custom_fill = s.pixels()[row + 50];
    let custom_track_a = s.pixels()[row + 220] >> 24;
    assert!((custom_fill & 0xff) > ((custom_fill >> 16) & 0xff) && custom_track_a >= 180);
    s.app.cfg.show_progress = false;
    s.draw_at(16);
    assert!(s.app.progress_rail.is_none());
    assert_eq!(
        desktop::gap(1200, vec![(0, 100), (450, 750), (1100, 1200)], true),
        Some((756, 1094))
    );
    assert_eq!(desktop::gap(300, vec![(0, 280)], false), None);
}
pub fn run(args: &[String]) -> Result<()> {
    let probe = args.iter().any(|s| s == "--probe");
    let demo = args.iter().any(|s| s == "--demo");
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let mut mutex = null_mut();
    if !probe && !demo {
        unsafe {
            mutex = CreateMutexW(null(), 1, w!("Local\\TaskbarLyrics.SingleInstance"));
            if mutex.is_null() {
                return Err(Error::last_os_error());
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                CloseHandle(mutex);
                desktop::panel("--settings");
                return Ok(());
            }
        }
    }
    if !probe && !demo {
        crate::history::migrate()?;
    }
    let exit_event = if probe || demo {
        None
    } else {
        crate::update::ExitEvent::open().ok()
    };
    let mut hidden = false;
    let mut resume = crate::media::Resume::default();
    let result = loop {
        match session(
            args,
            probe,
            demo,
            &mut hidden,
            &mut resume,
            exit_event.as_ref(),
        ) {
            Ok(true) => continue,
            Ok(false) => break Ok(()),
            Err(e) => break Err(e),
        }
    };
    if !mutex.is_null() {
        unsafe {
            windows_sys::Win32::System::Threading::ReleaseMutex(mutex);
            CloseHandle(mutex);
        }
    }
    result
}
fn session(
    args: &[String],
    probe: bool,
    demo: bool,
    hidden: &mut bool,
    resume: &mut crate::media::Resume,
    exit_event: Option<&crate::update::ExitEvent>,
) -> Result<bool> {
    let has = |s: &str| args.iter().any(|a| a == s);
    let get = |s: &str| args.windows(2).find(|p| p[0] == s).map(|p| p[1].as_str());
    let transient = probe || demo;
    let mut cfg = if transient {
        Config::default()
    } else {
        Config::load()
    };
    if transient {
        cfg.mode = "floating".into();
        cfg.fixed_width = true;
        cfg.online = false;
        cfg.auto_position = false;
    }
    if has("--taskbar") {
        cfg.mode = "taskbar".into();
        cfg.auto_position = false;
    }
    if has("--floating") {
        cfg.mode = "floating".into()
    }
    if has("--right") {
        cfg.text_align = "right".into();
        cfg.auto_align = "right".into();
        cfg.position = "right".into();
    }
    if let Some(x) = get("--x").and_then(|v| v.parse::<i32>().ok()) {
        cfg.x_offset = Some(x);
        cfg.float_x = Some(x);
        cfg.float_cx = None;
        cfg.x_center = None;
        cfg.position = "custom".into();
        cfg.auto_position = false;
    }
    if let Some(n) = get("--width").and_then(|s| s.parse::<i32>().ok()) {
        cfg.width = n.clamp(100, 2000);
        cfg.fixed_width = true
    }
    if let Some(i) = get("--monitor").and_then(|v| v.parse::<i32>().ok()) {
        cfg.monitor = i.clamp(0, 15)
    }
    let taskbar = cfg.mode == "taskbar";
    let locked = probe || has("--locked") || cfg.locked;
    let timeout = get("--seconds")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0);
    let timeout = if probe || has("--locked") {
        if timeout == 0 { 60 } else { timeout.min(600) }
    } else {
        timeout
    };
    // 限时验收通过窗口内部状态展示悬停，不移动真实光标，也不计入听歌历史。
    let preview = !transient && has("--locked") && has("--motion-probe") && has("--seconds");
    if preview {
        cfg.online = false;
        cfg.show_guide = false;
        cfg.update_check = false;
    }
    let auto = taskbar && (cfg.auto_position || has("--auto"));
    let stamp = || {
        std::fs::metadata(home().join("config.json"))
            .and_then(|m| m.modified())
            .ok()
    };
    let mut modified = stamp();
    if cfg.update_check {
        let _ = crate::update::check(false);
    }
    unsafe {
        let mut tray = desktop::taskbar(cfg.monitor);
        if tray.is_null() && !probe {
            tray = desktop::taskbar(0)
        }
        if taskbar && tray.is_null() {
            if !transient {
                std::thread::sleep(Duration::from_millis(1200));
                return Ok(true);
            }
            return Err(Error::other("taskbar unavailable"));
        }
        let scale = if tray.is_null() {
            GetDpiForSystem()
        } else {
            GetDpiForWindow(tray)
        }
        .max(96) as f32
            / 96.;
        let mut rect = RECT::default();
        let ok = if taskbar {
            GetClientRect(tray, &mut rect)
        } else {
            let monitor = if let (Some(x), Some(y)) = (cfg.float_cx.or(cfg.float_x), cfg.float_y) {
                MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST)
            } else {
                MonitorFromWindow(tray, MONITOR_DEFAULTTOPRIMARY)
            };
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as _,
                ..Default::default()
            };
            let result = GetMonitorInfoW(monitor, &mut info);
            rect = info.rcWork;
            result
        };
        if ok == 0 {
            return Err(Error::last_os_error());
        }
        let cy = if taskbar {
            rect.bottom
        } else {
            (48. * scale).round() as i32
        };
        let cx = ((cfg.width as f32 * scale).round() as i32
            + if cfg.show_cover && !demo { cy } else { 0 }
            + if cfg.show_controls && !transient {
                (122. * scale).round() as i32
            } else {
                0
            })
        .min(rect.right - rect.left);
        if cx < 1 || !(18..=256).contains(&cy) {
            return Err(Error::other("unsupported taskbar size"));
        }
        let mut x = manual_left(&cfg, (rect.left, rect.right), cx);
        let mut y = if taskbar {
            0
        } else {
            cfg.float_y
                .unwrap_or(rect.bottom - cy - 24)
                .clamp(rect.top, rect.bottom - cy)
        };
        let layer = Layer::new(
            if taskbar { tray } else { null_mut() },
            locked,
            x,
            y,
            cx,
            cy,
            false,
        )?;
        let hwnd = layer.hwnd;
        let mut icon = if !transient {
            desktop::Icon::new(hwnd)
        } else {
            None
        };
        if icon.is_none() && locked && !transient && timeout == 0 {
            return Err(Error::other("tray icon unavailable"));
        }
        let mut watcher = auto.then(|| {
            desktop::watch(
                tray,
                hwnd,
                cfg.auto_side == "right",
                (cfg.width as f32 * scale).round() as i32,
            )
        });
        let mut last_gap = Instant::now();
        let mut renewals = 0;
        let mut space = if auto { None } else { Some((x, x + cx)) };
        let mut surface = Surface::configured(cx as _, cy as _, scale, cfg.clone());
        let mut listener =
            (!demo).then(|| Listener::new(cfg.clone(), probe || preview, std::mem::take(resume)));
        surface.app.panel = !taskbar;
        surface.app.fill = auto;
        surface.app.light = desktop::light();
        if demo {
            surface.app.cfg.show_cover = false;
            surface.app.title = "晚风穿过长街".into();
            surface.app.artist = "任务栏歌词 · 演示".into();
        } else if cfg.show_guide {
            surface.app.set(
                "任务栏歌词已就绪",
                "右键打开设置，在「歌词」中开启在线搜索",
                0,
                vec![],
            );
        } else {
            surface
                .app
                .set("等待系统媒体会话", "右键打开设置或使用托盘菜单", 0, vec![]);
        }
        let start = Instant::now();
        let mut last = start;
        let mut deadline = start;
        let mut next_check = start;
        let mut msg = MSG::default();
        let exercise = probe && demo && has("--motion-probe");
        let mut effects = 0u64;
        let mut frames = 0u64;
        let mut animated = 0;
        let mut animation = Duration::ZERO;
        let mut popup: Option<menu::Popup> = None;
        let mut card: Option<flyout::Popup> = None;
        let mut card_blur_in_bar: Option<Instant> = None;
        let mut demo_favorite = true;
        let mut pressed = None;
        let mut drag: Option<(POINT, i32, i32, bool)> = None;
        let mut seeking: Option<f32> = None;
        let mut high_resolution = false;
        let mut restart = false;
        let mut fullscreen = false;
        let mut shown = false;
        let mut drawn_width = cx;
        let order = if taskbar { HWND_TOP } else { HWND_TOPMOST };
        'run: loop {
            if timeout > 0 && start.elapsed().as_secs() >= timeout {
                break;
            }
            if IsWindow(hwnd) == 0 {
                restart = !transient;
                break;
            }
            let v = &mut surface.app;
            let mut dirty = frames == 0;
            if Instant::now() >= next_check {
                if exit_event.is_some_and(|e| e.signaled()) {
                    break;
                }
                next_check = Instant::now() + Duration::from_millis(650);
                if !transient && stamp() != modified {
                    let current = stamp();
                    let next = Config::load();
                    // 偏移和第二行都在原会话内更新，保留播放进度。
                    if next
                        != (Config {
                            offset_ms: next.offset_ms,
                            second_line: next.second_line.clone(),
                            ..cfg.clone()
                        })
                    {
                        restart = true;
                        break;
                    }
                    modified = current;
                    cfg.offset_ms = next.offset_ms;
                    cfg.second_line = next.second_line;
                    popup = None;
                    if let Some(l) = &mut listener {
                        l.set_global_offset(cfg.offset_ms);
                        l.set_second_line(&cfg.second_line);
                    }
                    dirty = true;
                }
                fullscreen = !probe && cfg.hide_on_fullscreen && desktop::full(hwnd);
                if fullscreen || *hidden {
                    card = None;
                }
                if let Some(ic) = &mut icon {
                    ic.tooltip(&v.title, &v.artist, locked)
                }
                if auto && last_gap.elapsed().as_secs() >= 15 && renewals < 3 {
                    watcher = Some(desktop::watch(
                        tray,
                        hwnd,
                        cfg.auto_side == "right",
                        (cfg.width as f32 * scale).round() as i32,
                    ));
                    renewals += 1;
                    last_gap = Instant::now();
                }
                let light = desktop::light();
                dirty |= light != v.light;
                v.light = light;
                let mut r = RECT::default();
                if !transient
                    && taskbar
                    && ((!desktop::taskbar(cfg.monitor).is_null()
                        && tray != desktop::taskbar(cfg.monitor))
                        || GetClientRect(tray, &mut r) == 0
                        || r.right != rect.right
                        || r.bottom != rect.bottom
                        || GetDpiForWindow(tray) as f32 != 96. * scale)
                {
                    restart = true;
                    break;
                }
            }
            if let Some(rx) = &watcher {
                while let Ok(s) = rx.try_recv() {
                    dirty |= s != space;
                    last_gap = Instant::now();
                    space = s
                }
                if let Some((a, b)) = space {
                    v.limit = (b - a) as f32 / scale;
                }
            }
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    break 'run;
                }
                if let Some(c) = card.as_mut().filter(|c| c.hwnd() == msg.hwnd) {
                    if let Some(action) = c.event(&msg) {
                        match action {
                            flyout::Action::Close => {
                                if msg.message == flyout::CANCEL {
                                    let mut pt = POINT::default();
                                    let mut wr = RECT::default();
                                    if GetCursorPos(&mut pt) != 0
                                        && GetWindowRect(hwnd, &mut wr) != 0
                                        && (wr.left..=wr.right).contains(&pt.x)
                                        && (wr.top..=wr.bottom).contains(&pt.y)
                                    {
                                        card_blur_in_bar = Some(Instant::now());
                                    }
                                }
                                card = None;
                            }
                            flyout::Action::OpenSettings => {
                                card = None;
                                desktop::panel("--settings");
                            }
                            flyout::Action::PlayPause => {
                                if let Some(l) = &listener {
                                    let _ = l.controls.send(Command::PlayPause);
                                } else {
                                    v.paused = !v.paused;
                                    dirty = true;
                                }
                            }
                            flyout::Action::Prev => {
                                if let Some(l) = &listener {
                                    let _ = l.controls.send(Command::Prev);
                                } else {
                                    animation =
                                        animation.saturating_sub(Duration::from_millis(LINE_MS));
                                    dirty = true;
                                }
                            }
                            flyout::Action::Next => {
                                if let Some(l) = &listener {
                                    let _ = l.controls.send(Command::Next);
                                } else {
                                    animation += Duration::from_millis(LINE_MS);
                                    dirty = true;
                                }
                            }
                            flyout::Action::Seek(target) => {
                                if let Some(l) = &mut listener {
                                    l.seek(target, v);
                                } else {
                                    animation = Duration::from_millis(target);
                                }
                                dirty = true;
                            }
                            flyout::Action::ToggleShuffle => {
                                if let Some(l) = &mut listener {
                                    l.toggle_shuffle();
                                    dirty = true;
                                }
                            }
                            flyout::Action::CycleRepeat => {
                                if let Some(l) = &mut listener {
                                    l.cycle_repeat();
                                    dirty = true;
                                }
                            }
                            flyout::Action::ToggleFavorite => {
                                if let Some(l) = &mut listener {
                                    l.toggle_favorite(v);
                                } else {
                                    demo_favorite = !demo_favorite;
                                    v.favorite = Some(demo_favorite);
                                }
                                dirty = true;
                            }
                        }
                    }
                    continue;
                }
                let tray_event = msg.message == desktop::ICON_MSG + 1;
                let picked = if let Some(p) = popup.as_mut().filter(|p| p.hwnd() == msg.hwnd) {
                    let Some(cmd) = p.event(&msg) else { continue };
                    popup = None;
                    Some(cmd)
                } else {
                    None
                };
                if !transient
                    && (picked.is_some()
                        || tray_event
                        || (msg.hwnd == hwnd && msg.message == WM_RBUTTONUP))
                {
                    let ev = if tray_event {
                        msg.lParam as u32
                    } else {
                        WM_RBUTTONUP
                    };
                    if picked.is_none() && cfg.show_guide && ev == WM_RBUTTONUP {
                        cfg.show_guide = false;
                        if cfg.save().is_ok() {
                            modified = stamp()
                        }
                        if v.title.is_empty() {
                            v.set("等待系统媒体会话", "请打开播放器的系统媒体控件", 0, vec![]);
                            dirty = true
                        }
                    }
                    let action = if let Some(cmd) = picked {
                        cmd
                    } else {
                        match ev {
                            WM_LBUTTONUP => 1,
                            WM_RBUTTONUP => {
                                card = None;
                                let song = listener.as_ref().and_then(Listener::offset);
                                popup = menu::Popup::open(&cfg, *hidden, song);
                                if popup.is_some() {
                                    continue;
                                }
                                menu::native(hwnd, &cfg, *hidden, song)
                            }
                            _ => 0,
                        }
                    };
                    match action {
                        1 => desktop::panel("--settings"),
                        2 => desktop::panel("--stats"),
                        4 => {
                            if let Some(l) = &mut listener {
                                l.reload()
                            }
                        }
                        menu::TRANSLATION | menu::ROMAJI | menu::OFF => {
                            let mode = menu::second_line(action).unwrap();
                            if cfg.second_line == mode {
                                continue;
                            }
                            let next = Config {
                                second_line: mode.into(),
                                ..cfg.clone()
                            };
                            if next.save().is_ok() {
                                cfg = next;
                                modified = stamp();
                                if let Some(l) = &mut listener {
                                    l.set_second_line(mode);
                                }
                                dirty = true;
                            }
                        }
                        5 | 7 | 14 => {
                            if action == 5 {
                                cfg.locked = !cfg.locked
                            } else {
                                if (action == 7) == taskbar {
                                    continue;
                                }
                                cfg.mode = if action == 14 { "floating" } else { "taskbar" }.into()
                            }
                            if cfg.save().is_ok() {
                                restart = true;
                                break 'run;
                            }
                        }
                        9 => {
                            cfg.auto_position = !cfg.auto_position;
                            if cfg.save().is_ok() {
                                restart = true;
                                break 'run;
                            }
                        }
                        10..=12 => {
                            if let Some(l) = &mut listener {
                                l.nudge(match action {
                                    10 => 500,
                                    11 => -500,
                                    _ => 0,
                                })
                            }
                        }
                        15..=17 => {
                            let prev = cfg.offset_ms;
                            cfg.offset_ms = match action {
                                15 => prev + 500,
                                16 => prev - 500,
                                _ => 0,
                            }
                            .clamp(-3000, 3000);
                            if cfg.save().is_ok() {
                                modified = stamp();
                                if let Some(l) = &mut listener {
                                    l.set_global_offset(cfg.offset_ms)
                                }
                                dirty = true
                            } else {
                                cfg.offset_ms = prev
                            }
                        }
                        6 => *hidden = !*hidden,
                        8 => break 'run,
                        _ => {}
                    }
                    continue;
                } else if demo && msg.message == WM_RBUTTONUP {
                    break 'run;
                }
                if !locked && msg.hwnd == hwnd {
                    let mut p = POINT::default();
                    GetCursorPos(&mut p);
                    let lx = (msg.lParam as i16) as f32 / scale;
                    let ly = ((msg.lParam >> 16) as i16) as f32 / scale;
                    let view_h = cy as f32 / scale;
                    let prog = hit_progress(lx, ly, v.progress_rail, view_h);
                    let b = if prog.is_some() {
                        None
                    } else {
                        hit(lx, v.buttons)
                    };
                    match msg.message {
                        WM_MBUTTONDOWN if !cfg.show_guide => {
                            if let Some(l) = &listener {
                                let _ = l.controls.send(Command::PlayPause);
                            } else {
                                v.paused = !v.paused;
                                dirty = true
                            }
                        }
                        WM_LBUTTONDOWN => {
                            if let Some(ratio) = prog {
                                seeking = Some(ratio);
                                v.progress_hover = Some(ratio);
                                SetCapture(hwnd);
                                dirty = true;
                            } else {
                                pressed = b;
                                if b.is_none() && !probe {
                                    if !transient {
                                        SetCapture(hwnd);
                                    }
                                    drag = Some((p, x, y, false));
                                }
                            }
                        }
                        WM_MOUSEMOVE => {
                            if seeking.is_some()
                                && let Some(rail) = v.progress_rail
                                && rail.w > 1.
                            {
                                let ratio = ((lx - rail.x) / rail.w).clamp(0., 1.);
                                seeking = Some(ratio);
                                v.progress_hover = Some(ratio);
                                dirty = true;
                            } else if let Some((origin, ox, oy, ref mut moved)) = drag
                                && !transient
                                && (*moved
                                    || (p.x - origin.x).abs() >= 5
                                    || (p.y - origin.y).abs() >= 5)
                            {
                                *moved = true;
                                card = None;
                                x = (ox + p.x - origin.x)
                                    .clamp(rect.left, rect.right - drawn_width);
                                if !taskbar {
                                    y = (oy + p.y - origin.y).clamp(rect.top, rect.bottom - cy)
                                }
                                SetWindowPos(hwnd, order, x, y, 0, 0, SWP_NOACTIVATE | SWP_NOSIZE);
                            }
                        }
                        WM_CAPTURECHANGED => {
                            drag = None;
                            pressed = None;
                            seeking = None;
                        }
                        WM_LBUTTONUP => {
                            if let Some(ratio) = seeking.take() {
                                ReleaseCapture();
                                if v.song_duration > 0 {
                                    let target =
                                        (ratio as f64 * v.song_duration as f64).round() as u64;
                                    if let Some(l) = &mut listener {
                                        l.seek(target, v);
                                    } else {
                                        animation = Duration::from_millis(target);
                                    }
                                    dirty = true;
                                }
                            } else if let Some((_, ox, oy, moved)) = drag.take() {
                                if !transient {
                                    ReleaseCapture();
                                }
                                if moved && (x != ox || y != oy) {
                                    if taskbar {
                                        cfg.auto_position = false;
                                        cfg.position = "custom".into();
                                        cfg.x_center = (cfg.text_align == "center")
                                            .then_some(x + drawn_width / 2);
                                        cfg.x_offset = Some(x)
                                    } else {
                                        cfg.float_cx = (cfg.text_align == "center")
                                            .then_some(x + drawn_width / 2);
                                        cfg.float_x = Some(x);
                                        cfg.float_y = Some(y)
                                    }
                                    if cfg.save().is_ok() {
                                        restart = true;
                                        break 'run;
                                    }
                                } else if !moved && !probe {
                                    let recent_blur = card_blur_in_bar
                                        .take()
                                        .is_some_and(|t| t.elapsed() < Duration::from_millis(240));
                                    if card.is_some() || recent_blur {
                                        card = None;
                                    } else {
                                        popup = None;
                                        let mut anchor_rect = RECT::default();
                                        if GetWindowRect(hwnd, &mut anchor_rect) != 0 {
                                            let (meta, lyrics, cover) = if let Some(l) = &listener {
                                                l.refresh_favorite();
                                                (
                                                    l.flyout_meta(v),
                                                    l.flyout_lyrics(),
                                                    l.flyout_cover(v),
                                                )
                                            } else {
                                                let (m, ly) = demo_flyout(v, demo_favorite);
                                                (m, ly, None)
                                            };
                                            card = flyout::Popup::open(
                                                anchor_rect,
                                                meta,
                                                lyrics,
                                                cover,
                                            );
                                        }
                                    }
                                }
                            }
                            if let Some(i) = pressed.take().filter(|&i| Some(i) == b && v.hover) {
                                let offset = usize::from(v.favorite_enabled);
                                if v.favorite_enabled && i == 0 {
                                    if let Some(l) = &mut listener {
                                        l.toggle_favorite(v);
                                    } else {
                                        demo_favorite = !demo_favorite;
                                        v.favorite = Some(demo_favorite);
                                    }
                                } else if let Some(l) = &listener {
                                    let _ = l.controls.send(match i - offset {
                                        0 => Command::Prev,
                                        1 => Command::PlayPause,
                                        _ => Command::Next,
                                    });
                                } else {
                                    match i - offset {
                                        1 => v.paused = !v.paused,
                                        0 => {
                                            animation = animation
                                                .saturating_sub(Duration::from_millis(LINE_MS))
                                        }
                                        _ => animation += Duration::from_millis(LINE_MS),
                                    }
                                }
                                dirty = true
                            }
                        }
                        _ => {}
                    }
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if let Some(p) = &mut popup {
                p.sync_song(cfg.offset_ms, listener.as_ref().and_then(Listener::offset));
                if p.tick().is_err() {
                    popup = None;
                }
            }
            if !locked {
                let mut p = POINT::default();
                let mut r = RECT::default();
                let hys = if v.hover { 4 } else { 0 };
                let hover = shown
                    && GetCursorPos(&mut p) != 0
                    && GetWindowRect(hwnd, &mut r) != 0
                    && (r.left - hys..=r.right + hys).contains(&p.x)
                    && (r.top - hys..=r.bottom + hys).contains(&p.y)
                    && (!taskbar || {
                        let hit = WindowFromPoint(p);
                        hit == hwnd || hit == tray || IsChild(tray, hit) != 0
                    });
                let prog_hover = if let Some(ratio) = seeking {
                    Some(ratio)
                } else if hover {
                    hit_progress(
                        (p.x - r.left) as f32 / scale,
                        (p.y - r.top) as f32 / scale,
                        v.progress_rail,
                        cy as f32 / scale,
                    )
                } else {
                    None
                };
                let button = if hover && prog_hover.is_none() {
                    hit((p.x - r.left) as f32 / scale, v.buttons)
                } else {
                    None
                };
                if hover
                    && !v.hover
                    && let Some(l) = &listener
                {
                    l.refresh_favorite();
                }
                dirty |= hover != v.hover || button != v.button || prog_hover != v.progress_hover;
                v.hover = hover;
                v.button = button;
                v.progress_hover = prog_hover;
            }
            let now = Instant::now();
            if preview {
                let hover = start.elapsed().as_secs_f64() >= timeout as f64 / 2.;
                dirty |= v.hover != hover;
                v.hover = hover;
                v.button = hover.then_some(1);
            }
            if exercise {
                // 隐藏探测只模拟状态，不发送系统输入或播放器控制消息。
                let ms = start.elapsed().as_millis() % 6000;
                let h = (600..1100).contains(&ms)
                    || (1450..1540).contains(&ms)
                    || (1620..1880).contains(&ms);
                let p = (2290..2840).contains(&ms);
                dirty |= v.hover != h || v.paused != p;
                v.hover = h;
                v.paused = p;
            }
            if let Some(l) = &mut listener {
                dirty |= l.update(v);
                if cfg.show_guide && !v.title.is_empty() && !transient {
                    cfg.show_guide = false;
                    if cfg.save().is_ok() {
                        modified = stamp()
                    }
                }
            } else {
                if !v.paused {
                    animation += now - last;
                    dirty |= !v.hover;
                }
                v.favorite_enabled = true;
                v.favorite = Some(demo_favorite);
                v.demo(animation.as_millis() as u64);
            }
            dirty |= v.sync_pause(start.elapsed().as_millis() as u64);
            if let Some(c) = &mut card {
                if let Some(l) = &listener {
                    let meta = l.flyout_meta(v);
                    c.sync(meta, || l.flyout_lyrics(), || l.flyout_cover(v));
                } else {
                    let (meta, lyrics) = demo_flyout(v, demo_favorite);
                    c.sync(meta, || lyrics, || None);
                }
                if c.tick().is_err() {
                    card = None;
                }
            }
            last = now;
            let moving = !v.hover && !v.paused && v.words.last().is_some_and(|w| w.1 > v.elapsed);
            let show = !probe && !*hidden && !fullscreen && space.is_some();
            let moving = (moving || v.animating()) && (show || probe);
            dirty |= moving;
            if (dirty || show != shown) && (show || probe || frames == 0) {
                surface.draw();
                if surface.app.animating() {
                    effects += 1
                }
                // CPUI 绘制后按内容收缩窗口，固定宽度和自动避让保持稳定。
                drawn_width = ((surface.app.visible * scale).round() as i32).clamp(1, cx);
                layer.present(surface.pixels(), drawn_width)?;
                if let Some((a, b)) = space
                    && drag.is_none()
                {
                    let desired = if auto {
                        anchor(a, b, drawn_width.min(b - a), &cfg.auto_align)
                    } else {
                        manual_left(&cfg, (rect.left, rect.right), drawn_width)
                    };
                    if desired != x || frames == 0 {
                        x = desired;
                        SetWindowPos(hwnd, order, x, y, 0, 0, SWP_NOACTIVATE | SWP_NOSIZE);
                    }
                }
                frames += 1;
                if moving {
                    animated += 1
                }
            }
            if show != shown {
                if show {
                    if SetWindowPos(
                        hwnd,
                        order,
                        0,
                        0,
                        0,
                        0,
                        SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                    ) == 0
                    {
                        return Err(Error::last_os_error());
                    }
                } else {
                    ShowWindow(hwnd, SW_HIDE);
                }
                shown = show;
            }
            if has("--accept")
                && !transient
                && shown
                && let Some(path) = get("--ready")
                && (listener.as_ref().is_some_and(|l| l.received > 0)
                    || start.elapsed() >= Duration::from_secs(1))
                && !std::path::Path::new(path).exists()
            {
                let mut r = RECT::default();
                GetWindowRect(hwnd, &mut r);
                let status = serde_json::json!({"visible":IsWindowVisible(hwnd)!=0,"parent_ok":GetParent(hwnd)==tray,"monitor":cfg.monitor,"width":r.right-r.left,"height":r.bottom-r.top,"tray":icon.is_some(),"auto":auto,"locked":locked,"online":cfg.online,"gap":space.is_some(),
                    "position_ms":listener.as_ref().and_then(Listener::position_ms),
                    "timeline":listener.as_ref().is_some_and(Listener::has_timeline)});
                let _ = std::fs::write(path, status.to_string());
            }
            let moving = moving
                || popup.as_ref().is_some_and(menu::Popup::animating)
                || card.as_ref().is_some_and(flyout::Popup::animating)
                || (surface.app.animating() && (show || probe));
            if moving != high_resolution {
                if moving {
                    high_resolution = timeBeginPeriod(1) == 0;
                } else {
                    timeEndPeriod(1);
                    high_resolution = false;
                }
            }
            let delay = if moving {
                Duration::from_nanos(16666667)
            } else {
                Duration::from_millis(50)
            };
            deadline = (deadline + delay).max(Instant::now()).min(now + delay);
            let wait = deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as u32;
            MsgWaitForMultipleObjectsEx(0, null(), wait.max(1), QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
        if high_resolution {
            timeEndPeriod(1);
        }
        if let Some(path) = get("--probe") {
            let mut r = RECT::default();
            GetWindowRect(hwnd, &mut r);
            let report = serde_json::json!({
                "seconds":start.elapsed().as_secs_f64(),"frames":frames,"animated":animated,"effect_frames":effects,
                "child":taskbar&&GetParent(hwnd)==tray,"visible":IsWindowVisible(hwnd)!=0,
                "transparent":GetWindowLongW(hwnd,GWL_EXSTYLE) as u32&WS_EX_TRANSPARENT!=0,
                "size":[r.right-r.left,r.bottom-r.top],"scale":scale,
                "timeline":listener.as_ref().map(Listener::has_timeline),"polls":listener.as_ref().map(|l|l.polls),"metadata":listener.as_ref().map(|l|l.received),
                "tracked_seconds":listener.as_ref().map(Listener::tracked),"cover":surface.app.cover.is_some(),"player_cover":listener.as_ref().map(Listener::player_cover),"gap_found":space.is_some(),"playing":listener.as_ref().map(Listener::active),"cached":listener.as_ref().map(Listener::cached)
            });
            std::fs::write(path, report.to_string())?;
        }
        if restart && let Some(l) = listener {
            *resume = l.into_resume();
        }
        Ok(restart)
    }
}
