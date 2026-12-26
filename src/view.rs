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
    pub buttons: Option<(f32, usize)>,
    pub fill: bool,
    pub text: String,
    pub sub: String,
    pub title: String,
    pub artist: String,
    pub hover: bool,
    pub paused: bool,
    pub favorite_enabled: bool,
    pub favorite: Option<bool>,
    pub panel: bool,
    pub button: Option<usize>,
    pub elapsed: u64,
    pub duration: u64,
    pub song_position: u64,
    pub song_duration: u64,
    pub progress_rail: Option<Rect>,
    pub progress_hover: Option<f32>,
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
        let total = LINE_MS * lines.len() as u64;
        self.song_duration = total;
        self.song_position = ms % total;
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
        })
        .alpha(amount);
        let liked = self.favorite == Some(true);
        let heart = Color::hex(if self.light_surface() {
            0xe83a4f
        } else {
            0xf55666
        })
        .alpha(amount);
        // MDL2 的图标占一个方格，基线取整时保持上下对称。
        let size = (14.67 * f.scale() * 0.5).round() * 2. / f.scale();
        let font = Font::mono(size);
        let cy = r.h * 0.5;
        let play = if self.paused {
            ("\u{e768}", 0.67, color)
        } else {
            ("\u{e769}", 0., color)
        };
        let mut items: Vec<(&str, f32, Color)> = Vec::with_capacity(4);
        if self.favorite_enabled {
            items.push(if liked {
                ("\u{eb52}", 0., heart)
            } else {
                ("\u{eb51}", 0., color)
            });
        }
        // 按三角形与竖线的笔画重心微调，暂停图标自身对称。
        items.push(("\u{e892}", -0.5, color));
        items.push(play);
        items.push(("\u{e893}", 0.5, color));
        for (i, (glyph, optical, ink)) in items.into_iter().enumerate() {
            let cx = x + 26. * (i as f32 + 0.5);
            if self.button == Some(i) {
                let side = (r.h - 8.).clamp(0., 24.);
                f.rounded(
                    Rect::new(cx - side * 0.5, cy - side * 0.5, side, side),
                    5.,
                    self.overlay(0x22, 0x18, amount),
                )
            }
            let gx = cx - f.measure(font, glyph) * 0.5 + optical;
            f.text(font, (gx, cy + size * 0.5), glyph, ink, r);
        }
    }
    fn cover_zone(&self, f: &mut Frame, mask: Rect) {
        let side = (mask.h - 12.).max(1.);
        let rect = Rect::new(mask.x + 6., 6., side, side);
        if let Some(pixels) = &self.cover {
            f.within_rounded(rect, 4., (0, 0), (0, 0, i32::MAX, i32::MAX), |f| {
                f.pixels_scaled(rect, crate::art::SIZE, crate::art::SIZE, pixels, rect)
            });
        } else {
            f.rounded(rect, 4., self.overlay(0x2e, 0x24, 1.));
            let font = Font::mono(13.);
            let x = rect.x + (side - f.measure(font, "\u{e189}")) * 0.5 + 1.;
            f.text(
                font,
                (x, mask.h * 0.5 + 7.),
                "\u{e189}",
                self.overlay(0x99, 0x99, 1.),
                rect,
            );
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
    fn parse_color(code: &str, fallback_rgb: u32, fallback_alpha: f32) -> Color {
        let hex = code.trim().trim_start_matches('#');
        match hex.len() {
            6 => u32::from_str_radix(hex, 16)
                .map(|v| Color::hex(v & 0xffffff).alpha(fallback_alpha))
                .unwrap_or_else(|_| Color::hex(fallback_rgb).alpha(fallback_alpha)),
            8 => u32::from_str_radix(hex, 16)
                .map(|v| Color::hex((v >> 8) & 0xffffff).alpha((v & 0xff) as f32 / 255.))
                .unwrap_or_else(|_| Color::hex(fallback_rgb).alpha(fallback_alpha)),
            _ => Color::hex(fallback_rgb).alpha(fallback_alpha),
        }
    }
    fn progress_colors(&self, colors: (Color, Color), hovered: bool) -> (Color, Color, Color) {
        if self.cfg.progress_color_mode == "custom" {
            let track = Self::parse_color(&self.cfg.progress_track_color, 0x8a8a8a, 1.);
            let base_fill = Self::parse_color(&self.cfg.progress_color, 0x0067c0, 1.);
            let fill = if !hovered && self.paused {
                Color {
                    a: base_fill.a * 0.6,
                    ..base_fill
                }
            } else {
                base_fill
            };
            let preview = Color {
                a: (base_fill.a * 0.35).clamp(0.15, 0.5),
                ..base_fill
            };
            (track, fill, preview)
        } else {
            let track_alpha = (self.cfg.progress_track_opacity.clamp(10, 100) as f32) / 100.;
            let track_rgb = if self.light_surface() {
                0x000000
            } else {
                0xffffff
            };
            let track = Color::hex(track_rgb).alpha(track_alpha);
            let fill_alpha = if hovered {
                0.96
            } else if self.paused {
                0.55
            } else {
                0.88
            };
            (track, colors.0.alpha(fill_alpha), colors.0.alpha(0.32))
        }
    }
    fn progress_bar(&mut self, f: &mut Frame, r: Rect, mask: Rect, colors: (Color, Color)) {
        self.progress_rail = None;
        if !self.cfg.show_progress || self.song_duration == 0 || mask.w < 48. || r.h < 24. {
            return;
        }
        let pad = if self.panel { 8. } else { 6. };
        let bar_w = (mask.w - pad * 2.).max(0.);
        if bar_w < 24. {
            return;
        }
        let hovered = self.progress_hover.is_some();
        let bar_h = if hovered { 3. } else { 2. };
        let bar_x = mask.x + pad;
        let bar_y = if self.panel {
            r.h - bar_h - 2.
        } else {
            r.h - bar_h - 1.5
        };
        let radius = bar_h * 0.5;
        let track = Rect::new(bar_x, bar_y, bar_w, bar_h);
        self.progress_rail = Some(track);
        let (track_color, fill_color, preview_color) = self.progress_colors(colors, hovered);
        // 轨道底色：明暗任务栏自适应或按用户配置显示。
        f.rounded(track, radius, track_color);
        if let Some(hr) = self.progress_hover {
            let hw = (bar_w * hr.clamp(0., 1.)).clamp(0., bar_w);
            if hw >= 0.5 {
                f.rounded(
                    Rect::new(bar_x, bar_y, hw, bar_h),
                    radius.min(hw * 0.5),
                    preview_color,
                );
            }
        }
        let ratio = (self.song_position as f32 / self.song_duration as f32).clamp(0., 1.);
        let fill_w = (bar_w * ratio).clamp(0., bar_w);
        if fill_w >= 0.5 {
            f.rounded(
                Rect::new(bar_x, bar_y, fill_w, bar_h),
                radius.min(fill_w * 0.5),
                fill_color,
            );
        }
        if let Some(hr) = self.progress_hover {
            let dot = bar_h + 2.;
            let cx = bar_x + bar_w * hr.clamp(0., 1.);
            f.rounded(
                Rect::new(
                    (cx - dot * 0.5).clamp(bar_x, bar_x + bar_w - dot),
                    bar_y + (bar_h - dot) * 0.5,
                    dot,
                    dot,
                ),
                dot * 0.5,
                fill_color,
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
        let info = self.hover || self.info_mode;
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
        let btn_count = if self.favorite_enabled { 4 } else { 3 };
        let btn_w = 26. * btn_count as f32;
        let strip_full = btn_w + 18.;
        let controls = self.hover
            && self.cfg.show_controls
            && !self.title.is_empty()
            && r.w - cover >= strip_full + end + label_w.clamp(24., size * 3.);
        let art_w = if controls { strip_full } else { 0. };
        let info_w = if fixed && !self.hover {
            max_w
        } else {
            let compact = right && (controls || cover > 0.);
            let preferred = label_w + if compact { end } else { margin };
            let label = preferred.clamp(if compact { 32. } else { 80. }, self.cfg.width as f32);
            (label + cover + art_w).min(r.w)
        };
        let target = if info { info_w } else { line_w };
        let layers =
            self.motion
                .display
                .update(self.motion.now, self.hover, info, controls, target);
        let hold = self.motion.old.as_ref().map_or(0., |v| v.pose.width);
        let width = target
            .max(self.motion.display.hold)
            .max(if layers.lyrics > 0. { hold } else { 0. })
            .max(if self.hover { line_w } else { 0. })
            .min(r.w);
        self.visible = width;
        let dock = self.dock();
        let mask_w = layers.width.min(width);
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
        let reveal = strip_full * layers.slide;
        let gap = if cover == 0. { 6. } else { 0. };
        let buttons_x = if right {
            edge - gap - btn_w
        } else {
            edge + gap
        };
        let text_shift = reveal + inset * (1. - layers.slide);
        self.buttons = (controls && reveal >= btn_w).then_some((buttons_x, btn_count));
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
                buttons_x + btn_w - reveal
            } else {
                buttons_x
            };
            let strip = Rect::new(strip_x, 0., reveal, r.h);
            f.within(strip, |f| self.controls(f, r, buttons_x, layers.slide));
        }
        if layers.lyrics <= 0. {
            self.motion.pose = Pose::default();
            self.progress_bar(f, r, mask, colors);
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
                (width - pose.width) * dock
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
                p.x = mix(prev.sx + (p.width - prev.width) * dock, p.x, q);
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
        self.progress_bar(f, r, mask, colors);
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
