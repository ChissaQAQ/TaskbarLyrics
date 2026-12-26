//! 点击歌词条弹出的 Fluent 媒体控制与滚动歌词卡片。与歌词共用消息循环，实时同步进度与歌词。
use crate::{
    desktop,
    host::Layer,
    media::{FlyoutLine, FlyoutMeta, RepeatMode},
};
use cpui::{
    App, Color, ColorStop, Context, Font, FontSet, FontSpec, Frame, GradientShape, Offscreen, Rect,
    Sizing, StrokeStyle, Theme, Ui,
};
use cpui_render::FontWeight;
use std::{
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::w,
};

const PAD: f32 = 14.;
const CARD_W: f32 = 400.;
const CARD_H: f32 = 402.;
const WIN_W: f32 = CARD_W + PAD * 2.;
const WIN_H: f32 = CARD_H + PAD * 2.;
const WM_MOUSELEAVE: u32 = 0x02a3;
pub(crate) const CANCEL: u32 = WM_APP + 159;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Close,
    PlayPause,
    Prev,
    Next,
    Seek(u64),
    ToggleShuffle,
    CycleRepeat,
    ToggleFavorite,
    OpenSettings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Target {
    Settings,
    Slider,
    Shuffle,
    Prev,
    PlayPause,
    Next,
    Repeat,
    Favorite,
    LyricLine(usize),
}

struct RowLayout {
    y: f32,
    h: f32,
    main_line: String,
    sub_line: String,
    active: bool,
}

#[derive(Clone, Copy)]
struct Palette {
    dark: bool,
    border: Color,
    surface: Color,
    fg: Color,
    fg_sub: Color,
    fg_muted: Color,
    accent: Color,
    accent_hover: Color,
    accent_press: Color,
    accent_fg: Color,
    pill_hover: Color,
    pill_border: Color,
    hover_bg: Color,
    press_bg: Color,
    track_bg: Color,
    paused_fill: Color,
    thumb_outer: Color,
    thumb_border: Color,
    thumb_paused_dot: Color,
    playing_dot: Color,
    divider: Color,
}

impl Palette {
    fn new(dark: bool) -> Self {
        if dark {
            Self {
                dark: true,
                border: Color::hex(0x3e3e44),
                surface: Color::hex(0x232327),
                fg: Color::hex(0xffffff),
                fg_sub: Color::hex(0xd2d2d8),
                fg_muted: Color::hex(0x9898a2),
                accent: Color::hex(0x60cdff),
                accent_hover: Color::hex(0x7ad6ff),
                accent_press: Color::hex(0x4cc2fa),
                accent_fg: Color::hex(0x101216),
                pill_hover: Color::hex(0x3a3a42),
                pill_border: Color::hex(0x46464f),
                hover_bg: Color::hex(0xffffff).alpha(0.08),
                press_bg: Color::hex(0xffffff).alpha(0.13),
                track_bg: Color::hex(0x4a4a52),
                paused_fill: Color::hex(0x9696a0),
                thumb_outer: Color::hex(0x3c3c42),
                thumb_border: Color::hex(0x5a5a64),
                thumb_paused_dot: Color::hex(0xb0b0b8),
                playing_dot: Color::hex(0x4ade80),
                divider: Color::hex(0xffffff).alpha(0.07),
            }
        } else {
            Self {
                dark: false,
                border: Color::hex(0xdcdce0),
                surface: Color::hex(0xfaf9fa),
                fg: Color::hex(0x1a1a1d),
                fg_sub: Color::hex(0x4e4e54),
                fg_muted: Color::hex(0x7c7c84),
                accent: Color::hex(0x0067c0),
                accent_hover: Color::hex(0x1476cb),
                accent_press: Color::hex(0x0058a6),
                accent_fg: Color::hex(0xffffff),
                pill_hover: Color::hex(0xf2f2f5),
                pill_border: Color::hex(0xdedee2),
                hover_bg: Color::hex(0x000000).alpha(0.055),
                press_bg: Color::hex(0x000000).alpha(0.095),
                track_bg: Color::hex(0xc6c6cc),
                paused_fill: Color::hex(0x8e8e94),
                thumb_outer: Color::hex(0xffffff),
                thumb_border: Color::hex(0xd2d2d8),
                thumb_paused_dot: Color::hex(0xb8b8be),
                playing_dot: Color::hex(0x16a34a),
                divider: Color::hex(0x000000).alpha(0.06),
            }
        }
    }
}

pub fn format_time(ms: u64) -> String {
    let total = ms / 1000;
    let hours = total / 3600;
    let mins = (total % 3600) / 60;
    let secs = total % 60;
    if hours > 0 {
        format!("{hours}:{mins:02}:{secs:02}")
    } else {
        format!("{mins}:{secs:02}")
    }
}

fn extract_tint(rgba: &[u8]) -> Option<Color> {
    let pixels = rgba.len() / 4;
    if pixels == 0 {
        return None;
    }
    let stride = (pixels / 512).max(1);
    let (mut sr, mut sg, mut sb, mut sw) = (0f64, 0f64, 0f64, 0f64);
    for i in (0..pixels).step_by(stride) {
        let base = i * 4;
        let (r, g, b) = (
            rgba[base] as f64,
            rgba[base + 1] as f64,
            rgba[base + 2] as f64,
        );
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let chroma = max - min;
        let luma = 0.299 * r + 0.587 * g + 0.114 * b;
        if chroma < 24. || !(32.0..=232.0).contains(&luma) {
            continue;
        }
        let w = (chroma / 255.).powf(1.4);
        sr += r * w;
        sg += g * w;
        sb += b * w;
        sw += w;
    }
    if sw < 0.8 {
        return None;
    }
    let r = (sr / sw / 255.).clamp(0., 1.) as f32;
    let g = (sg / sw / 255.).clamp(0., 1.) as f32;
    let b = (sb / sw / 255.).clamp(0., 1.) as f32;
    Some(Color { r, g, b, a: 1. })
}

fn card_rect() -> Rect {
    Rect::new(PAD, PAD, CARD_W, CARD_H)
}
fn settings_rect() -> Rect {
    let c = card_rect();
    Rect::new(c.right() - 18. - 32., c.y + 14., 32., 32.)
}
fn cover_rect() -> Rect {
    let c = card_rect();
    Rect::new(c.x + 20., c.y + 62., 102., 102.)
}
fn lyrics_viewport() -> Rect {
    let c = card_rect();
    Rect::new(c.x + 16., c.y + 178., c.w - 32., 112.)
}
fn slider_rail(duration_ms: u64) -> Rect {
    let c = card_rect();
    let side = if duration_ms >= 3_600_000 { 56. } else { 42. };
    let x = c.x + 20. + side;
    let w = (c.w - 40. - side * 2.).max(80.);
    Rect::new(x, c.y + 306., w, 4.)
}
fn slider_hit_rect(duration_ms: u64) -> Rect {
    let r = slider_rail(duration_ms);
    Rect::new(r.x - 8., r.y - 11., r.w + 16., 26.)
}
fn control_rect(target: Target) -> Option<Rect> {
    let c = card_rect();
    let mid = c.x + c.w * 0.5;
    let cy = c.y + 358.;
    let (cx, side) = match target {
        Target::Shuffle => (mid - 102., 36.),
        Target::Prev => (mid - 54., 38.),
        Target::PlayPause => (mid, 48.),
        Target::Next => (mid + 54., 38.),
        Target::Repeat => (mid + 102., 36.),
        Target::Favorite => (c.right() - 20. - 18., 36.),
        _ => return None,
    };
    Some(Rect::new(cx - side * 0.5, cy - side * 0.5, side, side))
}

