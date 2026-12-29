use crate::{art, panel, stats::*};
use cpui::{App, Color, Font, Frame, Rect, Sizing, Ui};
use std::collections::{BTreeMap, BTreeSet};
fn duration(s: f64) -> String {
    let m = (s / 60.).round() as u64;
    match m {
        0 if s > 0. => format!("{} 秒", s as u64),
        0..60 => format!("{m} 分"),
        _ if m % 60 == 0 => format!("{} 小时", m / 60),
        _ => format!("{} 小时 {} 分", m / 60, m % 60),
    }
}
fn date_text(d: u64) -> String {
    let t = date(d);
    format!("{} 月 {} 日", t.wMonth, t.wDay)
}
fn fixture_rows() -> Vec<Segment> {
    let titles = [
        "海边来信",
        "蓝色时刻",
        "返航",
        "旧唱片",
        "四月的风",
        "在城市醒来前",
        "停靠",
        "在路上",
        "雪线",
        "落日航班",
    ];
    let artists = [
        "云端",
        "四月",
        "北方",
        "星野",
        "岛屿",
        "林间",
        "深蓝乐队",
        "候鸟",
        "山南",
        "小满",
    ];
    let mut rows = vec![];
    for i in 0..400u64 {
        for j in 0..(i * 7 % 19 + 4) {
            let n = ((i + j * 5 + j * j) % 10) as usize;
            rows.push(Segment {
                t: (today() - i) * 86400 + ((i * 11 + j * 31) % 17 + 6) * 3600 + j * 103,
                s: (120 + (i + j * 3) % 124) as f64,
                ti: titles[n].into(),
                ar: artists[n].into(),
                al: format!("{}唱片", artists[n]),
                src: ["cloudmusic", "qqmusic", "spotify"][(i % 3) as usize].into(),
                p: 1,
                ..Default::default()
            });
        }
    }
    rows
}
#[derive(Default)]
struct Overview {
    totals: [(f64, u32); 5],
    days: Vec<f64>,
    weeks: Vec<f64>,
    months: Vec<f64>,
    annual: [f64; 12],
    facts: Vec<(String, String, String)>,
    artists: usize,
    albums: usize,
}
impl Overview {
    fn build(rows: &[Segment], source: &str, year: u16, annual: bool) -> Self {
        let mut out = Self {
            days: vec![0.; 30],
            weeks: vec![0.; 12],
            months: vec![0.; 12],
            ..Default::default()
        };
        let end = today();
        let cur = date(end);
        let mut days = BTreeMap::<u64, f64>::new();
        let mut runs = BTreeMap::<(u64, &str), u32>::new();
        let mut artists = BTreeSet::new();
        let mut albums = BTreeSet::new();
        let mut earliest = 86400;
        let mut latest = 0;
        let mut last = 0;
        let mut longest = 0;
        let mut now_run = 0;
        let mut past = BTreeMap::new();
        let mut return_gap = (0, "");
        let mut prev_artist = "";
        let mut same = 0;
        let mut repeat = (0, "");
        for s in rows {
            let d = day(s.t, s.o);
            let dt = date(d);
            if d > end || annual && dt.wYear != year || !source.is_empty() && source != s.src {
                continue;
            }
            let month =
                (cur.wYear as i32 - dt.wYear as i32) * 12 + cur.wMonth as i32 - dt.wMonth as i32;
            let week = (end + 3) / 7 - (d + 3) / 7;
            for (i, yes) in [true, d == end, week == 0, month == 0, end - d < 30]
                .into_iter()
                .enumerate()
            {
                if yes {
                    out.totals[i].0 += s.s;
                    out.totals[i].1 = out.totals[i].1.saturating_add(s.p)
                }
            }
            if end - d < 30 {
                out.days[(29 - (end - d)) as usize] += s.s
            }
            if week < 12 {
                out.weeks[11 - week as usize] += s.s
            }
            if (0..12).contains(&month) {
                out.months[11 - month as usize] += s.s
            }
            if dt.wYear == year {
                out.annual[dt.wMonth as usize - 1] += s.s
            }
            *days.entry(d).or_default() += s.s;
            *runs.entry((d, &s.ti)).or_default() += s.p;
            let h = s.t.saturating_add_signed(s.o as i64 * 60) % 86400;
            if h >= 4 * 3600 {
                earliest = earliest.min(h)
            }
            latest = latest.max(if h < 14400 { h + 86400 } else { h });
            if s.t > last + 300 {
                now_run = 0
            }
            now_run += s.s.round() as u64;
            longest = longest.max(now_run);
            last = s.t + s.s as u64;
            if !s.ar.is_empty() {
                artists.extend(art::artists(&s.ar));
            }
            if let Some(album) = art::album(s) {
                albums.insert(album);
            }
            if s.p > 0 {
                if s.ar.trim().is_empty() {
                    same = 0;
                } else if s.ar == prev_artist {
                    same += 1
                } else {
                    prev_artist = &s.ar;
                    same = 1
                }
                if same > repeat.0 {
                    repeat = (same, &s.ar)
                }
                if let Some(old) = past.insert((&s.ti, &s.ar), d)
                    && d.saturating_sub(old) > return_gap.0
                {
                    return_gap = (d - old, &s.ti)
                }
            }
        }
        out.artists = artists.len();
        out.albums = albums.len();
        let mut fact = |a: &str, b: String, c: String| out.facts.push((a.into(), b, c));
        if let Some((&d, &s)) = days.iter().max_by(|a, b| a.1.total_cmp(b.1)) {
            fact("听歌最多的一天", duration(s), date_text(d));
        }
        if !days.is_empty() {
            fact(
                "一口气听最久",
                duration(longest as f64),
                "间隔不超过 5 分钟".into(),
            );
            if let Some(((_, song), n)) = runs.iter().max_by_key(|v| v.1)
                && *n > 0
            {
                fact("单日循环纪录", format!("{n} 遍"), song.to_string())
            }
            let hm = |h: u64| format!("{:02}:{:02}", h / 3600 % 24, h / 60 % 60);
            fact("最晚的一次夜猫子", hm(latest), "以凌晨四点为分界".into());
            if earliest < 86400 {
                fact("最早的一次早起", hm(earliest), "第一首歌开始的时刻".into())
            }
            let mut week = [0f64; 7];
            for (d, s) in &days {
                week[((d + 3) % 7) as usize] += s
            }
            let peak = week
                .iter()
                .enumerate()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .unwrap()
                .0;
            fact(
                "最爱星期几",
                ["周一", "周二", "周三", "周四", "周五", "周六", "周日"][peak].into(),
                duration(week[peak]),
            );
            if repeat.0 > 0 {
                fact(
                    "连听同一位歌手",
                    format!("{} 首", repeat.0),
                    repeat.1.into(),
                );
            }
            if return_gap.0 > 0 {
                fact(
                    "久别重逢",
                    format!("隔了 {} 天", return_gap.0),
                    return_gap.1.into(),
                );
            }
            fact(
                "听过的歌手",
                format!("{} 位", artists.len()),
                format!("{} 张专辑", albums.len()),
            );

            let mut prev = 0;
            let mut curr = 0;
            let mut best = 0;
            for &d in days.keys() {
                curr = if d == prev + 1 { curr + 1 } else { 1 };
                best = best.max(curr);
                prev = d
            }
            fact(
                "最长连续听歌",
                format!("{best} 天"),
                format!("有音乐的日子共 {} 天", days.len()),
            );
            fact(
                "当前连续听歌",
                format!("{} 天", if prev + 1 >= end { curr } else { 0 }),
                format!("上次收听在 {}", date_text(prev)),
            );
            let first = date(*days.keys().next().unwrap());
            fact(
                "一起听歌的第一天",
                format!("{}/{}/{}", first.wYear, first.wMonth, first.wDay),
                "从这一天开始记录".into(),
            );
        }
        out
    }
}
struct Recent {
    index: usize,
    seconds: f64,
    track: Rank,
}
// 按本地开始时间倒序，合并连续收听时写出的五分钟切片。循环重播保留独立记录。
fn recent_plays(rows: &[Segment], source: &str, period: usize) -> Vec<Recent> {
    let (first, last) = period_bounds(period, date(today()).wYear);
    let mut recent: Vec<Recent> = Vec::with_capacity(6);
    for (index, s) in rows.iter().enumerate().rev() {
        if (!source.is_empty() && s.src != source) || !(first..=last).contains(&day(s.t, s.o)) {
            continue;
        }
        if let Some(next) = recent.last_mut() {
            let other = &rows[next.index];
            if s.src == other.src
                && s.ti == other.ti
                && s.ar == other.ar
                && matches!(s.e.as_str(), "cap" | "day")
                && (s.t + s.s.round() as u64).abs_diff(other.t) <= 3
            {
                next.index = index;
                next.seconds += s.s;
                continue;
            }
        }
        if recent.len() == 6 {
            break;
        }
        recent.push(Recent {
            index,
            seconds: s.s,
            track: Rank {
                legacy: art::legacy_keys(s, 0, &s.ti),
                art: art::track_key(&s.ti, &s.ar, art::album(s)),
                ..Default::default()
            },
        });
    }
    recent
}
fn stamp(t: u64, o: i32) -> String {
    let d = day(t, o);
    let local = t.saturating_add_signed(o as i64 * 60) % 86400;
    let today = today();
    let dt = date(d);
    let label = match today.checked_sub(d) {
        Some(0) => "今天".into(),
        Some(1) => "昨天".into(),
        _ if dt.wYear == date(today).wYear => format!("{:02}/{:02}", dt.wMonth, dt.wDay),
        _ => format!("{}/{:02}/{:02}", dt.wYear, dt.wMonth, dt.wDay),
    };
    format!("{label}  {:02}:{:02}", local / 3600, local / 60 % 60)
}
fn elapsed(seconds: f64) -> String {
    let n = (seconds.round() as u64).max(1);
    if n >= 3600 {
        format!("{}:{:02}:{:02}", n / 3600, n / 60 % 60, n % 60)
    } else {
        format!("{}:{:02}", n / 60, n % 60)
    }
}
pub struct Board {
    pub annual: bool,
    pub year: u16,
    pub years: Vec<(u16, String)>,
    pub source: String,
    pub sources: Vec<(String, String)>,
    pub since: String,
    pub period: usize,
    pub trend: usize,
    rows: Vec<Segment>,
    history: History,
    recent: Vec<Recent>,
    rank: Vec<Report>,
    summary: Overview,
    sort: usize,
    images: bool,
    dark: bool,
    fixture: bool,
    photos: BTreeMap<String, Vec<u8>>,
    last: Option<(usize, usize, String, u16, bool)>,
    revision: u64,
}
impl Board {
    pub fn new(annual: bool, fixture: bool, images: bool) -> Self {
        let mut b = Self {
            annual,
            year: date(today()).wYear,
            years: vec![],
            source: String::new(),
            sources: vec![],
            since: String::new(),
            period: if annual { 5 } else { 2 },
            trend: 0,
            rows: vec![],
            history: History::default(),
            recent: vec![],
            rank: vec![],
            summary: Overview::default(),
            sort: 0,
            images,
            dark: false,
            fixture,
            photos: BTreeMap::new(),
            last: None,
            revision: 0,
        };
        b.refresh();
        b
    }
    pub fn refresh(&mut self) {
        if self.fixture {
            self.rows = fixture_rows();
            self.rows.sort_by_key(|r| r.t);
        } else {
            self.history.refresh(&dir(), &mut self.rows);
        }
        self.years = self
            .rows
            .iter()
            .map(|s| date(day(s.t, s.o)).wYear)
            .chain([date(today()).wYear])
            .collect::<BTreeSet<_>>()
            .into_iter()
            .rev()
            .map(|v| (v, format!("{v} 年")))
            .collect();
        self.sources = self
            .rows
            .iter()
            .map(|r| r.src.clone())
            .filter(|s| !s.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|s| (s.clone(), player(&s)))
            .collect();
        self.sources.insert(0, (String::new(), "全部播放器".into()));
        if !self.sources.iter().any(|(id, _)| id == &self.source) {
            self.source.clear();
        }
        self.last = None;
    }
    pub fn sort_controls(&mut self, ui: &mut Ui) {
        panel::tabs(ui, &mut self.sort, &["按次数", "按时长"])
    }
    pub fn revision(&self, pointer: Option<(f32, f32)>) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut key = DefaultHasher::new();
        let pos = pointer.map(|(x, y)| (x.to_bits(), y.to_bits()));
        (self.revision, self.dark, self.trend, pos).hash(&mut key);
        key.finish()
    }
    pub fn update(&mut self, dark: bool) {
        self.dark = dark;
        let key = (
            self.period,
            self.sort,
            self.source.clone(),
            self.year,
            self.annual,
        );
        if self.last.as_ref() == Some(&key) {
            return;
        }
        self.last = Some(key);
        self.revision += 1;
        self.since = self
            .rows
            .iter()
            .find(|s| self.source.is_empty() || s.src == self.source)
            .map(|s| {
                let d = date(day(s.t, s.o));
                format!("从 {}-{:02}-{:02} 开始记录", d.wYear, d.wMonth, d.wDay)
            })
            .unwrap_or_else(|| "还没有听歌记录".into());
        self.summary = Overview::build(&self.rows, &self.source, self.year, self.annual);
        self.recent = if self.annual {
            vec![]
        } else {
            recent_plays(&self.rows, &self.source, self.period)
        };
        self.rank = (0..4)
            .map(|kind| {
                report(
                    &self.rows,
                    if self.annual { 5 } else { self.period },
                    if self.annual {
                        self.year
                    } else {
                        date(today()).wYear
                    },
                    &self.source,
                    kind,
                    self.sort == 0,
                )
            })
            .collect();
        self.photos.clear();
        if self.fixture && self.images {
            // 离屏样例使用合成唱片，和真实封面经过相同的缩放、圆角和导出逻辑。
            for (i, row) in self.rank[0].top.iter().take(8).enumerate() {
                let mut data = Vec::new();
                let side = if self.annual && i == 0 {
                    256
                } else {
                    art::SIZE
                };
                for y in 0..side {
                    for x in 0..side {
                        let u = x as f32 / side as f32;
                        let v = y as f32 / side as f32;
                        let t = i as f32;
                        let mut rgb = if i % 2 == 0 {
                            [246., 153., 116.]
                        } else {
                            [81., 160., 212.]
                        };
                        if (u - 0.66).powi(2) + (v - 0.37).powi(2) < 0.021 {
                            rgb = [255., 240., 192.]
                        }
                        for k in 0..3 {
                            let z = k as f32;
                            if v > 0.52 + z * 0.15 + 0.11 * (u * 5. + t + z * 2.).sin() {
                                rgb = [79. - z * 26., 113. - z * 29., 153. - z * 33.]
                            }
                        }
                        data.extend(rgb.map(|c| (c * (0.81 + 0.19 * v)) as u8));
                        data.push(255);
                    }
                }
                self.photos.insert(row.legacy.clone(), data);
            }
        } else if self.images {
            let mut old = vec![];
            let sleeve = self.rank[0]
                .top
                .first()
                .filter(|_| self.annual)
                .map(|r| r.legacy.clone());
            for row in self
                .rank
                .iter()
                .flat_map(|r| r.top.iter().take(10))
                .chain(self.recent.iter().map(|r| &r.track))
            {
                if self.photos.contains_key(&row.legacy) {
                    continue;
                }
                if let Some(rgba) = art::read(&row.art) {
                    self.photos.insert(row.legacy.clone(), rgba);
                    if sleeve.as_ref() != Some(&row.legacy) {
                        continue;
                    }
                }
                {
                    let mut keys = row.alternate.clone();
                    keys.insert(0, row.legacy.clone());
                    old.push((row.legacy.clone(), keys));
                }
            }
            self.photos.extend(art::old_photos(old, sleeve));
        }
    }
    fn rank_rows(&self, k: usize) -> &[Rank] {
        // 全部历史没有可比较的上一周期。
        if k == 3 && self.period == 4 {
            return &[];
        }
        let rows = &self.rank[k].top;
        &rows[..rows.len().min(if self.annual { 8 } else { 10 })]
    }
    fn stacked(&self, k: usize) -> bool {
        // 年报专辑榜与年度记忆并排。其余榜单缺少一侧或行数悬殊时各占整行。
        if self.annual && k == 2 {
            return false;
        }
        let a = self.rank_rows(k).len();
        let b = self.rank_rows(k + 1).len();
        a == 0 || b == 0 || a.abs_diff(b) >= 4
    }
    fn rank_lines(&self, k: usize) -> usize {
        let count = self.rank_rows(k).len();
        if count > 2 && self.stacked(k / 2 * 2) {
            count.div_ceil(2)
        } else {
            count
        }
    }
    fn rank_height(&self, k: usize) -> i32 {
        let count = self.rank_lines(k);
        if count == 0 {
            0
        } else {
            48 + count as i32 * 53
        }
    }
    fn rank_span(&self, k: usize) -> i32 {
        let h = self.rank_height(k);
        if h == 0 { 0 } else { h + 14 }
    }
    fn pair_height(&self, k: usize) -> i32 {
        let a = self.rank_span(k);
        let b = self.rank_span(k + 1);
        if self.stacked(k) { a + b } else { a.max(b) }
    }
    pub(super) fn list_height(&self) -> i32 {
        self.pair_height(0) + self.pair_height(2)
    }
    fn player_height(&self) -> i32 {
        48 + self.rank[0].players.len() as i32 * 26
    }
    fn recent_height(&self) -> i32 {
        if self.recent.is_empty() {
            0
        } else {
            52 + self.recent.len() as i32 * 50
        }
    }
    fn year_notes_height(&self) -> i32 {
        64 + self.summary.facts.len().min(6) as i32 * 68
    }
    pub fn height(&self) -> i32 {
        self.shared_height()
            + if self.recent.is_empty() {
                0
            } else {
                self.recent_height() + 14
            }
    }
    fn shared_height(&self) -> i32 {
        if self.annual {
            if self.rank[0].songs == 0 {
                230
            } else {
                616 + self.pair_height(0) + self.rank_height(2).max(self.year_notes_height()) + 1
            }
        } else if self.rank[0].songs == 0 {
            36
        } else {
            self.list_height()
                + 490
                + self.player_height()
                + self.summary.facts.len().div_ceil(3) as i32 * 114
        }
    }
    pub fn image(&mut self) -> Option<Vec<u8>> {
        let dark = self.dark;
        // 分享图只包含汇总，避免泄露个人收听时间线。
        let h = self.shared_height() as u32 + if self.annual { 48 } else { 474 };
        let w = 920;
        panel::render(self, w, h, 1.5, dark)
    }
}
impl App for Board {
    fn ui(&mut self, ui: &mut Ui) {
        ui.custom_area(9, Sizing::FILL, Sizing::FILL);
    }
    fn paint(&mut self, _: u32, f: &mut Frame, r: Rect) {
        self.draw(9, f, r, None)
    }
}

