//! 新安装时使用独立的 CPUI 窗口。主窗口照常接收媒体事件，不会因为切歌关闭引导。
use super::{Preview, capture, desktop, monitors, tabs, theme};
use crate::config::{Config, home, write};
use cpui::{
    App, Bitmap, Color, Context, FontSpec, Frame, IconName as Icon, Offscreen, Options, Rect,
    Sizing, Ui,
};
use std::{
    path::Path,
    thread::JoinHandle,
    time::{Duration, Instant},
};

mod scene;
const WIDTH: u32 = 650;
const HEIGHT: u32 = 558;
const BANNER: u32 = 1;

// 旧配置迁移完成后才判断。只记录已展示，不在点“开始使用”前保存任何选择。
fn prepare(path: &Path) -> std::io::Result<bool> {
    if path.try_exists()? {
        return Ok(false);
    }
    let cfg = Config {
        mode: "taskbar".into(),
        ..Config::default()
    };
    write(path, &serde_json::to_vec_pretty(&cfg)?)?;
    Ok(true)
}
pub fn first_run() {
    let path = home().join("config.json");
    if !matches!(prepare(&path), Ok(true)) {
        return;
    }
    if std::env::current_exe()
        .and_then(|exe| std::process::Command::new(exe).arg("--welcome").spawn())
        .is_err()
    {
        // 无法打开独立窗口时，回退到歌词条内的提示。
        let mut cfg = Config::load();
        cfg.show_guide = true;
        let _ = cfg.save();
    }
}