fn fit_ellipsis(f: &mut Frame, font: Font, s: &str, max_w: f32) -> String {
    if max_w <= 4. || s.is_empty() {
        return String::new();
    }
    if f.measure(font, s) <= max_w {
        return s.to_owned();
    }
    let dots = f.measure(font, "…");
    let limit = (max_w - dots).max(0.);
    let mut end = 0;
    for (i, ch) in s.char_indices() {
        let next = i + ch.len_utf8();
        if f.measure(font, &s[..next]) > limit {
            break;
        }
        end = next;
    }
    let mut out = s[..end].trim_end().to_owned();
    out.push('…');
    out
}

fn wrap_lines(f: &mut Frame, font: Font, s: &str, max_w: f32, max_lines: usize) -> Vec<String> {
    let text = s.trim();
    if text.is_empty() || max_lines == 0 || max_w <= 8. {
        return Vec::new();
    }
    if max_lines == 1 || f.measure(font, text) <= max_w {
        return vec![fit_ellipsis(f, font, text, max_w)];
    }
    let mut lines = Vec::with_capacity(max_lines);
    let mut rest = text;
    while !rest.is_empty() && lines.len() + 1 < max_lines {
        if f.measure(font, rest) <= max_w {
            lines.push(rest.to_owned());
            return lines;
        }
        let mut cut = 0;
        let mut last_space = None;
        for (i, ch) in rest.char_indices() {
            let next = i + ch.len_utf8();
            if f.measure(font, &rest[..next]) > max_w {
                break;
            }
            cut = next;
            if ch.is_whitespace() {
                last_space = Some(next);
            }
        }
        if cut == 0 {
            cut = rest.chars().next().map_or(0, char::len_utf8);
        } else if let Some(sp) = last_space
            && sp * 2 >= cut
        {
            cut = sp;
        }
        lines.push(rest[..cut].trim_end().to_owned());
        rest = rest[cut..].trim_start();
    }
    if !rest.is_empty() {
        lines.push(fit_ellipsis(f, font, rest, max_w));
    }
    lines
}

fn draw_icon(
    f: &mut Frame,
    glyph: &str,
    size: f32,
    at: (f32, f32),
    optical: f32,
    color: Color,
    clip: Rect,
) {
    let snapped = (size * f.scale() * 0.5).round() * 2. / f.scale();
    let font = Font::mono(snapped);
    let gx = at.0 - f.measure(font, glyph) * 0.5 + optical;
    f.text(font, (gx, at.1 + snapped * 0.5), glyph, color, clip);
}

fn sung_width(
    f: &mut Frame,
    font: Font,
    text: &str,
    words: &[(u64, u64, usize)],
    elapsed: u64,
) -> f32 {
    let mut sung = 0.;
    for &(start, end, byte_end) in words {
        if byte_end > text.len() || !text.is_char_boundary(byte_end) {
            return 0.;
        }
        let x = f.measure(font, &text[..byte_end]);
        if elapsed <= start {
            break;
        }
        if elapsed >= end || end <= start {
            sung = x;
            continue;
        }
        let ratio = (elapsed - start) as f32 / (end - start) as f32;
        sung += (x - sung) * ratio;
        break;
    }
    sung
}

struct Card {
    dark: bool,
    meta: FlyoutMeta,
    lyrics: Vec<FlyoutLine>,
    cover: Option<(u32, Vec<u8>)>,
    tint: Option<Color>,
    hover: Option<Target>,
    pressed: Option<Target>,
    seeking: Option<f32>,
    row_layouts: Vec<RowLayout>,
    row_boxes: Vec<(usize, Rect)>,
    scroll_y: f32,
    target_scroll_y: f32,
    max_scroll: f32,
    manual_scroll_until: Option<Instant>,
    last_scroll_tick: Instant,
    scroll_initialized: bool,
    last_active_for_scroll: Option<usize>,
    last_track_key: (String, String),
    layout_dirty: bool,
    scrollbar_active_until: Option<Instant>,
}

impl Card {
    fn new(
        meta: FlyoutMeta,
        lyrics: Vec<FlyoutLine>,
        cover: Option<(u32, Vec<u8>)>,
        dark: bool,
    ) -> Self {
        let tint = cover.as_ref().and_then(|(_, px)| extract_tint(px));
        let last_track_key = (meta.title.clone(), meta.artist.clone());
        let now = Instant::now();
        Self {
            dark,
            meta,
            lyrics,
            cover,
            tint,
            hover: None,
            pressed: None,
            seeking: None,
            row_layouts: Vec::new(),
            row_boxes: Vec::new(),
            scroll_y: 0.,
            target_scroll_y: 0.,
            max_scroll: 0.,
            manual_scroll_until: None,
            last_scroll_tick: now,
            scroll_initialized: false,
            last_active_for_scroll: None,
            last_track_key,
            layout_dirty: true,
            scrollbar_active_until: None,
        }
    }

    fn set_cover(&mut self, cover: Option<(u32, Vec<u8>)>) {
        self.tint = cover.as_ref().and_then(|(_, px)| extract_tint(px));
        self.cover = cover;
    }

    fn set_lyrics(&mut self, lyrics: Vec<FlyoutLine>) {
        self.lyrics = lyrics;
        self.layout_dirty = true;
        self.scroll_initialized = false;
        self.manual_scroll_until = None;
    }

    fn wheel(&mut self, delta: i16) -> bool {
        if self.lyrics.is_empty() || self.max_scroll <= 0.5 {
            return false;
        }
        let step = -(delta as f32 / 120.) * 38.;
        self.target_scroll_y = (self.target_scroll_y + step).clamp(0., self.max_scroll);
        let now = Instant::now();
        self.manual_scroll_until = Some(now + Duration::from_millis(3200));
        self.scrollbar_active_until = Some(now + Duration::from_millis(1200));
        true
    }

    fn hit(&self, x: f32, y: f32) -> Option<Target> {
        if !card_rect().contains(x, y) {
            return None;
        }
        if settings_rect().contains(x, y) {
            return Some(Target::Settings);
        }
        if self.meta.duration_ms > 0 && slider_hit_rect(self.meta.duration_ms).contains(x, y) {
            return Some(Target::Slider);
        }
        for target in [
            Target::PlayPause,
            Target::Prev,
            Target::Next,
            Target::Shuffle,
            Target::Repeat,
        ] {
            if let Some(r) = control_rect(target)
                && r.contains(x, y)
            {
                return Some(target);
            }
        }
        if self.meta.favorite_enabled
            && let Some(r) = control_rect(Target::Favorite)
            && r.contains(x, y)
        {
            return Some(Target::Favorite);
        }
        let vp = lyrics_viewport();
        if vp.contains(x, y) {
            for &(idx, r) in &self.row_boxes {
                if r.contains(x, y) {
                    return Some(Target::LyricLine(idx));
                }
            }
        }
        None
    }

    fn slider_ratio(&self, x: f32) -> f32 {
        let rail = slider_rail(self.meta.duration_ms);
        ((x - rail.x) / rail.w.max(1.)).clamp(0., 1.)
    }

    fn scroll_animating(&self) -> bool {
        !self.lyrics.is_empty()
            && ((self.target_scroll_y - self.scroll_y).abs() > 0.35
                || self
                    .scrollbar_active_until
                    .is_some_and(|t| Instant::now() < t))
    }

    fn karaoke_animating(&self) -> bool {
        self.meta.playing
            && self
                .meta
                .active_line
                .and_then(|i| self.lyrics.get(i))
                .is_some_and(|l| l.words.last().is_some_and(|w| w.1 > self.meta.line_elapsed))
    }

