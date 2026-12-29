use crate::motion::*;
use cpui::{
    App, Color, Context, Font, FontSet, FontSpec, Frame, Offscreen, Rect, Sizing, Theme, Ui,
};

pub const TOP: &str = "晚风穿过长街灯火慢慢亮起来";
pub const NEXT: &str = "沿着星光走向下一个站台";
pub const LINE_MS: u64 = 3250;

#[derive(Default)]
pub struct Lyrics {
    pub cover: Option<Vec<u8>>,
    pub cfg: crate::config::Config,
    pub light: bool,
    pub limit: f32,
    pub visible: f32,
    pub buttons: Option<f32>,
    pub fill: bool,
    pub text: String,
    pub sub: String,
    pub title: String,
    pub artist: String,
    pub hover: bool,
    pub paused: bool,
    pub reduce_motion: bool,
    pub panel: bool,
    pub button: Option<usize>,
    pub elapsed: u64,
    pub duration: u64,
    // 每个词的起止时间和末尾 UTF-8 偏移，换句时更新。
    pub words: Vec<(u64, u64, usize)>,
    stops: Vec<f32>,
    motion: Motion,
    pause_since: Option<u64>,
    info_mode: bool,
    info_space: f32,
}
impl Lyrics {
    pub fn set(&mut self, text: &str, sub: &str, duration: u64, words: Vec<(u64, u64, usize)>) {
        self.motion.change(&mut self.text, &mut self.sub, text);
        self.elapsed = 0;
        self.text = text.into();
        self.sub = sub.into();
        self.duration = duration;
        self.words = words;
        if self.words.is_empty() && duration > 0 {
            let n = text.chars().count() as u64;
            self.words
                .extend(text.char_indices().enumerate().map(|(i, (b, c))| {
                    (
                        duration * i as u64 / n,
                        duration * (i as u64 + 1) / n,
                        b + c.len_utf8(),
                    )
                }));
        }
        self.stops.clear();
    }
    pub fn demo(&mut self, ms: u64) {
        let lines = [TOP, NEXT, "风吹过海面，把远方的光送到你身旁", "在清晨相遇"];
        let i = (ms / LINE_MS) as usize % lines.len();
        if self.text != lines[i] {
            self.set(lines[i], lines[(i + 1) % lines.len()], LINE_MS, vec![]);
        }
        self.elapsed = ms % LINE_MS;
    }
    pub fn animating(&self) -> bool {
        self.motion.moving()
    }
    fn align(&self) -> f32 {
        if self.cfg.text_align == "right" {
            1.
        } else if self.cfg.text_align == "center" {
            0.5
        } else {
            0.
        }
    }
    fn dock(&self) -> f32 {
        let name = if self.fill {
            &self.cfg.auto_align
        } else if self.panel {
            if self.cfg.float_x.is_none()
                || (self.cfg.text_align == "center" && self.cfg.float_cx.is_some())
            {
                return 0.5;
            }
            return 0.;
        } else if self.cfg.position == "custom" {
            if self.cfg.x_offset.is_none() && self.cfg.x_center.is_none() {
                return 1.;
            }
            if self.cfg.x_offset.is_none()
                || (self.cfg.text_align == "center" && self.cfg.x_center.is_some())
            {
                return 0.5;
            }
            return 0.;
        } else {
            &self.cfg.position
        };
        match name.as_str() {
            "right" | "tray_left" => 1.,
            "center" => 0.5,
            _ => 0.,
        }
    }
    fn light_surface(&self) -> bool {
        self.light && !self.panel
    }
    fn colors(&self) -> (Color, Color) {
        let pick = |code: &str, base, day| {
            Color::hex(if self.cfg.text_color_mode == "custom" {
                u32::from_str_radix(code.trim_start_matches('#'), 16).unwrap_or(base) & 0xffffff
            } else if self.light_surface() {
                day
            } else {
                base
            })
        };
        (
            pick(&self.cfg.text_color, 0xffffff, 0x1a1a1a),
            pick(&self.cfg.trans_color, 0xc8c8c8, 0x5a5a5a),
        )
    }
    fn overlay(&self, dark: u8, light: u8, opacity: f32) -> Color {
        let (rgb, a) = if self.light_surface() {
            (0, light)
        } else {
            (0xffffff, dark)
        };
        Color::hex(rgb).alpha(a as f32 / 255. * opacity)
    }
    fn controls(&self, f: &mut Frame, r: Rect, x: f32, amount: f32) {
        let color = Color::hex(if self.light_surface() {
            0x1a1a1a
        } else {
            0xffffff
        });
        // MDL2 的图标占一个方格，基线取整时保持上下对称。
        let size = (14.67 * f.scale() * 0.5).round() * 2. / f.scale();
        let font = Font::mono(size);
        let cy = r.h * 0.5;
        // 按三角形与竖线的笔画重心微调，暂停图标自身对称。
        for i in 0..3 {
            let cx = x + 26. * (i as f32 + 0.5);
            if self.button == Some(i) {
                let side = (r.h - 8.).clamp(0., 24.);
                f.rounded(
                    Rect::new(cx - side * 0.5, cy - side * 0.5, side, side),
                    5.,
                    self.overlay(0x22, 0x18, amount),
                )
            }
            let mut icon = |glyph: &str, optical: f32, fade: f32| {
                if fade > 0. {
                    let gx = cx - f.measure(font, glyph) * 0.5 + optical;
                    f.text(
                        font,
                        (gx, cy + size * 0.5),
                        glyph,
                        color.alpha(amount * fade),
                        r,
                    );
                }
            };
            match i {
                0 => icon("\u{e892}", -0.5, 1.),
                1 => {
                    let p = self.motion.pause.value;
                    icon("\u{e769}", 0., 1. - p);
                    icon("\u{e768}", 0.67, p);
                }
                _ => icon("\u{e893}", 0.5, 1.),
            }
        }
    }
    fn cover_zone(&self, f: &mut Frame, mask: Rect) {
        let side = (mask.h - 12.).max(1.);
        let rect = Rect::new(mask.x + 6., 6., side, side);
        let art = &self.motion.artwork;
        let placeholder = 1. - art.opacity();
        if placeholder > 0. {
            f.rounded(rect, 4., self.overlay(0x2e, 0x24, placeholder));
            let font = Font::mono(13.);
            let x = rect.x + (side - f.measure(font, "\u{e189}")) * 0.5 + 1.;
            f.text(
                font,
                (x, mask.h * 0.5 + 7.),
                "\u{e189}",
                self.overlay(0x99, 0x99, placeholder),
                rect,
            );
        }
        let mut paint = |pixels: &[u8], alpha: f32| {
            f.with_opacity(alpha, |f| {
                f.within_rounded(rect, 4., (0, 0), (0, 0, i32::MAX, i32::MAX), |f| {
                    f.pixels_scaled(rect, crate::art::SIZE, crate::art::SIZE, pixels, rect)
                });
            });
        };
        if let Some(old) = &art.previous {
            paint(
                old,
                if art.current.is_some() {
                    art.previous_alpha
                } else {
                    art.opacity()
                },
            );
        }
        if let Some(pixels) = &art.current {
            paint(pixels, art.progress);
        }
    }
    fn label(f: &mut Frame, font: Font, s: &str, clip: Rect, align: f32, y: f32, color: Color) {
        let w = f.measure(font, s);
        if w <= clip.w {
            f.text(font, (clip.x + (clip.w - w) * align, y), s, color, clip);
        } else {
            // 截断歌名或歌手时保留完整字符；与原版 TextTrimming 一致。
            let dots = f.measure(font, "…");
            let limit = clip.w - dots;
            let mut end = 0;
            for (i, c) in s.char_indices() {
                let n = i + c.len_utf8();
                if f.measure(font, &s[..n]) > limit {
                    break;
                }
                end = n;
            }
            let part = &s[..end];
            let width = f.measure(font, part);
            let x = clip.x + (limit - width).max(0.) * align;
            f.text(font, (x, y), part, color, clip);
            f.text(font, (x + width, y), "…", color, clip);
        }
    }
    pub fn sync_pause(&mut self, now: u64) -> bool {
        let before = self.info_mode;
        if self.paused && !self.title.is_empty() {
            self.info_mode = now.saturating_sub(*self.pause_since.get_or_insert(now)) > 5000;
        } else {
            self.pause_since = None;
            self.info_mode = false;
        }
        before != self.info_mode
    }
    fn main_font(&self, size: f32) -> Font {
        if self.cfg.font_bold {
            Font::ui(size).bold()
        } else {
            Font::ui(size)
        }
    }
    // 用对称的软阴影保持文字中心不偏移。深字用白影，浅字用黑影。
    fn text_shadow(
        f: &mut Frame,
        font: Font,
        at: (f32, f32),
        text: &str,
        ink: Color,
        alpha: f32,
        clip: Rect,
        spread: f32,
    ) {
        let luma = 0.299 * ink.r + 0.587 * ink.g + 0.114 * ink.b;
        let color = Color::hex(if luma >= 0.5 { 0 } else { 0xffffff }).alpha(alpha / 8.);
        for (dx, dy) in [
            (-1., 0.),
            (1., 0.),
            (0., -1.),
            (0., 1.),
            (-0.7, -0.7),
            (-0.7, 0.7),
            (0.7, -0.7),
            (0.7, 0.7),
        ] {
            f.text(
                font,
                (at.0 + dx * spread, at.1 + dy * spread),
                text,
                color,
                clip,
            );
        }
    }
    fn draw_line(
        &self,
        f: &mut Frame,
        clip: Rect,
        text: &str,
        sub: &str,
        p: Pose,
        colors: (Color, Color),
        alpha: f32,
    ) {
        let (white, second) = colors;
        let opacity = p.opacity * alpha;
        if opacity > 0.001 {
            let font = self.main_font(p.size);
            if self.cfg.shadow {
                let (spread, a) = if self.cfg.font_bold {
                    (1., 0.45)
                } else {
                    (1.6, 0.60)
                };
                Self::text_shadow(
                    f,
                    font,
                    (p.x, p.y),
                    text,
                    white,
                    a * opacity * p.base,
                    clip,
                    spread,
                );
            }
            f.text(font, (p.x, p.y), text, white.alpha(opacity * p.base), clip);
            if p.timed && p.sung > 0. {
                let hi = Rect::new(
                    clip.x,
                    clip.y,
                    (p.x + p.sung - clip.x).clamp(0., clip.w),
                    clip.h,
                );
                f.text(font, (p.x, p.y), text, white.alpha(opacity), hi);
            }
        }
        if !sub.is_empty() && p.secondary * alpha > 0.001 {
            let small = Font::ui((self.cfg.font_size as f32 * 4. / 3. - 16. / 3.).max(28. / 3.));
            if self.cfg.shadow {
                Self::text_shadow(
                    f,
                    small,
                    (p.sx, p.sy),
                    sub,
                    second,
                    0.5 * p.secondary * alpha,
                    clip,
                    1.,
                )
            }
            f.text(
                small,
                (p.sx, p.sy),
                sub,
                second.alpha(p.secondary * alpha),
                clip,
            );
        }
    }
    fn sung(&mut self, f: &mut Frame, font: Font) -> f32 {
        if self.stops.is_empty() {
            for &(_, _, end) in &self.words {
                self.stops.push(f.measure(font, &self.text[..end]));
            }
        }
        let mut sung = 0.;
        for (&(start, end, _), &x) in self.words.iter().zip(&self.stops) {
            if self.elapsed <= start {
                break;
            }
            if self.elapsed >= end {
                sung = x;
                continue;
            }
            sung = mix(
                sung,
                x,
                (self.elapsed - start) as f32 / (end - start) as f32,
            );
            break;
        }
        sung
    }
}
impl App for Lyrics {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.custom_area(0, Sizing::FILL, Sizing::FILL);
    }
    fn paint(&mut self, _: u32, f: &mut Frame<'_>, mut r: Rect) {
        let (t, age, follow) = self.motion.tick();
        let size = self.cfg.font_size as f32 * 4. / 3.;
        let small = (size - 16. / 3.).max(28. / 3.);
        let font = self.main_font(size);
        let tw = f.measure(font, &self.text);
        let sw = f.measure(Font::ui(small), &self.sub);
        let align = self.align();
        let right = align == 1.;
        let margin = if align == 0.5 { 28. } else { 16. };
        if self.limit > 0. {
            r.w = r.w.min(self.limit)
        }
        let cover = if self.cfg.show_cover && r.w >= 160. + r.h {
            r.h
        } else {
            0.
        };
        let max_w = r.w.min(self.cfg.width as f32 + cover);
        let fixed = self.fill || self.cfg.fixed_width;
        let line_w = if fixed {
            max_w
        } else {
            (cover + (((tw.max(sw) + margin) / 8.).ceil() * 8.).max(80.)).min(max_w)
        };
        // 切歌时媒体会话可能暂时没有标题，悬停也应画出当前的等待提示。
        let info = (self.hover || self.info_mode) && !self.title.is_empty();
        let label_w = f
            .measure(font, &self.title)
            .max(f.measure(Font::ui(small), &self.artist));
        // 无封面时给文字留出左边距。右边距始终在圆角背景以内。
        let inset = if cover == 0. { 8. } else { 0. };
        let end = 8.;
        // 无底色的左对齐歌词沿用原版起点。悬停信息和浮窗需要给圆角留边。
        let line_inset = if !self.panel && align == 0. {
            0.
        } else {
            inset
        };
        // 除按钮外至少能容下短标题，或两个全角字和省略号。
        let controls = self.hover
            && self.cfg.show_controls
            && !self.title.is_empty()
            && r.w - cover >= 96. + end + label_w.clamp(24., size * 3.);
        let art_w = if controls { 96. } else { 0. };
        let info_w = if fixed && !self.hover {
            max_w
        } else {
            let compact = right && (controls || cover > 0.);
            let preferred = label_w + if compact { end } else { margin };
            let label = preferred.clamp(if compact { 32. } else { 80. }, self.cfg.width as f32);
            (label + cover + art_w).min(r.w)
        };
        let target = if info { info_w } else { line_w };
        let now = self.motion.now;
        let mut layers = self.motion.display.update(now, self.hover, info, controls);
        let pause = self.motion.pause.update(
            now,
            self.paused as u8 as f32,
            if self.reduce_motion { 0 } else { 180 },
            0,
        );
        layers.lyrics *= 1. - 0.18 * pause;
        self.motion.artwork.update(
            now,
            if cover > 0. {
                self.cover.as_deref()
            } else {
                None
            },
            !self.reduce_motion && cover > 0.,
        );
        // 悬停时保留原有鼠标热区，背景独立伸缩。任务栏空档收窄必须立即裁切。
        let extent = if self.hover {
            target.max(line_w)
        } else {
            target
        };
        // 旧句上移后再收窄，避免提前截掉句首或句尾。新句较长时先展开。
        let (duration, delay) = if self.reduce_motion {
            (0, 0)
        } else if self.motion.display.moving {
            (240, 0)
        } else if !info && self.motion.old.is_some() {
            let half = LINE as u64 / 2;
            (
                half,
                if extent < self.motion.width.value {
                    half
                } else {
                    0
                },
            )
        } else {
            (260, 0)
        };
        let width = self
            .motion
            .width
            .update(now, extent, duration, delay)
            .min(r.w);
        self.visible = width;
        let dock = self.dock();
        let mask_w = self
            .motion
            .mask_width
            .update(now, target, duration, delay)
            .min(width);
        let mask = Rect::new((width - mask_w) * dock, 0., mask_w, r.h);
        // 原版透明任务栏只在悬停时着色。浮动窗底色是独立的一层。
        if self.panel {
            f.rounded(
                Rect::new(1., 1., width - 2., r.h - 2.),
                8.,
                Color::hex(0x222226).alpha(179. / 255.),
            );
        }
        if layers.mask > 0. {
            f.rounded(
                Rect::new(mask.x + 2., 4., mask.w - 4., mask.h - 8.),
                6.,
                self.overlay(0x17, 0x14, layers.mask),
            );
        }
        // 右对齐时把封面固定在文字这一端，短句也不与封面分离。
        // 展开方向随之反转，播放按钮的排列与点击顺序不变。
        let edge = if right {
            mask.x + mask.w - cover
        } else {
            mask.x + cover
        };
        if cover > 0. {
            let x = if right { edge } else { mask.x };
            self.cover_zone(f, Rect::new(x, 0., cover, r.h))
        }
        let reveal = 96. * layers.slide;
        let gap = if cover == 0. { 6. } else { 0. };
        let buttons_x = if right { edge - gap - 78. } else { edge + gap };
        let text_shift = reveal + inset * (1. - layers.slide);
        self.buttons = (controls && reveal >= 78.).then_some(buttons_x);
        let colors = self.colors();
        let line_h = (size * 1.3).ceil();
        let sub_h = (small * 1.3).ceil();
        let block_h = |single: bool| line_h + if single { 0. } else { sub_h + 3. };
        let baseline =
            |single: bool| ((r.h - block_h(single)) * 0.5).round() + line_h * 0.5 + size * 0.39;
        let secondary_y =
            ((r.h - block_h(false)) * 0.5).round() + line_h + 3. + sub_h * 0.5 + small * 0.29;
        self.motion.scrolling = false;
        // 宽度只在进场时确定。动画期间整体平移，不让省略号和字形随遮罩重排。
        if info {
            self.info_space =
                (info_w - cover - art_w - end - if controls { 0. } else { inset }).max(1.)
        }
        if layers.info > 0. {
            let slot_x = if right {
                edge - text_shift - self.info_space
            } else {
                edge + text_shift
            };
            let slot = Rect::new(slot_x, 0., self.info_space, r.h);
            f.within(Rect::new(0., 0., width, r.h), |f| {
                Self::label(
                    f,
                    font,
                    &self.title,
                    slot,
                    align,
                    baseline(self.artist.is_empty()),
                    colors.0.alpha(layers.info),
                );
                if !self.artist.is_empty() {
                    Self::label(
                        f,
                        Font::ui(small),
                        &self.artist,
                        slot,
                        align,
                        secondary_y,
                        colors.1.alpha(layers.info),
                    );
                }
            });
        }
        if reveal > 0. {
            let strip_x = if right {
                buttons_x + 78. - reveal
            } else {
                buttons_x
            };
            let strip = Rect::new(strip_x, 0., reveal, r.h);
            f.within(strip, |f| self.controls(f, r, buttons_x, layers.slide));
        }
        if layers.lyrics <= 0. {
            self.motion.pose = Pose::default();
            return;
        }
        let sung = self.sung(f, font);
        let area = (line_w - cover - line_inset - end).max(1.);
        let overflow = |w: f32| if w > area { w - area + 4. } else { 0. };
        let (long, sub_long) = (overflow(tw), overflow(sw));
        let timed = !self.words.is_empty();
        let pan = if timed {
            (sung - (area - 4.) * 0.35).clamp(0., long)
        } else {
            marquee(age, long)
        };
        let sub_pan = if timed {
            if long > 0. {
                sub_long * pan / long
            } else {
                sub_long * sung / tw.max(1.)
            }
        } else {
            marquee(age, sub_long)
        };
        let m = &mut self.motion;
        if timed {
            m.pan = mix(m.pan, pan, follow).min(long);
            m.sub_pan = mix(m.sub_pan, sub_pan, follow).min(sub_long);
            m.scrolling |= (m.pan - pan).abs() > 0.05 || (m.sub_pan - sub_pan).abs() > 0.05;
        } else {
            m.pan = pan;
            m.sub_pan = sub_pan;
            m.scrolling |= long > 0. || sub_long > 0.;
        }
        let base = if right { end } else { cover + line_inset };
        let mut p = Pose {
            width: line_w,
            size,
            timed,
            sung,
            opacity: 1.,
            secondary: 1.,
            base: if timed { 0.55 } else { 1. },
            x: base + align * (area - tw).max(0.) - m.pan,
            sx: base + align * (area - sw).max(0.) - m.sub_pan,
            y: baseline(self.sub.is_empty()),
            sy: secondary_y - 1.,
        };
        let place = |mut pose: Pose| {
            let dx = if layers.info > 0. || layers.slide > 0. {
                if right {
                    mask.x + mask.w - pose.width - reveal
                } else {
                    mask.x + reveal
                }
            } else {
                (width - pose.width) * align
            };
            pose.x += dx;
            pose.sx += dx;
            pose
        };
        let clip_h = block_h(self.sub.is_empty())
            .max(
                self.motion
                    .old
                    .as_ref()
                    .map_or(0., |o| block_h(o.sub.is_empty())),
            )
            .min(r.h);
        let shift = reveal + line_inset * (1. - layers.slide);
        let (clip_start, clip_end) = if right {
            (end, edge - shift)
        } else {
            (edge + shift, width - end)
        };
        let clip = Rect::new(
            clip_start,
            ((r.h - clip_h) * 0.5).round(),
            (clip_end - clip_start).max(1.),
            clip_h,
        );
        if let Some(old) = &self.motion.old {
            let q = sine(t);
            let mut prev = old.pose;
            let incoming = 1. - (1. - q) * (1. - q);
            let leaving = 1. - q * q;
            // 下行预告就是下一句时，连续调整共享文字的基线、字号与亮度。
            // 旧行的横向偏移和逐字高亮保持在最后渲染的位置。
            if old.sub == self.text && !old.sub.is_empty() {
                let pitch = line_h + 3. + prev.sy - (secondary_y - 1.);
                let shared_y = prev.sy;
                prev.y -= pitch * q;
                prev.secondary = 0.;
                p.x = mix(prev.sx + (p.width - prev.width) * align, p.x, q);
                p.y = mix(shared_y, p.y, q) + q * (1. - q) * 3.;
                p.sy += pitch * (1. - q);
                p.size = mix(small, size, q);
                p.sung *= p.size / size;
                // 共享句先由新字覆盖，再撤旧字，沿用原版的两个独立淡变区间。
                let from = Pose {
                    base: 1.,
                    timed: false,
                    opacity: old.pose.secondary * (1. - window(t, 0.2, 0.45)),
                    ..p
                };
                self.draw_line(
                    f,
                    clip,
                    &self.text,
                    "",
                    place(from),
                    (colors.1, colors.1),
                    layers.lyrics,
                );
                p.opacity = window(t, 0., 0.35);
            } else {
                let height = |sub: &str| block_h(sub.is_empty());
                let dist = (height(&old.sub) + height(&self.sub)) * 0.5 + 6.;
                let offset = prev.y - baseline(old.sub.is_empty());
                let travel = (dist + offset).max(0.);
                prev.y -= travel * q;
                prev.sy -= travel * q;
                prev.secondary *= leaving;
                p.y += travel * (1. - q);
                p.sy += travel * (1. - q);
                p.opacity = incoming;
            }
            p.secondary = incoming;
            prev.opacity *= leaving;
            self.draw_line(
                f,
                clip,
                &old.text,
                &old.sub,
                place(prev),
                colors,
                layers.lyrics,
            );
        }
        self.motion.pose = p;
        self.draw_line(
            f,
            clip,
            &self.text,
            &self.sub,
            place(p),
            colors,
            layers.lyrics,
        );
    }
}

