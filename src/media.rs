use crate::view::Lyrics;
use crate::{
    art,
    config::Config,
    cover,
    lyrics::{self, Cache, Key, TrackHint},
    qqmusic,
    stats::{Recorder, Segment},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::{
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};
use windows::{
    Media::Control::{
        GlobalSystemMediaTransportControlsSession as Session,
        GlobalSystemMediaTransportControlsSessionManager as Manager,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    },
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum RepeatMode {
    #[default]
    None,
    List,
    Track,
}
impl RepeatMode {
    pub fn from_str(s: &str) -> Self {
        match s {
            "track" => Self::Track,
            "list" => Self::List,
            _ => Self::None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::List => "list",
            Self::Track => "track",
        }
    }
    pub fn next(self) -> Self {
        match self {
            Self::None => Self::List,
            Self::List => Self::Track,
            Self::Track => Self::None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FlyoutLine {
    pub ms: u64,
    pub text: String,
    pub sub: String,
    pub words: Vec<(u64, u64, usize)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FlyoutMeta {
    pub has_session: bool,
    pub source: String,
    pub playing: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub position_ms: u64,
    pub duration_ms: u64,
    pub shuffle: bool,
    pub shuffle_enabled: bool,
    pub repeat: RepeatMode,
    pub repeat_enabled: bool,
    pub favorite_enabled: bool,
    pub favorite: Option<bool>,
    pub active_line: Option<usize>,
    pub line_elapsed: u64,
    pub lyrics_rev: u64,
    pub cover_rev: u64,
    pub online_enabled: bool,
}

// 系统事件只唤醒读取线程。去重后最多积压一次刷新，轮询保留作兜底。
#[derive(Clone, Copy, Debug)]
pub enum Command {
    Refresh,
    Prev,
    PlayPause,
    Next,
    Seek(u64),
    SetShuffle(bool),
    SetRepeat(RepeatMode),
    ToggleFavorite,
    RefreshFavorite,
}
struct Watch(Session, Option<i64>, Option<i64>, Option<i64>);
impl Watch {
    fn new(
        s: &Session,
        wake: &Sender<Command>,
        pending: &Arc<AtomicBool>,
        art_changed: Arc<AtomicBool>,
    ) -> Self {
        use windows::Foundation::TypedEventHandler;
        let notify = || {
            let (tx, flag) = (wake.clone(), pending.clone());
            move || {
                if !flag.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    let _ = tx.send(Command::Refresh);
                }
                Ok(())
            }
        };
        let a = notify();
        let b = notify();
        let c = notify();
        Self(
            s.clone(),
            s.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| a()))
                .ok(),
            s.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                art_changed.store(true, Ordering::Relaxed);
                b()
            }))
            .ok(),
            s.TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| c()))
                .ok(),
        )
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(token) = self.1 {
            let _ = self.0.RemovePlaybackInfoChanged(token);
        }
        if let Some(token) = self.2 {
            let _ = self.0.RemoveMediaPropertiesChanged(token);
        }
        if let Some(token) = self.3 {
            let _ = self.0.RemoveTimelinePropertiesChanged(token);
        }
    }
}
struct Sample {
    meta: Segment,
    cover: Option<Vec<u8>>,
    large_cover: Option<Vec<u8>>,
    key: (String, String, String, u64),
    position: Option<u64>,
    duration_ms: u64,
    timeline: Option<(u64, i64)>,
    raw_reading: Option<qqmusic::Reading>,
    waiting_handover: bool,
    playing: bool,
    shuffle_enabled: bool,
    repeat_enabled: bool,
    favorite_enabled: bool,
    favorite: Option<bool>,
    at: Instant,
}
impl Sample {
    fn album<'a>(&'a self, cache: &'a Cache) -> &'a str {
        art::album(&self.meta)
            .or(cache.album.as_deref())
            .unwrap_or_default()
    }
    fn hint(&self) -> TrackHint {
        TrackHint {
            album: self.meta.al.clone(),
            track_number: self.meta.tn,
        }
    }
}
fn utc_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn playing(s: &Session) -> bool {
    s.GetPlaybackInfo()
        .and_then(|p| p.PlaybackStatus())
        .is_ok_and(|s| s == Status::Playing)
}
fn read(
    m: &Manager,
    cfg: &Config,
    poll: &mut cover::Poll,
    notified: bool,
) -> windows::core::Result<(Sample, Session)> {
    let list = m.GetSessions()?;
    let all: Vec<_> = (0..list.Size()?)
        .filter_map(|i| list.GetAt(i).ok())
        .filter(|s| {
            s.SourceAppUserModelId()
                .is_ok_and(|id| cfg.allows(&id.to_string()))
        })
        .collect();
    let s = all
        .iter()
        .find(|s| playing(s))
        .or_else(|| all.first())
        .cloned()
        .ok_or_else(windows::core::Error::empty)?;
    let p = s.TryGetMediaPropertiesAsync()?.join()?;
    let t = s.GetTimelineProperties()?;
    let start_100ns = t.StartTime().map_or(0, |d| d.Duration).max(0);
    let pos = (t.Position()?.Duration.max(0) - start_100ns).max(0) as u64 / 10000;
    let duration_ms = (t.EndTime()?.Duration.max(0) - start_100ns).max(0) as u64 / 10000;
    let end = duration_ms / 1000;
    let info = s.GetPlaybackInfo()?;
    let active = info.PlaybackStatus()? == Status::Playing;
    let at = Instant::now();
    let updated = t.LastUpdatedTime()?.UniversalTime;
    let (position, raw_reading) = if updated >= 126227808000000000 && (pos > 0 || duration_ms > 0) {
        let updated_utc_ms = (updated as u64 - 116444736000000000) / 10000;
        let utc = utc_now_ms();
        let gap = utc.saturating_sub(updated_utc_ms);
        let cap = if duration_ms > 0 {
            duration_ms
        } else {
            3600000
        };
        let computed = if active {
            pos.saturating_add(gap).min(cap)
        } else {
            pos.min(cap)
        };
        (
            Some(computed),
            Some(qqmusic::Reading {
                pos_ms: pos,
                dur_ms: duration_ms,
                updated_utc_ms,
                updated_raw: updated,
            }),
        )
    } else {
        (None, None)
    };
    let key = (
        s.SourceAppUserModelId()?.to_string(),
        p.Title()?.to_string(),
        p.Artist()?.to_string(),
        end,
    );
    if key.1.trim().is_empty() {
        // 媒体信息短暂为空时不覆盖上一次有效的播放进度。
        return Err(windows::core::Error::empty());
    }
    let mut cover = None;
    let mut large_cover = None;
    if (cfg.show_cover || cfg.stats_enabled && cfg.stats_images)
        && poll.due(&key, at, notified)
        && let Ok((small, large)) = (|| -> windows::core::Result<(Vec<u8>, Option<Vec<u8>>)> {
            use windows::core::Interface;
            let stream = p.Thumbnail()?.OpenReadAsync()?.join()?;
            let stream: windows::Storage::Streams::IRandomAccessStream = stream.cast()?;
            let small = art::decode(&stream)?;
            let large = art::decode_large(&stream)
                .ok()
                .filter(|p| p.len() == (art::LARGE * art::LARGE * 4) as usize);
            Ok((small, large))
        })()
        && small.len() == (art::SIZE * art::SIZE * 4) as usize
    {
        cover = Some(small);
        large_cover = large;
    }
    let controls = info.Controls().ok();
    let shuffle_enabled = controls
        .as_ref()
        .and_then(|c| c.IsShuffleEnabled().ok())
        .unwrap_or(false);
    let repeat_enabled = controls
        .as_ref()
        .and_then(|c| c.IsRepeatEnabled().ok())
        .unwrap_or(false);
    use windows::Media::MediaPlaybackType as Type;
    let ty = info
        .PlaybackType()
        .and_then(|v| v.Value())
        .or_else(|_| p.PlaybackType().and_then(|v| v.Value()));
    let mut meta = Segment {
        ty: match ty {
            Ok(Type::Music) => "music",
            Ok(Type::Video) => "video",
            Ok(Type::Image) => "image",
            _ => "",
        }
        .into(),
        al: p.AlbumTitle().unwrap_or_default().to_string(),
        aa: p.AlbumArtist().unwrap_or_default().to_string(),
        tn: p.TrackNumber().unwrap_or_default(),
        sh: info
            .IsShuffleActive()
            .and_then(|v| v.Value())
            .unwrap_or_default(),
        rp: match info.AutoRepeatMode().and_then(|v| v.Value()).map(|v| v.0) {
            Ok(1) => "track",
            Ok(2) => "list",
            _ => "none",
        }
        .into(),
        ..Default::default()
    };
    if let Ok(g) = p.Genres() {
        meta.ge = (0..g.Size().unwrap_or(0).min(5))
            .filter_map(|i| g.GetAt(i).ok().map(|v| v.to_string()))
            .collect()
    }
    Ok((
        Sample {
            meta,
            cover,
            large_cover,
            key,
            position,
            duration_ms,
            playing: active,
            shuffle_enabled,
            repeat_enabled,
            favorite_enabled: false,
            favorite: None,
            at,
            timeline: position.map(|_| (pos, updated)),
            raw_reading,
            waiting_handover: false,
        },
        s,
    ))
}