    fn update_scroll(&mut self, f: &mut Frame) {
        let vp = lyrics_viewport();
        let active = self.meta.active_line;
        if self.layout_dirty || self.last_active_for_scroll != active {
            // 上下留白让第一句和最后一句也能自然停在视口中央。
            let pad_v = vp.h * 0.5;
            let max_text_w = vp.w - 28.;
            let mut y = pad_v;
            self.row_layouts.clear();
            for (i, line) in self.lyrics.iter().enumerate() {
                let is_active = active == Some(i);
                let main_font = if is_active {
                    Font::ui(15.5).weight(FontWeight::SEMIBOLD)
                } else {
                    Font::ui(13.)
                };
                let main_line = fit_ellipsis(f, main_font, line.text.trim(), max_text_w);
                // 仅在当前句展开译文/罗马音，确保上一句、这一句、下一句始终同屏清晰可见。
                let sub_line = if is_active && !line.sub.trim().is_empty() {
                    fit_ellipsis(f, Font::ui(11.5), line.sub.trim(), max_text_w)
                } else {
                    String::new()
                };
                let h = if is_active {
                    if sub_line.is_empty() { 34. } else { 46. }
                } else {
                    28.
                };
                self.row_layouts.push(RowLayout {
                    y,
                    h,
                    main_line,
                    sub_line,
                    active: is_active,
                });
                y += h + 3.;
            }
            let total_h = (y + pad_v).max(vp.h);
            self.max_scroll = (total_h - vp.h).max(0.);
            self.layout_dirty = false;
            self.last_active_for_scroll = active;
        }

        let now = Instant::now();
        let manual_active = self.manual_scroll_until.is_some_and(|until| now < until);
        if !manual_active {
            self.manual_scroll_until = None;
            let focus = active.unwrap_or(0);
            let desired = self.row_layouts.get(focus).map_or(0., |row| {
                (row.y + row.h * 0.5 - vp.h * 0.5).clamp(0., self.max_scroll)
            });
            self.target_scroll_y = desired;
            if !self.scroll_initialized {
                self.scroll_y = desired;
                self.scroll_initialized = true;
            }
        }
        let dt = now
            .saturating_duration_since(self.last_scroll_tick)
            .as_secs_f32()
            .clamp(0.001, 0.05);
        self.last_scroll_tick = now;
        let diff = self.target_scroll_y - self.scroll_y;
        if diff.abs() <= 0.35 {
            self.scroll_y = self.target_scroll_y;
        } else {
            let factor = 1. - (-dt * 11.).exp();
            self.scroll_y += diff * factor;
        }
        self.scroll_y = self.scroll_y.clamp(0., self.max_scroll);
    }

    fn paint_backdrop(&self, f: &mut Frame, p: &Palette) {
        let card = card_rect();
        let inner = card.inset(1., 1.);
        f.shadow(
            card,
            12.,
            12.,
            4.,
            Color::hex(0).alpha(if p.dark { 0.48 } else { 0.17 }),
            None,
        );
        f.rounded(card, 12., p.border);
        f.rounded(inner, 11., p.surface);

        let tint = self.tint.unwrap_or(if p.dark {
            Color::hex(0x4b87c8)
        } else {
            Color::hex(0xd8c8cc)
        });
        f.within_rounded(inner, 11., (0, 0), (0, 0, i32::MAX, i32::MAX), |f| {
            let wash_top = if p.dark { 0.13 } else { 0.065 };
            let wash_mid = if p.dark { 0.045 } else { 0.022 };
            f.fill_gradient(
                inner,
                0.,
                GradientShape::Linear(135.),
                &[
                    ColorStop::new(tint.alpha(wash_top), 0.),
                    ColorStop::new(tint.alpha(wash_mid), 0.45),
                    ColorStop::new(tint.alpha(0.), 1.),
                ],
                inner,
            );
            let bottom_glow = Rect::new(
                inner.x + inner.w * 0.05,
                inner.y + inner.h * 0.48,
                inner.w * 0.90,
                inner.h * 0.72,
            );
            let accent_glow = if p.dark {
                p.accent.alpha(0.085)
            } else {
                p.accent.alpha(0.06)
            };
            f.fill_gradient(
                bottom_glow,
                0.,
                GradientShape::Radial,
                &[
                    ColorStop::new(accent_glow, 0.),
                    ColorStop::new(p.accent.alpha(0.), 0.62),
                    ColorStop::new(p.accent.alpha(0.), 1.),
                ],
                inner,
            );
            let hi = if p.dark {
                Color::hex(0xffffff).alpha(0.06)
            } else {
                Color::hex(0xffffff).alpha(0.75)
            };
            f.rect(Rect::new(inner.x, inner.y, inner.w, 1.), hi);
        });
    }

    fn paint_header(&self, f: &mut Frame, p: &Palette) {
        let c = card_rect();
        let settings_btn = settings_rect();
        let max_left_w = (settings_btn.x - c.x - 28.).max(80.);

        let status_dot = if self.meta.has_session && self.meta.playing {
            p.playing_dot
        } else {
            p.fg_muted
        };
        let status_text = if !self.meta.has_session {
            "等待媒体"
        } else if self.meta.playing {
            "播放中"
        } else {
            "已暂停"
        };

        let source_font = Font::ui(14.5).weight(FontWeight::SEMIBOLD);
        let source_name = if self.meta.source.is_empty() {
            "任务栏歌词"
        } else {
            &self.meta.source
        };
        let source = fit_ellipsis(f, source_font, source_name, max_left_w);
        f.text(source_font, (c.x + 20., c.y + 29.), &source, p.fg, c);

        f.rounded(Rect::new(c.x + 20., c.y + 39.5, 6., 6.), 3., status_dot);
        f.text(
            Font::ui(12.),
            (c.x + 31., c.y + 46.5),
            status_text,
            p.fg_muted,
            c,
        );

        let set_hover = self.hover == Some(Target::Settings);
        let set_press = self.pressed == Some(Target::Settings);
        let set_bg = if set_press {
            p.press_bg
        } else if set_hover {
            p.pill_hover
        } else if p.dark {
            Color::hex(0xffffff).alpha(0.05)
        } else {
            Color::hex(0xffffff).alpha(0.65)
        };
        f.rounded(settings_btn, 8., set_bg);
        if set_hover || !p.dark {
            f.stroke_rounded(
                settings_btn,
                8.,
                StrokeStyle::new(1.),
                p.pill_border.alpha(if set_hover { 1. } else { 0.65 }),
                c,
            );
        }
        draw_icon(
            f,
            "\u{e713}",
            15.,
            (
                settings_btn.x + settings_btn.w * 0.5,
                settings_btn.y + settings_btn.h * 0.5,
            ),
            0.,
            p.fg_sub,
            settings_btn,
        );
    }

    fn paint_cover_in(&self, f: &mut Frame, p: &Palette, rect: Rect, radius: f32, note_size: f32) {
        if let Some((side, pixels)) = &self.cover {
            f.within_rounded(rect, radius, (0, 0), (0, 0, i32::MAX, i32::MAX), |f| {
                f.pixels_scaled(rect, *side, *side, pixels, rect);
            });
        } else {
            let bg_a = if p.dark {
                Color::hex(0x32323a)
            } else {
                Color::hex(0xededf2)
            };
            let bg_b = if p.dark {
                Color::hex(0x27272e)
            } else {
                Color::hex(0xe2e2e9)
            };
            f.fill_gradient(
                rect,
                radius,
                GradientShape::Linear(135.),
                &[ColorStop::new(bg_a, 0.), ColorStop::new(bg_b, 1.)],
                rect,
            );
            draw_icon(
                f,
                "\u{e189}",
                note_size,
                (rect.x + rect.w * 0.5, rect.y + rect.h * 0.5),
                0.5,
                p.fg_muted.alpha(0.75),
                rect,
            );
        }
        let stroke = if p.dark {
            Color::hex(0xffffff).alpha(0.11)
        } else {
            Color::hex(0x000000).alpha(0.08)
        };
        f.stroke_rounded(rect, radius, StrokeStyle::new(1.), stroke, card_rect());
    }

