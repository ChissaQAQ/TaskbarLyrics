//! 原版设置页的侧栏、分组、行说明和底部命令保持一致。统计和年报共用一个面板。
use crate::{
    config::{Config, home, now, write},
    dashboard::Board,
    desktop, history,
    stats::*,
};
use cpui::{
    App, ClipboardImage, Color, Context, FileDialog, FontSpec, Frame, IconName as Icon, Offscreen,
    Options, Rect, Sizing, Theme, Ui,
};
use std::{fs, path::Path};
pub mod welcome;

fn monitors(fixture: bool, selected: i32) -> Vec<(i32, String)> {
    let mut options = vec![(0, "主显示器".to_owned())];
    for i in 1..=15 {
        if (fixture && i == 1) || (!fixture && !desktop::taskbar(i).is_null()) || selected == i {
            options.push((i, format!("显示器 {}", i + 1)))
        } else {
            break;
        }
    }
    options
}
fn theme(dark: bool) -> Theme {
    let base = if dark {
        Theme::dark().with_accent(Color::hex(0x60cdff))
    } else {
        Theme::light().with_accent(Color::hex(0x0067c0))
    };
    let color = |a, b| Color::hex(if dark { b } else { a });
    Theme {
        background: color(0xf3f3f3, 0x202020),
        surface: color(0xffffff, 0x303030),
        foreground: color(0x1b1b1b, 0xffffff),
        muted_foreground: color(0x505050, 0xcecece),
        border: color(0xe3e3e3, 0x393939),
        muted: color(0xeaeaea, 0x383838),
        secondary: color(0xfefefe, 0x373737),
        secondary_foreground: color(0x191919, 0xf6f6f6),
        radius: 5.,
        ..base.with_font_size(14.)
    }
}
fn group(ui: &mut Ui, title: &str, content: impl FnOnce(&mut Ui)) {
    let t = ui.theme();
    ui.column().w_fill().gap(8).children(|ui| {
        ui.text(title).text_size(14).font_semibold();
        ui.column()
            .w_fill()
            .gap(0)
            .rounded(8)
            .border(1, t.border)
            .bg(if t.is_dark() {
                Color::hex(0x2b2b2b)
            } else {
                Color::hex(0xfafafa)
            })
            .children(content);
    });
}
fn row(ui: &mut Ui, label: &str, desc: &str, control: impl FnOnce(&mut Ui)) {
    ui.row()
        .w_fill()
        .items_center()
        .px(16)
        .py(13)
        .gap(12)
        .children(|ui| {
            ui.column().w_fill().gap(3).children(|ui| {
                ui.text(label).text_size(14);
                if !desc.is_empty() {
                    ui.text(desc).muted().text_size(13);
                }
            });
            control(ui)
        });
}
fn switch(ui: &mut Ui, label: &str, desc: &str, b: &mut bool) {
    row(ui, label, desc, |ui| {
        ui.switch(b, "");
    });
}
fn select(ui: &mut Ui, label: &str, desc: &str, value: &mut String, options: &[(&str, &str)]) {
    let choices: Vec<_> = options.iter().map(|&(v, s)| (v.to_owned(), s)).collect();
    row(ui, label, desc, |ui| {
        ui.select(value, &choices).w(146);
    });
}
fn number(ui: &mut Ui, label: &str, desc: &str, v: &mut i32, min: i32, max: i32, step: i32) {
    row(ui, label, desc, |ui| {
        ui.row().gap(6).items_center().children(|ui| {
            if ui.button("−").w(30).clicked() {
                *v = (*v - step).max(min)
            }
            ui.text(format!("{v}")).w(42);
            if ui.button("＋").w(30).clicked() {
                *v = (*v + step).min(max)
            }
        });
    })
}
fn input(ui: &mut Ui, label: &str, desc: &str, v: &mut String) {
    row(ui, label, desc, |ui| {
        ui.text_input(v).w(208);
    });
}
fn open_home() {
    let _ = fs::create_dir_all(home());
    let _ = std::process::Command::new("explorer.exe")
        .arg(home())
        .spawn();
}
fn link(url: &str) {
    unsafe {
        use windows_sys::{
            Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL},
            core::w,
        };
        ShellExecuteW(
            std::ptr::null_mut(),
            w!("open"),
            crate::config::wide(url).as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}
const TABS: [&str; 4] = ["通用", "歌词", "外观", "关于"];
const PREVIEW: u32 = 20;
// 独立的示例只走歌词绘制，不连接媒体会话，也不写听歌记录。
struct Preview {
    cfg: Config,
    light: bool,
    hover: bool,
    size: (u32, u32),
    visible: u32,
    pixels: Vec<u8>,
}
impl Preview {
    fn new(
        cfg: &Config,
        light: bool,
        hover: bool,
        size: (u32, u32),
        scale: f32,
        compact: bool,
    ) -> Self {
        use crate::view::{LINE_MS, NEXT, Surface, TOP};
        let (w, h) = size;
        let mut s = Surface::configured(w, h, scale, cfg.clone());
        let v = &mut s.app;
        v.panel = cfg.mode == "floating";
        v.fill = !v.panel && cfg.auto_position;
        v.light = light;
        v.hover = hover;
        v.title = "沿着星光".into();
        v.artist = "示例歌手".into();
        let (line, next) = if compact {
            v.cover = Some(crate::bench::demo_art());
            ("晚风穿过长街", "灯火慢慢亮起来")
        } else {
            (TOP, NEXT)
        };
        v.set(
            line,
            if cfg.second_line == "off" { "" } else { next },
            if cfg.karaoke { LINE_MS } else { 0 },
            vec![],
        );
        v.elapsed = LINE_MS / 2;
        s.draw_at(0);
        let visible = ((s.app.visible * scale).round() as u32).clamp(1, w);
        let mut pixels = Vec::with_capacity((visible * h * 4) as usize);
        for row in s.pixels().chunks_exact(w as usize) {
            for pixel in &row[..visible as usize] {
                let [b, g, r, a] = pixel.to_le_bytes();
                // 分层窗口是预乘 BGRA，CPUI 的图片接口接收非预乘 RGBA。
                let channel = |v: u8| ((v as u32 * 255 / a.max(1) as u32).min(255)) as u8;
                pixels.extend_from_slice(&[channel(r), channel(g), channel(b), a]);
            }
        }
        Self {
            cfg: cfg.clone(),
            light,
            hover,
            size,
            visible,
            pixels,
        }
    }
}
struct Panel {
    cfg: Config,
    guide: Option<std::process::Child>,
    checking: Option<std::thread::JoinHandle<String>>,
    download: Option<std::thread::JoinHandle<std::io::Result<crate::update::Download>>>,
    tab: usize,
    blocked: String,
    notice: String,
    confirm: u8,
    fixture: bool,
    auto: bool,
    auto_before: bool,
    baseline: Option<Config>,
    preview: Option<Preview>,
    preview_hover: bool,
    preview_light: bool,
    board: Option<Board>,
    status: String,
    logo: cpui::Bitmap,
    frame: Option<(bool, f32)>,
    chart_hover: Option<(u32, (f32, f32))>,
}
impl Panel {
    fn new(tab: usize, fixture: bool) -> Self {
        let cfg = if fixture {
            Config {
                mode: "taskbar".into(),
                monitor: 1,
                ..Default::default()
            }
        } else {
            Config::load()
        };
        let auto = !fixture && desktop::autostart();
        let board = (tab >= 4).then(|| Board::new(tab == 5, fixture, cfg.stats_images));
        Self {
            guide: None,
            checking: None,
            download: None,
            baseline: Some(cfg.clone()),
            preview: None,
            preview_hover: false,
            preview_light: false,
            blocked: cfg.player_blocklist.join(", "),
            cfg,
            tab,
            auto,
            auto_before: auto,
            notice: String::new(),
            confirm: 0,
            board,
            fixture,
            status: String::new(),
            logo: cpui::Bitmap::from_png(include_bytes!("../assets/app.png")).expect("app.png"),
            frame: None,
            chart_hover: None,
        }
    }
    fn save(&mut self) -> bool {
        let c = &mut self.cfg;
        if c.font_family.trim().is_empty() {
            self.notice = "请填写字体名称".into();
            return false;
        }
        if c.text_color_mode == "custom"
            && [&c.text_color, &c.trans_color].iter().any(|s| {
                s.len() != 7
                    || !s.starts_with('#')
                    || !s[1..].bytes().all(|b| b.is_ascii_hexdigit())
            })
        {
            self.notice = "请输入 #RRGGBB 格式的颜色".into();
            return false;
        }
        c.player_blocklist = self
            .blocked
            .split([',', '，', ';'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        if self.fixture {
            return true;
        }
        if c.apply(self.baseline.as_ref()).is_err() {
            self.notice = "保存失败，请检查配置文件和目录权限".into();
            return false;
        }
        self.baseline = Some(c.clone());
        self.blocked = c.player_blocklist.join(", ");
        if self.auto != self.auto_before {
            if desktop::set_autostart(self.auto).is_err() {
                self.notice = "设置已保存，但开机自启未更改".into();
                return false;
            }
            self.auto_before = self.auto
        }
        self.notice = "已应用".into();
        true
    }
    // 引导在单独的进程中保存。刷新已应用的项目，保留设置页上尚未提交的改动。
    fn sync_guide(&mut self, latest: Config, startup: bool) {
        if let Some(original) = &self.baseline
            && let Ok(merged) = self.cfg.merged(original, &latest)
        {
            self.cfg = merged;
            self.baseline = Some(latest);
        }
        if self.auto == self.auto_before {
            self.auto = startup;
        }
        self.auto_before = startup;
    }
    fn poll_guide(&mut self, ui: &mut Ui) {
        let Some(child) = &mut self.guide else { return };
        match child.try_wait() {
            Ok(None) => {
                ui.request_repaint_after(std::time::Duration::from_millis(350));
                return;
            }
            Ok(Some(exit)) if exit.success() => {
                if let Ok(latest) = Config::read() {
                    self.sync_guide(latest, desktop::autostart());
                }
            }
            _ => self.notice = "新手引导未能正常运行".into(),
        }
        self.guide = None;
    }
    fn settings(&mut self, ui: &mut Ui) {
        if self.tab == 3 {
            ui.row().w_fill().items_center().children(|ui| {
                ui.text(TABS[3]).font_semibold().text_size(25);
                ui.spacer();
                if ui
                    .button("重新查看新手引导")
                    .icon(Icon::Compass)
                    .disabled(self.guide.is_some())
                    .clicked()
                    && !self.fixture
                {
                    match std::env::current_exe()
                        .and_then(|exe| std::process::Command::new(exe).arg("--guide").spawn())
                    {
                        Ok(child) => {
                            self.guide = Some(child);
                            self.notice.clear();
                            ui.request_repaint_after(std::time::Duration::from_millis(350));
                        }
                        Err(_) => self.notice = "无法打开新手引导".into(),
                    }
                }
            });
        } else if self.tab != 2 {
            ui.text(TABS[self.tab]).font_semibold().text_size(25);
        }
        let c = &mut self.cfg;
        match self.tab {
            0 => {
                group(ui, "显示", |ui| {
                    select(
                        ui,
                        "显示模式",
                        "选择歌词条的显示方式",
                        &mut c.mode,
                        &[("taskbar", "任务栏模式"), ("floating", "浮动模式")],
                    );
                    if c.mode == "taskbar" {
                        ui.separator();
                        let monitors = monitors(self.fixture, c.monitor);
                        row(
                            ui,
                            "显示器",
                            "在哪块屏幕的任务栏上显示歌词",
                            |ui| {
                                ui.select(&mut c.monitor, &monitors).w(146);
                            },
                        );
                        ui.separator();
                        switch(
                            ui,
                            "自动避让任务栏元素",
                            "自动停靠在任务栏空档里，宽度随可用空间伸缩",
                            &mut c.auto_position,
                        );
                        ui.separator();
                        if c.auto_position {
                            select(
                                ui,
                                "避让停靠侧",
                                "优先在任务栏的哪一侧寻找空位",
                                &mut c.auto_side,
                                &[("left", "左侧"), ("right", "右侧")],
                            );
                            ui.separator();
                            select(
                                ui,
                                "停靠对齐",
                                "在可用空档内对齐歌词条",
                                &mut c.auto_align,
                                &[("left", "左对齐"), ("center", "居中"), ("right", "右对齐")],
                            );
                        } else {
                            select(
                                ui,
                                "停靠位置",
                                "解锁后可拖动歌词条微调位置",
                                &mut c.position,
                                &[
                                    ("left", "左侧"),
                                    ("center", "居中"),
                                    ("right", "右侧"),
                                    ("tray_left", "托盘左侧"),
                                    ("custom", "自定义"),
                                ],
                            );
                        }
                    } else {
                        ui.separator();
                        row(
                            ui,
                            "浮动位置",
                            "按住歌词条拖动，松开后自动保存",
                            |ui| {
                                if ui.button("恢复位置").clicked() {
                                    c.float_x = None;
                                    c.float_cx = None;
                                    c.float_y = None
                                }
                            },
                        );
                    }
                    ui.separator();
                    switch(
                        ui,
                        "全屏时自动隐藏",
                        "在当前显示器上运行全屏程序时隐藏歌词",
                        &mut c.hide_on_fullscreen,
                    );
                });
                group(ui, "行为", |ui| {
                    switch(
                        ui,
                        "锁定位置",
                        "锁定后鼠标穿透，可从托盘菜单解锁",
                        &mut c.locked,
                    );
                    ui.separator();
                    switch(ui, "开机自启", "登录 Windows 时启动此版本", &mut self.auto);
                });
                group(ui, "听歌统计", |ui| {
                    switch(
                        ui,
                        "记录听歌统计",
                        "记录只保存在本机，不上传",
                        &mut c.stats_enabled,
                    );
                    ui.separator();
                    switch(
                        ui,
                        "统计页显示封面和头像",
                        "听满 8 秒后缓存配图",
                        &mut c.stats_images,
                    );
                    ui.separator();
                    row(
                        ui,
                        "查看统计",
                        "收听趋势、歌曲榜单和年度回顾",
                        |ui| {
                            if ui.button("听歌统计").clicked() {
                                desktop::panel("--stats")
                            }
                        },
                    );
                    ui.separator();
                    row(
                        ui,
                        "清空听歌统计",
                        "仅影响当前版本的数据目录",
                        |ui| {
                            if ui.button("清空…").clicked() {
                                self.confirm = 1
                            }
                        },
                    );
                });
                group(ui, "更新", |ui| {
                    row(ui, "当前版本", "任务栏歌词 · Rust + CPUI", |ui| {
                        ui.text(env!("CARGO_PKG_VERSION")).muted();
                    });
                    ui.separator();
                    switch(
                        ui,
                        "自动检查更新",
                        "每天最多自动检查一次",
                        &mut c.update_check,
                    );
                    ui.separator();
                    row(
                        ui,
                        "检查更新",
                        "仅检查官方仓库的适用版本",
                        |ui| {
                            if ui.button("检查更新").clicked() && self.checking.is_none() {
                                self.checking = crate::update::check(true);
                                ui.request_repaint_after(std::time::Duration::from_millis(150));
                                self.notice = "正在检查更新".into();
                            }
                        },
                    );
                    if !self.fixture
                        && let Ok(result) = fs::read_to_string(home().join("update.txt"))
                    {
                        row(
                            ui,
                            "上次检查",
                            result.lines().next().unwrap_or(""),
                            |ui| {
                                if result.starts_with("发现新版本 ")
                                    && self.download.is_none()
                                    && ui.button("更新并重启").clicked()
                                {
                                    self.notice = "下载并校验中，请保持窗口打开".into();
                                    self.download =
                                        Some(std::thread::spawn(crate::update::download));
                                    ui.request_repaint_after(std::time::Duration::from_millis(100));
                                }
                                if ui.button("发布页").clicked() {
                                    link("https://github.com/ChissaQAQ/TaskbarLyrics/releases")
                                }
                            },
                        )
                    }
                });
            }
            1 => {
                group(ui, "内容", |ui| {
                    select(
                        ui,
                        "第二行",
                        "选择译文、罗马音或只显示一行",
                        &mut c.second_line,
                        &[
                            ("translation", "译文或下一句"),
                            ("romaji", "罗马音或下一句"),
                            ("off", "关闭"),
                        ],
                    );
                    ui.separator();
                    switch(ui, "逐字歌词", "跟随播放进度高亮当前歌词", &mut c.karaoke);
                    ui.separator();
                    number(
                        ui,
                        "歌词偏移",
                        "单位为毫秒，正数提前，负数延后",
                        &mut c.offset_ms,
                        -3000,
                        3000,
                        50,
                    );
                });
                group(ui, "播放源", |ui| {
                    select(
                        ui,
                        "播放器来源",
                        "优先选择正在播放的媒体会话",
                        &mut c.player_source,
                        &[
                            ("auto", "自动选择"),
                            ("netease", "仅网易云音乐"),
                            ("qqmusic", "仅 QQ 音乐"),
                            ("others", "其他播放器"),
                        ],
                    );
                    ui.separator();
                    input(
                        ui,
                        "屏蔽播放器",
                        "多个应用名称用逗号分隔",
                        &mut self.blocked,
                    );
                    ui.separator();
                    switch(
                        ui,
                        "在线搜索歌词和配图",
                        "允许向网易云、QQ 音乐、LRCLIB、酷狗查询当前歌名、歌手和时长",
                        &mut c.online,
                    );
                });
                group(ui, "缓存", |ui| {
                    row(
                        ui,
                        "歌词缓存",
                        "保留 30 天，最多 400 首。原版缓存只读。",
                        |ui| {
                            if ui.button("清空缓存…").clicked() {
                                self.confirm = 2
                            }
                        },
                    );
                });
            }
            2 => {
                group(ui, "文字", |ui| {
                    input(ui, "字体", "主歌词和第二行使用相同字体", &mut c.font_family);
                    ui.separator();
                    number(
                        ui,
                        "字号",
                        "主歌词字号，单位为磅",
                        &mut c.font_size,
                        8,
                        24,
                        1,
                    );
                    ui.separator();
                    switch(ui, "加粗原文", "第二行保持常规字重", &mut c.font_bold);
                    ui.separator();
                    select(
                        ui,
                        "文字对齐",
                        "歌词在可用区域内的排列方式",
                        &mut c.text_align,
                        &[("left", "左对齐"), ("center", "居中"), ("right", "右对齐")],
                    );
                    ui.separator();
                    select(
                        ui,
                        "文字颜色",
                        "跟随系统任务栏明暗或自定义颜色",
                        &mut c.text_color_mode,
                        &[("auto", "跟随系统"), ("custom", "自定义")],
                    );
                    if c.text_color_mode == "custom" {
                        ui.separator();
                        input(ui, "原文颜色", "#RRGGBB", &mut c.text_color);
                        ui.separator();
                        input(ui, "译文颜色", "#RRGGBB", &mut c.trans_color)
                    }
                    ui.separator();
                    switch(ui, "文字阴影", "增强复杂背景下的可读性", &mut c.shadow);
                });
                group(ui, "布局", |ui| {
                    switch(ui, "专辑封面", "在歌词旁显示封面", &mut c.show_cover);
                    ui.separator();
                    switch(
                        ui,
                        "悬停控制按钮",
                        "鼠标悬停时显示播放和切歌按钮",
                        &mut c.show_controls,
                    );
                    ui.separator();
                    number(
                        ui,
                        "最大宽度",
                        "超出部分跟随歌词进度横向滚动",
                        &mut c.width,
                        100,
                        2000,
                        10,
                    );
                    ui.separator();
                    switch(
                        ui,
                        "固定歌词宽度",
                        "手动停靠或浮动时，短歌词也保持最大宽度",
                        &mut c.fixed_width,
                    );
                });
            }
            _ => {
                group(ui, "任务栏歌词", |ui| {
                    ui.row().items_center().gap(14).p(18).children(|ui|{
                    ui.image(&self.logo).w(54).h(54);
                    ui.column().w_fill().gap(5).children(|ui|{
                        ui.text(format!("任务栏歌词   {}",env!("CARGO_PKG_VERSION"))).text_size(18).font_semibold();
                        ui.text("把正在播放的歌词嵌进 Windows 任务栏的空白处，也可以切换为独立置顶浮窗。").muted();
                    });
                });
                });
                group(ui, "链接", |ui| {
                    for (name, desc, url) in [
                        (
                            "项目主页",
                            "github.com/ChissaQAQ/TaskbarLyrics",
                            "https://github.com/ChissaQAQ/TaskbarLyrics",
                        ),
                        (
                            "反馈问题",
                            "歌词抓错、显示异常或使用建议",
                            "https://github.com/ChissaQAQ/TaskbarLyrics/issues",
                        ),
                    ] {
                        row(ui, name, desc, |ui| {
                            if ui.button("打开").icon(Icon::ExternalLink).clicked() {
                                link(url)
                            }
                        });
                        ui.separator();
                    }
                    row(
                        ui,
                        "数据文件夹",
                        "设置、听歌记录和缓存保存在本机",
                        |ui| {
                            if ui.button("打开").icon(Icon::Folder).clicked() {
                                open_home()
                            }
                        },
                    );
                    ui.separator();
                    row(
                        ui,
                        "诊断日志",
                        "只在本机保留最近事件，不记录歌名",
                        |ui| {
                            if ui.button("打开诊断日志").icon(Icon::Folder).clicked()
                                && !self.fixture
                                && crate::diagnostics::open().is_err()
                            {
                                self.notice = "无法打开日志目录".into();
                            }
                        },
                    );
                });
                group(ui, "说明", |ui| {
                    row(
                        ui,
                        "播放信息",
                        "播放器需要开启系统媒体控件（SMTC）。未提供时间轴时，将从本机接入播放的时刻开始计时。",
                        |_| {},
                    );
                    ui.separator();
                    row(
                        ui,
                        "歌词来源",
                        "QQ 音乐播放时优先查 QQ 音乐，其他来源优先查网易云。逐字歌词来自酷狗。",
                        |_| {},
                    );
                });
            }
        }
    }

    fn nav(&mut self, ui: &mut Ui) {
        let t = ui.theme();
        ui.column()
            .w(207)
            .h_fill()
            .px(8)
            .pt(17)
            .gap(4)
            .children(|ui| {
                ui.row()
                    .px(11)
                    .items_center()
                    .gap(11)
                    .pb(11)
                    .children(|ui| {
                        ui.image(&self.logo).w(36).h(36);
                        ui.column().gap(2).children(|ui| {
                            ui.text("任务栏歌词").font_semibold().text_size(16);
                            ui.text("设置").text_size(13).muted();
                        });
                    });
                for (i, ic) in [Icon::Settings, Icon::Music, Icon::Palette, Icon::Info]
                    .into_iter()
                    .enumerate()
                {
                    let active = self.tab == i;
                    let (_, r) = ui
                        .row()
                        .w_fill()
                        .h(39)
                        .items_center()
                        .rounded(5)
                        .bg(if active { t.muted } else { t.background })
                        .hover(|s| s.bg(t.muted))
                        .gap(12)
                        .children_with_response(|ui| {
                            ui.column()
                                .w(3)
                                .h(17)
                                .rounded(2)
                                .bg(if active {
                                    t.accent
                                } else {
                                    t.background.alpha(0.)
                                })
                                .children(|_| {});
                            ui.icon(ic).size(16);
                            ui.text(TABS[i]).text_size(14);
                        });
                    if r.clicked() {
                        self.tab = i;
                        self.confirm = 0;
                        self.notice.clear()
                    }
                }
            });
    }
    fn overview(&mut self, ui: &mut Ui) {
        let b = self.board.as_mut().unwrap();
        let mut annual = b.annual;
        b.update(ui.theme().is_dark());
        if let Some([p]) = ui.file_dialog_result("picture") {
            self.status = if b.image().is_some_and(|bytes| write(p, &bytes).is_ok()) {
                "图片已保存"
            } else {
                "图片保存失败"
            }
            .into();
        }
        if let Some([p]) = ui.file_dialog_result("backup") {
            self.status = if history::export(p).is_ok() {
                "备份已保存"
            } else {
                "备份失败"
            }
            .into();
        }
        if let Some(paths) = ui.file_dialog_result("merge") {
            self.status = match history::merge(paths) {
                Ok(n) => {
                    b.refresh();
                    format!("合并了 {n} 条记录")
                }
                Err(e) => format!("导入失败  {e}"),
            };
        }
        let bg = Color::hex(if ui.theme().is_dark() {
            0x191f2b
        } else {
            0xf3f6fb
        });
        ui.column().w_fill().h_fill().bg(bg).gap(0).children(|ui| {
            ui.column().w_fill().px(24).py(16).gap(6).children(|ui| {
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    if annual {
                        if ui.button("返回统计").ghost().clicked() {
                            annual = false;
                        }
                        ui.select(&mut b.year, &b.years).w(104);
                        ui.select(&mut b.source, &b.sources).w(128);
                        b.sort_controls(ui);
                        ui.spacer();
                    } else {
                        ui.column().gap(3).children(|ui| {
                            ui.text("听歌统计").text_size(24).font_semibold();
                            ui.text(&b.since).text_size(13).muted();
                        });
                        ui.spacer();
                        ui.select(&mut b.source, &b.sources).w(140);
                        if ui
                            .button("年度报告")
                            .primary()
                            .icon(Icon::Calendar)
                            .clicked()
                        {
                            annual = true;
                        }
                    }
                    if ui.button("保存图片").ghost().icon(Icon::Save).clicked() {
                        ui.show_file_dialog(
                            "picture",
                            FileDialog::save_file()
                                .file_name(if annual {
                                    "年度听歌报告.png"
                                } else {
                                    "听歌统计.png"
                                })
                                .filter("PNG", &["png"]),
                        );
                    }
                    if ui.button("复制").ghost().icon(Icon::Copy).clicked()
                        && let Some(p) = b.image().and_then(ClipboardImage::from_png)
                    {
                        ui.copy_image(p);
                        self.status = "已复制图片".into();
                    }
                    if !annual && ui.button("刷新").ghost().icon(Icon::Refresh).clicked() {
                        b.refresh();
                        self.status.clear()
                    }
                });
                if b.annual != annual {
                    b.annual = annual;
                    self.status.clear();
                }
                if !self.status.is_empty() {
                    ui.text(&self.status).muted();
                }
            });
            b.update(ui.theme().is_dark());
            self.chart_hover = None;
            let mut chart_area = |ui: &mut Ui, b: &Board, id, h: i32| {
                let revision = b.revision(ui.pointer());
                if ui
                    .custom_area(id, Sizing::FILL, h)
                    .revision(revision)
                    .hovered()
                {
                    self.chart_hover = ui.pointer().map(|pos| (id, pos));
                    // CPUI 在同一自绘区内移动时不会主动重绘。
                    ui.request_repaint_after(std::time::Duration::from_millis(40));
                }
            };
            ui.scroll().h_fill().w_fill().children(|ui| {
                ui.column().w_fill().px(24).pb(20).gap(14).children(|ui| {
                    if annual {
                        chart_area(ui, b, 5, b.height());
                    } else {
                        ui.custom_area(1, Sizing::FILL, 113)
                            .revision(b.revision(None));
                        ui.row().w_fill().items_center().gap(5).children(|ui| {
                            ui.text("听歌趋势").text_size(17).font_semibold();
                            ui.spacer();
                            tabs(ui, &mut b.trend, &["近 30 天", "近 12 周", "近 12 个月"]);
                        });
                        chart_area(ui, b, 2, 170);
                        ui.row().w_fill().items_center().gap(5).children(|ui| {
                            ui.text("收听排行").text_size(17).font_semibold();
                            ui.spacer();
                            b.sort_controls(ui);
                            ui.column().w(10).children(|_| {});
                            ui.segmented(&mut b.period).children(|g| {
                                for i in [1, 2, 5, 4] {
                                    g.item(i, PERIODS[i]);
                                }
                            });
                        });
                        b.update(ui.theme().is_dark());
                        chart_area(ui, b, 3, b.height());
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            ui.text("数据只保存在本机").font_semibold();
                            ui.spacer();
                            if ui.button("导入合并…").clicked() {
                                ui.show_file_dialog(
                                    "merge",
                                    FileDialog::open_files().filter("听歌记录", &["zip", "jsonl"]),
                                )
                            }
                            if ui.button("导出备份…").clicked() {
                                ui.show_file_dialog(
                                    "backup",
                                    FileDialog::save_file()
                                        .file_name(format!("听歌统计-{}.zip", now()))
                                        .filter("ZIP", &["zip"]),
                                )
                            }
                            if ui.button("打开文件夹").clicked() {
                                open_home()
                            }
                        });
                    }
                });
            });
        });
    }
}
pub fn tabs(ui: &mut Ui, index: &mut usize, labels: &[&str]) {
    ui.segmented(index).children(|g| {
        for (i, label) in labels.iter().enumerate() {
            g.item(i, label);
        }
    });
}
impl App for Panel {
    fn ui(&mut self, ui: &mut Ui) {
        self.poll_guide(ui);
        if self.checking.as_ref().is_some_and(|job| job.is_finished()) {
            self.notice = self
                .checking
                .take()
                .unwrap()
                .join()
                .unwrap_or_else(|_| "检查失败".into());
        } else if self.checking.is_some() {
            ui.request_repaint_after(std::time::Duration::from_millis(150));
        }
        if let Some(job) = self.download.take() {
            if job.is_finished() {
                match job
                    .join()
                    .unwrap_or_else(|_| Err(std::io::Error::other("更新失败")))
                    .and_then(crate::update::install)
                {
                    Ok(()) => {
                        ui.close_window();
                        return;
                    }
                    Err(e) => self.notice = e.to_string(),
                }
            } else {
                self.download = Some(job);
                ui.request_repaint_after(std::time::Duration::from_millis(150));
            }
        }
        let frame = (ui.theme().is_dark(), ui.scale_factor());
        if !self.fixture && self.frame != Some(frame) && desktop::frame(frame.0).is_some() {
            self.frame = Some(frame);
        }
        if self.tab >= 4 {
            self.overview(ui);
            return;
        }
        let t = ui.theme();
        ui.column().gap(0).h_fill().w_fill().children(|ui| {
            ui.row().gap(0).w_fill().h_fill().children(|ui| {
                self.nav(ui);
                ui.column().w(1).h_fill().bg(t.border).children(|_| {});
                ui.column().w_fill().h_fill().gap(0).children(|ui| {
                    if self.tab == 2 {
                        self.preview_light = if self.fixture {
                            !t.is_dark()
                        } else {
                            desktop::light()
                        };
                        ui.column().w_fill().px(26).pt(18).gap(12).children(|ui| {
                            ui.row().w_fill().items_center().children(|ui| {
                                ui.text(TABS[2]).font_semibold().text_size(25);
                                ui.spacer();
                                ui.text("实时预览 · 悬停查看播放信息").muted().text_size(13);
                            });
                            self.preview_hover =
                                ui.custom_area(PREVIEW, Sizing::FILL, 66).hovered();
                        });
                    }
                    ui.scroll().w_fill().h_fill().children(|ui| {
                        ui.column()
                            .w_fill()
                            .px(26)
                            .py(18)
                            .gap(20)
                            .children(|ui| self.settings(ui));
                    });
                });
            });
            ui.separator();
            if self.confirm != 0 {
                ui.row()
                    .p(12)
                    .items_center()
                    .w_fill()
                    .gap(10)
                    .children(|ui| {
                        ui.text(match self.confirm {
                            1 => "清空听歌记录和配图？",
                            2 => "清空歌词缓存？",
                            _ => "恢复默认设置？保存后生效。",
                        });
                        ui.spacer();
                        if ui.button("确认").clicked() {
                            if self.confirm == 3 {
                                self.baseline = None;
                                self.cfg = Config::default();
                                self.blocked = self.cfg.player_blocklist.join(", ")
                            } else if !self.fixture {
                                let mut ok = true;
                                for (name, ext) in [
                                    ("stats", "jsonl"),
                                    ("art-cache", "png"),
                                    ("lyrics-cache", "json"),
                                ] {
                                    if (self.confirm == 2) != (name == "lyrics-cache") {
                                        continue;
                                    }
                                    for e in fs::read_dir(home().join(name))
                                        .into_iter()
                                        .flatten()
                                        .flatten()
                                    {
                                        if e.path().extension().is_some_and(|s| s == ext) {
                                            ok &= fs::remove_file(e.path()).is_ok()
                                        }
                                    }
                                }
                                self.notice = if ok {
                                    "已清空"
                                } else {
                                    "部分文件正在使用"
                                }
                                .into()
                            }
                            self.confirm = 0
                        }
                        if ui.button("取消").clicked() {
                            self.confirm = 0
                        }
                    });
            } else {
                ui.row()
                    .w_fill()
                    .items_center()
                    .px(18)
                    .py(13)
                    .gap(8)
                    .children(|ui| {
                        if ui.button("恢复默认设置").clicked() {
                            self.confirm = 3
                        }
                        ui.text(&self.notice).muted();
                        ui.spacer();
                        if ui.button("确定").primary().w(88).clicked() && self.save() {
                            ui.close_window()
                        }
                        if ui.button("应用").w(88).clicked() {
                            self.save();
                        }
                        if ui.button("取消").w(88).clicked() {
                            ui.close_window()
                        }
                    });
            }
        });
    }
    fn paint(&mut self, id: u32, f: &mut Frame, r: Rect) {
        if id == PREVIEW && self.tab == 2 {
            let light = self.preview_light;
            let hover = self.preview_hover;
            let scale = f.scale();
            let w = ((r.w - 20.) * scale).round().max(1.) as u32;
            let h = (48. * scale).round() as u32;
            let size = (w, h);
            if self.preview.as_ref().is_none_or(|p| {
                p.cfg != self.cfg || p.size != size || p.light != light || p.hover != hover
            }) {
                self.preview = Some(Preview::new(&self.cfg, light, hover, size, scale, false));
            }
            let p = self.preview.as_ref().unwrap();
            f.rounded(r, 8., Color::hex(if light { 0xe3eaf4 } else { 0x202838 }));
            let width = p.visible as f32 / scale;
            let x = ((r.x + (r.w - width) / 2.) * scale).round() / scale;
            let y = ((r.y + (r.h - h as f32 / scale) / 2.) * scale).round() / scale;
            f.pixels_scaled(
                Rect::new(x, y, width, h as f32 / scale),
                p.visible,
                h,
                &p.pixels,
                r,
            );
            return;
        }
        if let Some(b) = &self.board {
            let pointer = self
                .chart_hover
                .filter(|(tag, _)| *tag == id)
                .map(|(_, pos)| pos);
            b.draw(id, f, r, pointer)
        }
    }
}
pub fn render(app: &mut impl App, w: u32, h: u32, scale: f32, dark: bool) -> Option<Vec<u8>> {
    let mut fonts = cpui::FontSet::default();
    fonts.ui = vec![FontSpec::Name("Microsoft YaHei UI".into())];
    let mut target = Offscreen::with_fonts(w as f32, h as f32, scale, &fonts).ok()?;
    let mut ctx = Context::new(theme(dark));
    for _ in 0..3 {
        ctx.frame(&mut target, app);
    }
    Some(capture(&target))
}
fn capture(target: &Offscreen) -> Vec<u8> {
    let pixels = &target.snapshot().pixels;
    let mut bytes = Vec::with_capacity(pixels.len() * 4);
    for pixel in pixels {
        let [b, g, r, a] = pixel.to_le_bytes();
        bytes.extend_from_slice(&[r, g, b, a]);
    }
    cpui_render::png::encode(target.snapshot().width, target.snapshot().height, &bytes)
}
fn dimensions(tab: usize) -> (u32, u32, u32, u32) {
    match tab {
        4 | 5 => (920, 760, 760, 520),
        _ => (820, 660, 720, 540),
    }
}
pub fn shots(dir: &Path) {
    welcome::shots(dir);
    for tab in 0..6 {
        let (w, h, mw, mh) = dimensions(tab);
        let mut panel = Panel::new(tab, true);
        for (width, height, dark, scale, tag) in [
            (w, h, false, 1., "panel"),
            (w, h, true, 1., "dark"),
            (mw, mh, false, 1.25, "compact"),
        ] {
            let png = render(&mut panel, width, height, scale, dark).unwrap();
            write(&dir.join(format!("{tag}{tab}.png")), &png).unwrap();
        }
        if let Some(b) = &mut panel.board {
            write(&dir.join(format!("share{tab}.png")), &b.image().unwrap()).unwrap();
        }
        if tab == 3 {
            let mut saved = panel.cfg.clone();
            saved.online = true;
            saved.auto_side = "left".into();
            panel.cfg.font_size = 19;
            panel.sync_guide(saved.clone(), true);
            assert!(panel.auto && panel.auto_before && panel.cfg.online);
            assert_eq!(panel.cfg.auto_side, "left");
            assert_eq!(panel.cfg.font_size, 19);
            assert_eq!(panel.baseline, Some(saved));
        }
    }
    preview_shots(dir);
    chart_shots(dir);
    crate::dashboard::recent_shots(dir);
}
fn preview_shots(dir: &Path) {
    let mut panel = Panel::new(2, true);
    let mut fonts = cpui::FontSet::default();
    fonts.ui = vec![FontSpec::Name("Microsoft YaHei UI".into())];
    let mut target = Offscreen::with_fonts(820., 660., 1., &fonts).unwrap();
    let mut ctx = Context::new(theme(false));
    for _ in 0..3 {
        ctx.frame(&mut target, &mut panel);
    }
    let initial = panel.preview.as_ref().unwrap().pixels.clone();
    panel.cfg.text_align = "right".into();
    panel.cfg.font_bold = true;
    ctx.frame(&mut target, &mut panel);
    let right = panel.preview.as_ref().unwrap().pixels.clone();
    assert!(initial != right);
    ctx.input.pointer = Some((490., 91.));
    ctx.frame(&mut target, &mut panel);
    ctx.frame(&mut target, &mut panel);
    let preview = panel.preview.as_ref().unwrap();
    assert!(preview.hover && preview.pixels != right);
    write(&dir.join("appearance-hover.png"), &capture(&target)).unwrap();
}
fn chart_shots(dir: &Path) {
    let mut fonts = cpui::FontSet::default();
    fonts.ui = vec![FontSpec::Name("Microsoft YaHei UI".into())];
    for (name, tab, x, y) in [
        ("trend", 4, 864., 324.),
        ("hours", 4, 630., 458.),
        ("heat", 4, 592., 616.),
        ("single", 4, 615., 270.),
        ("annual", 5, 454., 565.),
    ] {
        let mut panel = Panel::new(tab, true);
        if name == "single" {
            panel.board.as_mut().unwrap().source = "cloudmusic".into();
        }
        let mut target = Offscreen::with_fonts(920., 760., 1., &fonts).unwrap();
        let mut ctx = Context::new(theme(name == "annual"));
        for _ in 0..3 {
            ctx.frame(&mut target, &mut panel);
        }
        ctx.input.pointer = Some((460., 320.));
        if matches!(name, "hours" | "heat" | "single") {
            ctx.input.scroll = panel.board.as_ref().unwrap().list_height() as f32
                + if name == "single" { 354. } else { 166. };
        }
        ctx.frame(&mut target, &mut panel);
        ctx.input.pointer = None;
        for _ in 0..2 {
            ctx.frame(&mut target, &mut panel);
        }
        let base = target.snapshot().pixels.clone();
        // 排除滚动条的淡入淡出。
        let changed = |target: &Offscreen| {
            base.iter()
                .zip(&target.snapshot().pixels)
                .enumerate()
                .filter(|(i, (a, b))| i % 920 < 890 && a != b)
                .count()
        };
        ctx.input.pointer = Some((x, y));
        for _ in 0..2 {
            ctx.frame(&mut target, &mut panel);
        }
        write(&dir.join(format!("hover-{name}.png")), &capture(&target)).unwrap();
        assert!(changed(&target) > 3000, "hover {name}");
        if name == "hours" {
            let first = target.snapshot().pixels.clone();
            ctx.input.pointer = Some((x - 35., y));
            ctx.frame(&mut target, &mut panel);
            assert!(
                first
                    .iter()
                    .zip(&target.snapshot().pixels)
                    .filter(|(a, b)| a != b)
                    .count()
                    > 1000,
                "adjacent bars"
            );
        }
        ctx.input.pointer = None;
        for _ in 0..2 {
            ctx.frame(&mut target, &mut panel);
        }
        assert_eq!(changed(&target), 0, "leave {name}");
    }
}
// 隐藏运行真实的 CPUI 窗口，回读系统保存的两档图标和 DWM 属性。
pub fn frame_probe(log: std::path::PathBuf) {
    struct Probe(std::path::PathBuf);
    impl App for Probe {
        fn ui(&mut self, _: &mut Ui) {}
        fn update(&mut self, app: &mut cpui::AppControl<'_>) {
            use windows_sys::Win32::{Graphics::Dwm::*, UI::WindowsAndMessaging::*};
            let mut result = Vec::new();
            for dark in [false, true] {
                let (h, set) = desktop::frame(dark).expect("panel");
                assert!(set, "DWM write");
                unsafe {
                    assert_eq!(IsWindowVisible(h), 0);
                    for size in [ICON_SMALL, ICON_BIG] {
                        assert_ne!(SendMessageW(h, WM_GETICON, size as _, 0), 0);
                    }
                    if !desktop::high_contrast() {
                        for (attr, expected) in [
                            (DWMWA_CAPTION_COLOR, if dark { 0x202020 } else { 0xf3f3f3 }),
                            (DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND),
                            (DWMWA_USE_IMMERSIVE_DARK_MODE, dark as i32),
                        ] {
                            let mut value = -1i32;
                            let hr = DwmGetWindowAttribute(
                                h,
                                attr as _,
                                (&mut value as *mut i32).cast(),
                                4,
                            );
                            result.push((attr, hr, value));
                            // 部分系统对只写属性的回读返回 E_INVALIDARG。
                            if hr >= 0 {
                                assert_eq!(value, expected);
                            } else {
                                assert_eq!(hr, -2147024809);
                            }
                        }
                    }
                }
            }
            std::fs::write(&self.0, serde_json::to_vec(&result).unwrap()).unwrap();
            app.quit();
        }
    }
    cpui::run(
        Options::new("任务栏歌词 - 窗口验证")
            .visible(false)
            .icon(Panel::new(0, true).logo),
        Probe(log),
    )
    .unwrap();
}
pub fn run(tab: usize) -> Result<(), cpui::Error> {
    let (w, h, mw, mh) = dimensions(tab);
    let title = match tab {
        4 | 5 => "任务栏歌词 - 听歌统计",
        _ => "任务栏歌词 - 设置",
    };
    let panel = Panel::new(tab, false);
    let opt = Options::new(title)
        .icon(panel.logo.clone())
        .size(w as i32, h as i32)
        .min_size(mw as i32, mh as i32)
        .font(FontSpec::Name("Microsoft YaHei UI".into()))
        .theme(theme(!desktop::apps_light()));
    cpui::run(opt, panel)
}