// 无时间轴时，短暂断开或重建窗口不能把同一首歌当成从头播放。
#[derive(Default)]
pub struct Resume(std::collections::HashMap<String, Sample>);
impl Resume {
    fn remember(&mut self, mut old: Sample) {
        old.cover = None;
        old.large_cover = None;
        self.0.insert(old.key.0.clone(), old);
    }
    fn restore(&mut self, next: &mut Sample) {
        let Some(old) = self.0.remove(&next.key.0) else {
            return;
        };
        let keep = Duration::from_secs(if old.playing { 30 } else { 600 });
        if same_track(&old.key, &next.key) && next.at.saturating_duration_since(old.at) <= keep {
            next.follow(&old);
        }
    }
}
fn same_track(a: &Key, b: &Key) -> bool {
    a.0 == b.0 && a.1 == b.1 && a.2 == b.2 && (a.3 == b.3 || a.3 == 0 || b.3 == 0)
}
fn same_recording(a: &Sample, b: &Sample) -> bool {
    if !same_track(&a.key, &b.key) {
        return false;
    }
    if qqmusic::is_qqmusic(&a.key.0) {
        let al_a = a.meta.al.trim();
        let al_b = b.meta.al.trim();
        if !al_a.is_empty() && !al_b.is_empty() && !al_a.eq_ignore_ascii_case(al_b) {
            return false;
        }
        if a.meta.tn > 0 && b.meta.tn > 0 && a.meta.tn != b.meta.tn {
            return false;
        }
    }
    true
}
impl Sample {
    fn follow(&mut self, old: &Self) {
        if self.timeline.is_none() || self.timeline == old.timeline {
            let base = position(old, self.at);
            self.position = Some(if self.timeline.is_none() {
                local_base(base, old.playing, self.playing)
            } else {
                base
            });
        }
    }
}

type Fetched = (u64, Key, Cache, Option<Vec<u8>>, Option<Vec<u8>>);