    fn paint_hero(&self, f: &mut Frame, p: &Palette) {
        let c = card_rect();
        let art_box = cover_rect();
        f.shadow(
            art_box,
            10.,
            8.,
            2.5,
            Color::hex(0).alpha(if p.dark { 0.42 } else { 0.14 }),
            None,
        );
        self.paint_cover_in(f, p, art_box, 10., 30.);

        let info_x = art_box.right() + 16.;
        let info_w = (c.right() - 20. - info_x).max(60.);

        if !self.meta.has_session {
            let title_font = Font::ui(17.).weight(FontWeight::SEMIBOLD);
            let sub_font = Font::ui(12.5);
            let mid_y = art_box.y + art_box.h * 0.5;
            let title = fit_ellipsis(f, title_font, "等待系统媒体会话", info_w);
            let sub = fit_ellipsis(f, sub_font, "打开音乐播放器即可同步封面与歌词", info_w);
            f.text(title_font, (info_x, mid_y - 3.), &title, p.fg, c);
            f.text(sub_font, (info_x, mid_y + 19.), &sub, p.fg_muted, c);
            return;
        }

        let title_font = Font::ui(19.).weight(FontWeight::SEMIBOLD);
        let artist_font = Font::ui(13.5);
        let album_font = Font::ui(12.5);
        let title_lines = wrap_lines(f, title_font, &self.meta.title, info_w, 2);
        let artist_line = fit_ellipsis(f, artist_font, self.meta.artist.trim(), info_w);
        let album_line = fit_ellipsis(f, album_font, self.meta.album.trim(), info_w);

        let title_h = (title_lines.len().max(1) as f32) * 24.;
        let artist_h = if artist_line.is_empty() { 0. } else { 21. };
        let album_h = if album_line.is_empty() { 0. } else { 18. };
        let gap_after_title = if artist_h > 0. || album_h > 0. {
            5.
        } else {
            0.
        };
        let total_h = title_h + gap_after_title + artist_h + album_h;
        let mut y = art_box.y + ((art_box.h - total_h) * 0.5).max(1.);

        for line in &title_lines {
            f.text(title_font, (info_x, y + 19.), line, p.fg, c);
            y += 24.;
        }
        y += gap_after_title;
        if !artist_line.is_empty() {
            f.text(artist_font, (info_x, y + 14.), &artist_line, p.fg_sub, c);
            y += 21.;
        }
        if !album_line.is_empty() {
            f.text(album_font, (info_x, y + 13.), &album_line, p.fg_muted, c);
        }
    }

    fn paint_lyrics(&mut self, f: &mut Frame, p: &Palette) {
        self.row_boxes.clear();
        let c = card_rect();
        let vp = lyrics_viewport();
        f.rect(Rect::new(c.x + 20., vp.y - 5., c.w - 40., 1.), p.divider);

        if self.lyrics.is_empty() {
            let mid_x = vp.x + vp.w * 0.5;
            let mid_y = vp.y + vp.h * 0.5;
            let msg_font = Font::ui(13.5);
            let msg = if self.meta.has_session {
                "暂无同步歌词"
            } else {
                "开始播放音乐后将在此滚动显示歌词"
            };
            let mw = f.measure(msg_font, msg);
            f.text(
                msg_font,
                (
                    mid_x - mw * 0.5,
                    mid_y + if self.meta.has_session { -2. } else { 5. },
                ),
                msg,
                p.fg_muted,
                vp,
            );
            if self.meta.has_session {
                let hint_font = Font::ui(11.5);
                let hint = if !self.meta.online_enabled {
                    "可在右上角设置中开启「在线搜索歌词」"
                } else {
                    "纯音乐或暂未匹配到歌词"
                };
                let hw = f.measure(hint_font, hint);
                f.text(
                    hint_font,
                    (mid_x - hw * 0.5, mid_y + 18.),
                    hint,
                    p.fg_muted.alpha(0.75),
                    vp,
                );
            }
            return;
        }

        self.update_scroll(f);
        let scroll = self.scroll_y;
        let vp_mid = vp.y + vp.h * 0.5;

        f.within(vp, |f| {
            for (i, row) in self.row_layouts.iter().enumerate() {
                let top = vp.y + row.y - scroll;
                if top + row.h < vp.y - 4. || top > vp.bottom() + 4. {
                    continue;
                }
                let box_rect = Rect::new(vp.x + 6., top, vp.w - 12., row.h);
                let visible_hit = box_rect.intersect(vp);
                if visible_hit.h > 0. {
                    self.row_boxes.push((i, visible_hit));
                }
                let hovered = self.hover == Some(Target::LyricLine(i));
                // 按距中轴距离平滑衰减：居中当前句最清晰，上一句/下一句柔和过渡，边缘自然淡出。
                let row_mid = top + row.h * 0.5;
                let dist = (row_mid - vp_mid).abs();
                let opacity = if row.active || hovered {
                    1.
                } else {
                    let norm = (dist / (vp.h * 0.54)).clamp(0., 1.);
                    (0.76 * (1. - norm * norm * 0.85)).clamp(0.10, 0.76)
                };

                f.with_opacity(opacity, |f| {
                    if hovered {
                        f.rounded(box_rect, 7., p.hover_bg);
                    }
                    let main_font = if row.active {
                        Font::ui(15.5).weight(FontWeight::SEMIBOLD)
                    } else {
                        Font::ui(13.)
                    };
                    let main_w = f.measure(main_font, &row.main_line);
                    let text_x = box_rect.x + ((box_rect.w - main_w) * 0.5).max(8.);
                    let baseline = if row.active {
                        if row.sub_line.is_empty() {
                            top + 22.5
                        } else {
                            top + 20.5
                        }
                    } else {
                        top + 18.5
                    };
                    let karaoke_ready = row.active
                        && !self.lyrics[i].words.is_empty()
                        && row.main_line == self.lyrics[i].text;
                    if karaoke_ready {
                        let base = p.fg.alpha(if p.dark { 0.45 } else { 0.38 });
                        f.text(
                            main_font,
                            (text_x, baseline),
                            &row.main_line,
                            base,
                            box_rect,
                        );
                        let sung = sung_width(
                            f,
                            main_font,
                            &self.lyrics[i].text,
                            &self.lyrics[i].words,
                            self.meta.line_elapsed,
                        );
                        if sung > 0. {
                            let hi = Rect::new(
                                text_x,
                                box_rect.y,
                                sung.min(box_rect.right() - text_x),
                                box_rect.h,
                            );
                            let hi_color = if self.meta.playing { p.accent } else { p.fg };
                            f.text(main_font, (text_x, baseline), &row.main_line, hi_color, hi);
                        }
                    } else {
                        let color = if row.active {
                            p.fg
                        } else if hovered {
                            p.fg_sub
                        } else {
                            p.fg_muted
                        };
                        f.text(
                            main_font,
                            (text_x, baseline),
                            &row.main_line,
                            color,
                            box_rect,
                        );
                    }
                    if !row.sub_line.is_empty() {
                        let sub_font = Font::ui(11.5);
                        let sub_w = f.measure(sub_font, &row.sub_line);
                        let sub_x = box_rect.x + ((box_rect.w - sub_w) * 0.5).max(8.);
                        f.text(
                            sub_font,
                            (sub_x, baseline + 17.5),
                            &row.sub_line,
                            p.fg_sub,
                            box_rect,
                        );
                    }
                    if hovered {
                        let ts = format_time(self.lyrics[i].ms);
                        let ts_font = Font::ui(10.5).tabular_nums();
                        let tw = f.measure(ts_font, &ts);
                        let badge = Rect::new(
                            box_rect.right() - tw - 12.,
                            box_rect.y + (box_rect.h - 18.) * 0.5,
                            tw + 8.,
                            18.,
                        );
                        f.rounded(badge, 5., p.surface.alpha(0.92));
                        f.text(
                            ts_font,
                            (badge.x + 4., badge.y + 12.5),
                            &ts,
                            p.fg_sub,
                            badge,
                        );
                    }
                });
            }

            if self.max_scroll > 1.
                && (self
                    .scrollbar_active_until
                    .is_some_and(|t| Instant::now() < t)
                    || matches!(self.hover, Some(Target::LyricLine(_))))
            {
                let bar_h = ((vp.h / (vp.h + self.max_scroll)) * vp.h).clamp(20., vp.h - 16.);
                let bar_y = vp.y + (vp.h - bar_h) * (self.scroll_y / self.max_scroll);
                f.rounded(
                    Rect::new(vp.right() - 3.5, bar_y, 3., bar_h),
                    1.5,
                    p.fg_muted.alpha(0.42),
                );
            }
        });
    }

