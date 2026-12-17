//! 歌词条和托盘共用的 Fluent 风格菜单。与歌词共用消息循环，菜单展开时继续跟随歌曲。
use crate::{config::Config, desktop, host::Layer};
use cpui::{
    App, Color, Context, Font, FontSet, FontSpec, Frame, Offscreen, Rect, Sizing, Theme, Ui,
};
use std::{
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

const PAD: f32 = 12.;
const ROW: f32 = 34.;
const SEP: f32 = 5.;
const SUB_WIDTH: f32 = 270.;
const OFFSET: u32 = 20;
const WM_MOUSELEAVE: u32 = 0x02a3;
const CANCEL: u32 = WM_APP + 158;
const CAPTION: u32 = 21;
const SECOND: u32 = 22;
pub const TRANSLATION: u32 = 23;
pub const ROMAJI: u32 = 24;
pub const OFF: u32 = 25;
const MODES: [(u32, &str, &str); 3] = [
    (TRANSLATION, "translation", "译文"),
    (ROMAJI, "romaji", "罗马音"),
    (OFF, "off", "关闭"),
];
pub fn second_line(action: u32) -> Option<&'static str> {
    MODES.iter().find(|m| m.0 == action).map(|m| m.1)
}

struct Item {
    id: u32,
    label: String,
    checked: bool,
    enabled: bool,
    child: Option<List>,
}
impl Item {
    fn new(id: u32, label: &str) -> Self {
        Self {
            id,
            label: label.into(),
            checked: false,
            enabled: id != 0 && id != CAPTION,
            child: None,
        }
    }
    fn checked(mut self, b: bool) -> Self {
        self.checked = b;
        self
    }
    fn enabled(mut self, b: bool) -> Self {
        self.enabled = b;
        self
    }
    fn height(&self) -> f32 {
        if self.id == 0 { SEP } else { ROW }
    }
}
fn offset(global: i32, song: i32) -> String {
    let sec = |x: i32| {
        if x % 100 == 0 {
            format!("{:+.1}s", x as f32 / 1000.)
        } else {
            format!("{x:+}ms")
        }
    };
    let s = match (global, song) {
        (0, 0) => "当前无偏移".into(),
        (g, 0) => format!("全局 {}", sec(g)),
        (0, s) => format!("本首 {}", sec(s)),
        (g, s) => format!("全局 {} · 本首 {}", sec(g), sec(s)),
    };
    format!("歌词偏移（{s}）")
}
struct List {
    items: Vec<Item>,
    bounds: Rect,
}
impl List {
    fn new(items: Vec<Item>, width: f32) -> Self {
        let height = 8. + items.iter().map(Item::height).sum::<f32>();
        Self {
            items,
            bounds: Rect::new(0., 0., width, height),
        }
    }
    fn y(&self, index: usize) -> f32 {
        self.bounds.y + 4. + self.items[..index].iter().map(Item::height).sum::<f32>()
    }
    fn hit(&self, x: f32, y: f32) -> Option<usize> {
        let r = self.bounds;
        if x < r.x || x >= r.x + r.w {
            return None;
        }
        let mut top = r.y + 4.;
        for (i, row) in self.items.iter().enumerate() {
            if y >= top && y < top + row.height() {
                return row.enabled.then_some(i);
            }
            top += row.height()
        }
        None
    }
    fn step(&self, from: Option<usize>, back: bool) -> usize {
        let n = self.items.len();
        let mut i = from.unwrap_or(if back { 0 } else { n - 1 });
        for _ in 0..n {
            i = (i + if back { n - 1 } else { 1 }) % n;
            if self.items[i].enabled {
                return i;
            }
        }
        i
    }
    fn paint(&self, f: &mut Frame, dark: bool, selected: Option<usize>) {
        let color = |light, dim| Color::hex(if dark { dim } else { light });
        let r = self.bounds;
        let fg = color(0x1a1a1a, 0xffffff);
        f.shadow(
            r,
            8.,
            8.,
            3.,
            Color::hex(0).alpha(if dark { 0.42 } else { 0.19 }),
            None,
        );
        f.rounded(r, 8., color(0xd2d2d2, 0x191919));
        f.rounded(
            Rect::new(r.x + 1., r.y + 1., r.w - 2., r.h - 2.),
            7.,
            color(0xf9f9f9, 0x2c2c2c),
        );
        let mut top = r.y + 4.;
        for (i, row) in self.items.iter().enumerate() {
            if row.id == 0 {
                f.rect(
                    Rect::new(r.x + 1., top + 2., r.w - 2., 1.),
                    color(0xe9e9e9, 0x383838),
                );
            } else {
                if selected == Some(i) && row.enabled {
                    f.rounded(
                        Rect::new(r.x + 5., top + 1., r.w - 10., ROW - 2.),
                        5.,
                        color(0xededed, 0x3c3c3c),
                    );
                }
                let ink = if row.enabled {
                    fg
                } else {
                    color(0x999999, 0x808080)
                };
                f.text(Font::ui(14.), (r.x + 14., top + 22.), &row.label, ink, r);
                if row.checked || row.child.is_some() {
                    let (glyph, size) = if row.checked {
                        ("\u{e73e}", 13.)
                    } else {
                        ("\u{e76c}", 10.)
                    };
                    f.text(
                        Font::mono(size),
                        (r.x + r.w - 27., top + 23.),
                        glyph,
                        ink,
                        r,
                    );
                }
            }
            top += row.height();
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Pick {
    Main(usize),
    Sub(usize),
}
struct Menu {
    root: List,
    open: Option<usize>,
    selected: Option<Pick>,
    dark: bool,
    song: Option<i32>,
}
impl Menu {
    fn new(cfg: &Config, hidden: bool, song: Option<i32>, dark: bool) -> Self {
        let task = cfg.mode == "taskbar";
        let present = song.is_some();
        let caption = offset(cfg.offset_ms, song.unwrap_or(0));
        let width = if cfg.offset_ms != 0 && song.unwrap_or(0) != 0 {
            272.
        } else {
            208.
        };
        let item = Item::new;
        let mut second = item(SECOND, "");
        let mut modes = Vec::new();
        let mode = MODES
            .iter()
            .find(|m| m.1 == cfg.second_line)
            .unwrap_or(&MODES[0]);
        second.label = format!("第二行（{}）", mode.2);
        for (id, _, label) in MODES {
            modes
                .push(item(id, if id == OFF { "关闭第二行" } else { label }).checked(id == mode.0));
        }
        second.child = Some(List::new(modes, 156.));
        let mut items = vec![
            item(7, "任务栏模式").checked(task),
            item(14, "浮动模式").checked(!task),
            item(5, "锁定位置（鼠标穿透）").checked(cfg.locked),
            item(9, "自动避让任务栏元素").checked(cfg.auto_position),
            item(6, "临时隐藏歌词").checked(hidden),
            item(0, ""),
            item(4, "重新获取当前歌曲歌词").enabled(present),
            item(OFFSET, &caption),
            second,
            item(0, ""),
            item(2, "听歌统计…"),
            item(1, "打开设置…"),
            item(0, ""),
        ];
        items.push(item(8, "退出"));
        let branch = items.iter().position(|i| i.id == OFFSET).unwrap();
        items[branch].child = Some(List::new(
            vec![
                item(CAPTION, "仅这首歌（切歌后自动回正）"),
                item(10, "提前 0.5 秒").enabled(present),
                item(11, "延后 0.5 秒").enabled(present),
                item(12, "回正").enabled(present),
                item(0, ""),
                item(CAPTION, "所有歌曲"),
                item(15, "提前 0.5 秒（歌词比人声慢时选）"),
                item(16, "延后 0.5 秒（歌词比人声快时选）"),
                item(17, "归零"),
            ],
            SUB_WIDTH,
        ));
        Self {
            root: List::new(items, width),
            open: None,
            selected: None,
            dark,
            song,
        }
    }
    fn dimensions(&self) -> (f32, f32) {
        (
            self.root.bounds.w + SUB_WIDTH + PAD * 2.,
            self.root.bounds.h + PAD * 2.,
        )
    }
    fn layout(&mut self, left: bool) {
        self.root.bounds.x = PAD + if left { SUB_WIDTH } else { 0. };
        self.root.bounds.y = PAD;
        for i in 0..self.root.items.len() {
            let y = self.root.y(i) - 4.;
            if let Some(child) = &mut self.root.items[i].child {
                child.bounds.x = if left {
                    self.root.bounds.x + 2. - child.bounds.w
                } else {
                    PAD + self.root.bounds.w - 2.
                };
                child.bounds.y = y.min(PAD + self.root.bounds.h - child.bounds.h);
            }
        }
    }
    fn child(&self) -> Option<&List> {
        self.root.items.get(self.open?)?.child.as_ref()
    }
    fn branch(&self, id: u32) -> usize {
        self.root.items.iter().position(|row| row.id == id).unwrap()
    }
    fn hit(&self, x: f32, y: f32) -> Option<Pick> {
        if let Some(child) = self.child()
            && child.bounds.contains(x, y)
        {
            return child.hit(x, y).map(Pick::Sub);
        }
        self.root.hit(x, y).map(Pick::Main)
    }
    fn enter(&mut self, i: usize) {
        if let Some(child) = &self.root.items[i].child {
            self.open = Some(i);
            self.selected = Some(Pick::Sub(
                child
                    .items
                    .iter()
                    .position(|row| row.checked)
                    .unwrap_or_else(|| child.step(None, false)),
            ));
        }
    }
    fn back(&mut self) {
        self.selected = self.open.take().map(Pick::Main)
    }
    fn command(&mut self) -> Option<u32> {
        let row = match self.selected? {
            Pick::Main(i) if self.root.items[i].child.is_some() => {
                self.enter(i);
                return None;
            }
            Pick::Main(i) => &self.root.items[i],
            Pick::Sub(i) => self.child()?.items.get(i)?,
        };
        row.enabled.then_some(row.id)
    }
    fn key(&mut self, key: u16) -> Option<u32> {
        match key {
            VK_ESCAPE | VK_LEFT if self.open.is_some() => self.back(),
            VK_ESCAPE | VK_TAB | VK_MENU => return Some(0),
            VK_RETURN | VK_SPACE => return self.command(),
            VK_RIGHT => {
                if let Some(Pick::Main(i)) = self.selected {
                    self.enter(i)
                }
            }
            VK_UP | VK_DOWN | VK_HOME | VK_END => {
                let back = key == VK_UP || key == VK_END;
                let edge = key == VK_HOME || key == VK_END;
                self.selected = Some(match self.selected {
                    Some(Pick::Sub(i)) => Pick::Sub(self.child()?.step((!edge).then_some(i), back)),
                    p => {
                        self.open = None;
                        Pick::Main(self.root.step(
                            if !edge && let Some(Pick::Main(i)) = p {
                                Some(i)
                            } else {
                                None
                            },
                            back,
                        ))
                    }
                });
            }
            _ => {}
        }
        None
    }
}
impl App for Menu {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.custom_area(0, Sizing::FILL, Sizing::FILL);
    }
    fn paint(&mut self, _: u32, f: &mut Frame<'_>, _: Rect) {
        let root = if self.open.is_some() {
            self.open
        } else if let Some(Pick::Main(i)) = self.selected {
            Some(i)
        } else {
            None
        };
        self.root.paint(f, self.dark, root);
        if let Some(child) = self.child() {
            child.paint(
                f,
                self.dark,
                if let Some(Pick::Sub(i)) = self.selected {
                    Some(i)
                } else {
                    None
                },
            );
        }
    }
}

struct Canvas {
    target: Offscreen,
    context: Context,
}
impl Canvas {
    fn new(menu: &Menu, scale: f32) -> Option<Self> {
        let mut fonts = FontSet::default();
        fonts.ui = vec![FontSpec::Name("Microsoft YaHei UI".into())];
        fonts.mono = vec![FontSpec::Name("Segoe MDL2 Assets".into())];
        let (w, h) = menu.dimensions();
        let target = Offscreen::with_fonts(w, h, scale, &fonts)
            .ok()?
            .transparent(true);
        Some(Self {
            target,
            context: Context::new(if menu.dark {
                Theme::dark()
            } else {
                Theme::light()
            }),
        })
    }
    fn draw(&mut self, menu: &mut Menu) {
        self.context.frame(&mut self.target, menu);
    }
}

pub unsafe extern "system" fn procedure(h: HWND, m: u32, a: WPARAM, b: LPARAM) -> LRESULT {
    unsafe {
        if m == WM_CLOSE || m == WM_ACTIVATE && a & 0xffff == WA_INACTIVE as usize {
            PostMessageW(h, CANCEL, 0, 0);
            return 0;
        }
        DefWindowProcW(h, m, a, b)
    }
}
pub struct Popup {
    layer: Layer,
    menu: Menu,
    canvas: Canvas,
    scale: f32,
    pressed: Option<Pick>,
    pending: Option<(Option<usize>, Instant)>,
    started: Instant,
    alpha: u8,
    dirty: bool,
}
impl Popup {
    pub fn hwnd(&self) -> HWND {
        self.layer.hwnd
    }
    pub fn open(cfg: &Config, hidden: bool, song: Option<i32>) -> Option<Self> {
        if desktop::high_contrast() {
            return None;
        }
        let menu = Menu::new(cfg, hidden, song, !desktop::apps_light());
        unsafe {
            let mut pt = POINT::default();
            if GetCursorPos(&mut pt) == 0 {
                return None;
            }
            let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as _,
                ..Default::default()
            };
            if GetMonitorInfoW(monitor, &mut info) == 0 {
                return None;
            }
            let mut dx = 96;
            let mut dy = 96;
            GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let mut popup = Self::build(menu, pt, info.rcWork, dx.max(96) as f32 / 96.)?;
            popup.tick().ok()?;
            let h = popup.hwnd();
            // 只响应用户的右键操作。独立工具窗负责键盘和失焦关闭，不激活歌词窗口。
            if SetWindowPos(
                h,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_SHOWWINDOW | SWP_NOMOVE | SWP_NOSIZE,
            ) == 0
            {
                return None;
            }
            SetForegroundWindow(h);
            SetFocus(h);
            Some(popup)
        }
    }
    fn build(mut menu: Menu, pt: POINT, work: RECT, dpi: f32) -> Option<Self> {
        let (w, h) = menu.dimensions();
        let scale = dpi
            .min((work.right - work.left) as f32 / w)
            .min((work.bottom - work.top) as f32 / h);
        if scale <= 0. {
            return None;
        }
        let mut canvas = Canvas::new(&menu, scale)?;
        // 先绘制一帧，以渲染器的取整结果作为分层窗口的物理尺寸。
        let left = pt.x + (w * scale).ceil() as i32 > work.right;
        menu.layout(left);
        canvas.draw(&mut menu);
        let snap = canvas.target.snapshot();
        let (cx, cy) = (snap.width as i32, snap.height as i32);
        let px = |v: f32| (v * scale).round() as i32;
        let x = (pt.x - px(menu.root.bounds.x)).clamp(work.left, (work.right - cx).max(work.left));
        let y = (if pt.y + cy > work.bottom {
            pt.y - cy + px(PAD)
        } else {
            pt.y - px(PAD)
        })
        .clamp(work.top, (work.bottom - cy).max(work.top));
        let layer = Layer::new(null_mut(), false, x, y, cx, cy, true).ok()?;
        Some(Self {
            layer,
            menu,
            canvas,
            scale,
            pressed: None,
            pending: None,
            started: Instant::now(),
            alpha: 0,
            dirty: true,
        })
    }
    pub fn sync_song(&mut self, global: i32, song: Option<i32>) {
        if self.menu.song == song {
            return;
        }
        self.menu.song = song;
        for row in &mut self.menu.root.items {
            if row.id == 4 {
                row.enabled = song.is_some();
            }
            if row.id == OFFSET {
                row.label = offset(global, song.unwrap_or(0));
                if let Some(list) = &mut row.child {
                    for item in &mut list.items {
                        if matches!(item.id, 10..=12) {
                            item.enabled = song.is_some();
                        }
                    }
                }
            }
        }
        self.pressed = None;
        self.dirty = true;
    }
    pub fn animating(&self) -> bool {
        self.alpha < 255
    }
    pub fn tick(&mut self) -> std::io::Result<()> {
        if let Some((open, deadline)) = self.pending
            && Instant::now() >= deadline
        {
            self.menu.open = open;
            self.pending = None;
            self.dirty = true;
        }
        let t = (self.started.elapsed().as_secs_f32() / 0.12).min(1.);
        let alpha = (255. * (1. - (1. - t).powi(3))).round().max(1.) as u8;
        if self.dirty {
            self.canvas.draw(&mut self.menu)
        }
        if self.dirty || alpha != self.alpha {
            let image = self.canvas.target.snapshot();
            self.layer
                .present_alpha(&image.pixels, image.width as i32, alpha)?;
            self.alpha = alpha;
            self.dirty = false;
        }
        Ok(())
    }
    fn hover(&mut self, x: f32, y: f32) {
        let hit = self.menu.hit(x, y);
        if hit != self.menu.selected {
            self.menu.selected = hit;
            self.dirty = true;
        }
        // 从主项斜向移入子菜单时，留出跨过相邻行的时间。
        let want = if self.menu.child().is_some_and(|c| c.bounds.contains(x, y)) {
            self.menu.open
        } else if let Some(Pick::Main(i)) = hit
            && self.menu.root.items[i].child.is_some()
        {
            Some(i)
        } else {
            None
        };
        if want == self.menu.open {
            self.pending = None
        } else if self.pending.is_none_or(|(target, _)| target != want) {
            self.pending = Some((
                want,
                Instant::now() + Duration::from_millis(if want.is_some() { 180 } else { 270 }),
            ));
        }
    }
    pub fn event(&mut self, msg: &MSG) -> Option<u32> {
        let x = (msg.lParam as i16) as f32 / self.scale;
        let y = ((msg.lParam >> 16) as i16) as f32 / self.scale;
        match msg.message {
            CANCEL | WM_CLOSE => return Some(0),
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                self.pending = None;
                self.dirty = true;
                return self.menu.key(msg.wParam as u16);
            }
            WM_MOUSEMOVE => {
                let mut tracking = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as _,
                    dwFlags: TME_LEAVE,
                    hwndTrack: self.hwnd(),
                    dwHoverTime: 0,
                };
                unsafe {
                    TrackMouseEvent(&mut tracking);
                }
                self.hover(x, y)
            }
            WM_MOUSELEAVE => {
                self.hover(-1., -1.);
                self.pressed = None;
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
                self.hover(x, y);
                self.pressed = self.menu.selected;
                if self.pressed.is_none()
                    && !self.menu.root.bounds.contains(x, y)
                    && !self.menu.child().is_some_and(|c| c.bounds.contains(x, y))
                {
                    return Some(0);
                }
            }
            WM_LBUTTONUP | WM_RBUTTONUP => {
                self.hover(x, y);
                if self
                    .pressed
                    .take()
                    .is_some_and(|p| Some(p) == self.menu.selected)
                {
                    self.pending = None;
                    self.dirty = true;
                    return self.menu.command();
                }
            }
            _ => unsafe {
                TranslateMessage(msg);
                DispatchMessageW(msg);
            },
        }
        None
    }
}

