use crate::view::Lyrics;
use crate::{
    art,
    config::Config,
    cover,
    diagnostics::event,
    lookup,
    lyrics::{self, Cache, Key},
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
        GlobalSystemMediaTransportControlsSessionMediaProperties as Properties,
        GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status,
    },
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};

// 系统事件只唤醒读取线程。去重后最多积压一次刷新，轮询保留作兜底。
const REFRESH: usize = usize::MAX;
struct Watch(Session, Option<i64>, Option<i64>, Option<i64>);
impl Watch {
    fn new(
        s: &Session,
        wake: &Sender<usize>,
        pending: &Arc<AtomicBool>,
        art_changed: Arc<AtomicBool>,
    ) -> Self {
        use windows::Foundation::TypedEventHandler;
        let notify = || {
            let (tx, flag) = (wake.clone(), pending.clone());
            move || {
                if !flag.swap(true, std::sync::atomic::Ordering::Relaxed) {
                    let _ = tx.send(REFRESH);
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
    key: (String, String, String, u64),
    position: Option<u64>,
    timeline: Option<(u64, i64)>,
    raw_reading: Option<qqmusic::Reading>,
    waiting_handover: bool,
    playing: bool,
    at: Instant,
}
impl Sample {
    fn request(&self, serial: u64, cfg: &Config, force: bool) -> lookup::Request {
        lookup::Request {
            serial,
            key: self.key.clone(),
            config: cfg.clone(),
            force,
            hint: lyrics::TrackHint {
                album: art::album(&self.meta).unwrap_or_default().to_owned(),
                track_number: self.meta.tn,
            },
        }
    }
    fn album<'a>(&'a self, cache: &'a Cache) -> &'a str {
        art::album(&self.meta)
            .or(cache.album.as_deref())
            .unwrap_or_default()
    }
}
fn playing(s: &Session) -> bool {
    s.GetPlaybackInfo()
        .and_then(|p| p.PlaybackStatus())
        .is_ok_and(|s| s == Status::Playing)
}
// 先看播放状态，再优先已知音乐播放器。同一优先级沿用系统顺序。
// 读不到属性或遇到非歌曲时继续尝试，控制按钮只绑定最终入选的会话。
fn select_session<T, P>(
    mut candidates: Vec<(bool, String, T)>,
    mut sample: impl FnMut(&T, String) -> windows::core::Result<(Sample, P)>,
) -> Option<(Sample, T, P)> {
    candidates.sort_by_key(|(active, id, _)| (!*active, crate::stats::music_player(id).is_none()));
    for (_, id, session) in candidates {
        let Ok((s, props)) = sample(&session, id) else {
            continue;
        };
        if crate::stats::song(&s.key.0, &s.key.1, &s.key.2, &s.meta) {
            return Some((s, session, props));
        }
    }
    None
}
// 首次设置只检测系统媒体会话。沿用正式过滤规则，不读取封面或发起曲库请求。
pub fn detect_player(cfg: &Config) -> Option<&'static str> {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.ok()?;
    let result = (|| {
        let manager = Manager::RequestAsync().ok()?.join().ok()?;
        let options = Config {
            show_cover: false,
            stats_images: false,
            ..cfg.clone()
        };
        let (sample, _) = read(&manager, &options, &mut cover::Poll::default(), false).ok()?;
        Some(crate::stats::music_player(&sample.key.0).unwrap_or("系统媒体播放器"))
    })();
    unsafe { RoUninitialize() };
    result
}
fn read(
    m: &Manager,
    cfg: &Config,
    poll: &mut cover::Poll,
    notified: bool,
) -> windows::core::Result<(Sample, Session)> {
    let list = m.GetSessions()?;
    let candidates = (0..list.Size()?)
        .filter_map(|i| list.GetAt(i).ok())
        .filter_map(|s| {
            let id = s.SourceAppUserModelId().ok()?.to_string();
            cfg.allows(&id).then(|| (playing(&s), id, s))
        })
        .collect();
    let (mut sample, s, p) =
        select_session(candidates, read_sample).ok_or_else(windows::core::Error::empty)?;
    if (cfg.show_cover || cfg.stats_enabled && cfg.stats_images)
        && poll.due(&sample.key, sample.at, notified)
    {
        sample.cover = (|| -> windows::core::Result<Vec<u8>> {
            use windows::core::Interface;
            let stream = p.Thumbnail()?.OpenReadAsync()?.join()?;
            art::decode(&stream.cast()?)
        })()
        .ok()
        .filter(|p| p.len() == (art::SIZE * art::SIZE * 4) as usize);
    }
    Ok((sample, s))
}
fn utc_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn read_sample(s: &Session, id: String) -> windows::core::Result<(Sample, Properties)> {
    let p = s.TryGetMediaPropertiesAsync()?.join()?;
    let t = s.GetTimelineProperties()?;
    let qq = qqmusic::is_qqmusic(&id);
    let start = if qq {
        t.StartTime().map_or(0, |v| v.Duration.max(0))
    } else {
        0
    };
    let pos = (t.Position()?.Duration.max(0) - start).max(0) as u64 / 10000;
    let duration_ms = (t.EndTime()?.Duration.max(0) - start).max(0) as u64 / 10000;
    let end = duration_ms / 1000;
    let info = s.GetPlaybackInfo()?;
    let active = info.PlaybackStatus()? == Status::Playing;
    let at = Instant::now();
    let updated = t.LastUpdatedTime()?.UniversalTime;
    let valid = updated >= 126227808000000000;
    let raw_reading = (qq && valid && duration_ms > 0).then(|| qqmusic::Reading {
        pos_ms: pos,
        dur_ms: duration_ms,
        updated_utc_ms: (updated as u64 - 116444736000000000) / 10000,
        updated_raw: updated,
    });
    let position = if valid && (pos > 0 || end > 0) {
        let utc = utc_now_ms();
        let gap = utc.saturating_sub((updated as u64 - 116444736000000000) / 10000);
        let cap = if end > 0 { end * 1000 } else { 3600000 };
        Some(if active {
            pos.saturating_add(gap).min(cap)
        } else {
            pos
        })
    } else {
        None
    };
    let key = (id, p.Title()?.to_string(), p.Artist()?.to_string(), end);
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
            cover: None,
            key,
            position,
            playing: active,
            at,
            timeline: position.map(|_| (pos, updated)),
            raw_reading,
            waiting_handover: false,
        },
        p,
    ))
}