    fn paint_progress(&self, f: &mut Frame, p: &Palette) {
        let c = card_rect();
        let dur = self.meta.duration_ms;
        let rail = slider_rail(dur);
        let hovered = self.hover == Some(Target::Slider) || self.seeking.is_some();
        let ratio = if let Some(r) = self.seeking {
            r.clamp(0., 1.)
        } else if dur > 0 {
            (self.meta.position_ms as f32 / dur as f32).clamp(0., 1.)
        } else {
            0.
        };
        let shown_ms = if let Some(r) = self.seeking {
            (r as f64 * dur as f64).round() as u64
        } else {
            self.meta.position_ms
        };

        let time_font = Font::ui(12.).tabular_nums();
        let left_str = if dur > 0 || self.meta.has_session {
            format_time(shown_ms)
        } else {
            "0:00".into()
        };
        let right_str = if dur > 0 {
            format_time(dur)
        } else {
            "--:--".into()
        };
        let ty = rail.y + 6.5;
        f.text(time_font, (c.x + 20., ty), &left_str, p.fg_muted, c);
        let rw = f.measure(time_font, &right_str);
        f.text(
            time_font,
            (c.right() - 20. - rw, ty),
            &right_str,
            p.fg_muted,
            c,
        );

        let bar_h = if hovered && dur > 0 { 5. } else { 4. };
        let bar_y = rail.y + (4. - bar_h) * 0.5;
        let track = Rect::new(rail.x, bar_y, rail.w, bar_h);
        f.rounded(track, bar_h * 0.5, p.track_bg);

        let active_tint = self.meta.playing || hovered;
        let fill_color = if active_tint { p.accent } else { p.paused_fill };
        let fill_w = (rail.w * ratio).clamp(0., rail.w);
        if fill_w >= 0.5 {
            f.rounded(
                Rect::new(rail.x, bar_y, fill_w, bar_h),
                (bar_h * 0.5).min(fill_w * 0.5),
                fill_color,
            );
        }

        if dur > 0 {
            let cx = rail.x + rail.w * ratio;
            let cy = rail.y + 2.;
            let outer_d = 18.;
            let outer = Rect::new(cx - outer_d * 0.5, cy - outer_d * 0.5, outer_d, outer_d);
            f.shadow(
                outer,
                outer_d * 0.5,
                4.,
                1.5,
                Color::hex(0).alpha(if p.dark { 0.35 } else { 0.16 }),
                None,
            );
            f.rounded(outer, outer_d * 0.5, p.thumb_outer);
            f.stroke_rounded(
                outer,
                outer_d * 0.5,
                StrokeStyle::new(1.),
                p.thumb_border,
                c,
            );
            let inner_d = if self.seeking.is_some() {
                8.5
            } else if hovered {
                11.5
            } else {
                10.
            };
            let dot_color = if active_tint {
                p.accent
            } else {
                p.thumb_paused_dot
            };
            f.rounded(
                Rect::new(cx - inner_d * 0.5, cy - inner_d * 0.5, inner_d, inner_d),
                inner_d * 0.5,
                dot_color,
            );
        }
    }