pub struct Listener {
    resume: Resume,
    song_offset: i32,
    cfg: Config,
    probe: bool,
    recorder: Recorder,
    art_saved: bool,
    covers: cover::Display,
    large_cover: Option<Vec<u8>>,
    cover_rev: u64,
    lyrics_rev: u64,
    serial: u64,
    fetched: Receiver<Fetched>,
    requests: Sender<(u64, Key, TrackHint, Config, bool)>,
    refresh: bool,
    pending_fetch: bool,
    last_bar_px: f32,
    fav_hold: Option<(bool, Instant)>,
    pub controls: Sender<Command>,
    rx: Receiver<Option<Sample>>,
    current: Option<Sample>,
    cache: Cache,
    index: Option<usize>,
    pub polls: usize,
    pub received: usize,
}
impl Listener {
    pub fn new(cfg: Config, probe: bool, resume: Resume) -> Self {
        let (requests, work) = mpsc::channel::<(u64, Key, TrackHint, Config, bool)>();
        let (results, fetched) = mpsc::channel();
        std::thread::spawn(move || {
            if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
                return;
            }
            while let Ok(mut request) = work.recv() {
                for pending in work.try_iter() {
                    request = pending
                }
                let (serial, key, hint, c, force) = request;
                let mut cache = lyrics::load(&key, &c);
                if c.online
                    && (force
                        || cache.lines.is_empty()
                        || crate::config::now().saturating_sub(cache.at) > 2592000)
                    && let Some(data) = lyrics::fetch_with_hint(&key, &hint, &c)
                {
                    lyrics::store(&key, &c, &data);
                    cache = data;
                }
                let (cover, large_cover) = if c.show_cover || c.stats_enabled && c.stats_images {
                    if let Some(cached) =
                        art::read(&art::key(&key.1, &key.2)).filter(|p| art::usable(p))
                    {
                        (Some(cached), None)
                    } else if c.online {
                        cache
                            .cover
                            .as_deref()
                            .and_then(art::download_pair)
                            .map_or((None, None), |(s, l)| (Some(s), l))
                    } else {
                        (None, None)
                    }
                } else {
                    (None, None)
                };
                if results
                    .send((serial, key, cache, cover, large_cover))
                    .is_err()
                {
                    break;
                }
            }
            unsafe { RoUninitialize() }
        });
        let options = cfg.clone();
        let (controls, cmd) = mpsc::channel();
        let wake = controls.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
                return;
            }
            let mut manager = None;
            let mut poll = cover::Poll::default();
            let art_changed = Arc::new(AtomicBool::new(false));
            let mut watch: Option<Watch> = None;
            let pending = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let mut qq_tl = qqmusic::Timeline::default();
            let mut last_playing = false;
            let mut last_dur_ms = 0u64;
            let mut last_source = String::new();
            let mut fav_track = String::new();
            let mut fav_state: Option<bool> = None;
            let mut fav_recheck_at: Option<Instant> = None;
            let mut fast_until: Option<Instant> = None;
            let mut empty_polls = 0u32;
            loop {
                if manager.is_none() {
                    manager = Manager::RequestAsync().and_then(|a| a.join()).ok();
                }
                let readout = manager.as_ref().and_then(|m| {
                    read(
                        m,
                        &options,
                        &mut poll,
                        art_changed.swap(false, Ordering::Relaxed),
                    )
                    .ok()
                });
                let (sample, session) = match readout {
                    Some((mut s, c)) => {
                        empty_polls = 0;
                        if qqmusic::is_qqmusic(&s.key.0) {
                            qq_tl.select(&s.key.1, &s.key.2, &s.meta.al, s.meta.tn, s.at);
                            if let Some((pos_ms, dur_ms)) =
                                qq_tl.resolve(s.raw_reading, s.playing, s.at, utc_now_ms())
                            {
                                s.position = Some(pos_ms);
                                s.duration_ms = dur_ms;
                                s.key.3 = dur_ms / 1000;
                                s.timeline =
                                    Some((pos_ms, s.raw_reading.map_or(0, |r| r.updated_raw)));
                                s.waiting_handover = false;
                            } else if qq_tl.waiting_for_track(s.at) {
                                s.waiting_handover = true;
                                s.position = Some(0);
                                s.duration_ms = 0;
                                s.key.3 = 0;
                                s.timeline = None;
                            }
                        } else {
                            qq_tl.reset();
                        }
                        if qqmusic::is_desktop(&s.key.0) {
                            s.favorite_enabled = true;
                            let track_id = format!("{}\0{}", s.key.1, s.key.2);
                            let track_changed = fav_track != track_id;
                            let due = fav_recheck_at.is_some_and(|t| Instant::now() >= t);
                            if track_changed || due {
                                fav_track = track_id;
                                fav_recheck_at = None;
                                fav_state = qqmusic::favorite_state();
                            }
                            s.favorite = fav_state;
                        } else {
                            fav_track.clear();
                            fav_state = None;
                            fav_recheck_at = None;
                        }
                        last_playing = s.playing;
                        last_dur_ms = s.duration_ms;
                        last_source = s.key.0.clone();
                        (Some(s), Some(c))
                    }
                    None => {
                        empty_polls = empty_polls.saturating_add(1);
                        if empty_polls >= 6 {
                            watch = None;
                            manager = None;
                            qq_tl.reset();
                            fav_track.clear();
                            fav_state = None;
                            fav_recheck_at = None;
                            empty_polls = 0;
                        }
                        (None, None)
                    }
                };
                if session.as_ref() != watch.as_ref().map(|w| &w.0) {
                    watch = session
                        .as_ref()
                        .map(|s| Watch::new(s, &wake, &pending, art_changed.clone()));
                }
                if sample.is_none() {
                    poll = cover::Poll::default();
                }
                if tx.send(sample).is_err() {
                    break;
                }
                let wait = if fast_until.is_some_and(|t| Instant::now() < t) {
                    Duration::from_millis(120)
                } else {
                    fast_until = None;
                    Duration::from_millis(500)
                };
                match cmd.recv_timeout(wait) {
                    Ok(Command::Refresh) => {
                        pending.store(false, std::sync::atomic::Ordering::Relaxed)
                    }
                    Ok(action) => {
                        let qq_desktop = qqmusic::is_desktop(&last_source);
                        fast_until = Some(Instant::now() + Duration::from_secs(1));
                        match action {
                            Command::Prev => {
                                if !(qq_desktop && qqmusic::send_control(qqmusic::Control::Prev))
                                    && let Some(s) = session
                                {
                                    let _ = s.TrySkipPreviousAsync().and_then(|a| a.join());
                                }
                            }
                            Command::Next => {
                                if !(qq_desktop && qqmusic::send_control(qqmusic::Control::Next))
                                    && let Some(s) = session
                                {
                                    let _ = s.TrySkipNextAsync().and_then(|a| a.join());
                                }
                            }
                            Command::PlayPause => {
                                let want_play = !last_playing;
                                if qq_desktop {
                                    let ctrl = if want_play {
                                        qqmusic::Control::Play
                                    } else {
                                        qqmusic::Control::Pause
                                    };
                                    if !qqmusic::send_control(ctrl)
                                        && let Some(s) = session
                                    {
                                        let _ = if want_play {
                                            s.TryPlayAsync()
                                        } else {
                                            s.TryPauseAsync()
                                        }
                                        .and_then(|a| a.join());
                                    }
                                } else if let Some(s) = session {
                                    let _ = s.TryTogglePlayPauseAsync().and_then(|a| a.join());
                                }
                            }
                            Command::Seek(target_ms) => {
                                let smtc_seekable = session.as_ref().is_some_and(|s| {
                                    s.GetPlaybackInfo()
                                        .and_then(|i| i.Controls())
                                        .and_then(|c| c.IsPlaybackPositionEnabled())
                                        .unwrap_or(false)
                                });
                                let smtc_ok = smtc_seekable
                                    && session.as_ref().is_some_and(|s| {
                                        s.TryChangePlaybackPositionAsync((target_ms * 10000) as i64)
                                            .and_then(|a| a.join())
                                            .unwrap_or(false)
                                    });
                                if !smtc_ok && qq_desktop && last_dur_ms > 0 {
                                    let _ = qqmusic::seek_uia(target_ms, last_dur_ms);
                                }
                                if qqmusic::is_qqmusic(&last_source) && last_dur_ms > 0 {
                                    qq_tl.apply_seek(
                                        target_ms,
                                        last_dur_ms,
                                        last_playing,
                                        utc_now_ms(),
                                    );
                                }
                            }
                            Command::SetShuffle(active) => {
                                if let Some(s) = session {
                                    let _ = s
                                        .TryChangeShuffleActiveAsync(active)
                                        .and_then(|a| a.join());
                                }
                            }
                            Command::SetRepeat(mode) => {
                                if let Some(s) = session {
                                    use windows::Media::MediaPlaybackAutoRepeatMode as Mode;
                                    let target = match mode {
                                        RepeatMode::None => Mode::None,
                                        RepeatMode::Track => Mode::Track,
                                        RepeatMode::List => Mode::List,
                                    };
                                    let _ = s
                                        .TryChangeAutoRepeatModeAsync(target)
                                        .and_then(|a| a.join());
                                }
                            }
                            Command::ToggleFavorite => {
                                if qq_desktop {
                                    if let Some(next_fav) = qqmusic::toggle_favorite_uia() {
                                        fav_state = Some(next_fav);
                                    }
                                    fav_recheck_at =
                                        Some(Instant::now() + Duration::from_millis(450));
                                }
                            }
                            Command::RefreshFavorite => {
                                if qq_desktop {
                                    fav_state = qqmusic::favorite_state();
                                    fav_recheck_at = None;
                                }
                            }
                            Command::Refresh => {}
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(_) => {}
                }
            }
            drop(watch);
            drop(manager);
            unsafe { RoUninitialize() };
        });
        Self {
            resume,
            song_offset: 0,
            recorder: Recorder::new(cfg.stats_enabled && !probe),
            cfg,
            probe,
            requests,
            fetched,
            art_saved: false,
            covers: cover::Display::default(),
            large_cover: None,
            cover_rev: 0,
            lyrics_rev: 0,
            serial: 0,
            refresh: false,
            pending_fetch: false,
            last_bar_px: -1.,
            fav_hold: None,
            controls,
            rx,
            current: None,
            cache: Cache::default(),
            index: None,
            polls: 0,
            received: 0,
        }
    }
    pub fn into_resume(mut self) -> Resume {
        if let Some(old) = self.current.take() {
            self.resume.remember(old);
        }
        self.resume
    }
    pub fn set_second_line(&mut self, mode: &str) {
        if self.cfg.second_line == mode {
            return;
        }
        self.cfg.second_line = mode.to_owned();
        self.serial = self.serial.wrapping_add(1);
        self.index = None;
        // 等待新副行期间沿用当前原文和逐字时间，旧请求不得覆盖新选择。
        for line in &mut self.cache.lines {
            line.tr = None;
        }
        self.lyrics_rev = self.lyrics_rev.wrapping_add(1);
        if let Some(sample) = &self.current
            && !sample.waiting_handover
            && (mode != "off" || self.cache.lines.is_empty())
        {
            let _ = self.requests.send((
                self.serial,
                sample.key.clone(),
                sample.hint(),
                self.cfg.clone(),
                false,
            ));
        }
    }
    pub fn offset(&self) -> Option<i32> {
        self.current.as_ref().map(|_| self.song_offset)
    }
    pub fn set_global_offset(&mut self, ms: i32) {
        self.cfg.offset_ms = ms
    }
    pub fn nudge(&mut self, n: i32) {
        self.song_offset = if n == 0 {
            0
        } else {
            (self.song_offset + n).clamp(-3000, 3000)
        };
    }
    pub fn reload(&mut self) {
        self.refresh = true
    }
    pub fn seek(&mut self, target_ms: u64, v: &mut Lyrics) {
        let _ = self.controls.send(Command::Seek(target_ms));
        if let Some(sample) = &mut self.current {
            let cap = if sample.duration_ms > 0 {
                sample.duration_ms
            } else {
                v.song_duration
            };
            let clamped = if cap > 0 {
                target_ms.min(cap)
            } else {
                target_ms
            };
            sample.position = Some(clamped);
            sample.at = Instant::now();
            v.song_position = clamped;
            self.last_bar_px = -1.;
        }
    }
    pub fn position_ms(&self) -> Option<u64> {
        self.current.as_ref().map(|s| position(s, Instant::now()))
    }
    pub fn has_timeline(&self) -> bool {
        self.current.as_ref().is_some_and(|s| s.timeline.is_some())
    }
    pub fn tracked(&self) -> f64 {
        self.recorder.seconds()
    }
    pub fn player_cover(&self) -> bool {
        self.covers.from_player()
    }
    pub fn cached(&self) -> bool {
        !self.cache.lines.is_empty()
    }
    pub fn active(&self) -> bool {
        self.current.as_ref().is_some_and(|s| s.playing)
    }
    pub fn toggle_shuffle(&mut self) {
        let Some(sample) = &mut self.current else {
            return;
        };
        let next = !sample.meta.sh;
        let _ = self.controls.send(Command::SetShuffle(next));
        if sample.shuffle_enabled {
            sample.meta.sh = next;
        }
    }
    pub fn cycle_repeat(&mut self) {
        let Some(sample) = &mut self.current else {
            return;
        };
        let next = RepeatMode::from_str(&sample.meta.rp).next();
        let _ = self.controls.send(Command::SetRepeat(next));
        if sample.repeat_enabled {
            sample.meta.rp = next.as_str().into();
        }
    }
    pub fn toggle_favorite(&mut self, v: &mut Lyrics) {
        let Some(sample) = &mut self.current else {
            return;
        };
        if !sample.favorite_enabled {
            return;
        }
        let next = !sample.favorite.unwrap_or(false);
        sample.favorite = Some(next);
        v.favorite = Some(next);
        self.fav_hold = Some((next, Instant::now() + Duration::from_millis(900)));
        let _ = self.controls.send(Command::ToggleFavorite);
    }
    pub fn refresh_favorite(&self) {
        if self.current.as_ref().is_some_and(|s| s.favorite_enabled) {
            let _ = self.controls.send(Command::RefreshFavorite);
        }
    }
    pub fn flyout_meta(&self, v: &Lyrics) -> FlyoutMeta {
        let Some(sample) = &self.current else {
            return FlyoutMeta {
                online_enabled: self.cfg.online,
                lyrics_rev: self.lyrics_rev,
                cover_rev: self.cover_rev,
                ..FlyoutMeta::default()
            };
        };
        let raw_pos = if sample.waiting_handover {
            0
        } else {
            position(sample, Instant::now())
        };
        let duration_ms = v.song_duration;
        let position_ms = if duration_ms > 0 {
            raw_pos.min(duration_ms)
        } else {
            raw_pos
        };
        let ms = display_ms(raw_pos, self.cfg.offset_ms, self.song_offset);
        let line_elapsed = self
            .index
            .and_then(|i| self.cache.lines.get(i))
            .map_or(0, |line| ms.saturating_sub(line.ms));
        FlyoutMeta {
            has_session: true,
            source: source_label(&sample.key.0),
            playing: sample.playing,
            title: sample.key.1.clone(),
            artist: sample.key.2.clone(),
            album: sample.album(&self.cache).to_owned(),
            position_ms,
            duration_ms,
            shuffle: sample.meta.sh,
            shuffle_enabled: sample.shuffle_enabled,
            repeat: RepeatMode::from_str(&sample.meta.rp),
            repeat_enabled: sample.repeat_enabled,
            favorite_enabled: sample.favorite_enabled,
            favorite: sample.favorite,
            active_line: self.index,
            line_elapsed,
            lyrics_rev: self.lyrics_rev,
            cover_rev: self.cover_rev,
            online_enabled: self.cfg.online,
        }
    }
    pub fn flyout_lyrics(&self) -> Vec<FlyoutLine> {
        let show_sub = self.cfg.second_line != "off";
        self.cache
            .lines
            .iter()
            .map(|line| {
                let mut words = Vec::new();
                if self.cfg.karaoke
                    && let Some(row) = self.cache.rows.iter().find(|r| r.ms == line.ms)
                {
                    let mut joined = String::new();
                    for w in &row.w {
                        joined.push_str(&w.t);
                        words.push((w.o, w.o.saturating_add(w.d), joined.len()));
                    }
                    if joined != line.t {
                        words.clear();
                    }
                }
                FlyoutLine {
                    ms: line.ms,
                    text: line.t.clone(),
                    sub: if show_sub {
                        line.tr.clone().unwrap_or_default()
                    } else {
                        String::new()
                    },
                    words,
                }
            })
            .collect()
    }
    pub fn flyout_cover(&self, v: &Lyrics) -> Option<(u32, Vec<u8>)> {
        if let Some(large) = &self.large_cover {
            Some((art::LARGE, large.clone()))
        } else {
            v.cover.as_ref().map(|small| (art::SIZE, small.clone()))
        }
    }
    pub fn update(&mut self, v: &mut Lyrics) -> bool {
        let mut changed = false;
        while let Ok(next) = self.rx.try_recv() {
            self.polls += 1;
            let Some(mut next) = next else {
                if let Some(old) = self.current.take() {
                    self.covers
                        .clear(&mut v.cover, &old.key, old.album(&self.cache));
                    self.large_cover = None;
                    self.cover_rev = self.cover_rev.wrapping_add(1);
                    self.cache = Cache::default();
                    self.lyrics_rev = self.lyrics_rev.wrapping_add(1);
                    self.resume.remember(old);
                    self.recorder.finish("none");
                    self.index = None;
                    self.pending_fetch = false;
                    self.last_bar_px = -1.;
                    self.fav_hold = None;
                    v.title.clear();
                    v.artist.clear();
                    v.favorite_enabled = false;
                    v.favorite = None;
                    v.song_position = 0;
                    v.song_duration = 0;
                    v.set("等待系统媒体会话", "请打开播放器的系统媒体控件", 0, vec![]);
                    changed = true;
                }
                continue;
            };
            self.received += 1;
            if self
                .current
                .as_ref()
                .is_none_or(|old| !same_recording(old, &next))
            {
                self.art_saved = false;
                self.song_offset = 0;
                self.last_bar_px = -1.;
                self.fav_hold = None;
                if let Some(old) = self.current.take() {
                    self.covers
                        .clear(&mut v.cover, &old.key, old.album(&self.cache));
                    self.large_cover = None;
                    self.cover_rev = self.cover_rev.wrapping_add(1);
                    if old.key.0 != next.key.0 {
                        self.resume.remember(old);
                    }
                }
                self.resume.restore(&mut next);
                if self.received == 1
                    && !self.probe
                    && next.playing
                    && next.position.is_none()
                    && self.cfg.stats_enabled
                {
                    next.position = crate::stats::recent_position(&next.key);
                }
                let (_, title, artist, _duration) = &next.key;
                self.cache = Cache::default();
                self.lyrics_rev = self.lyrics_rev.wrapping_add(1);
                self.serial = self.serial.wrapping_add(1);
                if next.waiting_handover {
                    // QQ 音乐切歌交接期暂缓发搜词，等新歌真实时长到达后再查。
                    self.pending_fetch = true;
                } else {
                    self.pending_fetch = false;
                    let _ = self.requests.send((
                        self.serial,
                        next.key.clone(),
                        next.hint(),
                        self.cfg.clone(),
                        self.refresh,
                    ));
                    self.refresh = false;
                }
                v.title = title.clone();
                v.artist = artist.clone();
                v.song_position = 0;
                v.song_duration = next.duration_ms;
                v.set(title, artist, 0, vec![]);
                self.index = None;
                changed = true;
            } else if let Some(old) = &self.current {
                if old.playing != next.playing {
                    changed = true
                }
                if let Some((wanted, until)) = self.fav_hold {
                    if next.favorite == Some(wanted) || Instant::now() >= until {
                        self.fav_hold = None;
                    } else {
                        next.favorite = Some(wanted);
                    }
                }
                if !next.waiting_handover {
                    next.follow(old);
                }
                // 时长补报不改变已发请求的曲目标识，保留首个已知时长。
                if next.key.3 == 0 {
                    next.key.3 = old.key.3;
                }
                if next.duration_ms == 0 {
                    next.duration_ms = old.duration_ms;
                }
                if self.pending_fetch && !next.waiting_handover {
                    self.pending_fetch = false;
                    let _ = self.requests.send((
                        self.serial,
                        next.key.clone(),
                        next.hint(),
                        self.cfg.clone(),
                        self.refresh,
                    ));
                    self.refresh = false;
                }
            }
            if let Some(pic) = next.cover.take() {
                let large = next.large_cover.take();
                let same_pixels = v.cover.as_ref() == Some(&pic);
                if self.covers.accept(
                    &mut v.cover,
                    &next.key,
                    next.album(&self.cache),
                    pic,
                    Some(next.at),
                ) {
                    self.large_cover = large;
                    self.cover_rev = self.cover_rev.wrapping_add(1);
                    changed = true;
                } else if same_pixels && self.large_cover.is_none() && large.is_some() {
                    self.large_cover = large;
                    self.cover_rev = self.cover_rev.wrapping_add(1);
                }
            }
            if let Some(pos) = next.position
                && next.key.3 > 0
                && pos >= next.key.3 * 1000
                && next.meta.rp == "track"
            {
                next.position = Some(pos % (next.key.3 * 1000));
            }
            self.recorder.tick(
                &next.key,
                &next.meta,
                position(&next, Instant::now()),
                next.playing,
                &self.cache,
            );
            if !self.probe
                && self.cfg.stats_enabled
                && self.cfg.stats_images
                && crate::stats::song(&next.key.0, &next.key.2, &next.meta)
                && !next.key.1.trim().is_empty()
            {
                let qualified = self.recorder.seconds() >= 8.;
                self.covers.save(&v.cover, &next.key, next.at, qualified);
                if qualified && !self.art_saved && self.cfg.online {
                    self.art_saved = true;
                    let data = Cache {
                        artists: self.cache.artists.clone(),
                        ..Default::default()
                    };
                    std::thread::spawn(move || {
                        if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok() {
                            art::portraits(&data);
                            unsafe { RoUninitialize() }
                        }
                    });
                }
            }
            v.paused = !next.playing;
            if v.favorite_enabled != next.favorite_enabled || v.favorite != next.favorite {
                v.favorite_enabled = next.favorite_enabled;
                v.favorite = next.favorite;
                changed = true;
            }
            self.current = Some(next);
        }
        let Some(sample) = &self.current else {
            return changed;
        };
        if self.refresh && !sample.waiting_handover {
            let _ = self.requests.send((
                self.serial,
                sample.key.clone(),
                sample.hint(),
                self.cfg.clone(),
                true,
            ));
            self.refresh = false
        }
        let raw_pos = if sample.waiting_handover {
            0
        } else {
            position(sample, Instant::now())
        };
        let ms = display_ms(raw_pos, self.cfg.offset_ms, self.song_offset);
        while let Ok((serial, key, cache, cover, large_cover)) = self.fetched.try_recv() {
            if serial != self.serial || !same_track(&key, &sample.key) {
                continue;
            }
            // 结果可能晚于 8 秒门槛返回，下一次轮询再补存封面和歌手头像。
            if cache.lines.is_empty() && !self.cache.lines.is_empty() {
                continue;
            }
            self.art_saved = false;
            self.cache = cache;
            self.lyrics_rev = self.lyrics_rev.wrapping_add(1);
            self.index = None;
            changed = true;
            if self.cache.lines.first().is_none_or(|line| line.ms > ms) {
                v.set(&sample.key.1, &sample.key.2, 0, vec![]);
            }
            // 播放器和曲库都有专辑信息时，不能把同名歌的另一张专辑用作兜底。
            if let Some(pic) = cover
                && art::album(&sample.meta)
                    .zip(self.cache.album.as_deref())
                    .is_none_or(|(a, b)| lyrics::norm(a) == lyrics::norm(b))
                && self.covers.accept(
                    &mut v.cover,
                    &sample.key,
                    sample.album(&self.cache),
                    pic,
                    None,
                )
            {
                self.large_cover = large_cover;
                self.cover_rev = self.cover_rev.wrapping_add(1);
            }
        }
        let index = self
            .cache
            .lines
            .partition_point(|l| l.ms <= ms)
            .checked_sub(1);
        if index != self.index {
            self.index = index;
            if let Some(i) = index {
                let line = &self.cache.lines[i];
                let next = self.cache.lines.get(i + 1);
                let sub = line
                    .tr
                    .as_deref()
                    .filter(|t| !t.is_empty())
                    .or_else(|| next.map(|n| n.t.as_str()))
                    .unwrap_or("");
                let duration =
                    next.map_or(5000, |n| n.ms.saturating_sub(line.ms).clamp(800, 10000));
                let mut words = vec![];
                if let Some(row) = self.cache.rows.iter().find(|r| r.ms == line.ms) {
                    let mut joined = String::new();
                    for w in &row.w {
                        joined.push_str(&w.t);
                        words.push((w.o, w.o.saturating_add(w.d), joined.len()));
                    }
                    if joined != line.t {
                        words.clear()
                    }
                }
                let sub = if self.cfg.second_line == "off" {
                    ""
                } else {
                    sub
                };
                if !self.cfg.karaoke {
                    words.clear()
                }
                v.set(
                    &line.t,
                    sub,
                    if self.cfg.karaoke { duration } else { 0 },
                    words,
                );
            } else {
                v.set(&sample.key.1, &sample.key.2, 0, vec![])
            }
            changed = true;
        }
        if let Some(i) = index {
            let elapsed = ms - self.cache.lines[i].ms;
            changed |= elapsed != v.elapsed
                && elapsed.min(v.elapsed) < v.words.last().map_or(v.duration, |w| w.1);
            v.elapsed = elapsed;
        }
        let song_dur = if sample.waiting_handover {
            0
        } else if sample.duration_ms > 0 {
            sample.duration_ms
        } else if sample.key.3 > 0 {
            sample.key.3 * 1000
        } else {
            self.cache.duration.unwrap_or(0) * 1000
        };
        let song_pos = if song_dur > 0 {
            raw_pos.min(song_dur)
        } else {
            0
        };
        if v.song_duration != song_dur {
            v.song_duration = song_dur;
            v.song_position = song_pos;
            self.last_bar_px = -1.;
            changed = true;
        } else {
            v.song_position = song_pos;
            if v.cfg.show_progress && song_dur > 0 {
                let px = song_pos as f32 / song_dur as f32 * v.visible.max(120.);
                if (px - self.last_bar_px).abs() >= 0.5 {
                    self.last_bar_px = px;
                    changed = true;
                }
            }
        }
        changed
    }
}
pub fn source_label(raw: &str) -> String {
    if let Some(name) = crate::stats::music_player(raw) {
        return name.to_owned();
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "媒体播放".into();
    }
    let tail = trimmed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(trimmed)
        .split('!')
        .next()
        .unwrap_or(trimmed);
    let tail = tail.split('_').next().unwrap_or(tail);
    let tail = tail
        .strip_suffix(".exe")
        .or_else(|| tail.strip_suffix(".EXE"))
        .unwrap_or(tail);
    let tail = tail.rsplit('.').next().unwrap_or(tail);
    if tail.is_empty() {
        trimmed.to_owned()
    } else {
        tail.to_owned()
    }
}