struct Paint<'a, 'b> {
    f: &'a mut Frame<'b>,
    r: Rect,
    pointer: Option<(f32, f32)>,
    tip: Option<String>,
    ink: Color,
    dim: Color,
    card: Color,
    edge: Color,
    accent: Color,
    pale: Color,
}
impl Paint<'_, '_> {
    fn label(&mut self, x: f32, y: f32, width: f32, size: f32, s: &str, c: Color, bold: bool) {
        if width <= 0. {
            return;
        }
        let font = if bold {
            Font::ui(size).bold()
        } else {
            Font::ui(size)
        };
        let scale = self.f.scale();
        let x = ((self.r.x + x) * scale).round() / scale;
        let y = ((self.r.y + y) * scale).round() / scale;
        let clip = Rect::new(x, self.r.y, width, self.r.h);
        if self.f.measure(font, s) > width {
            let mut end = s.len();
            let mut text = String::new();
            for (i, ch) in s.char_indices().take(100) {
                if self.f.measure(font, &s[..i + ch.len_utf8()]) + size > width {
                    end = i;
                    break;
                }
            }
            text.push_str(&s[..end.min(s.len())]);
            text.push('…');
            self.f.text(font, (x, y), &text, c, clip);
        } else {
            self.f.text(font, (x, y), s, c, clip);
        }
    }
    fn box_at(&mut self, x: f32, y: f32, w: f32, h: f32, rad: f32, c: Color) {
        self.f.rounded(
            Rect::new(self.r.x + x, self.r.y + y, w.max(0.), h.max(0.)),
            rad,
            c,
        );
    }
    fn wash(&mut self, x: f32, y: f32, w: f32, h: f32, r: f32, colors: &[Color], angle: f32) {
        use cpui_render::{ColorStop, GradientShape};
        let stops = colors
            .iter()
            .enumerate()
            .map(|(i, c)| ColorStop::new(*c, i as f32 / (colors.len() - 1) as f32))
            .collect::<Vec<_>>();
        self.f.fill_gradient(
            Rect::new(self.r.x + x, self.r.y + y, w, h),
            r,
            GradientShape::Linear(angle),
            &stops,
            self.r,
        );
    }
    fn ring(&mut self, x: f32, y: f32, radius: f32, color: Color) {
        let rect = Rect::new(
            self.r.x + x - radius,
            self.r.y + y - radius,
            2. * radius,
            2. * radius,
        );
        self.f.stroke_rounded(
            rect,
            radius,
            cpui_render::StrokeStyle::new(1.),
            color,
            self.r,
        );
    }
    fn fit(&mut self, x: f32, y: f32, w: f32, mut size: f32, s: &str, c: Color) {
        while size > 14. && self.f.measure(Font::ui(size).bold(), s) > w {
            size -= 1.;
        }
        self.label(x, y, w, size, s, c, true)
    }
    fn center(&mut self, x: f32, y: f32, w: f32, size: f32, s: &str, c: Color, bold: bool) {
        let font = if bold {
            Font::ui(size).bold()
        } else {
            Font::ui(size)
        };
        let pad = ((w - self.f.measure(font, s)) * 0.5).max(0.);
        self.label(x + pad, y, w - pad + 1., size, s, c, bold);
    }
    fn tile(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.box_at(x, y, w, h, 12., self.edge);
        self.box_at(x + 1., y + 1., w - 2., h - 2., 11., self.card);
    }
    fn contains_pointer(&self, x: f32, y: f32, w: f32, h: f32) -> bool {
        self.pointer
            .is_some_and(|(a, b)| (x..x + w).contains(&a) && (y..y + h).contains(&b))
    }
    fn hint(&mut self, period: String, seconds: f64) {
        let s = seconds.round() as u64;
        let value = match s {
            0..60 => format!("{s} 秒"),
            60..3600 => format!("{} 分 {} 秒", s / 60, s % 60),
            _ => format!("{} 小时 {} 分 {} 秒", s / 3600, s / 60 % 60, s % 60),
        };
        self.tip = Some(format!("{period}   ·   {value}"));
    }
    // 标题行还有空间时，把提示放在这里，避免遮住相邻柱的数值。
    fn finish(&mut self, header: Option<f32>) {
        let (Some((mx, my)), Some(text)) = (self.pointer, self.tip.take()) else {
            return;
        };
        let w = self.f.measure(Font::ui(13.), &text) + 24.;
        let (x, y) = if let Some(y) = header.filter(|y| self.r.y + y >= 84.) {
            ((self.r.w - w) * 0.5, y)
        } else {
            let x = (mx - w * 0.5).min(self.r.w - w - 6.).max(6.);
            let above = my >= 48. && self.r.y + my >= 130.;
            let y = if above { my - 46. } else { my + 17. }.min(self.r.h - 35.);
            (x, y)
        };
        self.box_at(x, y, w, 32., 8., self.ink);
        self.center(x, y + 21., w, 13., &text, self.card, false);
    }
    fn chart(
        &mut self,
        data: &[f64],
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        labels: &[String],
        period: impl Fn(usize) -> String,
    ) {
        let peak = data.iter().copied().fold(1., f64::max);
        let step = w / data.len() as f32;
        let bw = (step * 0.58).min(32.);
        for line in 0..=2 {
            self.box_at(x, y + h * line as f32 / 2., w, 1., 0., self.edge);
        }
        for (i, v) in data.iter().enumerate() {
            let bh = (*v / peak) as f32 * h;
            let cx = x + (i as f32 + 0.5) * step;
            let hot = self.contains_pointer(x + i as f32 * step, y, step, h + 24.);
            if hot {
                self.box_at(
                    cx - step * 0.5 + 1.,
                    y - 4.,
                    step - 2.,
                    h + 8.,
                    5.,
                    self.accent.alpha(0.12),
                );
                self.hint(period(i), *v);
            }
            if bh > 0. {
                let tone = if hot || *v == peak {
                    self.accent
                } else {
                    self.pale
                };
                self.wash(
                    cx - bw * 0.5,
                    y + h - bh,
                    bw,
                    bh.max(1.),
                    4.,
                    &[tone, tone.mix(self.card, 0.36)],
                    180.,
                );
            }
            if let Some(label) = labels.get(i).filter(|l| !l.is_empty()) {
                let sw = self.f.measure(Font::ui(12.), label);
                self.label(
                    (cx - sw * 0.5).min(x + w - sw + 6.),
                    y + h + 21.,
                    sw + 2.,
                    12.,
                    label,
                    self.dim,
                    false,
                );
            }
        }
    }
}
impl Board {
    fn art(&self, p: &mut Paint, row: &Rank, x: f32, y: f32, sz: f32, round: bool) {
        let radius = if round { sz / 2. } else { sz * 0.16 };
        if let Some(pic) = self.photos.get(&row.legacy) {
            let rect = Rect::new(p.r.x + x, p.r.y + y, sz, sz);
            p.f.within_rounded(rect, radius, (0, 0), (0, 0, i32::MAX, i32::MAX), |f| {
                let side = (pic.len() / 4).isqrt() as u32;
                f.pixels_scaled(rect, side, side, pic, p.r);
            });
        } else {
            let index = row.legacy.bytes().fold(0usize, |n, b| n + b as usize) % 6;
            let base =
                Color::hex([0x4069a4, 0x247975, 0x825b9d, 0xa85e47, 0x56609e, 0x467494][index]);
            p.box_at(x, y, sz, sz, radius, base);
            let mark = if round {
                row.name.chars().next().unwrap_or('♪').to_string()
            } else {
                "♫".into()
            };
            let size = (sz * 0.46).round();
            let sw = p.f.measure(Font::ui(size), &mark);
            p.label(
                x + (sz - sw) * 0.5,
                y + sz * 0.67,
                sz,
                size,
                &mark,
                Color::hex(0xffffff),
                false,
            );
        }
    }
    fn pair(&self, p: &mut Paint, k: usize, y: f32) {
        let w = p.r.w;
        let half = (w - 14.) / 2.;
        if self.stacked(k) {
            self.list(p, k, 0., y, w);
            self.list(p, k + 1, 0., y + self.rank_span(k) as f32, w);
        } else {
            self.list(p, k, 0., y, half);
            self.list(p, k + 1, half + 14., y, half);
        }
    }
    fn list(&self, p: &mut Paint, k: usize, x: f32, y: f32, w: f32) {
        let h = self.rank_height(k);
        if h == 0 {
            return;
        }
        p.tile(x, y, w, h as f32);
        p.label(x + 19., y + 29., w - 42., 16., RANKS[k], p.ink, true);
        let rows = self.rank_rows(k);
        let note = format!("前 {} 名", rows.len());
        p.center(x + w - 76., y + 28., 65., 12., &note, p.dim, false);
        let unit = |r: &Rank| {
            if self.sort == 0 {
                r.count as f64
            } else {
                r.secs
            }
        };
        let max = rows.first().map_or(1., unit).max(1.);
        let lines = self.rank_lines(k);
        let w = if lines < rows.len() { w / 2. } else { w };
        for (i, r) in rows.iter().enumerate() {
            let x = x + (i / lines) as f32 * w;
            let yy = y + 48. + (i % lines) as f32 * 53.;
            let title = &r.name;
            let suffix = if k == 3 {
                if self.sort == 0 {
                    format!("+{} 次", r.count)
                } else {
                    format!("+{}", duration(r.secs))
                }
            } else {
                if self.sort == 0 {
                    format!("{} 次 · {}", r.count, duration(r.secs))
                } else {
                    format!("{} · {} 次", duration(r.secs), r.count)
                }
            };
            let sub = if !r.subtitle.is_empty() {
                r.subtitle.clone()
            } else if k == 3 {
                "较上一周期增加".into()
            } else if k == 1 {
                format!("{} 首歌", r.tracks.len())
            } else if k == 0 {
                "未知歌手".into()
            } else {
                "专辑".into()
            };
            if i == 0 {
                p.box_at(x + 8., yy - 7., w - 16., 50., 8., p.accent.alpha(0.074));
            }
            p.center(
                x + 9.,
                yy + 22.,
                28.,
                13.,
                &format!("{:02}", i + 1),
                if i < 3 { p.accent } else { p.dim },
                true,
            );
            self.art(p, r, x + 42., yy - 1., 38., k == 1 || k == 3);
            let sw = p.f.measure(Font::ui(12.), &suffix).min(w * 0.46);
            p.label(x + 90., yy + 13., w - 108., 14., title, p.ink, true);
            p.label(
                x + w - 16. - sw,
                yy + 32.,
                sw + 2.,
                12.,
                &suffix,
                p.dim,
                false,
            );
            p.label(x + 90., yy + 32., w - 116. - sw, 12., &sub, p.dim, false);
            let bar = (w * 0.25).min(120.);
            p.box_at(x + w - 16. - bar, yy + 38., bar, 2., 1., p.edge);
            p.box_at(
                x + w - 16. - bar,
                yy + 38.,
                bar * (unit(r) / max) as f32,
                2.,
                1.,
                if i == 0 { p.accent } else { p.pale },
            );
        }
    }
    fn top(&self, p: &mut Paint, y: f32) {
        let w = p.r.w;
        let lead = (w * 0.30).max(225.);
        p.tile(0., y, w, 112.);
        p.wash(
            0.,
            y,
            lead,
            112.,
            12.,
            &[0x244698, 0x315ecc, 0x287faf].map(Color::hex),
            118.,
        );
        let white = Color::hex(0xffffff);
        let (secs, count) = self.summary.totals[0];
        p.label(
            19.,
            y + 27.,
            lead - 40.,
            14.,
            "累计听歌",
            white.alpha(0.88),
            false,
        );
        p.fit(18., y + 64., lead - 35., 26., &duration(secs), white);
        p.label(
            19.,
            y + 91.,
            lead - 35.,
            13.,
            &format!("播放 {count} 次"),
            white.alpha(0.9),
            false,
        );
        for (i, h) in [5., 11., 19., 9., 15., 6.].iter().enumerate() {
            p.box_at(
                lead - 54. + i as f32 * 6.,
                y + 22. - h / 2.,
                3.,
                *h,
                1.5,
                white.alpha(0.8),
            );
        }
        let width = (w - lead) / 4.;
        for (i, label) in ["今天", "本周", "本月", "近 30 天日均"].iter().enumerate() {
            let x = lead + i as f32 * width;
            if i != 0 {
                p.box_at(x, y + 25., 1., 62., 0., p.edge)
            }
            let (s, n) = self.summary.totals[i + 1];
            let note = if i == 3 {
                format!("日均 {:.1} 次", n as f64 / 30.)
            } else {
                format!("{n} 次播放")
            };
            let inset = if width < 140. { 12. } else { 18. };
            p.label(x + inset, y + 29., width - inset, 13., label, p.dim, false);
            p.fit(
                x + inset,
                y + 62.,
                width - inset - 7.,
                20.,
                &duration(if i == 3 { s / 30. } else { s }),
                p.ink,
            );
            p.label(x + inset, y + 89., width - inset, 12., &note, p.dim, false);
        }
    }
    fn trend_chart(&self, p: &mut Paint, y: f32) {
        let w = p.r.w;
        p.tile(0., y, w, 169.);
        let end = today();
        let cur = date(end);
        let data = match self.trend {
            0 => &self.summary.days,
            1 => &self.summary.weeks,
            _ => &self.summary.months,
        };
        let labels = (0..data.len())
            .map(|i| {
                if self.trend == 2 {
                    return format!("{}月", (cur.wMonth as usize + i) % 12 + 1);
                }
                if self.trend == 0 && (i + 1) % 5 != 0 {
                    return String::new();
                }
                let dt = if self.trend == 0 {
                    date(end - 29 + i as u64)
                } else {
                    date(end - ((end + 3) % 7) - (11 - i) as u64 * 7)
                };
                format!("{}/{}", dt.wMonth, dt.wDay)
            })
            .collect::<Vec<_>>();
        let peak = data.iter().copied().fold(0., f64::max);
        let ticks = [duration(peak), duration(peak / 2.), "0".to_owned()];
        let gutter = ticks
            .iter()
            .map(|s| p.f.measure(Font::ui(12.), s))
            .fold(38., f32::max)
            + 28.;
        for (i, tick) in ticks.iter().enumerate() {
            if peak > 0. || i == 2 {
                p.label(
                    14.,
                    y + 27. + 54. * i as f32,
                    gutter - 20.,
                    12.,
                    tick,
                    p.dim,
                    false,
                );
            }
        }
        p.chart(
            data,
            gutter,
            y + 22.,
            w - gutter - 20.,
            108.,
            &labels,
            |i| match self.trend {
                0 => date_text(end - 29 + i as u64),
                1 => {
                    let first = end - ((end + 3) % 7) - (11 - i) as u64 * 7;
                    format!("{} – {}", date_text(first), date_text((first + 6).min(end)))
                }
                _ => {
                    let m = cur.wMonth as usize + i;
                    format!("{} 年 {} 月", cur.wYear - u16::from(m < 12), m % 12 + 1)
                }
            },
        );
    }
    fn recent_list(&self, p: &mut Paint, y: f32) {
        let w = p.r.w;
        p.tile(0., y, w, self.recent_height() as f32);
        p.label(17., y + 28., w - 220., 15., "最近播放", p.ink, true);
        p.label(w - 184., y + 27., 110., 12., "播放器", p.dim, false);
        p.center(w - 81., y + 27., 70., 12., "收听时长", p.dim, false);
        let with_year = self.recent.iter().any(|row| {
            let s = &self.rows[row.index];
            date(day(s.t, s.o)).wYear != date(today()).wYear
        });
        let x = if with_year { 155. } else { 113. };
        let name_width = w - x - 250.;
        for (i, row) in self.recent.iter().enumerate() {
            let s = &self.rows[row.index];
            let cy = y + 65. + 50. * i as f32;
            let hot = p.contains_pointer(8., cy - 24., w - 16., 48.);
            if hot {
                p.box_at(8., cy - 24., w - 16., 48., 7., p.accent.alpha(0.08));
            }
            if i + 1 < self.recent.len() {
                p.box_at(x - 0.5, cy + 5., 1., 40., 0., p.edge);
            }
            let selected = hot || i == 0;
            let tint = if selected { p.accent } else { p.pale };
            if selected {
                p.box_at(x - 7., cy - 7., 14., 14., 7., tint.alpha(0.14));
            }
            p.box_at(x - 3.5, cy - 3.5, 7., 7., 3.5, tint);
            p.label(
                18.,
                cy + 5.,
                x - 29.,
                12.,
                &stamp(s.t, s.o),
                if selected { p.accent } else { p.dim },
                false,
            );
            self.art(p, &row.track, x + 18., cy - 18., 36., false);
            let artist = if s.ar.trim().is_empty() {
                "未知歌手"
            } else {
                s.ar.as_str()
            };
            p.label(x + 64., cy - 2., name_width, 14., &s.ti, p.ink, true);
            p.label(x + 64., cy + 15., name_width, 12., artist, p.dim, false);
            p.label(w - 184., cy + 5., 96., 12., &player(&s.src), p.dim, false);
            p.center(
                w - 81.,
                cy + 5.,
                70.,
                13.,
                &elapsed(row.seconds),
                p.ink,
                false,
            );
        }
    }
    fn details(&self, p: &mut Paint, y: f32, local: bool) {
        let a = &self.rank[0];
        let w = p.r.w;

        let intro = if a.songs > 0 {
            format!(
                "{}听了 {}，播放 {} 次，共 {} 首歌、{} 位歌手。",
                PERIODS[self.period],
                duration(a.secs),
                a.count,
                a.songs,
                self.rank[1].top.len()
            )
        } else {
            "这段时间还没有听歌记录。播放后，暂停或切歌即可生成记录。".into()
        };
        p.label(1., y + 17., w - 8., 14., &intro, p.dim, false);
        if a.songs == 0 {
            return;
        }
        self.pair(p, 0, y + 36.);
        self.pair(p, 2, y + 36. + self.pair_height(0) as f32);
        let yy = y + 36. + self.list_height() as f32;
        p.tile(0., yy, w, 178.);
        p.label(17., yy + 27., w - 34., 15., "一天里什么时候听", p.ink, true);
        let labels = (0..24)
            .map(|h| {
                if h % 3 == 0 {
                    format!("{h}")
                } else {
                    String::new()
                }
            })
            .collect::<Vec<_>>();
        let hour = |i: usize| format!("{i:02}:00 – {:02}:00", i + 1);
        p.chart(&a.hours, 20., yy + 48., w - 40., 96., &labels, hour);
        p.finish(Some(yy + 6.));
        let yy = yy + 192.;
        p.tile(0., yy, w, 198.);
        p.label(17., yy + 28., w - 34., 15., "一周里什么时候听", p.ink, true);
        let max = a.heat.iter().flatten().copied().fold(1., f64::max);
        let step = (w - 62.) / 24.;
        for (i, days) in a.heat.iter().enumerate() {
            let y = yy + 44. + i as f32 * 17.;
            let weekday = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"][i];
            p.label(15., y + 12., 33., 11., weekday, p.dim, false);
            for (j, v) in days.iter().enumerate() {
                let x = 46. + step * j as f32;
                if p.contains_pointer(x, y, step - 3., 14.) {
                    p.box_at(x - 1., y - 1., step - 1., 16., 4., p.ink);
                    p.box_at(x, y, step - 3., 14., 3., p.card);
                    p.hint(format!("{weekday}  {}", hour(j)), *v);
                }
                p.box_at(
                    x,
                    y,
                    step - 3.,
                    14.,
                    3.,
                    if *v > 0. {
                        p.accent.alpha(0.16 + 0.84 * (*v / max) as f32)
                    } else {
                        p.edge
                    },
                );
                if i == 6 && !labels[j].is_empty() {
                    p.label(x + 3., y + 33., 25., 11., &labels[j], p.dim, false)
                }
            }
        }
        p.finish(Some(yy + 6.));
        let yy = yy + 212.;
        p.tile(0., yy, w, self.player_height() as f32);
        p.label(17., yy + 27., w - 34., 15., "用什么播放器听", p.ink, true);
        for (i, (name, s)) in a.players.iter().enumerate() {
            let y = yy + 54. + i as f32 * 26.;
            let frac = (*s / a.secs.max(f64::EPSILON)).clamp(0., 1.) as f32;
            let left = (w * 0.19).min(168.);
            let bar = (w - left - 192.).max(0.);
            p.label(17., y, left - 26., 13., name, p.ink, false);
            p.box_at(left, y - 8., bar, 6., 3., p.edge);
            p.box_at(left, y - 8., bar * frac, 6., 3., p.accent);
            p.label(
                w - 174.,
                y,
                164.,
                12.,
                &format!("{:.1}%   ·   {}", 100. * frac, duration(*s)),
                p.dim,
                false,
            );
        }
        let mut yy = yy + self.player_height() as f32;
        if local && !self.recent.is_empty() {
            self.recent_list(p, yy + 14.);
            yy += self.recent_height() as f32 + 14.;
        }
        let yy = yy + 38.;
        p.label(0., yy, w, 17., "趣味发现 · 全部记录", p.ink, true);
        let tw = (w - 24.) / 3.;
        for (i, (label, value, sub)) in self.summary.facts.iter().enumerate() {
            let x = (i % 3) as f32 * (tw + 12.);
            let y = yy + 14. + (i / 3) as f32 * 114.;
            p.tile(x, y, tw, 102.);
            p.label(x + 15., y + 26., tw - 30., 13., label, p.dim, false);
            p.label(x + 15., y + 57., tw - 30., 21., value, p.ink, true);
            p.label(x + 15., y + 81., tw - 30., 12., sub, p.dim, false);
        }
    }
    fn year_card(&self, p: &mut Paint) {
        let w = p.r.w;
        let r = &self.rank[0];
        let white = Color::hex(0xffffff);
        let sky = Color::hex(0xb3ebff);
        let until = if self.year == date(today()).wYear {
            date_text(today())
        } else {
            "12 月 31 日".into()
        };
        p.wash(
            0.,
            0.,
            w,
            230.,
            16.,
            &[0x141e46, 0x273f88, 0x3458a3, 0x307f99].map(Color::hex),
            109.,
        );
        let top = r.top.first();
        let left = w - 310.;
        p.label(
            28.,
            43.,
            left,
            18.,
            &format!("{}   年度听歌报告", self.year),
            white,
            true,
        );
        p.label(
            28.,
            70.,
            left,
            13.,
            &format!("1 月 1 日 — {until}"),
            sky,
            false,
        );
        if top.is_some() {
            p.label(
                28.,
                113.,
                left,
                14.,
                &format!("这一年，有 {} 天在听歌", r.days),
                white.alpha(0.9),
                false,
            );
            p.fit(26., 163., left - 14., 38., &duration(r.secs), white);
            p.label(
                28.,
                201.,
                left,
                14.,
                &format!("共播放 {} 次    ·    最长连续听歌 {} 天", r.count, r.streak),
                sky,
                false,
            );
        } else {
            p.label(28., 153., left, 23., "这一年还没有歌曲记录", white, true);
        }
        // 唱片的高光与沟槽用矢量绘制，封套取自当年的第一名。
        let cx = w - 133.;
        let cy = 115.;
        p.ring(cx, cy, 108., sky.alpha(0.25));
        p.wash(
            cx - 97.,
            cy - 97.,
            194.,
            194.,
            97.,
            &[0x0d142f, 0x303654, 0x080e24, 0x323e60, 0x0b1026].map(Color::hex),
            132.,
        );
        for i in 0..13 {
            p.ring(
                cx,
                cy,
                44. + 4. * i as f32,
                white.alpha(if i % 4 == 0 { 0.16 } else { 0.06 }),
            );
        }
        p.wash(
            cx - 37.,
            cy - 37.,
            74.,
            74.,
            37.,
            &[0xf9d095, 0xeb795f].map(Color::hex),
            155.,
        );
        p.ring(cx, cy, 30., white.alpha(0.62));
        p.box_at(cx - 5., cy - 5., 10., 10., 5., Color::hex(0x1c2853));
        let Some(top) = top else { return };
        p.box_at(
            w - 276.,
            46.,
            154.,
            154.,
            12.,
            Color::hex(0x070f30).alpha(0.25),
        );
        self.art(p, top, w - 280., 39., 151., false);
        let cw = (w - 24.) / 3.;
        for (i, (kind, name, amount)) in [
            (0, "年度歌曲", r.songs),
            (1, "年度歌手", self.rank[1].top.len()),
            (2, "年度专辑", self.rank[2].top.len()),
        ]
        .into_iter()
        .enumerate()
        {
            let x = i as f32 * (cw + 12.);
            p.tile(x, 244., cw, 133.);
            p.label(x + 16., 272., cw - 30., 14., name, p.ink, true);
            let unit = ["首", "位", "张"][i];
            let count = format!("共 {amount} {unit}");
            let sw = p.f.measure(Font::ui(12.), &count);
            p.label(x + cw - sw - 15., 271., sw + 2., 12., &count, p.dim, false);
            if let Some(row) = self.rank[kind].top.first() {
                self.art(p, row, x + 16., 295., 58., i == 1);
                let label = &row.name;
                p.label(x + 86., 312., cw - 100., 16., label, p.ink, true);
                let detail = if self.sort == 0 {
                    format!("播放 {} 次", row.count)
                } else {
                    duration(row.secs)
                };
                p.label(x + 86., 339., cw - 99., 13., &detail, p.accent, false);
            } else {
                p.label(x + 16., 326., cw - 32., 14., "暂无记录", p.dim, false);
            }
        }
        p.tile(0., 391., w, 209.);
        p.label(20., 424., 200., 17., "每月听歌时长", p.ink, true);
        if let Some((i, secs)) = self
            .summary
            .annual
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
        {
            let note = format!("{} 月听得最多    ·    {}", i + 1, duration(*secs));
            let sw = p.f.measure(Font::ui(13.), &note);
            p.label(w - sw - 21., 423., sw + 2., 13., &note, p.accent, false);
        }
        let months = (1..=12).map(|m| format!("{m} 月")).collect::<Vec<_>>();
        let peak = self.summary.annual.iter().copied().fold(1., f64::max);
        p.chart(
            &self.summary.annual,
            19.,
            462.,
            w - 38.,
            99.,
            &months,
            |i| format!("{} 年 {} 月", self.year, i + 1),
        );
        p.finish(Some(401.));
        let step = (w - 38.) / 12.;
        for (idx, secs) in self.summary.annual.iter().enumerate() {
            if *secs > 0. {
                let caption = if *secs >= 3600. {
                    format!("{:.1}h", *secs / 3600.)
                } else {
                    format!("{}分", (*secs / 60.).round() as u32)
                };
                p.center(
                    19. + idx as f32 * step,
                    554. - (*secs / peak) as f32 * 99.,
                    step,
                    12.,
                    &caption,
                    if *secs == peak { p.accent } else { p.dim },
                    false,
                );
            }
        }
        self.pair(p, 0, 616.);
        let y = 616. + self.pair_height(0) as f32;
        let half = (w - 14.) / 2.;
        self.list(p, 2, 0., y, half);
        let x = if self.rank_height(2) > 0 {
            half + 14.
        } else {
            0.
        };
        p.tile(x, y, w - x, self.year_notes_height() as f32);
        p.label(x + 20., y + 30., w - x - 40., 16., "年度记忆", p.ink, true);
        for (i, (label, value, sub)) in self.summary.facts.iter().take(6).enumerate() {
            let yy = y + 52. + i as f32 * 68.;
            if i > 0 {
                p.box_at(x + 20., yy - 7., w - x - 40., 1., 0., p.edge);
            }
            let sw = p.f.measure(Font::ui(15.).bold(), value).min((w - x) * 0.44);
            p.label(x + 20., yy + 15., w - x - 50. - sw, 14., label, p.ink, true);
            p.label(x + 20., yy + 39., w - x - 40., 13., sub, p.dim, false);
            p.label(w - sw - 20., yy + 15., sw + 2., 15., value, p.accent, true);
        }
    }
    pub fn draw(&self, id: u32, f: &mut Frame, r: Rect, pointer: Option<(f32, f32)>) {
        let col = |a, b| Color::hex(if self.dark { b } else { a });
        let r = if id == 9 {
            Rect::new(r.x + 24., r.y + 24., r.w - 48., r.h - 48.)
        } else {
            r
        };
        if id == 9 {
            f.rounded(f.bounds(), 0., col(0xf3f6fb, 0x191f2b));
        }
        let mut p = Paint {
            f,
            r,
            pointer: pointer.map(|(x, y)| (x - r.x, y - r.y)),
            tip: None,
            ink: col(0x192339, 0xf2f6ff),
            dim: col(0x596578, 0xbac8db),
            card: col(0xffffff, 0x242b38),
            edge: col(0xe2e7f0, 0x354054),
            accent: col(0x285ccc, 0x79baff),
            pale: col(0x83afe9, 0x477fb9),
        };
        if self.annual {
            self.year_card(&mut p);
            return;
        }
        match id {
            1 => self.top(&mut p, 0.),
            2 => self.trend_chart(&mut p, 0.),
            3 => self.details(&mut p, 0., true),
            11 => self.recent_list(&mut p, 0.),
            _ => {
                p.label(0., 26., r.w, 23., "听歌统计", p.ink, true);
                p.label(0., 50., r.w, 13., &self.since, p.dim, false);
                self.top(&mut p, 74.);
                p.label(0., 222., r.w, 17., "听歌趋势", p.ink, true);
                self.trend_chart(&mut p, 235.);
                self.details(&mut p, 426., false)
            }
        }
        p.finish(None);
    }
}
pub fn recent_shots(dir: &std::path::Path) {
    struct Preview(Board);
    impl App for Preview {
        fn ui(&mut self, ui: &mut Ui) {
            ui.custom_area(11, Sizing::FILL, Sizing::FILL);
        }
        fn paint(&mut self, id: u32, f: &mut Frame, r: Rect) {
            self.0.draw(id, f, r, Some((r.x + 20., r.y + 115.)));
        }
    }
    let mut view = Preview(Board::new(false, true, true));
    for (dark, width, scale, name) in [(false, 872, 1., "recent"), (true, 712, 1.25, "recent-dark")]
    {
        view.0.update(dark);
        assert_eq!(view.0.recent.len(), 6);
        let height = view.0.recent_height() as u32;
        assert_eq!(view.0.height() - view.0.shared_height(), height as i32 + 14);
        let png = panel::render(&mut view, width, height, scale, dark).unwrap();
        crate::config::write(&dir.join(format!("{name}.png")), &png).unwrap();
    }
    let b = &mut view.0;
    b.source = "spotify".into();
    b.period = 1;
    b.update(false);
    assert!(b.recent.iter().all(|entry| {
        let s = &b.rows[entry.index];
        s.src == "spotify" && day(s.t, s.o) >= today() - 6
    }));
    b.annual = true;
    b.update(false);
    assert!(b.recent.is_empty() && b.height() == b.shared_height());
    let s = Segment {
        t: today() * 86400 + 60,
        s: 300.,
        e: "cap".into(),
        ti: "示例".into(),
        src: "cloudmusic".into(),
        ..Default::default()
    };
    let rows = [
        s.clone(),
        Segment {
            t: s.t + 300,
            s: 9.,
            e: "repeat".into(),
            ..s.clone()
        },
        Segment {
            t: s.t + 309,
            s: 36.,
            e: "pause".into(),
            ..s
        },
    ];
    let plays = recent_plays(&rows, "", 1);
    assert_eq!(plays.len(), 2);
    assert_eq!(
        (plays[1].index, elapsed(plays[1].seconds)),
        (0, "5:09".into())
    );
    assert_eq!(stamp(today() * 86400 - 60, 480), "今天  07:59");
}
// 只输出各榜单命中计数，避免在诊断文件中写入听歌记录。
pub fn photo_counts(path: &std::path::Path) {
    let mut b = Board::new(false, false, true);
    let mut counts = Vec::new();
    for period in [2, 1, 5, 4] {
        b.period = period;
        b.update(false);
        let hits = b
            .rank
            .iter()
            .map(|r| {
                let rows = &r.top[..r.top.len().min(10)];
                [
                    rows.iter()
                        .filter(|r| b.photos.contains_key(&r.legacy))
                        .count(),
                    rows.len(),
                ]
            })
            .collect::<Vec<_>>();
        if period == 2 {
            // 验证真实配图进入导出路径，图像和个人数据不落盘。
            let with = b.image().unwrap();
            if !b.photos.is_empty() {
                b.photos.clear();
                assert!(with != b.image().unwrap());
            }
        }
        if period == 5 {
            let secs = b.rank[0].secs;
            b.annual = true;
            b.update(true);
            assert_eq!(b.rank[0].secs, secs);
            assert!((b.summary.annual.iter().sum::<f64>() - secs).abs() < 0.01);
            assert!(b.rows.iter().all(|s| song(&s.src, &s.ti, &s.ar, s)));
            assert!(b.image().is_some());
            b.annual = false;
        }
        counts.push((period, hits));
    }
    std::fs::write(path, serde_json::to_vec(&counts).unwrap()).unwrap();
}