    fn paint_controls(&self, f: &mut Frame, p: &Palette) {
        let c = card_rect();
        if let Some(r) = control_rect(Target::Shuffle) {
            let hover = self.hover == Some(Target::Shuffle);
            let press = self.pressed == Some(Target::Shuffle);
            if press {
                f.rounded(r, r.w * 0.5, p.press_bg);
            } else if hover {
                f.rounded(r, r.w * 0.5, p.hover_bg);
            }
            let ink = if self.meta.shuffle {
                p.accent
            } else if self.meta.shuffle_enabled {
                p.fg_sub
            } else {
                p.fg_muted.alpha(0.62)
            };
            draw_icon(
                f,
                "\u{e8b1}",
                15.,
                (r.x + r.w * 0.5, r.y + r.h * 0.5),
                0.,
                ink,
                c,
            );
            if self.meta.shuffle {
                f.rounded(
                    Rect::new(r.x + r.w * 0.5 - 1.5, r.bottom() - 5.5, 3., 3.),
                    1.5,
                    p.accent,
                );
            }
        }
        if let Some(r) = control_rect(Target::Prev) {
            let hover = self.hover == Some(Target::Prev);
            let press = self.pressed == Some(Target::Prev);
            if press {
                f.rounded(r, r.w * 0.5, p.press_bg);
            } else if hover {
                f.rounded(r, r.w * 0.5, p.hover_bg);
            }
            let ink = if self.meta.has_session {
                p.fg
            } else {
                p.fg_muted.alpha(0.6)
            };
            draw_icon(
                f,
                "\u{e892}",
                16.,
                (r.x + r.w * 0.5, r.y + r.h * 0.5),
                -0.5,
                ink,
                c,
            );
        }
        if let Some(r) = control_rect(Target::PlayPause) {
            let hover = self.hover == Some(Target::PlayPause);
            let press = self.pressed == Some(Target::PlayPause);
            let fill = if press {
                p.accent_press
            } else if hover {
                p.accent_hover
            } else {
                p.accent
            };
            f.shadow(
                r,
                r.w * 0.5,
                10.,
                3.,
                p.accent.alpha(if p.dark { 0.25 } else { 0.30 }),
                None,
            );
            f.rounded(r, r.w * 0.5, fill);
            let (glyph, optical) = if self.meta.playing {
                ("\u{e769}", 0.)
            } else {
                ("\u{e768}", 1.5)
            };
            draw_icon(
                f,
                glyph,
                18.,
                (r.x + r.w * 0.5, r.y + r.h * 0.5),
                optical,
                p.accent_fg,
                r,
            );
        }
        if let Some(r) = control_rect(Target::Next) {
            let hover = self.hover == Some(Target::Next);
            let press = self.pressed == Some(Target::Next);
            if press {
                f.rounded(r, r.w * 0.5, p.press_bg);
            } else if hover {
                f.rounded(r, r.w * 0.5, p.hover_bg);
            }
            let ink = if self.meta.has_session {
                p.fg
            } else {
                p.fg_muted.alpha(0.6)
            };
            draw_icon(
                f,
                "\u{e893}",
                16.,
                (r.x + r.w * 0.5, r.y + r.h * 0.5),
                0.5,
                ink,
                c,
            );
        }
        if let Some(r) = control_rect(Target::Repeat) {
            let hover = self.hover == Some(Target::Repeat);
            let press = self.pressed == Some(Target::Repeat);
            if press {
                f.rounded(r, r.w * 0.5, p.press_bg);
            } else if hover {
                f.rounded(r, r.w * 0.5, p.hover_bg);
            }
            let active = self.meta.repeat != RepeatMode::None;
            let glyph = if self.meta.repeat == RepeatMode::Track {
                "\u{e8ed}"
            } else {
                "\u{e8ee}"
            };
            let ink = if active {
                p.accent
            } else if self.meta.repeat_enabled {
                p.fg_sub
            } else {
                p.fg_muted.alpha(0.62)
            };
            draw_icon(
                f,
                glyph,
                15.,
                (r.x + r.w * 0.5, r.y + r.h * 0.5),
                0.,
                ink,
                c,
            );
            if active {
                f.rounded(
                    Rect::new(r.x + r.w * 0.5 - 1.5, r.bottom() - 5.5, 3., 3.),
                    1.5,
                    p.accent,
                );
            }
        }
        if self.meta.favorite_enabled
            && let Some(r) = control_rect(Target::Favorite)
        {
            let hover = self.hover == Some(Target::Favorite);
            let press = self.pressed == Some(Target::Favorite);
            let liked = self.meta.favorite == Some(true);
            let heart = if p.dark {
                Color::hex(0xf55666)
            } else {
                Color::hex(0xe83a4f)
            };
            if press {
                f.rounded(
                    r,
                    r.w * 0.5,
                    if liked {
                        heart.alpha(if p.dark { 0.22 } else { 0.16 })
                    } else {
                        p.press_bg
                    },
                );
            } else if hover {
                f.rounded(
                    r,
                    r.w * 0.5,
                    if liked {
                        heart.alpha(if p.dark { 0.15 } else { 0.10 })
                    } else {
                        p.hover_bg
                    },
                );
            }
            let (glyph, ink) = if liked {
                ("\u{eb52}", heart)
            } else if self.meta.favorite.is_some() {
                ("\u{eb51}", if hover { p.fg } else { p.fg_sub })
            } else {
                ("\u{eb51}", p.fg_muted.alpha(0.75))
            };
            draw_icon(
                f,
                glyph,
                15.5,
                (r.x + r.w * 0.5, r.y + r.h * 0.5),
                0.,
                ink,
                c,
            );
        }
    }
}

impl App for Card {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        ui.custom_area(0, Sizing::FILL, Sizing::FILL);
    }
    fn paint(&mut self, _: u32, f: &mut Frame<'_>, _: Rect) {
        let p = Palette::new(self.dark);
        self.paint_backdrop(f, &p);
        self.paint_header(f, &p);
        self.paint_hero(f, &p);
        self.paint_lyrics(f, &p);
        self.paint_progress(f, &p);
        self.paint_controls(f, &p);
    }
}

struct Canvas {
    target: Offscreen,
    context: Context,
}
impl Canvas {
    fn new(dark: bool, scale: f32) -> Option<Self> {
        let mut fonts = FontSet::default();
        fonts.ui = vec![FontSpec::Name("Microsoft YaHei UI".into())];
        fonts.mono = vec![
            FontSpec::Name("Segoe Fluent Icons".into()),
            FontSpec::Name("Segoe MDL2 Assets".into()),
        ];
        let target = Offscreen::with_fonts(WIN_W, WIN_H, scale, &fonts)
            .ok()?
            .transparent(true);
        Some(Self {
            target,
            context: Context::new(if dark { Theme::dark() } else { Theme::light() }),
        })
    }
    fn draw(&mut self, card: &mut Card) {
        self.context.frame(&mut self.target, card);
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
    card: Card,
    canvas: Canvas,
    scale: f32,
    anchor_x: i32,
    anchor_y: i32,
    slide_from: i32,
    last_y: i32,
    started: Instant,
    alpha: u8,
    dirty: bool,
    lyrics_rev: u64,
    cover_rev: u64,
}

impl Popup {
    pub fn hwnd(&self) -> HWND {
        self.layer.hwnd
    }

    pub fn open(
        anchor: RECT,
        meta: FlyoutMeta,
        lyrics: Vec<FlyoutLine>,
        cover: Option<(u32, Vec<u8>)>,
    ) -> Option<Self> {
        let dark = !desktop::apps_light();
        unsafe {
            let monitor = MonitorFromRect(&anchor, MONITOR_DEFAULTTONEAREST);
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
            let mut popup = Self::build(
                Card::new(meta, lyrics, cover, dark),
                anchor,
                info.rcWork,
                dx.max(96) as f32 / 96.,
            )?;
            popup.tick().ok()?;
            let h = popup.hwnd();
            if SetWindowPos(
                h,
                HWND_TOPMOST,
                popup.anchor_x,
                popup.last_y,
                0,
                0,
                SWP_SHOWWINDOW | SWP_NOSIZE,
            ) == 0
            {
                return None;
            }
            SetForegroundWindow(h);
            SetFocus(h);
            Some(popup)
        }
    }

    fn build(mut card: Card, anchor: RECT, work: RECT, dpi: f32) -> Option<Self> {
        let scale = dpi
            .min((work.right - work.left) as f32 / WIN_W)
            .min((work.bottom - work.top) as f32 / WIN_H);
        if scale <= 0. {
            return None;
        }
        let mut canvas = Canvas::new(card.dark, scale)?;
        canvas.draw(&mut card);
        let snap = canvas.target.snapshot();
        let (cx, cy) = (snap.width as i32, snap.height as i32);
        let px = |v: f32| (v * scale).round() as i32;
        let pad_px = px(PAD);
        let gap_px = px(8.);
        let edge_px = px(8.);

        let anchor_cx = (anchor.left + anchor.right) / 2;
        let min_x = work.left + edge_px - pad_px;
        let max_x = (work.right - edge_px + pad_px - cx).max(min_x);
        let x = (anchor_cx - cx / 2).clamp(min_x, max_x);

        let room_above = anchor.top.min(work.bottom) - work.top;
        let room_below = work.bottom - anchor.bottom.max(work.top);
        let place_above = room_above >= cy - pad_px * 2 + gap_px || room_above >= room_below;
        let min_y = work.top + edge_px - pad_px;
        let max_y = (work.bottom - edge_px + pad_px - cy).max(min_y);
        let target_y = if place_above {
            (anchor.top.min(work.bottom) - gap_px - cy + pad_px).clamp(min_y, max_y)
        } else {
            (anchor.bottom.max(work.top) + gap_px - pad_px).clamp(min_y, max_y)
        };
        let slide_delta = px(10.) * if place_above { 1 } else { -1 };
        let start_y = target_y + slide_delta;

        let layer = Layer::new_custom(
            null_mut(),
            false,
            x,
            start_y,
            cx,
            cy,
            w!("TaskbarLyricsFlyout"),
            procedure,
            true,
        )
        .ok()?;
        let lyrics_rev = card.meta.lyrics_rev;
        let cover_rev = card.meta.cover_rev;
        Some(Self {
            layer,
            card,
            canvas,
            scale,
            anchor_x: x,
            anchor_y: target_y,
            slide_from: start_y,
            last_y: start_y,
            started: Instant::now(),
            alpha: 0,
            dirty: true,
            lyrics_rev,
            cover_rev,
        })
    }