pub struct Surface {
    pub app: Lyrics,
    context: Context,
    clock: std::time::Instant,
    target: Offscreen,
}
impl Surface {
    pub fn new(w: u32, h: u32, scale: f32) -> Self {
        let mut cfg = crate::config::Config::default();
        cfg.fixed_width = true;
        cfg.shadow = false;
        cfg.show_cover = false;
        Self::configured(w, h, scale, cfg)
    }
    pub fn configured(w: u32, h: u32, scale: f32, cfg: crate::config::Config) -> Self {
        let mut fonts = FontSet::default();
        fonts.mono = vec![FontSpec::Name("Segoe MDL2 Assets".into())];
        fonts.ui = vec![
            FontSpec::Name(cfg.font_family.clone()),
            FontSpec::Name("Microsoft YaHei UI".into()),
        ];
        let target = Offscreen::with_fonts(w as f32 / scale, h as f32 / scale, scale, &fonts)
            .unwrap()
            .transparent(true);
        Self {
            app: Lyrics {
                cfg,
                ..Lyrics::default()
            },
            clock: std::time::Instant::now(),
            context: Context::new(Theme::dark()),
            target,
        }
    }
    pub fn pixels(&self) -> &[u32] {
        &self.target.snapshot().pixels
    }
    pub fn draw(&mut self) -> &[u32] {
        self.draw_at(self.clock.elapsed().as_millis() as u64)
    }
    pub fn draw_at(&mut self, ms: u64) -> &[u32] {
        self.app.motion.now = ms;
        self.context.frame(&mut self.target, &mut self.app);
        &self.target.snapshot().pixels
    }
}