// 原版 SmtcLatencyS。无时间轴时仅在暂停与恢复的边沿补偿，上报真实时间的播放器不叠加。
fn local_base(base: u64, was: bool, now: bool) -> u64 {
    match (was, now) {
        (true, false) => base.saturating_sub(450),
        (false, true) => base.saturating_add(450),
        _ => base,
    }
}
fn display_ms(ms: u64, global: i32, song: i32) -> u64 {
    ms.saturating_add_signed(global as i64 + song as i64)
}
pub fn check() {
    check_covers();
    assert_eq!(local_base(10450, true, false), 10000);
    assert_eq!(local_base(10000, false, false), 10000);
    assert_eq!(local_base(10000, false, true), 10450);
    assert_eq!(local_base(350, true, false), 0);
    for t in [5000, 180000, 3600000] {
        assert_eq!(display_ms(t, -150, 0), t - 150);
        assert_eq!(display_ms(t, -150, 150), t);
    }
    assert_eq!(display_ms(25, -150, 0), 0);
}
fn position(s: &Sample, now: Instant) -> u64 {
    s.position.unwrap_or_default()
        + if s.playing {
            now.saturating_duration_since(s.at).as_millis() as u64
        } else {
            0
        }
}
// 本地诊断只记录匹配关系，不输出媒体元数据或图片。
pub fn audit(path: &std::path::Path) -> windows::core::Result<()> {
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED)?;
    }
    let m = Manager::RequestAsync()?.join()?;
    let cfg = Config {
        show_cover: true,
        online: false,
        ..Config::load()
    };
    let (s, _) = read(&m, &cfg, &mut cover::Poll::default(), false)?;
    let a = art::read(&art::key(&s.key.1, &s.key.2));
    let delta = a.as_ref().zip(s.cover.as_ref()).map(|(cache, pic)| {
        let rgb = cache
            .chunks_exact(4)
            .zip(pic.chunks_exact(4))
            .map(|(a, b)| (0..3).map(|i| a[i].abs_diff(b[i]) as usize).sum::<usize>())
            .sum::<usize>();
        rgb as f64 / (art::SIZE * art::SIZE * 3) as f64
    });
    let status = serde_json::json!({"playing":s.playing,"player_image":s.cover.is_some(),"player_usable":s.cover.as_deref().is_some_and(art::usable),"cache":a.is_some(),"same":a.is_some() && a==s.cover,"mean_rgb_delta":delta,"timeline":s.timeline.is_some()});
    std::fs::write(path, status.to_string()).unwrap();
    Ok(())
}
fn check_covers() {
    let at = Instant::now();
    let key = |s: &str| ("player".to_owned(), s.to_owned(), "artist".to_owned(), 180);
    let a = key("A");
    let b = key("B");
    let mut poll = cover::Poll::default();
    let due: Vec<_> = (0..=10000)
        .filter(|&i| poll.due(&a, at + Duration::from_millis(i), false))
        .collect();
    assert_eq!(due, [0, 450, 950, 1450, 2450, 3950, 5950, 8950]);
    assert!(poll.due(&a, at + Duration::from_millis(11000), true));
    assert!(!poll.due(&a, at + Duration::from_millis(11050), true));
    assert!(poll.due(&a, at + Duration::from_millis(12000), false));
    assert!(poll.due(&a, at + Duration::from_millis(13000), false));
    assert!(!poll.due(&a, at + Duration::from_millis(14000), false));
    assert!(poll.due(&b, at + Duration::from_millis(14001), false));

    // 通过实际收件通道重放切歌顺序，不读取网络和真实听歌记录。
    let (tx, rx) = mpsc::channel();
    let (results, fetched) = mpsc::channel();
    let (requests, work) = mpsc::channel();
    let mut listener = Listener {
        resume: Resume::default(),
        song_offset: 0,
        recorder: Recorder::new(false),
        cfg: Config::default(),
        probe: true,
        requests,
        fetched,
        art_saved: false,
        covers: Default::default(),
        large_cover: None,
        cover_rev: 0,
        lyrics_rev: 0,
        serial: 0,
        refresh: false,
        pending_fetch: false,
        last_bar_px: -1.,
        fav_hold: None,
        controls: mpsc::channel().0,
        rx,
        current: None,
        cache: Cache::default(),
        index: None,
        polls: 0,
        received: 0,
    };
    let mut v = Lyrics::default();
    let img = |n: u8| [n, 60, 185, 255].repeat((art::SIZE * art::SIZE) as usize);
    let play = |k: &Key, pic: Option<Vec<u8>>| {
        tx.send(Some(Sample {
            key: k.clone(),
            cover: pic,
            large_cover: None,
            meta: Segment::default(),
            position: None,
            duration_ms: k.3 * 1000,
            timeline: None,
            raw_reading: None,
            waiting_handover: false,
            playing: false,
            shuffle_enabled: false,
            repeat_enabled: false,
            favorite_enabled: false,
            favorite: None,
            at,
        }))
        .unwrap()
    };
    let fetch = |serial, k: &Key, n| {
        results
            .send((
                serial,
                k.clone(),
                Cache {
                    album: Some("shared".to_owned()),
                    ..Default::default()
                },
                Some(img(n)),
                None,
            ))
            .unwrap()
    };
    play(&a, Some(img(1)));
    listener.update(&mut v);
    play(&b, Some(img(1)));
    fetch(2, &b, 1);
    listener.update(&mut v);
    assert!(v.cover.is_none());
    play(&b, Some(vec![255; (art::SIZE * art::SIZE * 4) as usize]));
    listener.update(&mut v);
    assert!(v.cover.is_none());
    fetch(2, &b, 2);
    listener.update(&mut v);
    assert!(v.cover == Some(img(2)) && !listener.player_cover());
    play(&b, Some(img(3)));
    assert!(listener.update(&mut v));
    play(&b, Some(img(3)));
    assert!(!listener.update(&mut v));
    fetch(2, &b, 4);
    listener.update(&mut v);
    assert!(v.cover == Some(img(3)) && listener.player_cover());
    play(&a, None);
    fetch(1, &a, 1);
    listener.update(&mut v);
    assert!(v.cover.is_none());
    fetch(3, &a, 3);
    listener.update(&mut v);
    assert!(v.cover == Some(img(3)));
    tx.send(None).unwrap();
    listener.update(&mut v);
    assert!(v.cover.is_none());
    play(&a, Some(img(3)));
    listener.update(&mut v);
    assert!(v.cover == Some(img(3)));

    // 在 87 秒处暂停切换第二行，过期的译文不应覆盖新模式，原文与计时均保持不变。
    let entry = listener.current.as_mut().unwrap();
    entry.position = Some(87000);
    listener.cfg.offset_ms = -150;
    listener.nudge(500);
    let _ = work.try_iter().count();
    let data = |sub: &str| Cache {
        lines: vec![
            lyrics::Line {
                ms: 86000,
                t: "原文".into(),
                tr: Some(sub.into()),
            },
            lyrics::Line {
                ms: 89000,
                t: "下一句".into(),
                tr: None,
            },
        ],
        ..Default::default()
    };
    let initial = listener.serial;
    results
        .send((initial, a.clone(), data("译文"), None, None))
        .unwrap();
    listener.update(&mut v);
    assert_eq!((&*v.text, &*v.sub, v.elapsed), ("原文", "译文", 1350));
    listener.set_second_line("romaji");
    let (id, _, _, cfg, force) = work.try_recv().unwrap();
    assert!(cfg.second_line == "romaji" && !force);
    results
        .send((id, a.clone(), data("romaji"), None, None))
        .unwrap();
    results
        .send((initial, a.clone(), data("旧结果"), None, None))
        .unwrap();
    listener.update(&mut v);
    assert_eq!((&*v.text, &*v.sub, v.elapsed), ("原文", "romaji", 1350));
    listener.set_second_line("off");
    listener.update(&mut v);
    assert_eq!((&*v.text, &*v.sub, v.elapsed), ("原文", "", 1350));
    assert!(work.try_recv().is_err());
    listener.set_second_line("translation");
    listener.update(&mut v);
    assert_eq!((&*v.text, &*v.sub, v.elapsed), ("原文", "下一句", 1350));
    let (id, _, _, _, _) = work.try_recv().unwrap();
    results
        .send((id, a.clone(), data("译文"), None, None))
        .unwrap();
    listener.update(&mut v);
    assert_eq!((&*v.text, &*v.sub, v.elapsed), ("原文", "译文", 1350));
    assert_eq!(listener.offset(), Some(500));

    // 同一句从预览变为主行时不带行首分隔，且沿用逐字时间和 UTF-8 边界。
    listener.cfg.karaoke = true;
    let mut split = Cache {
        lines: lyrics::lrc("[01:26]燕子\n[01:29]回家"),
        ..Default::default()
    };
    split.rows = lyrics::attach(
        &mut split.lines,
        lyrics::parse_krc("[86000,4000]<0,900,0>燕子<2950,50,0> <3000,230,0> 回<3230,410,0>家"),
    );
    results.send((id, a.clone(), split, None, None)).unwrap();
    listener.update(&mut v);
    assert_eq!((&*v.text, &*v.sub), ("燕子", "回家"));
    listener.current.as_mut().unwrap().position = Some(89000);
    listener.update(&mut v);
    assert_eq!(v.text, "回家");
    assert_eq!(v.words, [(50, 280, 3), (280, 690, 6)]);
    listener.current.as_mut().unwrap().position = Some(87000);
    listener.update(&mut v);
    assert_eq!((v.song_position, v.song_duration), (87000, 180000));

    let mut resume = listener.into_resume();
    let sample = |key: &Key, secs| Sample {
        key: key.clone(),
        position: None,
        duration_ms: key.3 * 1000,
        playing: true,
        shuffle_enabled: false,
        repeat_enabled: false,
        favorite_enabled: false,
        favorite: None,
        at: at + Duration::from_secs(secs),
        meta: Segment::default(),
        timeline: None,
        raw_reading: None,
        waiting_handover: false,
        cover: None,
        large_cover: None,
    };
    let mut next = sample(&a, 90);
    resume.restore(&mut next);
    assert_eq!(next.position, Some(87450));
    resume.remember(next);
    let mut next = sample(&a, 96);
    next.key.3 = 0;
    resume.restore(&mut next);
    assert_eq!(next.position, Some(93450));
    resume.remember(next);
    let mut seek = sample(&a, 97);
    seek.timeline = Some((23000, 1));
    seek.position = Some(23000);
    resume.restore(&mut seek);
    assert_eq!(seek.position, Some(23000));
    resume.remember(seek);
    let mut different = sample(&b, 98);
    resume.restore(&mut different);
    assert!(different.position.is_none());
    resume.remember(sample(&a, 99));
    let mut expired = sample(&a, 135);
    resume.restore(&mut expired);
    assert!(expired.position.is_none());
}
