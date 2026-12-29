use crate::{
    config::{home, now},
    lyrics::{Cache, Key},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    time::{Instant, SystemTime},
};
use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    System::Time::*,
};
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Segment {
    // 仅供统计窗口识别该行来自哪个月文件，不写入记录或备份。
    #[serde(skip)]
    pub(crate) file_id: usize,
    pub t: u64,
    pub o: i32,
    pub s: f64,
    pub ti: String,
    pub ar: String,
    pub src: String,
    pub p: u32,
    pub v: u8,
    pub al: String,
    pub aa: String,
    pub tn: i32,
    pub ge: Vec<String>,
    pub sh: bool,
    pub ty: String,
    pub dl: bool,
    pub rp: String,
    pub d: u64,
    pub ps: f64,
    pub pe: f64,
    pub e: String,
    pub lid: Option<String>,
    pub lal: Option<String>,
}
// 和 WPF 的 StatsReport.IsSong 共用同一口径。网页视频也常被 SMTC 标为 music。
const PLAYERS: &[(&str, &str)] = &[
    ("cloudmusic", "网易云音乐"),
    ("qqmusic", "QQ 音乐"),
    ("kugou", "酷狗音乐"),
    ("kwmusic", "酷我音乐"),
    ("kuwo", "酷我音乐"),
    ("lx-music", "洛雪音乐"),
    ("spotify", "Spotify"),
    ("applemusic", "Apple Music"),
    ("zunemusic", "媒体播放器"),
    ("foobar2000", "foobar2000"),
    ("musicbee", "MusicBee"),
    ("aimp", "AIMP"),
];
pub fn music_player(src: &str) -> Option<&'static str> {
    let id = src.to_ascii_lowercase();
    PLAYERS
        .iter()
        .find_map(|(k, name)| id.contains(k).then_some(*name))
}
// 启动器的内嵌网页也可能上报 Music，甚至把页面路径和参数放进标题。
fn page_title(title: &str) -> bool {
    let title = title.trim().to_ascii_lowercase();
    let path = title.split(['#', '?']).next().unwrap_or_default();
    title.starts_with("https://")
        || title.starts_with("http://")
        || title.starts_with("file://")
        || path == "about:blank"
        || path.ends_with(".html")
        || path.ends_with(".htm")
}
pub fn song(src: &str, title: &str, artist: &str, meta: &Segment) -> bool {
    let spoken = |s: &str| {
        matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "video"
                | "image"
                | "podcast"
                | "podcasts"
                | "audiobook"
                | "audiobooks"
                | "播客"
                | "有声书"
                | "有声小说"
        )
    };
    !title.trim().is_empty()
        && !page_title(title)
        && !spoken(&meta.ty)
        && !meta.ge.iter().any(|g| spoken(g))
        && (!artist.trim().is_empty() || music_player(src).is_some())
}
pub fn offset() -> i32 {
    let mut tz = TIME_ZONE_INFORMATION::default();
    let mode = unsafe { GetTimeZoneInformation(&mut tz) };
    -tz.Bias
        - match mode {
            1 => tz.StandardBias,
            2 => tz.DaylightBias,
            _ => 0,
        }
}
pub fn day(t: u64, o: i32) -> u64 {
    t.saturating_add_signed(o as i64 * 60) / 86400
}
pub fn date(day: u64) -> SYSTEMTIME {
    let ft = day.min(1000000) * 864000000000 + 116444736000000000;
    let mut time = SYSTEMTIME::default();
    unsafe {
        FileTimeToSystemTime(
            &FILETIME {
                dwLowDateTime: ft as u32,
                dwHighDateTime: (ft >> 32) as u32,
            },
            &mut time,
        );
    }
    time
}
pub fn today() -> u64 {
    day(now(), offset())
}
pub fn dir() -> std::path::PathBuf {
    home().join("stats")
}
fn append(s: &Segment) -> std::io::Result<()> {
    let date = date(day(s.t, s.o));
    fs::create_dir_all(dir())?;
    let path = dir().join(format!("{:04}-{:02}.jsonl", date.wYear, date.wMonth));
    let mut line = serde_json::to_vec(s)?;
    line.push(b'\n');
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(&line)
}
pub fn plays(secs: f64, duration: u64) -> u32 {
    let d = if duration >= 10 { duration as f64 } else { 0. };
    let threshold = if d > 0. { 30f64.min(d / 2.) } else { 30. };
    if secs < threshold {
        0
    } else if d == 0. {
        1
    } else {
        1 + ((secs - threshold) / d) as u32
    }
}
pub struct Recorder {
    progress: BTreeMap<String, ((String, String), f64, u32)>,
    active: Option<(Instant, Segment)>,
    last: Instant,
    enabled: bool,
    queue: Vec<Segment>,
    pub segments: usize,
}
impl Recorder {
    pub fn new(enabled: bool) -> Self {
        Self {
            active: None,
            progress: BTreeMap::new(),
            last: Instant::now(),
            enabled,
            queue: vec![],
            segments: 0,
        }
    }
    pub fn tick(&mut self, key: &Key, meta: &Segment, pos: u64, playing: bool, cache: &Cache) {
        let at = Instant::now();
        let dt = at.saturating_duration_since(self.last).as_secs_f64();
        self.last = at;
        if !song(&key.0, &key.1, &key.2, meta) {
            self.finish("non_song");
            self.progress.remove(&key.0);
            return;
        }
        let mut reason = "";
        if let Some((_, s)) = &mut self.active {
            if dt > 4. {
                reason = "jump"
            } else if key.0 != s.src {
                reason = "src"
            } else if key.1 != s.ti || key.2 != s.ar {
                reason = "song"
            } else if !playing {
                reason = "pause"
            } else if pos as f64 / 1000. + 2. < s.pe {
                reason = "repeat"
            } else if day(now(), s.o) != day(s.t, s.o) {
                reason = "day"
            } else if s.s >= 300. {
                reason = "cap"
            } else {
                s.s += dt;
                if let Some((_, secs, count)) = self.progress.get_mut(&s.src) {
                    *secs += dt;
                    let total = plays(*secs, s.d);
                    s.p += total.saturating_sub(*count);
                    *count = (*count).max(total);
                }
                s.pe = pos as f64 / 1000.;
                s.lid = cache.id.clone();
                s.lal = cache.album.clone();
            }
        }
        if !reason.is_empty() {
            self.finish(reason)
        }
        if self.active.is_none() && playing && !key.1.is_empty() {
            let mut s = meta.clone();
            s.t = now();
            s.o = offset();
            s.ti = key.1.clone();
            s.ar = key.2.clone();
            s.src = key.0.clone();
            s.d = key.3;
            s.v = 2;
            let state = self.progress.entry(key.0.clone()).or_default();
            if state.0.0 != key.1 || state.0.1 != key.2 {
                *state = ((key.1.clone(), key.2.clone()), 0., 0)
            }
            s.p = 0;
            s.ps = pos as f64 / 1000.;
            s.pe = s.ps;
            self.active = Some((at, s));
        }
    }
    pub fn seconds(&self) -> f64 {
        self.active.as_ref().map_or(0., |(_, s)| s.s)
    }
    pub fn finish(&mut self, reason: &str) {
        if let Some((_, mut s)) = self.active.take()
            && s.s >= 1.
        {
            s.e = reason.to_owned();
            self.segments += 1;
            if self.enabled && self.queue.len() < 200 {
                self.queue.push(s);
            }
        }
        self.queue.retain(|s| append(s).is_err());
    }
}
impl Drop for Recorder {
    fn drop(&mut self) {
        self.finish("exit")
    }
}
// 快速重启时只接续刚刚正常退出、来源和曲目均匹配的片段。播放器自带时间轴优先。
pub fn recent_position(key: &Key) -> Option<u64> {
    use std::io::{Read, Seek, SeekFrom};
    let file = crate::history::files(&dir()).into_iter().last()?;
    let mut f = fs::File::open(file).ok()?;
    let meta = f.metadata().ok()?;
    let age = meta.modified().ok()?.elapsed().ok()?.as_millis() as u64;
    if age > RESUME_MS {
        return None;
    }
    f.seek(SeekFrom::Start(meta.len().saturating_sub(65536)))
        .ok()?;
    let mut tail = vec![];
    f.take(65536).read_to_end(&mut tail).ok()?;
    let last = tail.rsplit(|b| *b == b'\n').find(|l| !l.is_empty())?;
    let s = crate::history::parse(std::str::from_utf8(last).ok()?)?;
    resume_ms(&s, key, age, now())
}
// 覆盖短时验收切换，仍需核实记录时间，避免把旧备份当成当前进度。
const RESUME_MS: u64 = 12000;
fn resume_ms(s: &Segment, key: &Key, age: u64, current: u64) -> Option<u64> {
    if age > RESUME_MS
        || s.e != "exit"
        || s.src != key.0
        || s.ti != key.1
        || s.ar != key.2
        || !(0.0..86400.).contains(&s.pe)
        || current.abs_diff(s.t.saturating_add(s.s.round() as u64)) > RESUME_MS / 1000 + 2
        || !song(&s.src, &s.ti, &s.ar, s)
    {
        return None;
    }
    Some((s.pe * 1000.) as u64 + age)
}
// 窗口内保留一份排好序的记录。刷新时只解析改动过的文件，导入旧月份、
// 截短和删除文件都按原文件整体替换，不依赖文件名和记录日期一致。
#[derive(Default)]
pub struct History {
    files: BTreeMap<PathBuf, (u64, SystemTime, usize)>,
    sequence: usize,
}
impl History {
    pub fn refresh(&mut self, folder: &Path, rows: &mut Vec<Segment>) -> usize {
        let mut current = BTreeMap::new();
        let mut new_rows = vec![];
        let mut loaded = 0;
        for path in crate::history::files(folder) {
            let Some((len, modified)) = path
                .metadata()
                .ok()
                .and_then(|m| Some((m.len(), m.modified().ok()?)))
            else {
                continue;
            };
            if let Some(&stamp) = self.files.get(&path)
                && (stamp.0, stamp.1) == (len, modified)
            {
                current.insert(path, stamp);
                continue;
            }
            let before = new_rows.len();
            self.sequence += 1;
            let read = fs::File::open(&path).and_then(|file| {
                for bytes in BufReader::new(file).split(b'\n') {
                    if let Ok(line) = std::str::from_utf8(&bytes?)
                        && let Some(mut s) = crate::history::parse(line)
                        && song(&s.src, &s.ti, &s.ar, &s)
                    {
                        s.file_id = self.sequence;
                        new_rows.push(s);
                    }
                }
                Ok(())
            });
            if read.is_ok() {
                current.insert(path, (len, modified, self.sequence));
                loaded += 1;
            } else {
                new_rows.truncate(before);
                if let Some(&stamp) = self.files.get(&path) {
                    current.insert(path, stamp);
                }
            }
        }
        if self.files != current {
            let keep = current
                .values()
                .map(|s| s.2)
                .collect::<std::collections::BTreeSet<_>>();
            rows.retain(|s| keep.contains(&s.file_id));
            rows.extend(new_rows);
            rows.sort_by_key(|s| s.t);
            self.files = current;
        }
        loaded
    }
}
pub const PERIODS: [&str; 6] = ["今天", "近 7 天", "近 30 天", "本月", "全部", "今年"];
pub const RANKS: [&str; 4] = [
    "最常听的歌",
    "最常听的歌手",
    "最常听的专辑",
    "越听越多的歌手",
];
#[derive(Default, Clone)]
pub struct Rank {
    pub legacy: String,
    pub alternate: Vec<String>,
    pub tracks: std::collections::BTreeSet<String>,
    pub subtitle: String,
    pub name: String,
    pub secs: f64,
    pub count: u32,
    pub art: String,
}
pub fn player(s: &str) -> String {
    if let Some(name) = music_player(s) {
        return name.into();
    }
    let id = s.to_lowercase();
    for (k, name) in [("msedge", "Edge"), ("chrome", "Chrome")] {
        if id.contains(k) {
            return name.into();
        }
    }
    s.rsplit(['\\', '/'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("其他播放器")
        .into()
}
#[derive(Default)]
pub struct Report {
    pub secs: f64,
    pub players: Vec<(String, f64)>,
    pub count: u32,
    pub days: usize,
    pub hours: [f64; 24],
    pub weekdays: [f64; 7],
    pub heat: [[f64; 24]; 7],
    pub top: Vec<Rank>,
    pub songs: usize,
    pub streak: u64,
    pub peak: String,
}
pub fn period_bounds(period: usize, year: u16) -> (u64, u64) {
    let end = today();
    let cur = date(end);
    let first = match period {
        0 => end,
        1 => end - 6,
        2 => end - 29,
        3 => end + 1 - cur.wDay as u64,
        5 => {
            let mut d = end;
            while d > 0 && date(d).wYear >= year {
                d -= 1
            }
            d + 1
        }
        _ => 0,
    };
    let last = if period == 5 {
        (first..=first + 365)
            .take_while(|&d| date(d).wYear == year)
            .last()
            .unwrap_or(first)
            .min(end)
    } else {
        end
    };
    (first, last)
}
pub fn report(
    data: &[Segment],
    period: usize,
    year: u16,
    src: &str,
    kind: usize,
    by_count: bool,
) -> Report {
    let (first, last) = period_bounds(period, year);
    let mut rank = BTreeMap::<String, Rank>::new();
    let mut players = BTreeMap::<String, f64>::new();
    let mut previous = BTreeMap::<String, f64>::new();
    let mut days = BTreeMap::<u64, f64>::new();
    let mut songs = std::collections::BTreeSet::new();
    let mut out = Report::default();
    let mut seen_art = std::collections::BTreeSet::new();
    for s in data {
        if !src.is_empty() && src != s.src {
            continue;
        }
        let d = day(s.t, s.o);
        if d > last {
            continue;
        }
        if d < first {
            if kind == 3 && first - d <= last.saturating_sub(first) + 1 {
                for ar in crate::art::artists(&s.ar) {
                    *previous.entry(ar.trim().into()).or_default() +=
                        if by_count { s.p as f64 } else { s.s }
                }
            }
            continue;
        }
        out.secs += s.s;
        if kind == 0 {
            *players.entry(player(&s.src)).or_default() += s.s;
        }
        out.count = out.count.saturating_add(s.p);
        songs.insert((&s.ti, &s.ar));
        *days.entry(d).or_default() += s.s;
        let local = s.t.saturating_add_signed(s.o as i64 * 60);
        let mut rest = s.s;
        let mut time = local;
        while rest > 0. {
            let dt = rest.min((3600 - time % 3600) as f64);
            out.hours[(time / 3600 % 24) as usize] += dt;
            out.heat[((time / 86400 + 3) % 7) as usize][(time / 3600 % 24) as usize] += dt;
            out.weekdays[((time / 86400 + 3) % 7) as usize] += dt;
            rest -= dt;
            time += dt as u64;
        }
        let names = match kind {
            0 => vec![s.ti.clone()],
            2 => crate::art::album(s)
                .map(str::to_owned)
                .into_iter()
                .collect(),
            _ => crate::art::artists(&s.ar),
        };
        for name in names {
            if name.is_empty() {
                continue;
            }
            let id = if kind == 0 {
                format!("{}\0{}", s.ti, s.ar)
            } else if kind == 2 {
                crate::art::legacy_keys(s, 2, &name)
            } else {
                name.clone()
            };
            let r = rank.entry(id).or_insert_with_key(|id| Rank {
                subtitle: if kind == 0 {
                    s.ar.clone()
                } else if kind == 2 {
                    if s.aa.trim().is_empty() {
                        s.ar.clone()
                    } else {
                        s.aa.clone()
                    }
                } else {
                    String::new()
                },
                legacy: if kind == 2 {
                    id.clone()
                } else {
                    crate::art::legacy_keys(s, kind, &name)
                },
                art: if kind == 1 || kind == 3 {
                    crate::art::key("", &name)
                } else {
                    crate::art::track_key(&s.ti, &s.ar, crate::art::album(s))
                },
                name,
                ..Default::default()
            });
            // 同一首歌在不同播放器中可能分别带有专辑名和歌词库专辑名。
            if (kind == 0 || kind == 2) && seen_art.insert((&s.ti, &s.ar, &s.aa, &s.al, &s.lal)) {
                let mut remember = |key: String| {
                    if key != r.legacy && r.alternate.len() < 8 && !r.alternate.contains(&key) {
                        r.alternate.push(key);
                    }
                };
                if kind == 2 {
                    remember(crate::art::legacy_keys(s, 0, &s.ti));
                }
                if let Some(album) = crate::art::album(s) {
                    if kind == 0 {
                        remember(crate::art::legacy_keys(s, 2, album));
                    }
                    if !s.aa.is_empty() && s.aa != s.ar {
                        let fallback = Segment {
                            ar: s.ar.clone(),
                            ..Default::default()
                        };
                        remember(crate::art::legacy_keys(&fallback, 2, album));
                    }
                }
                if let Some(lal) = s
                    .lal
                    .as_deref()
                    .map(str::trim)
                    .filter(|a| !a.is_empty() && *a != s.al.trim())
                {
                    remember(crate::art::legacy_keys(s, 2, lal));
                }
            } else if kind == 1 {
                r.tracks.insert(s.ti.clone());
            }
            r.secs += s.s;
            r.count = r.count.saturating_add(s.p);
        }
    }
    out.players = players.into_iter().collect();
    out.players.sort_by(|a, b| b.1.total_cmp(&a.1));
    if out.players.len() > 4 {
        let rest = out.players.drain(3..).map(|(_, secs)| secs).sum();
        out.players.push(("其余播放器".into(), rest));
    }
    out.days = days.len();
    out.songs = songs.len();
    let mut prev = 0;
    let mut streak = 0;
    for &d in days.keys() {
        streak = if prev + 1 == d { streak + 1 } else { 1 };
        prev = d;
        out.streak = out.streak.max(streak)
    }
    if let Some((&d, _)) = days.iter().max_by(|a, b| a.1.total_cmp(b.1)) {
        let dt = date(d);
        out.peak = format!("{} 月 {} 日", dt.wMonth, dt.wDay)
    }
    for mut r in rank.into_values() {
        if kind == 3 {
            let was = previous.get(&r.name).copied().unwrap_or_default();
            if by_count {
                r.count = r.count.saturating_sub(was as u32);
                if r.count == 0 {
                    continue;
                }
            } else {
                r.secs -= was;
            }
            if r.secs <= 0. {
                continue;
            }
        }
        out.top.push(r)
    }
    out.top.sort_by(|a, b| {
        if by_count {
            b.count.cmp(&a.count).then(b.secs.total_cmp(&a.secs))
        } else {
            b.secs.total_cmp(&a.secs)
        }
    });
    out
}
pub fn fixture() -> Vec<Segment> {
    (0..24)
        .map(|i| Segment {
            t: (today() - i / 3) * 86400 + (i * 3600),
            s: (130 + i * 17) as f64,
            ti: ["海边来信", "停靠", "蓝色时刻", "回声", "雪线", "暮色"][i as usize % 6].into(),
            ar: ["北方", "四月", "云端"][i as usize % 3].into(),
            al: "散步日记".into(),
            src: "Player".into(),
            p: 1,
            ..Default::default()
        })
        .collect()
}
pub fn check() {
    let key = (
        "cloudmusic.exe".to_string(),
        "track".to_string(),
        "artist".to_string(),
        0,
    );
    let last = Segment {
        t: 1000,
        s: 187.5,
        pe: 187.5,
        src: key.0.clone(),
        ti: key.1.clone(),
        ar: key.2.clone(),
        e: "exit".into(),
        ..Default::default()
    };
    assert_eq!(resume_ms(&last, &key, 6500, 1194), Some(194000));
    assert_eq!(resume_ms(&last, &key, 15000, 1203), None);
    assert_eq!(resume_ms(&last, &key, 500, 1300), None);
    assert_eq!(
        resume_ms(
            &Segment {
                e: "pause".into(),
                ..last
            },
            &key,
            500,
            1188
        ),
        None
    );
    for (src, ar, ty, expected) in [
        ("app.minipane.desktop", "", "music", false),
        ("WeChatAppEx.exe", " ", "music", false),
        ("308046B0AF4A39CB", "", "", false),
        ("com.electron.Feishu", "", "music", false),
        ("cloudmusic.exe", "歌手", "Video", false),
        ("Spotify", "artist", "image", false),
        ("Chrome", "歌手", "music", true),
        ("Foobar2000.exe", "", "", true),
        ("QQMusic", "", "music", true),
    ] {
        assert_eq!(
            song(
                src,
                "歌曲",
                ar,
                &Segment {
                    ty: ty.into(),
                    ..Default::default()
                }
            ),
            expected
        );
    }
    let mut rec = Recorder::new(false);
    let key = ("cloudmusic.exe".into(), "歌曲".into(), "".into(), 240);
    let mut meta = Segment::default();
    rec.tick(&key, &meta, 0, true, &Cache::default());
    assert!(rec.active.is_some());
    meta.ty = "video".into();
    rec.tick(&key, &meta, 0, true, &Cache::default());
    assert!(rec.active.is_none());
    meta.ty = "music".into();
    meta.ge.push("Podcast".into());
    assert!(!song(&key.0, &key.1, "作者", &meta));
    assert_eq!(
        [
            plays(29., 0),
            plays(30., 0),
            plays(12., 24),
            plays(230., 200)
        ],
        [0, 1, 1, 2]
    );
    let mut data = fixture();
    assert_eq!(
        crate::art::artists("A & B feat. C／D；D"),
        ["A & B", "C", "D"]
    );
    let song = &mut data[0];
    song.al = "未知专辑".into();
    song.lal = Some("唱片".into());
    let track = report(std::slice::from_ref(song), 4, 0, "", 0, false);
    assert_eq!(
        track.top[0].alternate.first().map(String::as_str),
        Some(crate::art::legacy_keys(song, 2, "唱片").as_str())
    );
    let data = fixture();
    let r = report(&data, 4, 0, "", 0, false);
    assert_eq!((r.days, r.count, r.streak, r.top.len()), (8, 24, 8, 6));
    assert_eq!(r.hours.iter().sum::<f64>(), r.secs);
    let week = report(&data, 1, 0, "", 0, false);
    assert!(week.secs < r.secs);
    assert_eq!(week.players, [("Player".into(), week.secs)]);
    let mut multiple = data.clone();
    for (i, row) in multiple.iter_mut().enumerate() {
        row.src = format!("Player{}", i % 5);
    }
    let mix = report(&multiple, 1, 0, "", 0, false);
    assert_eq!(mix.players.len(), 4);
    assert_eq!(mix.players.iter().map(|(_, s)| *s).sum::<f64>(), week.secs);
    assert_eq!(report(&data, 1, 0, "", 1, true).count, 21);
    assert_eq!(report(&data, 4, 0, "missing", 1, true).count, 0);
}