struct Welcome {
    replay: bool,
    original: Config,
    cfg: Config,
    startup: bool,
    was_startup: bool,
    fixture: bool,
    logo: Bitmap,
    styled: Option<(bool, f32)>,
    preview: Option<Preview>,
    hover: bool,
    dark: bool,
    error: &'static str,
    player: Option<&'static str>,
    checked: bool,
    detector: Option<JoinHandle<Option<&'static str>>>,
    next_check: Instant,
}
impl Welcome {
    fn new(fixture: bool) -> Self {
        let cfg = if fixture {
            Config {
                mode: "taskbar".into(),
                ..Config::default()
            }
        } else {
            Config::load()
        };
        let startup = !fixture && desktop::autostart();
        Self {
            replay: false,
            original: cfg.clone(),
            cfg,
            startup,
            was_startup: startup,
            fixture,
            logo: Bitmap::from_png(include_bytes!("../../assets/app.png")).expect("app.png"),
            styled: None,
            preview: None,
            hover: false,
            dark: false,
            error: "",
            player: None,
            checked: fixture,
            detector: None,
            next_check: Instant::now(),
        }
    }
    fn detect(&mut self, ui: &mut Ui) {
        if self.fixture {
            return;
        }
        if self.detector.as_ref().is_some_and(|h| h.is_finished()) {
            self.player = self.detector.take().unwrap().join().unwrap_or_default();
            self.checked = true;
            self.next_check = Instant::now() + Duration::from_secs(2);
        }
        if self.detector.is_none() && Instant::now() >= self.next_check {
            let cfg = self.cfg.clone();
            self.detector = Some(std::thread::spawn(move || {
                crate::media::detect_player(&cfg)
            }));
        }
        ui.request_repaint_after(if self.detector.is_some() {
            Duration::from_millis(300)
        } else {
            Duration::from_secs(2)
        });
    }
    fn apply(&mut self) -> bool {
        if self.fixture {
            return true;
        }
        if self.cfg.monitor != self.original.monitor && desktop::taskbar(self.cfg.monitor).is_null()
        {
            self.error = "请重新选择可用的显示器";
            self.cfg.monitor = 0;
            return false;
        }
        if self.cfg != self.original && self.cfg.apply(Some(&self.original)).is_err() {
            self.error = "无法保存设置，请检查目录权限";
            return false;
        }
        self.original = self.cfg.clone();
        if self.startup != self.was_startup && desktop::set_autostart(self.startup).is_err() {
            self.error = "设置已保存，开机自启更改失败";
            return false;
        }
        true
    }
    fn content(&mut self, ui: &mut Ui) {
        let t = ui.theme();
        let region = ui.custom_area(BANNER, Sizing::FILL, 162).response();
        let r = region.rect();
        self.hover = region.hovered()
            && ui.pointer().is_some_and(|(x, y)| {
                let side = if self.cfg.auto_side == "left" {
                    x - r.x
                } else {
                    r.x + r.w - x
                };
                y >= r.y + r.h - 52. && side < r.w / 2. - 52.
            });
        let group = |ui: &mut Ui, rows: &mut dyn FnMut(&mut Ui)| {
            ui.column()
                .w_fill()
                .rounded(9)
                .border(1, t.border)
                .bg(if t.is_dark() {
                    Color::hex(0x2b2b2b)
                } else {
                    Color::hex(0xfdfdfd)
                })
                .gap(0)
                .children(rows);
        };
        group(ui, &mut |ui| {
            let location = if self.cfg.mode == "floating" {
                "当前为浮动模式，可在通用设置中切换"
            } else if !self.cfg.auto_position {
                "手动停靠位置可在通用设置中调整"
            } else {
                "自动避让任务栏上的其他图标"
            };
            setting(ui, Icon::Monitor, "显示位置", location, |ui| {
                if self.cfg.mode == "floating" {
                    ui.text("浮动模式").muted().text_size(13);
                    return;
                }
                let options = monitors(self.fixture, self.cfg.monitor);
                ui.select(&mut self.cfg.monitor, &options).w(126);
                if self.cfg.auto_position {
                    let mut side = usize::from(self.cfg.auto_side == "right");
                    tabs(ui, &mut side, &["左侧", "右侧"]);
                    self.cfg.auto_side = if side == 0 { "left" } else { "right" }.into();
                }
            });
            ui.separator();
            let desc = if self.player.is_some() {
                "已识别歌曲，切歌时会自动跟随"
            } else {
                "在播放器中开启「系统媒体控件」，然后播放一首歌"
            };
            setting(ui, Icon::Headphones, "播放器检测", desc, |ui| {
                if let Some(name) = self.player {
                    let green = Color::hex(if t.is_dark() { 0x76dfb1 } else { 0x117751 });
                    ui.icon(Icon::Check).size(16).text_color(green);
                    ui.text(name).text_color(green).text_size(13);
                } else {
                    ui.text(if self.checked {
                        "等待播放"
                    } else {
                        "正在检测…"
                    })
                    .muted()
                    .text_size(13);
                }
            });
        });
        group(ui, &mut |ui| {
            setting(
                ui,
                Icon::Cloud,
                "在线搜索歌词和配图",
                "开启后向曲库发送歌名、歌手和时长。关闭时只使用本地缓存",
                |ui| {
                    ui.switch(&mut self.cfg.online, "");
                },
            );
            ui.separator();
            setting(
                ui,
                Icon::Power,
                "开机自启动",
                "登录 Windows 时自动在任务栏显示歌词",
                |ui| {
                    ui.switch(&mut self.startup, "");
                },
            );
        });
    }
}
fn setting(ui: &mut Ui, icon: Icon, title: &str, description: &str, control: impl FnOnce(&mut Ui)) {
    let t = ui.theme();
    ui.row()
        .w_fill()
        .h(65)
        .items_center()
        .px(18)
        .gap(14)
        .children(|ui| {
            ui.icon(icon).size(19).text_color(t.accent);
            ui.column().w_fill().gap(3).children(|ui| {
                ui.text(title).text_size(14).font_semibold();
                ui.text(description).muted().text_size(13);
            });
            ui.row().items_center().gap(9).children(control);
        });
}
impl App for Welcome {
    fn ui(&mut self, ui: &mut Ui) {
        let t = ui.theme();
        self.dark = t.is_dark();
        let style = (self.dark, ui.scale_factor());
        if !self.fixture && self.styled != Some(style) && desktop::frame(self.dark).is_some() {
            self.styled = Some(style);
        }
        self.detect(ui);
        ui.column().w_fill().h_fill().gap(0).children(|ui| {
            ui.scroll().w_fill().h_fill().children(|ui| {
                ui.column()
                    .w_fill()
                    .px(22)
                    .pt(20)
                    .pb(16)
                    .gap(14)
                    .children(|ui| self.content(ui));
            });
            ui.separator();
            ui.row()
                .items_center()
                .h(64)
                .w_fill()
                .px(22)
                .gap(10)
                .children(|ui| {
                    if self.error.is_empty() {
                        ui.text(if self.replay {
                            "已载入当前设置，关闭窗口不会保存改动"
                        } else {
                            "以后可右键歌词栏或托盘图标打开设置"
                        })
                        .muted()
                        .text_size(13);
                    } else {
                        ui.text(self.error)
                            .text_color(Color::hex(if self.dark { 0xffb5ae } else { 0xb02924 }))
                            .text_size(13);
                    }
                    ui.spacer();
                    if ui
                        .button(if self.replay { "取消" } else { "跳过" })
                        .ghost()
                        .w(76)
                        .clicked()
                    {
                        ui.close_window();
                    }
                    if ui
                        .button(if self.replay {
                            "保存设置"
                        } else {
                            "开始使用"
                        })
                        .primary()
                        .w(108)
                        .clicked()
                        && self.apply()
                    {
                        ui.close_window();
                    }
                });
        });
    }
    fn paint(&mut self, id: u32, f: &mut Frame, r: Rect) {
        if id != BANNER || r.w < 100. {
            return;
        }
        let scale = f.scale();
        let size = (
            ((r.w / 2. - 64.) * scale).round().max(1.) as u32,
            (48. * scale).round() as u32,
        );
        if self.preview.as_ref().is_none_or(|p| {
            p.size != size || p.light == self.dark || p.hover != self.hover || p.cfg != self.cfg
        }) {
            self.preview = Some(Preview::new(
                &self.cfg, !self.dark, self.hover, size, scale, true,
            ));
        }
        scene::draw(f, r, &self.logo, self.preview.as_ref().unwrap());
    }
}
pub fn run(replay: bool) -> Result<(), cpui::Error> {
    let mut app = Welcome::new(false);
    app.replay = replay;
    let options = Options::new(if replay {
        "任务栏歌词 - 新手引导"
    } else {
        "任务栏歌词 - 首次设置"
    })
    .size(WIDTH as i32, HEIGHT as i32)
    .min_size(570, 420)
    .centered()
    .icon(app.logo.clone())
    .font(FontSpec::Name("Microsoft YaHei UI".into()))
    .theme(theme(!desktop::apps_light()));
    cpui::run(options, app)
}
pub fn shots(dir: &Path) {
    // 用单独的目录验证首次启动和已有配置的行为，不触碰用户配置、注册表或实际播放器。
    let file = dir.join(format!(
        "first-run-{}/config.json",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    assert!(prepare(&file).unwrap());
    let mut saved: Config = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert!(!saved.online && !saved.show_guide && saved.mode == "taskbar");
    saved.monitor = 1;
    saved.online = true;
    let data = serde_json::to_vec(&saved).unwrap();
    write(&file, &data).unwrap();
    assert!(!prepare(&file).unwrap());
    assert_eq!(std::fs::read(&file).unwrap(), data);
    let mut app = Welcome::new(true);
    let mut fonts = cpui::FontSet::default();
    fonts.ui = vec![FontSpec::Name("Microsoft YaHei UI".into())];
    for (dark, hover, w, h, scale, file) in [
        (false, false, WIDTH, HEIGHT, 1., "welcome-light"),
        (true, true, WIDTH, HEIGHT, 1., "welcome-dark"),
        (false, false, 570, HEIGHT, 1.5, "welcome-compact"),
        (false, false, WIDTH, HEIGHT, 1., "welcome-replay"),
    ] {
        app.replay = file == "welcome-replay";
        app.cfg.online = dark || app.replay;
        app.cfg.monitor = i32::from(dark || app.replay);
        app.startup = app.replay;
        app.cfg.auto_side = if dark { "left" } else { "right" }.into();
        app.player = dark.then_some("网易云音乐");
        let mut target = Offscreen::with_fonts(w as f32, h as f32, scale, &fonts).unwrap();
        let mut ctx = Context::new(theme(dark));
        if hover {
            ctx.input.pointer = Some((118., 153.));
        }
        for _ in 0..4 {
            ctx.frame(&mut target, &mut app);
        }
        assert_eq!(app.hover, hover);
        write(&dir.join(format!("{file}.png")), &capture(&target)).unwrap();
        if w == WIDTH {
            let mut click = |app: &mut Welcome, x, y| {
                ctx.input.pointer = Some((x, y));
                ctx.input.pressed = true;
                ctx.frame(&mut target, app);
                ctx.input.released = true;
                ctx.frame(&mut target, app).close_window
            };
            if app.replay {
                assert!(!click(&mut app, 585., 374.));
                assert!(!app.cfg.online);
                assert!(click(&mut app, 472., 527.));
            } else if !dark {
                assert!(!click(&mut app, 531., 228.));
                assert_eq!(app.cfg.auto_side, "left");
                assert!(!click(&mut app, 585., 374.));
                assert!(app.cfg.online);
                assert!(!click(&mut app, 585., 438.));
                assert!(app.startup);
                assert!(click(&mut app, 472., 527.));
                assert!(!app.original.online && !app.was_startup);
                app.startup = false;
            } else {
                assert!(click(&mut app, 574., 527.));
            }
        }
    }
}
