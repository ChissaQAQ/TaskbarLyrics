use crate::view::{LINE_MS, NEXT, Surface, TOP};
use std::{
    fs,
    path::Path,
    thread::sleep,
    time::{Duration, Instant},
};
use windows_sys::Win32::Media::{timeBeginPeriod, timeEndPeriod};

fn save(dir: &Path, name: &str, buf: &[u32]) {
    let bytes: Vec<_> = buf.iter().flat_map(|p| p.to_le_bytes()).collect();
    fs::write(dir.join(name), bytes).unwrap();
}
pub fn run(dir: &str) {
    let start = Instant::now();
    let dir = Path::new(dir);
    fs::create_dir_all(dir).unwrap();
    let mut surface = Surface::new(280, 48, 1.);
    surface.app.set(TOP, NEXT, LINE_MS, vec![]);
    let mut pixels = vec![0u32; 280 * 48];
    let mut draw = |i: u64, out: &mut [u32]| {
        surface.app.elapsed = i * 1000 / 60 % LINE_MS;
        out.copy_from_slice(surface.draw());
        std::hint::black_box(out);
    };
    draw(0, &mut pixels);
    let first = start.elapsed().as_secs_f64() * 1000.;
    save(dir, "first.bgra", &pixels);
    for i in 1..=90 {
        draw(i, &mut pixels);
    }
    save(dir, "mid.bgra", &pixels);
    fs::write(dir.join("ready"), format!("{first:.4}")).unwrap();
    let go = dir.join("go");
    while !go.exists() {
        if start.elapsed().as_secs() > 60 {
            return;
        }
        sleep(Duration::from_millis(50));
    }
    let mut us = Vec::with_capacity(720);
    unsafe {
        timeBeginPeriod(1);
    }
    let t = Instant::now();
    for i in 0..720 {
        let ms = (i as f64 * 1000. / 60. - t.elapsed().as_secs_f64() * 1000.).round() as u64;
        if ms > 0 {
            sleep(Duration::from_millis(ms));
        }
        let at = Instant::now();
        draw(i, &mut pixels);
        us.push(at.elapsed().as_micros());
    }
    unsafe {
        timeEndPeriod(1);
    }
    fs::write(
        dir.join("times"),
        us.iter()
            .map(u128::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    sleep(Duration::from_millis(400));
}

pub fn samples(dir: &str) {
    let dir = Path::new(dir);
    fs::create_dir_all(dir).unwrap();
    let mut s = Surface::new(420, 72, 1.5);
    s.app.title = "晚风穿过长街".into();
    s.app.artist = "任务栏歌词 · 演示".into();
    s.app.panel = true;
    s.app.demo(1470);
    for (name, right, hover) in [
        ("left", false, false),
        ("right", true, false),
        ("controls", true, true),
    ] {
        s.app.cfg.text_align = if right { "right" } else { "left" }.into();
        s.app.hover = hover;
        s.app.button = Some(1);
        s.draw_at(0);
        save(
            dir,
            &format!("{name}.bgra"),
            s.draw_at(if hover { 240 } else { 0 }),
        );
    }
}
// 同一时刻只切换热区，实际帧的差分范围应为以按钮为中心的正方形。
fn button_samples(dir: &Path) {
    let mut preview = Vec::new();
    let mut native = Vec::new();
    for scale in [1., 1.25, 1.5, 1.75, 2.] {
        let w = (320. * scale) as usize;
        let h = (48. * scale) as usize;
        for right in [false, true] {
            let mut s = Surface::new(w as u32, h as u32, scale);
            let v = &mut s.app;
            v.title = "晚风穿过长街".into();
            v.artist = "北方".into();
            v.fill = true;
            v.cfg.auto_align = if right { "right" } else { "left" }.into();
            v.cfg.text_align = v.cfg.auto_align.clone();
            v.cfg.show_cover = true;
            v.set(TOP, NEXT, 0, vec![]);
            s.draw_at(0);
            s.app.hover = true;
            s.draw_at(50);
            let base = s.draw_at(400).to_vec();
            let (bx, _) = s.app.buttons.unwrap();
            for (i, paused) in [(0, false), (1, false), (2, false), (1, true)] {
                s.app.paused = paused;
                s.app.button = Some(i);
                let frame = s.draw_at(400);
                let (mut l, mut t, mut r, mut b) = (w, h, 0, 0);
                let cx = (bx + 13. + 26. * i as f32) * scale;
                let cy = h as f32 * 0.5;
                // 取方块内靠上的纯底色作基准，按图标的像素覆盖率计算实际重心。
                let bg_alpha = frame[(cy - 9. * scale) as usize * w + cx as usize] >> 24;
                let mut ink = (0., 0., 0.);
                for (p, (old, new)) in base.iter().zip(frame).enumerate() {
                    let dx = (p % w) as f32 + 0.5 - cx;
                    let dy = (p / w) as f32 + 0.5 - cy;
                    if dx.abs() < 10. * scale && dy.abs() < 10. * scale {
                        let weight = (new >> 24).saturating_sub(bg_alpha) as f32;
                        ink.0 += dx * weight;
                        ink.1 += dy * weight;
                        ink.2 += weight;
                    }
                    if old != new {
                        l = l.min(p % w);
                        t = t.min(p / w);
                        r = r.max(p % w + 1);
                        b = b.max(p / w + 1);
                    }
                    if scale == 2. || (scale == 1. && !right) {
                        let [blue, green, red, alpha] = new.to_le_bytes();
                        let bg = ((255 - alpha) as u16 * 32 / 255) as u8;
                        let output = if scale == 2. {
                            &mut preview
                        } else {
                            &mut native
                        };
                        output.extend_from_slice(&[
                            red.saturating_add(bg),
                            green.saturating_add(bg),
                            blue.saturating_add(bg),
                            255,
                        ]);
                    }
                }
                let (dx, dy) = (ink.0 / ink.2, ink.1 / ink.2);
                assert!(
                    dx.abs() < 0.5 && dy.abs() < 0.5,
                    "icon {i}, paused {paused}, scale {scale}, right {right}, offset {dx} {dy}"
                );
                let side = (24. * scale) as usize;
                assert!(
                    r > l
                        && b > t
                        && (r - l).abs_diff(side) <= 1
                        && (b - t).abs_diff(side) <= 1
                        && (r - l).abs_diff(b - t) <= 1
                        && ((l + r) as f32 * 0.5 - cx).abs() <= 1.
                        && (t + b).abs_diff(h) <= 1,
                    "button {i}, scale {scale}, right {right}, bounds {l} {t} {r} {b}, cx {cx}"
                );
            }
        }
    }
    fs::write(
        dir.join("buttons-100.png"),
        cpui_render::png::encode(320, 48 * 4, &native),
    )
    .unwrap();
    fs::write(
        dir.join("buttons.png"),
        cpui_render::png::encode(640, 96 * 8, &preview),
    )
    .unwrap();
}
// 用同一套 CPUI 绘制路径按固定时间采样，让切行、悬停、反向时的中间态可回归。
pub fn motion(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    let file = dir.join("failure.log");
    std::panic::set_hook(Box::new(move |e| {
        let _ = fs::write(&file, e.to_string());
    }));
    button_samples(dir);
    for name in [
        "next",
        "translated",
        "hover",
        "reverse",
        "pause",
        "right",
        "marquee",
        "dense",
        "follow",
        "narrow",
        "timed",
        "cover",
    ] {
        let mut s = Surface::new(420, 72, 1.5);
        let v = &mut s.app;
        v.title = "晚风穿过长街".into();
        v.artist = "北方".into();
        v.cfg.auto_align = if name == "right" { "right" } else { "left" }.into();
        v.cfg.text_align = v.cfg.auto_align.clone();
        v.fill = true;
        if name == "narrow" {
            v.limit = 100.;
        }
        if name == "cover" {
            v.cover =
                Some([64, 145, 195, 255].repeat((crate::art::SIZE * crate::art::SIZE) as usize));
            v.limit = 272.;
            v.cfg.show_cover = true;
        }
        let long = "晚风穿过长街，沿着星光走向下一个站台，星河就在不远的前方";
        if matches!(name, "marquee" | "follow") {
            v.set(
                long,
                "远处还有一盏灯，在漫长的路上指引着方向",
                if name == "follow" { 2200 } else { 0 },
                vec![],
            );
        } else {
            v.set(
                TOP,
                if name == "translated" {
                    "The street lights come on"
                } else {
                    NEXT
                },
                0,
                vec![],
            );
        }
        s.draw_at(0);
        for frame in 0..=54u64 {
            let v = &mut s.app;
            let time = frame * 20;
            match name {
                "next" | "translated" | "dense" if frame == 5 => {
                    v.set(
                        NEXT,
                        if name == "translated" {
                            "Heading to the next stop"
                        } else {
                            "风吹过海面"
                        },
                        0,
                        vec![],
                    );
                }
                "timed" if frame == 5 => v.set(NEXT, "风吹过海面", 2000, vec![]),
                "dense" if frame == 12 => v.set("风吹过海面", "在清晨相遇", 0, vec![]),
                "dense" if frame == 18 => v.set("在清晨相遇", "落叶回到林间", 0, vec![]),
                "hover" | "right" | "narrow" | "cover" => v.hover = (5..32).contains(&frame),
                "pause" => {
                    v.paused = (5..32).contains(&frame);
                    v.sync_pause(0);
                    v.sync_pause(5001);
                }
                "reverse" => v.hover = (5..10).contains(&frame) || (14..22).contains(&frame),
                "follow" => v.elapsed = time * 2,
                _ => {}
            }
            let now = match name {
                "marquee" => time * 10,
                "follow" => time * 2,
                _ => time,
            };
            save(dir, &format!("{name}-{frame:02}.bgra"), s.draw_at(now));
            let v = &s.app;
            if name == "narrow" {
                assert!(v.buttons.is_none() && v.visible <= 100.)
            }
            if name == "pause" {
                assert!(v.buttons.is_none())
            }
            if matches!(name, "hover" | "right") && frame == 24 {
                assert!(v.buttons.is_some())
            }
            if frame == 54 {
                if matches!(name, "marquee" | "narrow") {
                    assert!(v.animating(), "{name}")
                } else if name != "follow" {
                    assert!(!v.animating(), "{name}")
                }
            }
        }
    }
}
// 与 Reference.csx 使用同一组输入、尺寸和时钟。暂停样本从 5 秒阈值起计。
pub fn parity(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    for name in [
        "dark",
        "light",
        "right",
        "placeholder",
        "bare",
        "floating",
        "paused",
        "next",
        "translated",
        "shadow",
        "leave",
        "reverse",
        "long",
    ] {
        let mut cfg = crate::config::Config::default();
        cfg.mode = if name == "floating" {
            "floating"
        } else {
            "taskbar"
        }
        .into();
        cfg.shadow = name == "shadow";
        cfg.show_cover = name != "bare";
        cfg.auto_align = if name == "right" { "right" } else { "left" }.into();
        let mut s = Surface::configured(320, 48, 1., cfg);
        let v = &mut s.app;
        v.title = if name == "long" {
            "晚风穿过长街灯火慢慢亮起来，沿着星光走向下一个站台"
        } else {
            "晚风穿过长街"
        }
        .into();
        v.artist = "北方".into();
        v.fill = true;
        v.limit = 320.;
        v.panel = name == "floating";
        v.light = name == "light";
        if name != "placeholder" {
            v.cover =
                Some([64, 145, 195, 255].repeat((crate::art::SIZE * crate::art::SIZE) as usize));
        }
        v.set(
            TOP,
            if name == "translated" {
                "星光照亮归途"
            } else {
                NEXT
            },
            0,
            vec![],
        );
        s.draw_at(0);
        if matches!(name, "leave" | "reverse") {
            s.app.hover = true;
            s.draw_at(if name == "leave" { 4761 } else { 4901 });
        }
        save(dir, &format!("{name}--1.bgra"), s.draw_at(5001));
        let v = &mut s.app;
        let line = matches!(name, "next" | "translated");
        if line {
            v.set(NEXT, "风吹过海面", 0, vec![])
        } else if name == "paused" {
            v.paused = true;
            assert!(!v.sync_pause(0));
            assert!(!v.sync_pause(5000));
            assert!(v.sync_pause(5001));
        } else {
            v.hover = !matches!(name, "leave" | "reverse")
        }
        for ms in (0..=if line { 360 } else { 240 }).step_by(20) {
            save(dir, &format!("{name}-{ms}.bgra"), s.draw_at(5001 + ms));
        }
    }
}
// 对照文字对齐与停靠方向。全部截图走任务栏的实际绘制路径。
pub fn alignment(dir: &Path) {
    fs::create_dir_all(dir).unwrap();

    let w = 298;
    let h = 48;
    for (i, title, artist, hover, limit, cover, controls) in [
        (0, "沿着星光", "北方", false, 298., true, true),
        (1, "沿着星光", "北方", true, 298., true, true),
        (
            2,
            "沿着星光走向下一个站台 · Live",
            "北方 / 四月",
            true,
            298.,
            true,
            true,
        ),
        (3, "沿着星光", "北方", true, 298., false, false),
        (4, "沿着星光", "北方", true, 172., false, true),
        (5, "沿着星光", "北方", true, 124., false, true),
        (6, "沿着星光", "北方", true, 298., true, false),
        (7, "沿着星光", "北方", true, 298., true, true),
    ] {
        for (dock, text) in [("left", "left"), ("right", "left"), ("right", "right")] {
            let mut s = Surface::configured(
                w,
                h,
                1.,
                crate::config::Config {
                    mode: "taskbar".into(),
                    text_align: text.into(),
                    auto_align: dock.into(),
                    show_cover: cover,
                    show_controls: controls,
                    ..Default::default()
                },
            );
            let v = &mut s.app;
            v.fill = true;
            v.limit = limit;
            v.title = title.into();
            v.artist = artist.into();
            v.set("靠近海岸的最后一班车", "晚风吹过长街", 0, vec![]);
            s.draw_at(0);
            s.app.hover = hover;
            s.app.button = Some(1);
            s.draw_at(50);
            s.draw_at(if i == 7 { 190 } else { 400 });
            let visible = s.app.visible.round() as usize;
            assert!(visible <= limit as usize);
            if i == 5 {
                assert!(s.app.buttons.is_none());
            }
            if i == 4 {
                assert!(s.app.buttons.is_some());
            }
            // 按宿主的实际可见宽度裁切，再在统一的任务栏范围内停靠。
            let mut frame = vec![0; (w * h) as usize];
            let x = if dock == "right" {
                w as usize - visible
            } else {
                0
            };
            for (row, source) in frame
                .chunks_mut(w as usize)
                .zip(s.pixels().chunks(w as usize))
            {
                row[x..x + visible].copy_from_slice(&source[..visible]);
            }
            save(dir, &format!("{i}-{dock}-{text}.bgra"), &frame);
        }
    }
}