    pub fn sync(
        &mut self,
        meta: FlyoutMeta,
        fetch_lyrics: impl FnOnce() -> Vec<FlyoutLine>,
        fetch_cover: impl FnOnce() -> Option<(u32, Vec<u8>)>,
    ) {
        let dark = !desktop::apps_light();
        if dark != self.card.dark {
            self.card.dark = dark;
            self.dirty = true;
        }
        if meta.lyrics_rev != self.lyrics_rev {
            self.lyrics_rev = meta.lyrics_rev;
            self.card.set_lyrics(fetch_lyrics());
            self.dirty = true;
        }
        if meta.cover_rev != self.cover_rev {
            self.cover_rev = meta.cover_rev;
            self.card.set_cover(fetch_cover());
            self.dirty = true;
        }
        let track_key = (meta.title.clone(), meta.artist.clone());
        if track_key != self.card.last_track_key {
            self.card.last_track_key = track_key;
            self.card.scroll_initialized = false;
            self.card.manual_scroll_until = None;
            self.card.layout_dirty = true;
            self.dirty = true;
        }
        let changed = self.card.meta.has_session != meta.has_session
            || self.card.meta.source != meta.source
            || self.card.meta.playing != meta.playing
            || self.card.meta.title != meta.title
            || self.card.meta.artist != meta.artist
            || self.card.meta.album != meta.album
            || self.card.meta.duration_ms != meta.duration_ms
            || self.card.meta.shuffle != meta.shuffle
            || self.card.meta.shuffle_enabled != meta.shuffle_enabled
            || self.card.meta.repeat != meta.repeat
            || self.card.meta.repeat_enabled != meta.repeat_enabled
            || self.card.meta.active_line != meta.active_line
            || self.card.meta.online_enabled != meta.online_enabled
            || self.card.meta.position_ms / 250 != meta.position_ms / 250
            || (self.card.meta.line_elapsed != meta.line_elapsed && self.card.karaoke_animating());
        self.card.meta = meta;
        if changed {
            self.dirty = true;
        }
    }

    pub fn animating(&self) -> bool {
        self.alpha < 255
            || self.last_y != self.anchor_y
            || self.card.scroll_animating()
            || self.card.karaoke_animating()
    }

    pub fn tick(&mut self) -> std::io::Result<()> {
        let t = (self.started.elapsed().as_secs_f32() / 0.15).min(1.);
        let ease = 1. - (1. - t).powi(3);
        let alpha = (255. * ease).round().max(1.) as u8;
        let next_y = (self.slide_from as f32 + (self.anchor_y - self.slide_from) as f32 * ease)
            .round() as i32;
        if next_y != self.last_y {
            self.last_y = next_y;
            unsafe {
                SetWindowPos(
                    self.hwnd(),
                    HWND_TOPMOST,
                    self.anchor_x,
                    next_y,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
                );
            }
        }
        let scrolling = self.card.scroll_animating();
        if self.dirty || scrolling {
            self.canvas.draw(&mut self.card);
        }
        if self.dirty || scrolling || alpha != self.alpha {
            let image = self.canvas.target.snapshot();
            self.layer
                .present_alpha(&image.pixels, image.width as i32, alpha)?;
            self.alpha = alpha;
            self.dirty = false;
        }
        Ok(())
    }

