//! 首次设置的小型桌面示意图，歌词部分直接使用任务栏渲染结果。
use super::Preview;
use cpui::{Bitmap, Color, Font, Frame, Rect};
use cpui_render::{ColorStop, Corners, FillRule, GradientShape, Path};

pub(super) fn draw(f: &mut Frame, r: Rect, logo: &Bitmap, p: &Preview) {
    let dark = !p.light;
    let c = |day, night| Color::hex(if dark { night } else { day });
    let rect = |x, y, w, h| Rect::new(r.x + x, r.y + y, w, h);
    let horizon = r.h - 52.;
    let sky = rect(0., 0., r.w, horizon + 1.);
    let white = Color::hex(0xffffff);
    let top = Corners {
        top_left: 11.,
        top_right: 11.,
        ..Default::default()
    };
    f.fill_gradient(
        sky,
        top,
        GradientShape::Linear(104.),
        &[
            ColorStop::new(c(0x183675, 0x0c1742), 0.),
            ColorStop::new(c(0x3764b5, 0x243e87), 0.52),
            ColorStop::new(c(0x83a6ea, 0x4e65b2), 0.85),
            ColorStop::new(c(0x628dd6, 0x334887), 1.),
        ],
        r,
    );
    let moon = r.w * 0.802;
    f.fill_gradient(
        rect(moon - 99., -59., 198., 198.),
        0.,
        GradientShape::Radial,
        &[
            ColorStop::new(c(0xffe2cd, 0xdff7ff).alpha(0.58), 0.),
            ColorStop::new(white.alpha(0.), 0.63),
        ],
        rect(10., 0., r.w - 20., horizon),
    );
    f.rounded(rect(moon - 17., 22., 34., 34.), 17., c(0xfff7e4, 0xe7f6ff));
    // 星点由固定序列生成，重绘时保持位置不变。
    for i in 1..78 {
        let x = 12. + ((i * 373) % 787) as f32 / 787. * (r.w - 24.);
        let y = 4. + ((i * i * 101) % 673) as f32 / 673. * 88.;
        if (x < 330. && (18. ..84.).contains(&y)) || (moon - x).abs() < 18. {
            continue;
        }
        let size = if i % 7 == 0 { 2. } else { 1. };
        f.rounded(
            rect(x, y, size, size),
            size * 0.5,
            white.alpha(if i % 3 == 0 { 0.85 } else { 0.5 }),
        );
    }
    for (x, y) in [(0.62, 27.), (0.93, 20.), (0.71, 55.)] {
        let x = r.w * x;
        f.rounded(rect(x - 3., y, 7., 1.), 0.5, white.alpha(0.8));
        f.rounded(rect(x, y - 3., 1., 7.), 0.5, white.alpha(0.85));
    }
    // 远山、山脊和近景松林。
    let mut ridge = |points: &[(f32, f32)], ink: Color| {
        let mut path = Path::new();
        path.move_to(r.x, r.y + horizon);
        for &(x, y) in points {
            path.line_to(r.x + x * r.w, r.y + y);
        }
        path.line_to(r.x + r.w, r.y + horizon).close();
        f.fill_path(&path, FillRule::NonZero, ink, sky);
    };
    ridge(
        &[
            (0., 97.),
            (0.27, 102.),
            (0.47, 92.),
            (0.53, 94.),
            (0.59, 81.),
            (0.62, 83.),
            (0.69, 68.),
            (0.73, 75.),
            (0.79, 61.),
            (0.82, 64.),
            (0.88, 46.),
            (0.94, 61.),
            (1., 51.),
        ],
        c(0x6685cc, 0x41589d),
    );
    ridge(
        &[
            (0., 103.),
            (0.21, 99.),
            (0.38, 107.),
            (0.53, 94.),
            (0.64, 96.),
            (0.70, 86.),
            (0.75, 82.),
            (0.78, 76.),
            (0.83, 78.),
            (0.92, 63.),
            (0.96, 68.),
            (1., 60.),
        ],
        c(0x3d64ac, 0x2b4184),
    );
    let ink = c(0x234987, 0x182d61);
    ridge(
        &[
            (0., 98.),
            (0.11, 103.),
            (0.28, 104.),
            (0.42, 98.),
            (0.62, 106.),
            (0.80, 98.),
            (0.94, 81.),
            (1., 74.),
        ],
        ink,
    );
    let mut trees = Path::new();
    for i in 0..69 {
        let u = i as f32 / 68.;
        let x = r.x + r.w * (0.67 + 0.33 * u);
        let y = r.y + 106. - 29. * u * u;
        let h = (6. + ((i * 37) % 17) as f32) * (0.24 + 0.95 * u * u);
        for j in 0..3 {
            let y = y - h + j as f32 * h * 0.25;
            let w = h * (0.1 + j as f32 * 0.035);
            trees
                .move_to(x, y)
                .line_to(x + w, y + h * 0.55)
                .line_to(x - w, y + h * 0.55)
                .close();
        }
    }
    f.fill_path(&trees, FillRule::NonZero, ink, sky);
    let (w, h) = logo.size();
    f.pixels_scaled(rect(24., 29., 44., 44.), w, h, logo.rgba(), r);
    f.text(
        Font::ui(23.).bold(),
        (r.x + 82., r.y + 48.),
        "欢迎使用任务栏歌词",
        white,
        r,
    );
    f.text(
        Font::ui(13.),
        (r.x + 83., r.y + 72.),
        "悬停控制播放，右键切换译文或罗马音",
        Color::hex(0xe4efff),
        r,
    );
    let strip = rect(0., horizon, r.w, 52.);
    let bg = c(0xe1eaf9, 0x202b43);
    f.rounded(
        strip,
        Corners {
            bottom_left: 11.,
            bottom_right: 11.,
            ..Default::default()
        },
        bg,
    );
    let center = r.w * 0.5;
    let y = horizon + 16.;
    for (x, y) in [(0., 0.), (11., 0.), (0., 11.), (11., 11.)] {
        f.rounded(
            rect(center - 45. + x, y + horizon + 16., 9.6, 9.6),
            0.7,
            c(0x1379df, 0x54bcff),
        );
    }
    let fg = c(0x405577, 0xd6e5fb);
    for i in 0..6 {
        let d = i as f32;
        f.rounded(rect(center + 3. + d, y + 13. + d, 2.5, 2.5), 1., fg);
    }
    f.rounded(rect(center - 10., y, 16., 16.), 8., fg);
    f.rounded(rect(center - 8., y + 2., 12., 12.), 6., bg);
    f.pixels_scaled(rect(center + 23., y - 1., 23., 23.), w, h, logo.rgba(), r);
    f.rounded(
        rect(center + 30., y + 27., 10., 2.5),
        1.,
        c(0x0067c0, 0x59bffc),
    );
    let scale = f.scale();
    let label = if p.cfg.monitor == 0 {
        "主显示器 · 预览".to_owned()
    } else {
        format!("显示器 {} · 预览", p.cfg.monitor + 1)
    };
    let font = Font::ui(12.);
    let dx = if p.cfg.auto_side == "left" {
        r.w - 17. - f.measure(font, &label)
    } else {
        17.
    };
    f.text(font, (r.x + dx, r.y + horizon + 30.), &label, fg, strip);
    let width = p.visible as f32 / scale;
    let x = if p.cfg.auto_side == "left" {
        10.
    } else {
        r.w - width - 10.
    };
    f.pixels_scaled(
        rect(x, horizon + 2., width, p.size.1 as f32 / scale),
        p.visible,
        p.size.1,
        &p.pixels,
        strip,
    );
}
