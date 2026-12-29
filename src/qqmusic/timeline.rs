//! QQ 音乐 SMTC 时间轴。来自 PoseidonLi0514 的 PR #2，原实现参考 AFMediaBar QQMusicTrackTimeline / Monitor。
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
const HANDOVER_MS: u64 = 3000;
const STALE_PRE_PAUSE_MS: u64 = 750;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reading {
    pub pos_ms: u64,
    pub dur_ms: u64,
    pub updated_utc_ms: u64,
    pub updated_raw: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Recording {
    title: String,
    artist: String,
    album: String,
    track_number: i32,
}

#[derive(Clone, Copy, Debug)]
struct ObservedPlayback {
    playing: bool,
    pos_ms: u64,
    dur_ms: u64,
    updated_utc_ms: u64,
}

pub struct Timeline {
    selected: Recording,
    previous: Option<Reading>,
    current: Option<Reading>,
    pending_duration: Option<(Reading, Instant, Instant)>,

    recent_tracks: VecDeque<(Recording, Reading)>,
    parked_during_handover: Vec<Reading>,
    track_changed_at: Instant,
    // 播放状态防抖（暂停回跳、恢复滞后、百分之一秒重打时间戳微抖动）
    last_raw: Option<Reading>,
    last_published: Option<ObservedPlayback>,
    last_observed_pause_utc_ms: u64,
    waiting_for_resume: bool,
    active: bool,
}

impl Default for Timeline {
    fn default() -> Self {
        Self {
            selected: Recording::default(),
            previous: None,
            current: None,
            pending_duration: None,

            recent_tracks: VecDeque::new(),
            parked_during_handover: Vec::new(),
            track_changed_at: Instant::now(),
            last_raw: None,
            last_published: None,
            last_observed_pause_utc_ms: 0,
            waiting_for_resume: false,
            active: false,
        }
    }
}

fn same_duration(a: Reading, b: Reading) -> bool {
    a.dur_ms.abs_diff(b.dur_ms) < 100
}

fn continues_clock(prev: Reading, next: Reading) -> bool {
    let elapsed_ms = next.updated_utc_ms.saturating_sub(prev.updated_utc_ms) as i64;
    let movement_ms = next.pos_ms as i64 - prev.pos_ms as i64;
    movement_ms >= -1000 && movement_ms <= elapsed_ms * 2 + 1000
}

fn project_ms(base: ObservedPlayback, target_utc_ms: u64) -> u64 {
    if base.dur_ms == 0 {
        return 0;
    }
    let pos = if base.playing && base.updated_utc_ms > 0 {
        base.pos_ms
            .saturating_add(target_utc_ms.saturating_sub(base.updated_utc_ms))
    } else {
        base.pos_ms
    };
    pos.min(base.dur_ms)
}

impl Timeline {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    fn is_different_edition(&self, album: &str, track_number: i32) -> bool {
        let a = self.selected.album.trim();
        let b = album.trim();
        (!a.is_empty() && !b.is_empty() && !a.eq_ignore_ascii_case(b))
            || (self.selected.track_number > 0
                && track_number > 0
                && self.selected.track_number != track_number)
    }

    /// 切歌交接期：已有上一首时钟，但尚未观测到新歌的有效时间轴。
    pub fn waiting_for_track(&self, now: Instant) -> bool {
        self.active
            && self.previous.is_some()
            && self.current.is_none()
            && now.saturating_duration_since(self.track_changed_at)
                < Duration::from_millis(HANDOVER_MS)
    }

    /// 选中曲目；标题、歌手或版本（专辑/曲目号）变化时进入切歌交接保护。
    pub fn select(
        &mut self,
        title: &str,
        artist: &str,
        album: &str,
        track_number: i32,
        now: Instant,
    ) -> bool {
        let changed = !self.active
            || self.selected.title != title
            || self.selected.artist != artist
            || self.is_different_edition(album, track_number);
        if changed {
            if self.active
                && let Some(outgoing) = self.current.take()
            {
                let owner = self.selected.clone();
                self.recent_tracks.retain(|(o, _)| o != &owner);
                self.recent_tracks.push_back((owner, outgoing));
                while self.recent_tracks.len() > 16 {
                    self.recent_tracks.pop_front();
                }
                self.previous = Some(outgoing);
            }
            self.parked_during_handover.clear();
            self.track_changed_at = now;

            // 若切歌前短时间内已观测到待确认的新时长，可直接承接。
            self.current = self.pending_duration.take().and_then(|(r, _, last_seen)| {
                (now.saturating_duration_since(last_seen) <= Duration::from_millis(HANDOVER_MS))
                    .then_some(r)
            });
            self.selected = Recording {
                title: title.into(),
                artist: artist.into(),
                album: album.trim().into(),
                track_number: track_number.max(0),
            };
            self.last_raw = None;
            self.last_published = None;
            self.last_observed_pause_utc_ms = 0;
            self.waiting_for_resume = false;
            self.active = true;
            return true;
        }
        if self.selected.album.is_empty() && !album.trim().is_empty() {
            self.selected.album = album.trim().into();
        }
        if self.selected.track_number == 0 && track_number > 0 {
            self.selected.track_number = track_number;
        }
        false
    }

    fn is_earlier_recording(&mut self, reading: Reading, now: Instant) -> bool {
        if let Some(known) = self.current.or(self.previous)
            && reading.updated_utc_ms < known.updated_utc_ms
        {
            return true;
        }
        let switching = now.saturating_duration_since(self.track_changed_at)
            < Duration::from_millis(HANDOVER_MS);
        let same_length = self.current.is_some_and(|c| same_duration(c, reading));
        for (owner, clock) in &self.recent_tracks {
            if owner == &self.selected || !same_duration(*clock, reading) {
                continue;
            }
            if reading == *clock {
                return true;
            }
            if reading.pos_ms.abs_diff(clock.pos_ms) >= 1000
                || (same_length && self.current.is_some_and(|c| continues_clock(c, reading)))
            {
                continue;
            }
            if switching
                && clock.pos_ms > HANDOVER_MS
                && reading.updated_utc_ms > clock.updated_utc_ms
                && !self.parked_during_handover.contains(clock)
            {
                self.parked_during_handover.push(*clock);
            }
            if self.parked_during_handover.contains(clock) {
                return true;
            }
            if Some(*clock) != self.previous && (switching || (!same_length && clock.pos_ms > 1000))
            {
                return true;
            }
        }
        false
    }

    /// 过滤切歌残留/旧时钟，返回当前曲目可信的原始时钟。
    fn observe(&mut self, reading: Reading, now: Instant) -> Option<Reading> {
        if reading.dur_ms == 0
            || (reading.updated_utc_ms == 0 && (self.current.is_some() || self.previous.is_some()))
        {
            return self.current;
        }
        // 切回暂停过的同一首歌时允许认领它的精确旧时钟
        if self.current.is_none()
            && self
                .recent_tracks
                .iter()
                .any(|(o, c)| o == &self.selected && *c == reading)
        {
            self.current = Some(reading);
            return self.current;
        }
        if self.is_earlier_recording(reading, now) {
            return self.current;
        }
        let switching = now.saturating_duration_since(self.track_changed_at)
            < Duration::from_millis(HANDOVER_MS);
        let Some(current) = self.current else {
            if let Some(prev) = self.previous
                && same_duration(prev, reading)
                && (reading == prev
                    || reading.updated_utc_ms < prev.updated_utc_ms
                    || (switching && continues_clock(prev, reading)))
            {
                return None;
            }
            self.current = Some(reading);
            return self.current;
        };

        if same_duration(current, reading) {
            if let Some(prev) = self.previous
                && same_duration(prev, reading)
                && switching
                && continues_clock(prev, reading)
                && !continues_clock(current, reading)
            {
                return self.current;
            }
            if let Some((cand, _, last_seen)) = self.pending_duration
                && (now.saturating_duration_since(last_seen) > Duration::from_millis(HANDOVER_MS)
                    || reading.updated_utc_ms > cand.updated_utc_ms)
            {
                self.pending_duration = None;
            }
            if reading.updated_utc_ms > current.updated_utc_ms {
                self.current = Some(Reading {
                    dur_ms: current.dur_ms,
                    ..reading
                });
            }
            return self.current;
        }

        if let Some(old) = self.previous
            && same_duration(old, reading)
            && (reading.updated_utc_ms <= current.updated_utc_ms || continues_clock(old, reading))
        {
            return self.current;
        }

        if reading.updated_utc_ms <= current.updated_utc_ms {
            return self.current;
        }
        match self.pending_duration {
            Some((pending, since, _)) if same_duration(pending, reading) => {
                if now.saturating_duration_since(since) >= Duration::from_millis(HANDOVER_MS) {
                    self.previous = Some(current);
                    self.current = Some(reading);
                    self.pending_duration = None;
                } else {
                    self.pending_duration = Some((reading, since, now));
                }
            }
            _ => {
                self.pending_duration = Some((reading, now, now));
            }
        }
        self.current
    }

    /// 结合播放/暂停状态与当前 UTC 毫秒，抑制暂停回跳、恢复滞后与百分之一秒重打时间戳抖动。
    /// 返回 `(显示毫秒, 总时长毫秒)`。
    pub fn resolve(
        &mut self,
        raw: Option<Reading>,
        playing: bool,
        now: Instant,
        now_utc_ms: u64,
    ) -> Option<(u64, u64)> {
        let accepted = raw.and_then(|r| self.observe(r, now))?;
        let Some(before) = self.last_published else {
            if !playing {
                self.last_observed_pause_utc_ms = now_utc_ms;
            }
            self.last_raw = Some(accepted);
            let pos = if playing && accepted.updated_utc_ms > 0 {
                accepted
                    .pos_ms
                    .saturating_add(now_utc_ms.saturating_sub(accepted.updated_utc_ms))
                    .min(accepted.dur_ms)
            } else {
                accepted.pos_ms.min(accepted.dur_ms)
            };
            self.last_published = Some(ObservedPlayback {
                playing,
                pos_ms: accepted.pos_ms.min(accepted.dur_ms),
                dur_ms: accepted.dur_ms,
                updated_utc_ms: accepted.updated_utc_ms,
            });
            return Some((pos, accepted.dur_ms));
        };

        let was_playing = before.playing;
        let state_changed = playing != was_playing;
        if !playing {
            self.last_observed_pause_utc_ms = now_utc_ms;
            self.waiting_for_resume = false;
        } else if state_changed && self.last_observed_pause_utc_ms == 0 {
            self.last_observed_pause_utc_ms = before.updated_utc_ms;
        }

        // 暂停后收到多拍过期心跳，不得把暂停锚点拉回旧位置
        if !was_playing
            && before.dur_ms > 0
            && before
                .updated_utc_ms
                .saturating_sub(accepted.updated_utc_ms)
                > STALE_PRE_PAUSE_MS
        {
            self.waiting_for_resume = playing;
            let anchored = ObservedPlayback {
                playing,
                pos_ms: before.pos_ms,
                dur_ms: before.dur_ms,
                updated_utc_ms: if playing {
                    now_utc_ms
                } else {
                    before.updated_utc_ms
                },
            };
            self.last_published = Some(anchored);
            return Some((project_ms(anchored, now_utc_ms), anchored.dur_ms));
        }

        let mut moved = false;
        if accepted.dur_ms > 0
            && self
                .last_raw
                .is_none_or(|last| accepted.updated_utc_ms >= last.updated_utc_ms)
        {
            moved = self.last_raw.is_none_or(|prev| {
                prev.pos_ms != accepted.pos_ms || prev.dur_ms != accepted.dur_ms
            });
            self.last_raw = Some(accepted);
        }

        // 恢复播放后收到新时间戳：直接采纳
        if playing
            && accepted.dur_ms > 0
            && accepted.updated_utc_ms > self.last_observed_pause_utc_ms
            && (state_changed || self.waiting_for_resume)
        {
            self.waiting_for_resume = false;
            let next = ObservedPlayback {
                playing: true,
                pos_ms: accepted.pos_ms.min(accepted.dur_ms),
                dur_ms: accepted.dur_ms,
                updated_utc_ms: accepted.updated_utc_ms,
            };
            self.last_published = Some(next);
            return Some((project_ms(next, now_utc_ms), next.dur_ms));
        }

        if moved {
            // 恢复播放瞬间仍上报暂停前时间戳：保持冻结位置向前推演直到新时间戳到来
            if playing && accepted.updated_utc_ms <= self.last_observed_pause_utc_ms {
                let next = if state_changed || before.dur_ms == 0 || before.updated_utc_ms == 0 {
                    self.waiting_for_resume = true;
                    ObservedPlayback {
                        playing: true,
                        pos_ms: accepted.pos_ms.min(accepted.dur_ms),
                        dur_ms: accepted.dur_ms,
                        updated_utc_ms: now_utc_ms,
                    }
                } else {
                    ObservedPlayback {
                        playing: true,
                        ..before
                    }
                };
                self.last_published = Some(next);
                return Some((project_ms(next, now_utc_ms), next.dur_ms));
            }

            // Playing -> Paused 时若 SMTC 时间戳已滞后 >750ms，向前推算冻结位置而非倒退
            if !playing
                && was_playing
                && state_changed
                && accepted.dur_ms > 0
                && accepted.updated_utc_ms > 0
                && now_utc_ms.saturating_sub(accepted.updated_utc_ms) > STALE_PRE_PAUSE_MS
            {
                let frozen = if accepted.updated_utc_ms > before.updated_utc_ms {
                    project_ms(
                        ObservedPlayback {
                            playing: true,
                            pos_ms: accepted.pos_ms,
                            dur_ms: accepted.dur_ms,
                            updated_utc_ms: accepted.updated_utc_ms,
                        },
                        now_utc_ms,
                    )
                } else {
                    project_ms(before, now_utc_ms)
                };
                let next = ObservedPlayback {
                    playing: false,
                    pos_ms: frozen,
                    dur_ms: accepted.dur_ms,
                    updated_utc_ms: now_utc_ms,
                };
                self.last_published = Some(next);
                return Some((frozen, next.dur_ms));
            }

            // 连续播放中百分之一秒重打时间戳抖动：防止歌词向后跨行回退
            if was_playing
                && playing
                && before.updated_utc_ms > 0
                && accepted.updated_utc_ms > before.updated_utc_ms
                && accepted.updated_utc_ms <= now_utc_ms
                && before.dur_ms == accepted.dur_ms
            {
                let projected = project_ms(before, accepted.updated_utc_ms);
                let lag = projected as i64 - accepted.pos_ms as i64;
                // 近似重复帧（位置几乎不变但时间戳更新）：沿用旧锚点
                if lag > 200 && accepted.pos_ms.abs_diff(before.pos_ms) <= 40 {
                    return Some((project_ms(before, now_utc_ms), before.dur_ms));
                }
                if lag > 0 && lag <= 60 {
                    let next = ObservedPlayback {
                        playing: true,
                        pos_ms: projected,
                        dur_ms: accepted.dur_ms,
                        updated_utc_ms: accepted.updated_utc_ms,
                    };
                    self.last_published = Some(next);
                    return Some((project_ms(next, now_utc_ms), next.dur_ms));
                }
            }

            let next = ObservedPlayback {
                playing,
                pos_ms: accepted.pos_ms.min(accepted.dur_ms),
                dur_ms: accepted.dur_ms,
                updated_utc_ms: accepted.updated_utc_ms,
            };
            self.last_published = Some(next);
            return Some((project_ms(next, now_utc_ms), next.dur_ms));
        }

        if state_changed {
            self.waiting_for_resume = playing;
            let pos = project_ms(before, now_utc_ms);
            let next = ObservedPlayback {
                playing,
                pos_ms: pos,
                dur_ms: before.dur_ms,
                updated_utc_ms: now_utc_ms,
            };
            self.last_published = Some(next);
            return Some((pos, next.dur_ms));
        }

        Some((project_ms(before, now_utc_ms), before.dur_ms))
    }
}

pub(super) fn check() {
    // SMTC 切歌交接防串台 + 暂停防回跳 + 百分之一秒微抖动平滑
    let mut tl = Timeline::default();
    let t0 = Instant::now();
    assert!(tl.select("SongA", "Singer", "Album1", 1, t0));
    let r_a = Reading {
        pos_ms: 195_000,
        dur_ms: 200_000,
        updated_utc_ms: 1_000_000,
        updated_raw: 1,
    };
    assert_eq!(
        tl.resolve(Some(r_a), true, t0, 1_000_500),
        Some((195_500, 200_000))
    );

    // 切歌到 SongB：标题先变，SMTC 仍延迟回报 SongA 残留时钟，应拦截并保持等待
    let t1 = t0 + Duration::from_millis(800);
    assert!(tl.select("SongB", "Singer", "Album2", 2, t1));
    assert!(tl.waiting_for_track(t1));
    let stale_a = Reading {
        pos_ms: 196_000,
        dur_ms: 200_000,
        updated_utc_ms: 1_001_000,
        updated_raw: 2,
    };
    assert_eq!(tl.resolve(Some(stale_a), true, t1, 1_001_300), None);
    assert!(tl.waiting_for_track(t1));

    // 新歌时钟到达：立刻解锁
    let t2 = t0 + Duration::from_millis(1400);
    let r_b = Reading {
        pos_ms: 500,
        dur_ms: 240_000,
        updated_utc_ms: 1_001_800,
        updated_raw: 3,
    };
    assert_eq!(
        tl.resolve(Some(r_b), true, t2, 1_001_900),
        Some((600, 240_000))
    );
    assert!(!tl.waiting_for_track(t2));

    // 连续播放中百分之一秒微回退（lag = 40ms <= 60ms）：不倒退
    let t3 = t0 + Duration::from_millis(2400);
    let jitter_b = Reading {
        pos_ms: 1_460,
        dur_ms: 240_000,
        updated_utc_ms: 1_002_800,
        updated_raw: 4,
    };
    assert_eq!(
        tl.resolve(Some(jitter_b), true, t3, 1_002_800),
        Some((1_500, 240_000))
    );

    // 暂停瞬间收到滞后 >750ms 的旧读数：冻结在当前推演位置而非回退到旧值
    let t4 = t0 + Duration::from_millis(4400);
    let stale_pause = Reading {
        pos_ms: 2_000,
        dur_ms: 240_000,
        updated_utc_ms: 1_003_300,
        updated_raw: 5,
    };
    assert_eq!(
        tl.resolve(Some(stale_pause), false, t4, 1_004_800),
        Some((3_500, 240_000))
    );
    // 恢复时播放器尚未发布新时间戳，不能跳回暂停前的位置。
    let t5 = t4 + Duration::from_secs(2);
    assert_eq!(
        tl.resolve(Some(stale_pause), true, t5, 1_006_800),
        Some((3500, 240000))
    );
    assert!(!tl.select("SongB", "Singer", "", 0, t5));
    assert!(tl.select("SongB", "Singer", "Deluxe", 2, t5));
    assert!(tl.waiting_for_track(t5));
    assert!(!tl.waiting_for_track(t5 + Duration::from_secs(3)));
    assert!(tl.select("SongB", "Singer", "Deluxe", 3, t5));
    tl.reset();
    assert!(!tl.waiting_for_track(t5));
}