// 缺少可用渲染器或系统开启高对比度时仍提供原生可访问菜单。
pub fn native(owner: HWND, cfg: &Config, hidden: bool, song: Option<i32>) -> u32 {
    unsafe {
        let menu = Menu::new(cfg, hidden, song, false);
        unsafe fn build(list: &List) -> HMENU {
            unsafe {
                let handle = CreatePopupMenu();
                if handle.is_null() {
                    return handle;
                }
                for row in &list.items {
                    let mut flags = if row.id == 0 {
                        MF_SEPARATOR
                    } else if row.checked {
                        MF_CHECKED
                    } else {
                        MF_STRING
                    };
                    if !row.enabled {
                        flags |= MF_GRAYED;
                    }
                    let id = if let Some(child) = &row.child {
                        let sub = build(child);
                        if sub.is_null() {
                            continue;
                        }
                        flags |= MF_POPUP;
                        sub as usize
                    } else {
                        row.id as usize
                    };
                    if AppendMenuW(handle, flags, id, crate::config::wide(&row.label).as_ptr()) == 0
                        && row.child.is_some()
                    {
                        DestroyMenu(id as HMENU);
                    }
                }
                handle
            }
        }
        let top = build(&menu.root);
        if top.is_null() {
            return 0;
        }
        let mut p = POINT::default();
        GetCursorPos(&mut p);
        let cmd = TrackPopupMenu(
            top,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            p.x,
            p.y,
            0,
            owner,
            null_mut(),
        );
        DestroyMenu(top);
        cmd as u32
    }
}