// 无时间轴时，短暂断开或重建窗口不能把同一首歌当成从头播放。
#[derive(Default)]
pub struct Resume(std::collections::HashMap<String, Sample>);
impl Resume {
    fn remember(&mut self, mut old: Sample) {
        old.cover = None;
        self.0.insert(old.key.0.clone(), old);
    }
    fn restore(&mut self, next: &mut Sample) {
        let Some(old) = self.0.remove(&next.key.0) else {
            return;
        };
        let keep = Duration::from_secs(if old.playing { 30 } else { 600 });
        if same_recording(&old, next) && next.at.saturating_duration_since(old.at) <= keep {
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
    fn stabilize(&mut self, tl: &mut qqmusic::Timeline, now_ms: u64) {
        tl.select(
            &self.key.1,
            &self.key.2,
            &self.meta.al,
            self.meta.tn,
            self.at,
        );
        if let Some((p, d)) = tl.resolve(self.raw_reading, self.playing, self.at, now_ms) {
            self.key.3 = d / 1000;
            self.position = Some(p);
            self.timeline = Some((p, self.raw_reading.map_or(0, |r| r.updated_raw)));
        } else if self.raw_reading.is_some() || tl.waiting_for_track(self.at) {
            // QQ 音乐可能先换歌名，稍后才换时间轴。不要拿上一首的时长搜词。
            self.waiting_handover = tl.waiting_for_track(self.at);
            self.key.3 = 0;
            self.timeline = None;
            self.position = self.waiting_handover.then_some(0);
        }
    }
    fn follow(&mut self, old: &Self) {
        if self.waiting_handover
            || old.waiting_handover
            || self.raw_reading.is_some() && self.timeline.is_some()
        {
            return;
        }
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

pub struct Listener {
    resume: Resume,
    song_offset: i32,
    cfg: Config,
    probe: bool,
    recorder: Recorder,
    art_saved: bool,
    covers: cover::Display,
    serial: u64,
    generation: lookup::Generation,
    pictures: lookup::Pictures,
    fetched: Receiver<lookup::ResultRow>,
    requests: Sender<lookup::Request>,
    refresh: bool,
    pub controls: Sender<usize>,
    rx: Receiver<Option<Sample>>,
    current: Option<Sample>,
    cache: Cache,
    index: Option<usize>,
    pub polls: usize,
    pub received: usize,
}
impl Listener {
    pub fn new(cfg: Config, probe: bool, resume: Resume) -> Self {
        let generation = lookup::Generation::default();
        let (requests, fetched) = lookup::start(&generation);
        let pictures = lookup::Pictures::start(&generation);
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
            let mut qq_tl = qqmusic::Timeline::default();
            let mut qq_active = false;
            let mut empty_polls = 0u8;
            let pending = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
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
                            qq_active = true;
                            s.stabilize(&mut qq_tl, utc_now_ms());
                        } else if qq_active {
                            qq_active = false;
                            qq_tl.reset();
                        }
                        (Some(s), Some(c))
                    }
                    None => {
                        if qq_active {
                            empty_polls += 1;
                            if empty_polls == 6 {
                                manager = None;
                                qq_tl.reset();
                                qq_active = false;
                            }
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
                let desktop = sample
                    .as_ref()
                    .filter(|s| qqmusic::is_desktop(&s.key.0))
                    .map(|s| s.playing);
                if tx.send(sample).is_err() {
                    break;
                }
                match cmd.recv_timeout(Duration::from_millis(500)) {
                    Ok(REFRESH) => pending.store(false, std::sync::atomic::Ordering::Relaxed),
                    Ok(i) => {
                        if let Some(s) = session {
                            event(match i {
                                0 => "上一首",
                                1 => "切换播放状态",
                                _ => "下一首",
                            });
                            if let Some(playing) = desktop {
                                use qqmusic::Control;
                                let action = match i {
                                    0 => Control::Prev,
                                    1 if playing => Control::Pause,
                                    1 => Control::Play,
                                    _ => Control::Next,
                                };
                                if qqmusic::send_control(action) {
                                    continue;
                                }
                            }
                            let result = match i {
                                0 => s.TrySkipPreviousAsync(),
                                1 => s.TryTogglePlayPauseAsync(),
                                _ => s.TrySkipNextAsync(),
                            }
                            .and_then(|a| a.join());
                            if !matches!(result, Ok(true)) {
                                event("播放器未接受控制请求");
                            }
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
            generation,
            pictures,
            requests,
            fetched,
            art_saved: false,
            covers: cover::Display::default(),
            serial: 0,
            refresh: false,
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
        self.generation.set(self.serial);
        self.index = None;
        // 等待新副行期间沿用当前原文和逐字时间，旧请求不得覆盖新选择。
        for line in &mut self.cache.lines {
            line.tr = None;
        }
        if let Some(sample) = &self.current
            && !sample.waiting_handover
            && (mode != "off" || self.cache.lines.is_empty())
        {
            let _ = self
                .requests
                .send(sample.request(self.serial, &self.cfg, false));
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
    pub fn update(&mut self, v: &mut Lyrics) -> bool {
        let mut changed = false;
        while let Ok(next) = self.rx.try_recv() {
            self.polls += 1;
            let Some(mut next) = next else {
                if let Some(old) = self.current.take() {
                    self.generation.set(u64::MAX);
                    event("媒体会话暂时不可用");
                    self.covers
                        .clear(&mut v.cover, &old.key, old.album(&self.cache));
                    self.cache = Cache::default();
                    self.resume.remember(old);
                    self.recorder.finish("none");
                    self.index = None;
                    v.title.clear();
                    v.artist.clear();
                    v.set("等待系统媒体会话", "请打开播放器的系统媒体控件", 0, vec![]);
                    changed = true;
                }
                continue;
            };
            self.received += 1;
            let mut request_track = false;
            if self
                .current
                .as_ref()
                .is_none_or(|old| !same_recording(old, &next))
            {
                self.art_saved = false;
                self.song_offset = 0;
                if let Some(old) = self.current.take() {
                    self.covers
                        .clear(&mut v.cover, &old.key, old.album(&self.cache));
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
                self.serial = self.serial.wrapping_add(1);
                self.generation.set(self.serial);
                event(if next.waiting_handover {
                    "切换歌曲，等待 QQ 音乐更新进度"
                } else if next.timeline.is_some() {
                    "切换歌曲，使用播放器时间轴"
                } else {
                    "切换歌曲，使用本地计时"
                });
                request_track = true;
                v.title = title.clone();
                v.artist = artist.clone();
                v.set(title, artist, 0, vec![]);
                self.index = None;
                changed = true;
            } else if let Some(old) = &self.current {
                if old.playing != next.playing {
                    changed = true
                }
                next.follow(old);
                request_track = old.waiting_handover;
                // 时长补报不改变已发请求的曲目标识，保留首个已知时长。
                if next.key.3 == 0 {
                    next.key.3 = old.key.3;
                }
            }
            if request_track && !next.waiting_handover {
                let _ = self
                    .requests
                    .send(next.request(self.serial, &self.cfg, self.refresh));
                self.refresh = false;
            }
            if let Some(pic) = next.cover.take() {
                changed |= self.covers.accept(
                    &mut v.cover,
                    &next.key,
                    next.album(&self.cache),
                    pic,
                    Some(next.at),
                );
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
                && !next.key.1.trim().is_empty()
            {
                let qualified = self.recorder.seconds() >= 8.;
                self.covers.save(
                    &v.cover,
                    &next.key,
                    art::album(&next.meta),
                    next.at,
                    qualified,
                );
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
            self.current = Some(next);
        }
        let Some(sample) = &self.current else {
            return changed;
        };
        if self.refresh && !sample.waiting_handover {
            self.serial = self.serial.wrapping_add(1);
            self.generation.set(self.serial);
            let _ = self
                .requests
                .send(sample.request(self.serial, &self.cfg, true));
            self.refresh = false
        }
        let ms = display_ms(
            position(sample, Instant::now()),
            self.cfg.offset_ms,
            self.song_offset,
        );
        while let Ok((serial, key, cache, cover)) = self.fetched.try_recv() {
            if serial != self.serial || !same_track(&key, &sample.key) {
                continue;
            }
            // 结果可能晚于 8 秒门槛返回，下一次轮询再补存封面和歌手头像。
            if cache.lines.is_empty() && !self.cache.lines.is_empty() {
                continue;
            }
            self.art_saved = false;
            self.cache = cache;
            self.index = None;
            changed = true;
            if self.cache.lines.first().is_none_or(|line| line.ms > ms) {
                v.set(&sample.key.1, &sample.key.2, 0, vec![]);
            }
            if let Some(pic) = cover {
                self.covers.accept(
                    &mut v.cover,
                    &sample.key,
                    sample.album(&self.cache),
                    pic,
                    None,
                );
            }
            if !album_matches(sample, &self.cache) {
                event("专辑不符，跳过在线备用封面");
                continue;
            }
            if v.cover.is_none()
                && self.cfg.online
                && (self.cfg.show_cover || self.cfg.stats_enabled && self.cfg.stats_images)
                && let Some(url) = &self.cache.cover
            {
                let _ = self.pictures.requests.send((serial, url.clone()));
            }
        }
        while let Ok((serial, url, pic)) = self.pictures.results.try_recv() {
            if serial == self.serial
                && self.cache.cover.as_ref() == Some(&url)
                && album_matches(sample, &self.cache)
            {
                changed |= self.covers.accept(
                    &mut v.cover,
                    &sample.key,
                    sample.album(&self.cache),
                    pic,
                    None,
                );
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
        changed
    }
}
fn album_matches(sample: &Sample, cache: &Cache) -> bool {
    art::album(&sample.meta)
        .zip(cache.album.as_deref())
        .is_none_or(|(a, b)| lyrics::norm(a) == lyrics::norm(b))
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
    check_sessions();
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
fn check_sessions() {
    // 启动器在播放，音乐暂停，或两者同时播放。来源和封面必须始终来自同一首歌。
    let choose = |items: &[(bool, &str, &str, &str, &str)]| {
        let all = items
            .iter()
            .enumerate()
            .map(|(i, &(active, id, ..))| (active, id.to_owned(), i))
            .collect();
        select_session(all, |&i, id| {
            let (playing, _, title, artist, ty) = items[i];
            if ty == "error" {
                return Err(windows::core::Error::empty());
            }
            Ok((
                Sample {
                    key: (id, title.into(), artist.into(), 0),
                    playing,
                    meta: Segment {
                        ty: ty.into(),
                        ..Default::default()
                    },
                    cover: None,
                    position: None,
                    timeline: None,
                    raw_reading: None,
                    waiting_handover: false,
                    at: Instant::now(),
                },
                i,
            ))
        })
        .map(|(_, id, props)| {
            assert_eq!(id, props);
            id
        })
    };
    let page = (
        true,
        "hypergryph.launcher",
        "index.html#?lang=zh-cn&app_code=test",
        "",
        "music",
    );
    let paused = (false, "cloudmusic.exe", "夜空", "歌手", "music");
    let track = (true, "QQMusic", "清晨", "", "music");
    let web = (true, "web", "正常歌曲", "歌手", "music");
    assert_eq!(choose(&[page]), None);
    assert_eq!(choose(&[page, paused]), Some(1));
    assert_eq!(choose(&[page, track]), Some(1));
    assert_eq!(choose(&[web, track]), Some(1));
    assert_eq!(choose(&[paused, web]), Some(1));
    for bad in [
        (true, "Spotify", "INDEX.HTML?launch=1", "作者", "music"),
        (
            true,
            "Spotify",
            "https://example.org/player",
            "作者",
            "music",
        ),
        (true, "Spotify", "短片", "作者", "video"),
        (true, "Spotify", " ", "作者", "music"),
        (true, "Spotify", "", "", "error"),
    ] {
        assert_eq!(choose(&[bad, paused]), Some(1));
    }
}
fn position(s: &Sample, now: Instant) -> u64 {
    if s.waiting_handover {
        return 0;
    }
    s.position.unwrap_or_default()
        + if s.playing {
            now.saturating_duration_since(s.at).as_millis() as u64
        } else {
            0
        }
}
// 本地诊断只记录已知播放器名称和匹配关系，不输出歌名、来源 ID 或图片。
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
    let a = art::read(&art::track_key(&s.key.1, &s.key.2, art::album(&s.meta)));
    let delta = a.as_ref().zip(s.cover.as_ref()).map(|(cache, pic)| {
        let rgb = cache
            .chunks_exact(4)
            .zip(pic.chunks_exact(4))
            .map(|(a, b)| (0..3).map(|i| a[i].abs_diff(b[i]) as usize).sum::<usize>())
            .sum::<usize>();
        rgb as f64 / (art::SIZE * art::SIZE * 3) as f64
    });
    let status = serde_json::json!({
        "player":crate::stats::music_player(&s.key.0),
        "playing":s.playing,"player_image":s.cover.is_some(),
        "player_usable":s.cover.as_deref().is_some_and(art::usable),
        "cache":a.is_some(),"same":a.is_some() && a==s.cover,
        "mean_rgb_delta":delta,"timeline":s.timeline.is_some()
    });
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
    let (photos, images) = mpsc::channel();
    let mut listener = Listener {
        resume: Resume::default(),
        song_offset: 0,
        recorder: Recorder::new(false),
        cfg: Config::default(),
        probe: true,
        generation: lookup::Generation::default(),
        pictures: lookup::Pictures {
            requests: mpsc::channel().0,
            results: images,
        },
        requests,
        fetched,
        art_saved: false,
        covers: Default::default(),
        serial: 0,
        refresh: false,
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
            meta: Segment::default(),
            position: None,
            timeline: None,
            raw_reading: None,
            waiting_handover: false,
            playing: false,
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
            ))
            .unwrap()
    };
    play(&a, Some(img(1)));
    listener.update(&mut v);
    play(&b, Some(img(1)));
    fetch(2, &b, 1);
    photos.send((1, "older".into(), img(5))).unwrap();
    listener.update(&mut v);
    assert!(v.cover.is_none());
    play(&b, Some(vec![255; (art::SIZE * art::SIZE * 4) as usize]));
    listener.update(&mut v);
    assert!(v.cover.is_none());
    // 同 URL 旧代的下载、同代旧 URL 的下载都不能抢先覆盖新图。
    listener.cache.cover = Some("new".into());
    photos.send((1, "new".into(), img(4))).unwrap();
    photos.send((2, "older".into(), img(5))).unwrap();
    listener.update(&mut v);
    assert!(v.cover.is_none());
    photos.send((2, "new".into(), img(2))).unwrap();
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
        .send((initial, a.clone(), data("译文"), None))
        .unwrap();
    listener.update(&mut v);
    assert_eq!((&*v.text, &*v.sub, v.elapsed), ("原文", "译文", 1350));
    listener.set_second_line("romaji");
    let lookup::Request {
        serial: id,
        config: cfg,
        force,
        ..
    } = work.try_recv().unwrap();
    assert!(cfg.second_line == "romaji" && !force);
    results.send((id, a.clone(), data("romaji"), None)).unwrap();
    results
        .send((initial, a.clone(), data("旧结果"), None))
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
    let id = work.try_recv().unwrap().serial;
    results.send((id, a.clone(), data("译文"), None)).unwrap();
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
    results.send((id, a.clone(), split, None)).unwrap();
    listener.update(&mut v);
    assert_eq!((&*v.text, &*v.sub), ("燕子", "回家"));
    listener.current.as_mut().unwrap().position = Some(89000);
    listener.update(&mut v);
    assert_eq!(v.text, "回家");
    assert_eq!(v.words, [(50, 280, 3), (280, 690, 6)]);
    listener.current.as_mut().unwrap().position = Some(87000);

    // 将切歌交接贯穿到搜词队列，旧时长不能参与匹配，新时长到达只发一次。
    while work.try_recv().is_ok() {}
    let mut tl = qqmusic::Timeline::default();
    let mut publish = |title: &str, album: &str, sec: u64, pos: u64, dur: u64, stamp: u64| {
        let mut s = Sample {
            key: ("Tencent.QQMusic".into(), title.into(), "Singer".into(), dur),
            meta: Segment {
                al: album.into(),
                tn: 2,
                ..Default::default()
            },
            at: at + Duration::from_secs(sec),
            cover: None,
            playing: true,
            position: None,
            timeline: None,
            waiting_handover: false,
            raw_reading: Some(qqmusic::Reading {
                pos_ms: pos,
                dur_ms: dur * 1000,
                updated_utc_ms: stamp,
                updated_raw: stamp as i64,
            }),
        };
        s.stabilize(&mut tl, 100000 + sec * 1000);
        tx.send(Some(s)).unwrap();
    };
    publish("First", "Single", 0, 95000, 180, 100000);
    listener.update(&mut v);
    assert_eq!(work.try_recv().unwrap().key.3, 180);
    publish("Next", "Album", 1, 95000, 180, 100000);
    listener.update(&mut v);
    assert_eq!(v.title, "Next");
    assert!(work.try_recv().is_err());
    assert_eq!(listener.position_ms(), Some(0));
    publish("Next", "Album", 2, 500, 240, 102000);
    publish("Next", "Album", 3, 1500, 240, 103000);
    listener.update(&mut v);
    let req = work.try_recv().unwrap();
    assert_eq!(req.key.3, 240);
    assert_eq!(req.hint.album, "Album");
    assert_eq!(req.hint.track_number, 2);
    assert!(work.try_recv().is_err());
    publish("Next", "Live", 4, 1500, 240, 103000);
    listener.update(&mut v);
    assert!(work.try_recv().is_err());
    publish("Next", "Live", 8, 1500, 240, 103000);
    listener.update(&mut v);
    let expired = work.try_recv().unwrap();
    assert_eq!(expired.key.3, 0);
    assert_eq!(expired.hint.album, "Live");
    let mut resume = listener.into_resume();
    let sample = |key: &Key, secs| Sample {
        key: key.clone(),
        position: None,
        playing: true,
        at: at + Duration::from_secs(secs),
        meta: Segment::default(),
        timeline: None,
        raw_reading: None,
        waiting_handover: false,
        cover: None,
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