    pub fn event(&mut self, msg: &MSG) -> Option<Action> {
        let x = (msg.lParam as i16) as f32 / self.scale;
        let y = ((msg.lParam >> 16) as i16) as f32 / self.scale;
        match msg.message {
            CANCEL | WM_CLOSE => return Some(Action::Close),
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let key = msg.wParam as u16;
                match key {
                    VK_ESCAPE => return Some(Action::Close),
                    VK_SPACE => return Some(Action::PlayPause),
                    VK_LEFT if self.card.meta.duration_ms > 0 => {
                        return Some(Action::Seek(
                            self.card.meta.position_ms.saturating_sub(5000),
                        ));
                    }
                    VK_RIGHT if self.card.meta.duration_ms > 0 => {
                        return Some(Action::Seek(
                            (self.card.meta.position_ms + 5000).min(self.card.meta.duration_ms),
                        ));
                    }
                    _ => {}
                }
            }
            WM_MOUSEWHEEL => {
                let delta = ((msg.wParam >> 16) & 0xffff) as i16;
                if self.card.wheel(delta) {
                    self.dirty = true;
                }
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
                if self.card.seeking.is_some() {
                    let ratio = self.card.slider_ratio(x);
                    if self.card.seeking != Some(ratio) {
                        self.card.seeking = Some(ratio);
                        self.dirty = true;
                    }
                } else {
                    let hit = self.card.hit(x, y);
                    if hit != self.card.hover {
                        self.card.hover = hit;
                        self.dirty = true;
                    }
                }
            }
            WM_MOUSELEAVE => {
                if self.card.seeking.is_none()
                    && (self.card.hover.is_some() || self.card.pressed.is_some())
                {
                    self.card.hover = None;
                    self.card.pressed = None;
                    self.dirty = true;
                }
            }
            WM_CAPTURECHANGED => {
                if self.card.seeking.take().is_some() || self.card.pressed.take().is_some() {
                    self.dirty = true;
                }
            }
            WM_LBUTTONDOWN => {
                let hit = self.card.hit(x, y);
                self.card.hover = hit;
                if hit == Some(Target::Slider) && self.card.meta.duration_ms > 0 {
                    self.card.seeking = Some(self.card.slider_ratio(x));
                    self.card.pressed = Some(Target::Slider);
                    unsafe {
                        SetCapture(self.hwnd());
                    }
                    self.dirty = true;
                } else if hit.is_some() {
                    self.card.pressed = hit;
                    self.dirty = true;
                } else if !card_rect().contains(x, y) {
                    return Some(Action::Close);
                }
            }
            WM_LBUTTONUP => {
                if let Some(ratio) = self.card.seeking.take() {
                    self.card.pressed = None;
                    unsafe {
                        ReleaseCapture();
                    }
                    self.dirty = true;
                    if self.card.meta.duration_ms > 0 {
                        let target =
                            (ratio as f64 * self.card.meta.duration_ms as f64).round() as u64;
                        return Some(Action::Seek(target));
                    }
                } else {
                    let hit = self.card.hit(x, y);
                    self.card.hover = hit;
                    let clicked = self.card.pressed.take().filter(|&p| Some(p) == hit);
                    self.dirty = true;
                    if let Some(target) = clicked {
                        return match target {
                            Target::Settings => Some(Action::OpenSettings),
                            Target::PlayPause => Some(Action::PlayPause),
                            Target::Prev => Some(Action::Prev),
                            Target::Next => Some(Action::Next),
                            Target::Shuffle => Some(Action::ToggleShuffle),
                            Target::Repeat => Some(Action::CycleRepeat),
                            Target::Favorite => Some(Action::ToggleFavorite),
                            Target::LyricLine(idx) => {
                                self.card.manual_scroll_until = None;
                                self.card.lyrics.get(idx).map(|line| Action::Seek(line.ms))
                            }
                            Target::Slider => None,
                        };
                    }
                }
            }
            WM_RBUTTONUP => {
                if !card_rect().contains(x, y) {
                    return Some(Action::Close);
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

fn fixture_cover() -> (u32, Vec<u8>) {
    let side = 128u32;
    let mut data = Vec::with_capacity((side * side * 4) as usize);
    for y in 0..side {
        for x in 0..side {
            let fx = x as f32 / side as f32;
            let fy = y as f32 / side as f32;
            let r = (244. - fy * 28. + (fx - 0.5).abs() * 14.).clamp(0., 255.) as u8;
            let g = (240. - fy * 16. - fx * 12.).clamp(0., 255.) as u8;
            let b = (242. - fy * 12. + fx * 12.).clamp(0., 255.) as u8;
            let stripe = fy > 0.72 && fy < 0.88;
            let dot = ((fx - 0.5).powi(2) + (fy - 0.36).powi(2)).sqrt() < 0.14;
            let (r, g, b) = if dot {
                (214, 72, 68)
            } else if stripe {
                (76, 134, 158)
            } else {
                (r, g, b)
            };
            data.extend_from_slice(&[r, g, b, 255]);
        }
    }
    (side, data)
}

fn fixture_lyrics(with_sub: bool) -> Vec<FlyoutLine> {
    let sub = |s: &str| if with_sub { s.into() } else { String::new() };
    vec![
        FlyoutLine {
            ms: 68_000,
            text: "走过的路 啊 追过的梦".into(),
            sub: sub("The roads we walked and dreams we chased"),
            words: vec![],
        },
        FlyoutLine {
            ms: 78_000,
            text: "仿佛还是昨天 可是时光已走远".into(),
            sub: sub("It feels like yesterday, yet time has drifted far"),
            words: vec![],
        },
        FlyoutLine {
            ms: 86_000,
            text: "抓紧我 往前去张望".into(),
            sub: sub("Hold onto me and look ahead"),
            words: vec![
                (0, 500, 3),
                (500, 1000, 6),
                (1000, 1500, 9),
                (1500, 1800, 10),
                (1800, 2300, 13),
                (2300, 2800, 16),
                (2800, 3300, 19),
                (3300, 3900, 22),
                (3900, 4500, 25),
            ],
        },
        FlyoutLine {
            ms: 95_000,
            text: "你被写在我的歌里".into(),
            sub: sub("You are written into my song"),
            words: vec![],
        },
        FlyoutLine {
            ms: 106_000,
            text: "快乐的 忧伤的 都成了回忆".into(),
            sub: sub("Both joy and sorrow became our memories"),
            words: vec![],
        },
    ]
}

pub fn check() {
    assert_eq!(format_time(0), "0:00");
    assert_eq!(format_time(77_000), "1:17");
    assert_eq!(format_time(275_000), "4:35");
    assert_eq!(format_time(3_665_000), "1:01:05");

    let meta = FlyoutMeta {
        has_session: true,
        source: "QQ 音乐".into(),
        playing: false,
        title: "你被写在我的歌里".into(),
        artist: "苏打绿/Ella陈嘉桦".into(),
        album: "你在烦恼什么".into(),
        position_ms: 86_000,
        duration_ms: 275_000,
        shuffle: false,
        shuffle_enabled: true,
        repeat: RepeatMode::List,
        repeat_enabled: true,
        favorite_enabled: true,
        favorite: Some(true),
        active_line: Some(2),
        line_elapsed: 2200,
        lyrics_rev: 1,
        cover_rev: 1,
        online_enabled: true,
    };
    let mut card = Card::new(meta, fixture_lyrics(true), Some(fixture_cover()), false);
    let mut canvas = Canvas::new(false, 1.).unwrap();
    canvas.draw(&mut card);

    let st = settings_rect();
    assert_eq!(
        card.hit(st.x + st.w * 0.5, st.y + st.h * 0.5),
        Some(Target::Settings)
    );
    let play = control_rect(Target::PlayPause).unwrap();
    assert_eq!(
        card.hit(play.x + play.w * 0.5, play.y + play.h * 0.5),
        Some(Target::PlayPause)
    );
    let fav = control_rect(Target::Favorite).unwrap();
    assert_eq!(
        card.hit(fav.x + fav.w * 0.5, fav.y + fav.h * 0.5),
        Some(Target::Favorite)
    );
    let rail = slider_rail(275_000);
    assert_eq!(
        card.hit(rail.x + rail.w * 0.5, rail.y + 2.),
        Some(Target::Slider)
    );
    assert!((card.slider_ratio(rail.x + rail.w * 0.5) - 0.5).abs() < 0.01);

    // 验证上一句 / 当前句 / 下一句均处于视口内且可点击跳转
    assert!(card.row_boxes.len() >= 3);
    assert!(card.row_boxes.iter().any(|(i, _)| *i == 1));
    assert!(card.row_boxes.iter().any(|(i, _)| *i == 2));
    assert!(card.row_boxes.iter().any(|(i, _)| *i == 3));
    let (idx, row_r) = card.row_boxes[1];
    assert_eq!(
        card.hit(row_r.x + row_r.w * 0.5, row_r.y + row_r.h * 0.5),
        Some(Target::LyricLine(idx))
    );
    if card.max_scroll > 1. {
        assert!(card.wheel(-120));
    }
    let p = Popup::build(
        card,
        RECT {
            left: 1500,
            top: 1032,
            right: 1780,
            bottom: 1080,
        },
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1032,
        },
        1.25,
    )
    .unwrap();
    assert!(p.anchor_x >= 0 && p.anchor_y >= 0);
}

pub fn samples(dir: &std::path::Path) {
    use std::fs;
    fs::create_dir_all(dir).unwrap();
    check();
    let cover = Some(fixture_cover());
    let cases = [
        ("light-paused", false, false, false, true, 1.5),
        ("light-playing", false, true, false, true, 1.5),
        ("light-playing-sub", false, true, true, true, 1.5),
        ("dark-playing-sub", true, true, true, true, 1.5),
        ("empty-light", false, false, false, false, 1.5),
    ];
    for (name, dark, playing, with_sub, has_session, scale) in cases {
        let meta = if has_session {
            FlyoutMeta {
                has_session: true,
                source: "QQ 音乐".into(),
                playing,
                title: "你被写在我的歌里".into(),
                artist: "苏打绿/Ella陈嘉桦".into(),
                album: "你在烦恼什么".into(),
                position_ms: 86_000,
                duration_ms: 275_000,
                shuffle: playing,
                shuffle_enabled: true,
                repeat: if playing {
                    RepeatMode::Track
                } else {
                    RepeatMode::None
                },
                repeat_enabled: true,
                favorite_enabled: true,
                favorite: Some(playing),
                active_line: Some(2),
                line_elapsed: 2400,
                lyrics_rev: 1,
                cover_rev: 1,
                online_enabled: true,
            }
        } else {
            FlyoutMeta::default()
        };
        let mut card = Card::new(
            meta,
            if has_session {
                fixture_lyrics(with_sub)
            } else {
                vec![]
            },
            if has_session { cover.clone() } else { None },
            dark,
        );
        let mut canvas = Canvas::new(dark, scale).unwrap();
        canvas.draw(&mut card);
        let snap = canvas.target.snapshot();
        let mut data = Vec::with_capacity((snap.width * snap.height * 4) as usize);
        let bg = if dark { 24u32 } else { 235u32 };
        for px in &snap.pixels {
            let [b, g, r, a] = px.to_le_bytes();
            let k = ((255 - a) as u32 * bg / 255) as u8;
            data.extend_from_slice(&[
                r.saturating_add(k),
                g.saturating_add(k),
                b.saturating_add(k),
                255,
            ]);
        }
        fs::write(
            dir.join(format!("{name}.png")),
            cpui_render::png::encode(snap.width, snap.height, &data),
        )
        .unwrap();
    }
}