pub fn check() {
    let cfg = Config {
        mode: "taskbar".into(),
        ..Config::default()
    };
    assert_eq!(offset(-150, 0), "歌词偏移（全局 -150ms）");
    assert_eq!(offset(0, 0), "歌词偏移（当前无偏移）");
    assert_eq!(offset(500, -1000), "歌词偏移（全局 +0.5s · 本首 -1.0s）");
    let mut m = Menu::new(&cfg, false, None, true);
    assert!(!m.root.items.iter().any(|i| i.label.contains("年度报告")));
    for left in [true, false] {
        m.layout(left);
        for (i, row) in m.root.items.iter().enumerate() {
            let hit = m.hit(m.root.bounds.x + 20., m.root.y(i) + row.height() * 0.5);
            assert_eq!(hit, row.enabled.then_some(Pick::Main(i)));
        }
        m.selected = Some(Pick::Main(m.branch(OFFSET)));
        m.key(VK_RIGHT);
        assert_eq!(m.command(), Some(15));
        m.key(VK_END);
        assert_eq!(m.command(), Some(17));
        m.key(VK_LEFT);
        assert!(m.open.is_none());
        m.key(VK_DOWN);
        assert_eq!(m.selected, Some(Pick::Main(m.branch(SECOND))));
        m.key(VK_RIGHT);
        assert_eq!(m.command(), Some(TRANSLATION));
        m.key(VK_DOWN);
        assert_eq!(m.command(), Some(ROMAJI));
        m.key(VK_DOWN);
        assert_eq!(m.command(), Some(OFF));
        m.key(VK_LEFT);
        m.key(VK_HOME);
        assert_eq!(m.command(), Some(7));
        m.key(VK_UP);
        assert_eq!(m.command(), Some(8));
        assert_eq!(m.key(VK_ESCAPE), Some(0));
    }
}
pub fn samples(dir: &std::path::Path) {
    use std::fs;
    fs::create_dir_all(dir).unwrap();
    check();
    for (name, dark, expanded, present, scale) in [
        ("light", false, false, true, 1.),
        ("dark", true, false, true, 1.),
        ("offset", true, true, true, 1.),
        ("disabled", false, true, false, 1.),
        ("scaled", false, true, true, 1.5),
        ("reverse", true, true, true, 1.25),
        ("second", true, true, true, 1.),
        ("second-left", false, true, true, 1.),
    ] {
        let cfg = Config {
            mode: "taskbar".into(),
            second_line: if name == "second-left" {
                "romaji"
            } else {
                "translation"
            }
            .into(),
            offset_ms: if name.starts_with("second") {
                -150
            } else if expanded {
                500
            } else {
                0
            },
            ..Config::default()
        };
        let mut m = Menu::new(
            &cfg,
            false,
            present.then_some(if expanded && !name.starts_with("second") {
                -1000
            } else {
                0
            }),
            dark,
        );
        m.layout(matches!(name, "reverse" | "second-left"));
        if expanded {
            m.enter(m.branch(if name.starts_with("second") {
                SECOND
            } else {
                OFFSET
            }))
        } else {
            m.selected = Some(Pick::Main(m.branch(OFFSET)))
        }
        let mut canvas = Canvas::new(&m, scale).unwrap();
        canvas.draw(&mut m);
        let snap = canvas.target.snapshot();
        let mut data = Vec::new();
        let (start, width) = if name.starts_with("second") {
            (if name == "second-left" { 114 } else { 0 }, 388)
        } else if expanded {
            (0, snap.width)
        } else {
            (0, ((m.root.bounds.w + 2. * PAD) * scale).round() as u32)
        };
        for row in snap.pixels.chunks_exact(snap.width as usize) {
            for px in &row[start..start + width as usize] {
                let [b, g, r, a] = px.to_le_bytes();
                let bg = if dark { 31 } else { 233 };
                let k = ((255 - a) as u32 * bg / 255) as u8;
                data.extend([
                    r.saturating_add(k),
                    g.saturating_add(k),
                    b.saturating_add(k),
                    255,
                ]);
            }
        }
        fs::write(
            dir.join(format!("{name}.png")),
            cpui_render::png::encode(width, snap.height, &data),
        )
        .unwrap();
    }
}
// 用真实但始终隐藏的分层窗口验证命中、子菜单、键盘、负坐标与缩放。不会触发任何菜单命令。
pub fn probe() {
    let cfg = Config {
        mode: "taskbar".into(),
        ..Config::default()
    };
    for i in 0..24 {
        let mut p = Popup::build(
            Menu::new(&cfg, false, Some(0), i % 2 == 0),
            POINT {
                x: if i % 2 == 0 { -1919 } else { -2 },
                y: 1079,
            },
            RECT {
                left: -1920,
                right: 0,
                top: 0,
                bottom: 1032,
            },
            [1., 1.25, 1.5, 2.][i % 4],
        )
        .unwrap();
        p.tick().unwrap();
        let mut r = RECT::default();
        unsafe {
            assert_eq!(IsWindowVisible(p.hwnd()), 0);
            assert_ne!(GetWindowRect(p.hwnd(), &mut r), 0);
        }
        assert!(r.left >= -1920 && r.top >= 0 && r.bottom <= 1032 && r.right <= 0);
        let click = |p: &mut Popup, x: f32, y: f32| {
            let mut msg = MSG {
                hwnd: p.hwnd(),
                message: WM_LBUTTONDOWN,
                lParam: ((x * p.scale) as isize) | (((y * p.scale) as isize) << 16),
                ..Default::default()
            };
            assert!(p.event(&msg).is_none());
            msg.message = WM_LBUTTONUP;
            p.event(&msg)
        };
        let a = p.menu.root.bounds.x + 36.;
        let b = p.menu.root.y(p.menu.branch(OFFSET)) + 10.;
        assert_eq!(click(&mut p, a, b), None);
        assert!(p.menu.open.is_some());
        p.tick().unwrap();
        let x = p.menu.child().unwrap().bounds.x + 30.;
        let y = p.menu.child().unwrap().y(1) + 10.;
        assert_eq!(click(&mut p, x, y), Some(10));
        p.sync_song(0, None);
        assert_eq!(click(&mut p, x, y), None);
        p.sync_song(0, Some(0));
        p.menu.back();
        p.hover(a, b);
        assert!(p.pending.is_some());
        p.pending = Some((Some(p.menu.branch(OFFSET)), Instant::now()));
        p.tick().unwrap();
        assert!(p.menu.open.is_some());
        // 从偏移分支直接划到第二行，命中区域和命令都应切换。
        let y = p.menu.root.y(p.menu.branch(SECOND)) + 12.;
        p.hover(a, y);
        let target = p.pending.unwrap().0;
        assert_eq!(target, Some(p.menu.branch(SECOND)));
        p.pending = Some((target, Instant::now()));
        p.tick().unwrap();
        for (i, (id, mode, _)) in MODES.iter().enumerate() {
            let child = p.menu.child().unwrap();
            let (x, y) = (child.bounds.x + 30., child.y(i) + 12.);
            assert_eq!(click(&mut p, x, y), Some(*id));
            assert_eq!(second_line(*id), Some(*mode));
        }
        let key = |k: u16| MSG {
            message: WM_KEYDOWN,
            wParam: k as usize,
            ..Default::default()
        };
        assert_eq!(p.event(&key(VK_ESCAPE)), None);
        assert!(p.menu.open.is_none());
        assert_eq!(p.event(&key(VK_ESCAPE)), Some(0));
        assert_eq!(
            p.event(&MSG {
                message: CANCEL,
                ..Default::default()
            }),
            Some(0)
        );
        assert_eq!(unsafe { IsWindowVisible(p.hwnd()) }, 0);
    }
}
