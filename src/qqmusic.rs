//! QQ 音乐专项适配：SMTC 时间轴稳态与切歌防串台、原生命令行控制、UIA 进度跳转、
//! 桌面端曲库精准搜索以及 QRC 逐字歌词 3DES 解密与解析。
use crate::{
    config::{Config, wide},
    lyrics::{self, Cache, Key, Line, Row, TrackHint, Word},
    net::{escape, post, post_json, query},
};
use std::{
    collections::VecDeque,
    ffi::c_void,
    path::PathBuf,
    ptr::null,
    time::{Duration, Instant},
};

pub const DESKTOP_ID: &str = "Tencent.QQMusic";
const HANDOVER_MS: u64 = 3000;
const STALE_PRE_PAUSE_MS: u64 = 750;
const QRC_KEY: &[u8; 24] = b"!@#)(*$%123ZXC!@!@#)(NHL";

const ID_FRAGMENTS: &[&str] = &[
    "qqmusic",
    "y.qq.com",
    "music.qq.com",
    "difmhklfbejcgiocghhcofgeaoljlecj",
];

pub fn is_qqmusic(source_id: &str) -> bool {
    let id = source_id.to_ascii_lowercase();
    ID_FRAGMENTS.iter().any(|f| id.contains(f))
}

pub fn is_desktop(source_id: &str) -> bool {
    source_id.eq_ignore_ascii_case(DESKTOP_ID)
        || source_id.to_ascii_lowercase().contains("qqmusic.exe")
}

// ============================================================================
// 1. SMTC 时间轴稳态与切歌交接（移植自 AFMediaBar QQMusicTrackTimeline / Monitor）
// ============================================================================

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
    replaced_before_title: Option<Reading>,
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
            replaced_before_title: None,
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

    pub fn is_different_edition(&self, album: &str, track_number: i32) -> bool {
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
            self.replaced_before_title = None;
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
    pub fn observe(&mut self, reading: Reading, now: Instant) -> Option<Reading> {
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
                    self.replaced_before_title = Some(current);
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
    /// 返回 `(显示毫秒, 总时长毫秒, 是否产生新锚点)`。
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

    /// 主动跳转（seek）后立即更新本地锚点，等待下一次真实 SMTC 读回。
    pub fn apply_seek(&mut self, target_ms: u64, dur_ms: u64, playing: bool, now_utc_ms: u64) {
        let clamped = target_ms.min(dur_ms);
        let reading = Reading {
            pos_ms: clamped,
            dur_ms,
            updated_utc_ms: now_utc_ms,
            updated_raw: 0,
        };
        self.current = Some(reading);
        self.last_raw = Some(reading);
        self.waiting_for_resume = false;
        self.last_published = Some(ObservedPlayback {
            playing,
            pos_ms: clamped,
            dur_ms,
            updated_utc_ms: now_utc_ms,
        });
    }
}

// ============================================================================
// 2. QRC 3DES-ECB 解密与解析（零外部加密依赖，兼容腾讯修改版 S-box / 密钥调度）
// ============================================================================

const IP: [u8; 64] = [
    58, 50, 42, 34, 26, 18, 10, 2, 60, 52, 44, 36, 28, 20, 12, 4, 62, 54, 46, 38, 30, 22, 14, 6,
    64, 56, 48, 40, 32, 24, 16, 8, 57, 49, 41, 33, 25, 17, 9, 1, 59, 51, 43, 35, 27, 19, 11, 3, 61,
    53, 45, 37, 29, 21, 13, 5, 63, 55, 47, 39, 31, 23, 15, 7,
];
const FP: [u8; 64] = [
    40, 8, 48, 16, 56, 24, 64, 32, 39, 7, 47, 15, 55, 23, 63, 31, 38, 6, 46, 14, 54, 22, 62, 30,
    37, 5, 45, 13, 53, 21, 61, 29, 36, 4, 44, 12, 52, 20, 60, 28, 35, 3, 43, 11, 51, 19, 59, 27,
    34, 2, 42, 10, 50, 18, 58, 26, 33, 1, 41, 9, 49, 17, 57, 25,
];
const E: [u8; 48] = [
    32, 1, 2, 3, 4, 5, 4, 5, 6, 7, 8, 9, 8, 9, 10, 11, 12, 13, 12, 13, 14, 15, 16, 17, 16, 17, 18,
    19, 20, 21, 20, 21, 22, 23, 24, 25, 24, 25, 26, 27, 28, 29, 28, 29, 30, 31, 32, 1,
];
const P: [u8; 32] = [
    16, 7, 20, 21, 29, 12, 28, 17, 1, 15, 23, 26, 5, 18, 31, 10, 2, 8, 24, 14, 32, 27, 3, 9, 19,
    13, 30, 6, 22, 11, 4, 25,
];
const PC1: [u8; 56] = [
    57, 49, 41, 33, 25, 17, 9, 1, 58, 50, 42, 34, 26, 18, 10, 2, 59, 51, 43, 35, 27, 19, 11, 3, 60,
    52, 44, 36, 63, 55, 47, 39, 31, 23, 15, 7, 62, 54, 46, 38, 30, 22, 14, 6, 61, 53, 45, 37, 29,
    21, 13, 5, 28, 20, 12, 4,
];
const PC2: [u8; 48] = [
    14, 17, 11, 24, 1, 5, 3, 28, 15, 6, 21, 10, 23, 19, 12, 4, 26, 8, 16, 7, 27, 20, 13, 2, 41, 52,
    31, 37, 47, 55, 30, 40, 51, 45, 33, 48, 44, 49, 39, 56, 34, 53, 46, 42, 50, 36, 29, 32,
];
const SHIFTS: [u32; 16] = [1, 1, 2, 2, 2, 2, 2, 2, 1, 2, 2, 2, 2, 2, 2, 1];
// 注意：QQ 音乐 QRC 历史实现中 S2[1][7] = 15 (原 14)、S4[3][5] = 10 (原 1)。
const SBOX: [[[u8; 16]; 4]; 8] = [
    [
        [14, 4, 13, 1, 2, 15, 11, 8, 3, 10, 6, 12, 5, 9, 0, 7],
        [0, 15, 7, 4, 14, 2, 13, 1, 10, 6, 12, 11, 9, 5, 3, 8],
        [4, 1, 14, 8, 13, 6, 2, 11, 15, 12, 9, 7, 3, 10, 5, 0],
        [15, 12, 8, 2, 4, 9, 1, 7, 5, 11, 3, 14, 10, 0, 6, 13],
    ],
    [
        [15, 1, 8, 14, 6, 11, 3, 4, 9, 7, 2, 13, 12, 0, 5, 10],
        [3, 13, 4, 7, 15, 2, 8, 15, 12, 0, 1, 10, 6, 9, 11, 5],
        [0, 14, 7, 11, 10, 4, 13, 1, 5, 8, 12, 6, 9, 3, 2, 15],
        [13, 8, 10, 1, 3, 15, 4, 2, 11, 6, 7, 12, 0, 5, 14, 9],
    ],
    [
        [10, 0, 9, 14, 6, 3, 15, 5, 1, 13, 12, 7, 11, 4, 2, 8],
        [13, 7, 0, 9, 3, 4, 6, 10, 2, 8, 5, 14, 12, 11, 15, 1],
        [13, 6, 4, 9, 8, 15, 3, 0, 11, 1, 2, 12, 5, 10, 14, 7],
        [1, 10, 13, 0, 6, 9, 8, 7, 4, 15, 14, 3, 11, 5, 2, 12],
    ],
    [
        [7, 13, 14, 3, 0, 6, 9, 10, 1, 2, 8, 5, 11, 12, 4, 15],
        [13, 8, 11, 5, 6, 15, 0, 3, 4, 7, 2, 12, 1, 10, 14, 9],
        [10, 6, 9, 0, 12, 11, 7, 13, 15, 1, 3, 14, 5, 2, 8, 4],
        [3, 15, 0, 6, 10, 10, 13, 8, 9, 4, 5, 11, 12, 7, 2, 14],
    ],
    [
        [2, 12, 4, 1, 7, 10, 11, 6, 8, 5, 3, 15, 13, 0, 14, 9],
        [14, 11, 2, 12, 4, 7, 13, 1, 5, 0, 15, 10, 3, 9, 8, 6],
        [4, 2, 1, 11, 10, 13, 7, 8, 15, 9, 12, 5, 6, 3, 0, 14],
        [11, 8, 12, 7, 1, 14, 2, 13, 6, 15, 0, 9, 10, 4, 5, 3],
    ],
    [
        [12, 1, 10, 15, 9, 2, 6, 8, 0, 13, 3, 4, 14, 7, 5, 11],
        [10, 15, 4, 2, 7, 12, 9, 5, 6, 1, 13, 14, 0, 11, 3, 8],
        [9, 14, 15, 5, 2, 8, 12, 3, 7, 0, 4, 10, 1, 13, 11, 6],
        [4, 3, 2, 12, 9, 5, 15, 10, 11, 14, 1, 7, 6, 0, 8, 13],
    ],
    [
        [4, 11, 2, 14, 15, 0, 8, 13, 3, 12, 9, 7, 5, 10, 6, 1],
        [13, 0, 11, 7, 4, 9, 1, 10, 14, 3, 5, 12, 2, 15, 8, 6],
        [1, 4, 11, 13, 12, 3, 7, 14, 10, 15, 6, 8, 0, 5, 9, 2],
        [6, 11, 13, 8, 1, 4, 10, 7, 9, 5, 0, 15, 14, 2, 3, 12],
    ],
    [
        [13, 2, 8, 4, 6, 15, 11, 1, 10, 9, 3, 14, 5, 0, 12, 7],
        [1, 15, 13, 8, 10, 3, 7, 4, 12, 5, 6, 11, 0, 14, 9, 2],
        [7, 11, 4, 1, 9, 12, 14, 2, 0, 6, 10, 13, 15, 3, 5, 8],
        [2, 1, 14, 7, 4, 10, 8, 13, 15, 12, 9, 0, 3, 5, 6, 11],
    ],
];

fn swap4(b: [u8; 8]) -> [u8; 8] {
    [b[3], b[2], b[1], b[0], b[7], b[6], b[5], b[4]]
}

fn perm(val: u64, table: &[u8], nbits: u32) -> u64 {
    let mut out = 0u64;
    for &p in table {
        out = (out << 1) | ((val >> (nbits - p as u32)) & 1);
    }
    out
}

fn qq_subkeys(key8: [u8; 8]) -> [u64; 16] {
    let k56 = perm(u64::from_be_bytes(swap4(key8)), &PC1, 64);
    let mut c = (((k56 >> 28) & 0x0fff_ffff) as u32) << 4;
    let mut d = ((k56 & 0x0fff_ffff) as u32) << 4;
    let mut ks = [0u64; 16];
    for (round, &sh) in SHIFTS.iter().enumerate() {
        c = ((c << sh) | (c >> (28 - sh))) & 0xffff_fff0;
        d = ((d << sh) | (d >> (28 - sh))) & 0xffff_fff0;
        let mut k48 = 0u64;
        for &p in &PC2[..24] {
            k48 = (k48 << 1) | ((c >> (31 - (p as u32 - 1))) & 1) as u64;
        }
        for &p in &PC2[24..] {
            // 与 QQ 音乐服务端 DES key_setup 一致：右半区偏移量为 -27 而非标准 -28。
            let idx = (p as u32 - 1) - 27;
            k48 = (k48 << 1) | ((d >> (31 - idx)) & 1) as u64;
        }
        ks[round] = k48;
    }
    ks
}

fn qq_des_block(blk: [u8; 8], ks: &[u64; 16], rev: bool) -> [u8; 8] {
    let x = perm(u64::from_be_bytes(swap4(blk)), &IP, 64);
    let mut l = (x >> 32) as u32;
    let mut r = x as u32;
    for i in 0..16 {
        let k = ks[if rev { 15 - i } else { i }];
        let er = perm(r as u64, &E, 32) ^ k;
        let mut s_out = 0u64;
        for (s, box_i) in SBOX.iter().enumerate() {
            let ch = ((er >> (42 - 6 * s)) & 0x3f) as usize;
            let row = ((ch & 0x20) >> 4) | (ch & 1);
            let col = (ch >> 1) & 0x0f;
            s_out = (s_out << 4) | box_i[row][col] as u64;
        }
        let f = perm(s_out, &P, 32) as u32;
        let next_r = l ^ f;
        l = r;
        r = next_r;
    }
    let out = perm(((r as u64) << 32) | l as u64, &FP, 64);
    swap4(out.to_be_bytes())
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.trim().as_bytes();
    if b.len() < 16 || !b.len().is_multiple_of(16) {
        return None;
    }
    let mut out = Vec::with_capacity(b.len() / 2);
    for pair in b.chunks_exact(2) {
        let hi = hex_val(pair[0])?;
        let lo = hex_val(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hex_val(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}

pub fn decrypt_qrc(hex_str: &str) -> Option<String> {
    let raw = hex_decode(hex_str)?;
    let k1 = qq_subkeys(QRC_KEY[0..8].try_into().ok()?);
    let k2 = qq_subkeys(QRC_KEY[8..16].try_into().ok()?);
    let k3 = qq_subkeys(QRC_KEY[16..24].try_into().ok()?);
    let mut out = Vec::with_capacity(raw.len());
    for chunk in raw.chunks_exact(8) {
        let mut blk: [u8; 8] = chunk.try_into().ok()?;
        blk = qq_des_block(blk, &k3, true);
        blk = qq_des_block(blk, &k2, false);
        blk = qq_des_block(blk, &k1, true);
        out.extend_from_slice(&blk);
    }
    let inflated =
        miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&out, 4 * 1024 * 1024).ok()?;
    String::from_utf8(inflated).ok()
}

fn encrypt_qrc(plain: &str) -> String {
    let mut compressed = miniz_oxide::deflate::compress_to_vec_zlib(plain.as_bytes(), 6);
    let rem = compressed.len() % 8;
    let pad = if rem == 0 { 8 } else { 8 - rem };
    compressed.resize(compressed.len() + pad, pad as u8);
    let k1 = qq_subkeys(QRC_KEY[0..8].try_into().unwrap());
    let k2 = qq_subkeys(QRC_KEY[8..16].try_into().unwrap());
    let k3 = qq_subkeys(QRC_KEY[16..24].try_into().unwrap());
    let mut hex = String::with_capacity(compressed.len() * 2);
    use std::fmt::Write;
    for chunk in compressed.chunks_exact(8) {
        let mut blk: [u8; 8] = chunk.try_into().unwrap();
        blk = qq_des_block(blk, &k1, false);
        blk = qq_des_block(blk, &k2, true);
        blk = qq_des_block(blk, &k3, false);
        for b in blk {
            let _ = write!(hex, "{b:02X}");
        }
    }
    hex
}

fn extract_cdata<'a>(xml: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}");
    let start = xml.find(&open)?;
    let rest = &xml[start..];
    let gt = rest.find('>')?;
    let body = &rest[gt + 1..];
    let close = format!("</{tag}>");
    let end = body.find(&close)?;
    let inner = body[..end].trim();
    if let Some(c) = inner.strip_prefix("<![CDATA[") {
        c.strip_suffix("]]>").or(Some(c))
    } else {
        Some(inner)
    }
}

fn unescape_xml(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        let Some(semi) = rest.find(';') else {
            out.push('&');
            break;
        };
        let ent = &rest[..semi];
        match ent {
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "amp" => out.push('&'),
            _ if ent.starts_with('#') => {
                let code =
                    if let Some(hex) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        ent[1..].parse::<u32>().ok()
                    };
                if let Some(c) = code.and_then(char::from_u32) {
                    out.push(c);
                } else {
                    out.push('&');
                    out.push_str(ent);
                    out.push(';');
                }
            }
            _ => {
                out.push('&');
                out.push_str(ent);
                out.push(';');
            }
        }
        rest = &rest[semi + 1..];
    }
    out.push_str(rest);
    out
}

fn unwrap_qrc_content(raw: &str) -> String {
    if let Some(pos) = raw.find("LyricContent=\"") {
        let after = &raw[pos + "LyricContent=\"".len()..];
        if let Some(end) = after.find('"') {
            return unescape_xml(&after[..end]);
        }
    }
    raw.to_owned()
}

/// 匹配形如 `(start,dur)` 或 `(start,dur,0)` 的 QRC 词时间标签，返回 `(start, dur, 消费字节数)`。
fn parse_word_tag(s: &str) -> Option<(u64, u64, usize)> {
    let bytes = s.as_bytes();
    if bytes.first() != Some(&b'(') {
        return None;
    }
    let close = s[1..].find(')')? + 1;
    let inner = &s[1..close];
    let mut parts = inner.split(',');
    let a = parts.next()?.parse::<u64>().ok()?;
    let b = parts.next()?.parse::<u64>().ok()?;
    if let Some(c) = parts.next()
        && (!c.bytes().all(|x| x.is_ascii_digit()) || parts.next().is_some())
    {
        return None;
    }
    if a < 86_400_000 && b < 120_000 {
        Some((a, b, close + 1))
    } else {
        None
    }
}

pub fn parse_qrc(raw: &str) -> (Vec<Line>, Vec<Row>) {
    let content = unwrap_qrc_content(raw);
    let mut lines = vec![];
    let mut rows = vec![];
    let mut shift = 0i64;
    for raw_line in content.lines().take(5000) {
        let trimmed = raw_line.trim();
        let Some((tag, body)) = trimmed.strip_prefix('[').and_then(|s| s.split_once(']')) else {
            continue;
        };
        if let Some(v) = tag.strip_prefix("offset:") {
            shift = v.trim().parse::<i64>().unwrap_or(0).clamp(-60_000, 60_000);
            continue;
        }
        let mut head = tag.split(',');
        let Some(ms) = head
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|&x| x < 86_400_000)
        else {
            continue;
        };
        let line_dur = head.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        let mut words = vec![];
        let mut full = String::new();
        let mut text_start = 0usize;
        let mut i = 0usize;
        while i < body.len() {
            if body.as_bytes()[i] == b'('
                && let Some((w_start, w_dur, consumed)) = parse_word_tag(&body[i..])
            {
                let token = &body[text_start..i];
                if !token.is_empty() {
                    // QRC 词时间一般为绝对毫秒；若早于行首且落在行时长内则视为相对偏移。
                    let offset = if ms > 0 && w_start < ms && line_dur > 0 && w_start <= line_dur {
                        w_start
                    } else {
                        w_start.saturating_sub(ms)
                    };
                    full.push_str(token);
                    words.push(Word {
                        o: offset.min(120_000),
                        d: w_dur.min(60_000),
                        t: token.to_owned(),
                    });
                }
                i += consumed;
                text_start = i;
                continue;
            }
            i += body[i..].chars().next().map_or(1, char::len_utf8);
        }
        if text_start < body.len() {
            let tail = &body[text_start..];
            if !tail.trim().is_empty() && words.is_empty() {
                full.push_str(tail);
            }
        }
        let clean = full.trim();
        if clean.is_empty() || clean.len() > 2048 || lyrics::is_credit(clean) {
            continue;
        }
        let line_ms = ms.saturating_add_signed(shift);
        lines.push(Line {
            ms: line_ms,
            t: full,
            tr: None,
        });
        if !words.is_empty() && words.len() <= 512 {
            rows.push(Row {
                ms: line_ms,
                w: words,
            });
        }
    }
    lyrics::trim_line_edges(&mut lines, &mut rows);
    lines.sort_by_key(|l| l.ms);
    rows.sort_by_key(|r| r.ms);
    lines.dedup_by(|a, b| a.ms == b.ms && a.t == b.t);
    rows.dedup_by(|a, b| a.ms == b.ms);
    (lines, rows)
}

fn parse_sub_field(raw: &str) -> Vec<Line> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return vec![];
    }
    let decoded = decrypt_qrc(trimmed);
    let text = decoded.as_deref().unwrap_or(trimmed);
    if text.contains("LyricContent=") || (text.contains('[') && text.contains('(')) {
        let (qrc_lines, _) = parse_qrc(text);
        if !qrc_lines.is_empty() {
            return qrc_lines;
        }
    }
    lyrics::lrc(text)
}

pub fn fetch_qrc(song_id: &str, second_line: &str) -> Option<(Vec<Line>, Vec<Row>)> {
    if song_id.is_empty() || !song_id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let form = format!("version=15&miniversion=82&lrctype=4&musicid={song_id}");
    let raw = post(
        "https://c.y.qq.com/qqmusic/fcgi-bin/lyric_download.fcg",
        "application/x-www-form-urlencoded",
        form.as_bytes(),
    )?;
    let xml = std::str::from_utf8(&raw).ok()?;
    let content_hex = extract_cdata(xml, "content")?;
    let decrypted = decrypt_qrc(content_hex)?;
    let (mut lines, rows) = parse_qrc(&decrypted);
    if lines.is_empty() {
        return None;
    }
    let sub_tag = match second_line {
        "translation" => Some("contentts"),
        "romaji" => Some("contentroma"),
        _ => None,
    };
    if let Some(tag) = sub_tag
        && let Some(raw_sub) = extract_cdata(xml, tag)
    {
        let sub_lines = parse_sub_field(raw_sub);
        if !sub_lines.is_empty() {
            lyrics::merge(&mut lines, &sub_lines);
        }
    }
    Some((lines, rows))
}

// ============================================================================
// 3. QQ 音乐三层曲库搜索（桌面端 musicu -> smartbox -> 旧版 client_search_cp）
// ============================================================================

struct Candidate {
    score: i32,
    id: String,
    mid: String,
    album: Option<String>,
    cover: Option<String>,
    artists: Vec<[String; 2]>,
    duration: u64,
}

fn val_str(v: &serde_json::Value) -> String {
    v.as_str()
        .map(str::to_owned)
        .or_else(|| v.as_u64().map(|n| n.to_string()))
        .unwrap_or_default()
}

fn score_candidate(
    k: &Key,
    hint: &TrackHint,
    name: &str,
    artists: &str,
    album: &str,
    dur: u64,
    track_number: i32,
) -> Option<i32> {
    let mut s = lyrics::score(k, name, artists, dur)?;
    let want_album = lyrics::norm(&hint.album);
    let got_album = lyrics::norm(album);
    if !want_album.is_empty() && !got_album.is_empty() {
        if want_album == got_album {
            s += 60;
        } else if got_album.contains(&want_album) || want_album.contains(&got_album) {
            s += 30;
        }
    }
    if hint.track_number > 0 && track_number > 0 {
        if hint.track_number == track_number {
            s += 35;
        } else {
            s -= 15;
        }
    }
    Some(s)
}

fn search_desktop_query(k: &Key, hint: &TrackHint, q: &str) -> Vec<Candidate> {
    let body = serde_json::json!({
        "comm": { "ct": 19, "cv": 1859 },
        "req": {
            "module": "music.search.SearchCgiService",
            "method": "DoSearchForQQMusicDesktop",
            "param": { "search_type": 0, "query": q, "page_num": 1, "num_per_page": 20 }
        }
    });
    let Some(resp) = post_json("https://u.y.qq.com/cgi-bin/musicu.fcg", &body) else {
        return vec![];
    };
    if resp["code"].as_i64() != Some(0) || resp["req"]["code"].as_i64() != Some(0) {
        return vec![];
    }
    let Some(list) = resp["req"]["data"]["body"]["song"]["list"].as_array() else {
        return vec![];
    };
    let mut out = vec![];
    for v in list.iter().take(20) {
        let name = val_str(&v["title"]);
        let name = if name.is_empty() {
            val_str(&v["name"])
        } else {
            name
        };
        let mut refs = vec![];
        for a in v["singer"].as_array().into_iter().flatten() {
            let sname = val_str(&a["name"]);
            let sname = if sname.is_empty() {
                val_str(&a["title"])
            } else {
                sname
            };
            let smid = val_str(&a["mid"]);
            let photo = if smid.is_empty() {
                String::new()
            } else {
                format!("https://y.gtimg.cn/music/photo_new/T001R300x300M000{smid}.jpg")
            };
            refs.push([sname, photo]);
        }
        let artist_names = refs
            .iter()
            .map(|r| r[0].as_str())
            .collect::<Vec<_>>()
            .join("/");
        let album_obj = &v["album"];
        let album_name = val_str(&album_obj["name"]);
        let album_name = if album_name.is_empty() {
            val_str(&album_obj["title"])
        } else {
            album_name
        };
        let album_mid = val_str(&album_obj["mid"]);
        let dur = v["interval"].as_u64().unwrap_or(0);
        let track_number = v["index_album"]
            .as_i64()
            .or_else(|| v["index_album"].as_str().and_then(|s| s.parse().ok()))
            .unwrap_or(0) as i32;
        if let Some(sc) = score_candidate(
            k,
            hint,
            &name,
            &artist_names,
            &album_name,
            dur,
            track_number,
        ) {
            out.push(Candidate {
                score: sc,
                id: val_str(&v["id"]),
                mid: val_str(&v["mid"]),
                album: (!album_name.is_empty()).then_some(album_name),
                cover: (!album_mid.is_empty()).then(|| {
                    format!("https://y.gtimg.cn/music/photo_new/T002R300x300M000{album_mid}.jpg")
                }),
                artists: refs,
                duration: dur,
            });
        }
    }
    out.sort_by_key(|c| -c.score);
    out
}

fn search_smartbox(k: &Key, hint: &TrackHint) -> Vec<Candidate> {
    let q = escape(&format!("{} {}", k.1, k.2));
    let Some(resp) = query(&format!(
        "https://c.y.qq.com/splcloud/fcgi-bin/smartbox_new.fcg?format=json&key={q}"
    )) else {
        return vec![];
    };
    if resp["code"].as_i64() != Some(0) {
        return vec![];
    }
    let Some(items) = resp["data"]["song"]["itemlist"].as_array() else {
        return vec![];
    };
    let mut out = vec![];
    for item in items.iter().take(10) {
        let name = val_str(&item["name"]);
        let singer = val_str(&item["singer"]);
        let mid = val_str(&item["mid"]);
        let id = val_str(&item["id"]);
        if mid.is_empty() && id.is_empty() {
            continue;
        }
        if let Some(sc) = score_candidate(k, hint, &name, &singer, "", 0, 0) {
            out.push(Candidate {
                score: sc,
                id,
                mid,
                album: None,
                cover: None,
                artists: vec![[singer, String::new()]],
                duration: 0,
            });
        }
    }
    out.sort_by_key(|c| -c.score);
    out
}

fn search_legacy(k: &Key, hint: &TrackHint) -> Vec<Candidate> {
    let q = escape(&format!("{} {}", k.1, k.2));
    let Some(resp) = query(&format!(
        "https://c.y.qq.com/soso/fcgi-bin/client_search_cp?w={q}&format=json&n=8"
    )) else {
        return vec![];
    };
    let Some(list) = resp["data"]["song"]["list"].as_array() else {
        return vec![];
    };
    let mut out = vec![];
    for v in list.iter().take(20) {
        let name = val_str(&v["songname"]);
        let mut refs = vec![];
        for a in v["singer"].as_array().into_iter().flatten() {
            let smid = val_str(&a["mid"]);
            let photo = if smid.is_empty() {
                String::new()
            } else {
                format!("https://y.gtimg.cn/music/photo_new/T001R300x300M000{smid}.jpg")
            };
            refs.push([val_str(&a["name"]), photo]);
        }
        let artist_names = refs
            .iter()
            .map(|r| r[0].as_str())
            .collect::<Vec<_>>()
            .join("/");
        let album_name = val_str(&v["albumname"]);
        let album_mid = val_str(&v["albummid"]);
        let dur = v["interval"].as_u64().unwrap_or(0);
        if let Some(sc) = score_candidate(k, hint, &name, &artist_names, &album_name, dur, 0) {
            out.push(Candidate {
                score: sc,
                id: val_str(&v["songid"]),
                mid: val_str(&v["songmid"]),
                album: (!album_name.is_empty()).then_some(album_name),
                cover: (!album_mid.is_empty()).then(|| {
                    format!("https://y.gtimg.cn/music/photo_new/T002R300x300M000{album_mid}.jpg")
                }),
                artists: refs,
                duration: dur,
            });
        }
    }
    out.sort_by_key(|c| -c.score);
    out
}

fn fetch_legacy_lrc(mid: &str, second_line: &str) -> Option<Vec<Line>> {
    if mid.is_empty() {
        return None;
    }
    let id = escape(mid);
    let url = format!(
        "https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg?songmid={id}&format=json&nobase64=1&g_tk=5381"
    );
    let d = query(&url)?;
    let mut lines = lyrics::lrc(d["lyric"].as_str().unwrap_or(""));
    if lines.is_empty() {
        return None;
    }
    if second_line == "translation"
        && let Some(trans) = d["trans"].as_str()
    {
        lyrics::merge(&mut lines, &lyrics::lrc(trans));
    }
    Some(lines)
}

/// 搜索并拉取 QQ 音乐歌词：优先桌面目录搜索 + 原生 QRC 逐字（含译文与罗马音），失败自动回退旧接口。
pub fn fetch_lyrics(k: &Key, hint: &TrackHint, c: &Config) -> Option<Cache> {
    let base_q = format!("{} {}", k.1, k.2);
    let mut candidates = if !hint.album.trim().is_empty() {
        let with_album = format!("{base_q} {}", hint.album.trim());
        let list = search_desktop_query(k, hint, &with_album);
        if list.is_empty() {
            search_desktop_query(k, hint, &base_q)
        } else {
            list
        }
    } else {
        search_desktop_query(k, hint, &base_q)
    };
    // 繁体/日文汉字在 QQ 桌面搜索接口有时返回空列表，自动转简体再试一次。
    if candidates.is_empty() {
        let simp = lyrics::to_simplified(&base_q);
        if simp != base_q {
            candidates = search_desktop_query(k, hint, &simp);
        }
    }
    if candidates.is_empty() {
        candidates = search_smartbox(k, hint);
    }
    if candidates.is_empty() {
        candidates = search_legacy(k, hint);
    }
    for cand in candidates.into_iter().take(3) {
        if let Some((lines, rows)) = fetch_qrc(&cand.id, &c.second_line) {
            return Some(Cache {
                lines,
                rows,
                src: "qq".into(),
                album: cand.album,
                cover: cand.cover,
                artists: Some(cand.artists),
                id: Some(if !cand.mid.is_empty() {
                    format!("qq:{}", cand.mid)
                } else {
                    format!("qq:id:{}", cand.id)
                }),
                duration: (cand.duration > 0).then_some(cand.duration),
                ..Default::default()
            });
        }
        if let Some(lines) = fetch_legacy_lrc(&cand.mid, &c.second_line) {
            return Some(Cache {
                lines,
                src: "qq".into(),
                album: cand.album,
                cover: cand.cover,
                artists: Some(cand.artists),
                id: Some(format!("qq:{}", cand.mid)),
                duration: (cand.duration > 0).then_some(cand.duration),
                ..Default::default()
            });
        }
    }
    None
}

// ============================================================================
// 4. QQ 音乐桌面端原生控制（CLI /playcontrol）与 UIA 底部进度条跳转
// ============================================================================

#[derive(Clone, Copy, Debug)]
pub enum Control {
    Prev,
    Next,
    Play,
    Pause,
}

fn find_daemon_pid() -> Option<u32> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId};
    unsafe {
        // FindWindowW 仅检索当前桌面会话内的顶层窗口。
        let hwnd = FindWindowW(wide("QQMusic_Daemon_Wnd").as_ptr(), null());
        if hwnd.is_null() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        (pid != 0).then_some(pid)
    }
}

fn process_exe(pid: u32) -> Option<PathBuf> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{
            OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
        },
    };
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return None;
        }
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) != 0;
        CloseHandle(handle);
        if !ok || len == 0 {
            return None;
        }
        let path = PathBuf::from(String::from_utf16_lossy(&buf[..len as usize]));
        path.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("QQMusic.exe"))
            .then_some(path)
    }
}

/// 通过 QQMusic.exe 命令行转发绝对播放控制命令（最小化至托盘同样有效）。
pub fn send_control(action: Control) -> bool {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
    let Some(pid) = find_daemon_pid() else {
        return false;
    };
    let Some(exe) = process_exe(pid) else {
        return false;
    };
    let arg = match action {
        Control::Prev => "prev",
        Control::Next => "next",
        Control::Play => "play",
        Control::Pause => "pause",
    };
    let Ok(mut child) = std::process::Command::new(&exe)
        .args(["/playcontrol", arg])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
    else {
        return false;
    };
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => return false,
        }
    }
    // 转发进程可能已完成转发但退出较慢，避免重复触发切歌。
    true
}

fn find_main_window(pid: u32) -> Option<windows_sys::Win32::Foundation::HWND> {
    use windows_sys::Win32::{
        Foundation::{HWND, LPARAM},
        UI::{
            Input::KeyboardAndMouse::IsWindowEnabled,
            WindowsAndMessaging::{
                EnumWindows, GetClassNameW, GetWindowTextW, GetWindowThreadProcessId,
            },
        },
    };
    struct Ctx {
        pid: u32,
        found: Vec<HWND>,
    }
    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> i32 {
        unsafe {
            let ctx = &mut *(lparam as *mut Ctx);
            let mut wpid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut wpid);
            if wpid != ctx.pid || IsWindowEnabled(hwnd) == 0 {
                return 1;
            }
            let mut cls = [0u16; 64];
            let cn = GetClassNameW(hwnd, cls.as_mut_ptr(), cls.len() as i32);
            if cn <= 0 || String::from_utf16_lossy(&cls[..cn as usize]) != "TXGuiFoundation" {
                return 1;
            }
            let mut title = [0u16; 256];
            let tn = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32);
            if tn <= 0 {
                return 1;
            }
            let text = String::from_utf16_lossy(&title[..tn as usize]);
            if text.contains(" - ") || text.contains("QQ音乐") {
                ctx.found.push(hwnd);
            }
            1
        }
    }
    let mut ctx = Ctx { pid, found: vec![] };
    unsafe {
        EnumWindows(Some(visit), (&mut ctx as *mut Ctx) as LPARAM);
    }
    ctx.found.into_iter().next()
}

struct BackgroundReveal {
    hwnd: windows_sys::Win32::Foundation::HWND,
    pid: u32,
    temp_style: i32,
    restore_cmd: i32,
    was_hidden_iconic: bool,
}

impl BackgroundReveal {
    fn open(hwnd: windows_sys::Win32::Foundation::HWND, pid: u32) -> Option<Self> {
        use windows_sys::Win32::{
            Graphics::Dwm::DwmFlush,
            UI::{
                Input::KeyboardAndMouse::IsWindowEnabled,
                WindowsAndMessaging::{
                    GWL_EXSTYLE, GetWindowLongW, IsIconic, IsWindowVisible, LWA_ALPHA, SW_HIDE,
                    SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, SetLayeredWindowAttributes,
                    SetWindowLongW, ShowWindow, WS_EX_LAYERED, WS_EX_NOACTIVATE,
                },
            },
        };
        unsafe {
            if IsWindowEnabled(hwnd) == 0 {
                return None;
            }
            let visible = IsWindowVisible(hwnd) != 0;
            let iconic = IsIconic(hwnd) != 0;
            if visible && !iconic {
                return Some(Self {
                    hwnd,
                    pid,
                    temp_style: 0,
                    restore_cmd: 0,
                    was_hidden_iconic: false,
                });
            }
            let style = GetWindowLongW(hwnd, GWL_EXSTYLE);
            if (style & WS_EX_LAYERED as i32) != 0 {
                return None;
            }
            let changes = WS_EX_LAYERED as i32 | (WS_EX_NOACTIVATE as i32 & !style);
            SetWindowLongW(hwnd, GWL_EXSTYLE, style | changes);
            if (GetWindowLongW(hwnd, GWL_EXSTYLE) & changes) != changes
                || SetLayeredWindowAttributes(hwnd, 0, 0, LWA_ALPHA) == 0
            {
                SetWindowLongW(hwnd, GWL_EXSTYLE, style);
                return None;
            }
            let _ = DwmFlush();
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            Some(Self {
                hwnd,
                pid,
                temp_style: changes,
                restore_cmd: if visible { SW_SHOWMINNOACTIVE } else { SW_HIDE },
                was_hidden_iconic: !visible && iconic,
            })
        }
    }

    fn notify_layout(&self) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            IsIconic, IsWindowVisible, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SHOWWINDOW,
        };
        if self.temp_style == 0 {
            return;
        }
        unsafe {
            if IsWindowVisible(self.hwnd) != 0 && IsIconic(self.hwnd) == 0 {
                let mut res = 0usize;
                let _ = SendMessageTimeoutW(
                    self.hwnd,
                    WM_SHOWWINDOW,
                    1,
                    0,
                    SMTO_ABORTIFHUNG,
                    300,
                    &mut res,
                );
            }
        }
    }
}

impl Drop for BackgroundReveal {
    fn drop(&mut self) {
        use windows_sys::Win32::{
            Graphics::Dwm::DwmFlush,
            UI::WindowsAndMessaging::{
                GWL_EXSTYLE, GetForegroundWindow, GetWindowLongW, GetWindowThreadProcessId,
                IsIconic, SW_SHOWMINNOACTIVE, SetWindowLongW, ShowWindow,
            },
        };
        if self.temp_style == 0 {
            return;
        }
        unsafe {
            let fg = GetForegroundWindow();
            let mut fg_pid = 0u32;
            if !fg.is_null() {
                GetWindowThreadProcessId(fg, &mut fg_pid);
            }
            if fg_pid != self.pid {
                if self.was_hidden_iconic && IsIconic(self.hwnd) == 0 {
                    ShowWindow(self.hwnd, SW_SHOWMINNOACTIVE);
                }
                ShowWindow(self.hwnd, self.restore_cmd);
                let _ = DwmFlush();
            }
            let style = GetWindowLongW(self.hwnd, GWL_EXSTYLE);
            SetWindowLongW(self.hwnd, GWL_EXSTYLE, style & !self.temp_style);
        }
    }
}

fn parse_clock_secs(s: &str) -> Option<u64> {
    let s = s.trim();
    let mut parts = s.split(':');
    let a = parts.next()?.parse::<u64>().ok()?;
    let b = parts.next()?.parse::<u64>().ok()?;
    if let Some(c) = parts.next() {
        if parts.next().is_some() {
            return None;
        }
        let sec = c.parse::<u64>().ok()?;
        (b < 60 && sec < 60).then_some(a * 3600 + b * 60 + sec)
    } else {
        (b < 60).then_some(a * 60 + b)
    }
}

/// 当 QQ 音乐 SMTC 不响应进度跳转时，通过 UIA 定位主窗口底栏滑块并发送鼠标点击完成精准跳转。
pub fn seek_uia(target_ms: u64, duration_ms: u64) -> bool {
    use windows::Win32::{System::Com::*, UI::Accessibility::*};
    use windows_sys::Win32::{
        Foundation::{POINT, RECT},
        Graphics::Gdi::ClientToScreen,
        UI::{
            HiDpi::{GetDpiForWindow, GetWindowDpiAwarenessContext, SetThreadDpiAwarenessContext},
            WindowsAndMessaging::GetClientRect,
        },
    };
    if duration_ms == 0 {
        return false;
    }
    let Some(pid) = find_daemon_pid() else {
        return false;
    };
    if process_exe(pid).is_none() {
        return false;
    }
    let Some(hwnd) = find_main_window(pid) else {
        return false;
    };
    let Some(guard) = BackgroundReveal::open(hwnd, pid) else {
        return false;
    };
    guard.notify_layout();

    unsafe {
        let prev_dpi = SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(hwnd));
        let ok = (|| -> Option<bool> {
            let mut origin = POINT::default();
            let mut client = RECT::default();
            if ClientToScreen(hwnd, &mut origin) == 0 || GetClientRect(hwnd, &mut client) == 0 {
                return None;
            }
            let cw = client.right - client.left;
            let ch = client.bottom - client.top;
            if cw < 300 || ch < 200 {
                return None;
            }
            let uia: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
            let _ = uia.SetConnectionTimeout(800);
            let _ = uia.SetTransactionTimeout(800);
            let root = uia
                .ElementFromHandle(windows::Win32::Foundation::HWND(hwnd as *mut c_void))
                .ok()?;
            let cond = uia.CreateTrueCondition().ok()?;
            let dur_secs = (duration_ms + 500) / 1000;
            let deadline = Instant::now() + Duration::from_millis(1200);
            let mut stack = vec![root];
            let mut visited = 0usize;
            let mut found_bar: Option<(i32, i32, i32)> = None;

            while let Some(node) = stack.pop() {
                if visited >= 450 || Instant::now() > deadline {
                    break;
                }
                let Ok(children) = node.FindAll(TreeScope_Children, &cond) else {
                    continue;
                };
                let count = children.Length().unwrap_or(0).min(64);
                let mut elems = Vec::with_capacity(count as usize);
                for idx in 0..count {
                    if let Ok(e) = children.GetElement(idx) {
                        elems.push(e);
                    }
                }
                // 检测同一容器内的 [Text(已播时间), Slider|Pane, Text(总时长)] 三元组
                if elems.len() >= 3 {
                    for w in elems.windows(3) {
                        let (Ok(t0), Ok(t1), Ok(t2)) = (
                            w[0].CurrentControlType(),
                            w[1].CurrentControlType(),
                            w[2].CurrentControlType(),
                        ) else {
                            continue;
                        };
                        if t0 != UIA_TextControlTypeId
                            || t2 != UIA_TextControlTypeId
                            || (t1 != UIA_SliderControlTypeId && t1 != UIA_PaneControlTypeId)
                            || w[1].CurrentIsOffscreen().is_ok_and(|b| b.as_bool())
                        {
                            continue;
                        }
                        let (Ok(r0), Ok(r1), Ok(r2)) = (
                            w[0].CurrentBoundingRectangle(),
                            w[1].CurrentBoundingRectangle(),
                            w[2].CurrentBoundingRectangle(),
                        ) else {
                            continue;
                        };
                        let w1 = r1.right - r1.left;
                        let cy = (r1.top + r1.bottom) / 2 - origin.y;
                        if w1 < 100
                            || cy < ch * 3 / 4
                            || cy >= ch
                            || r0.right > r1.left
                            || r2.left < r1.right
                        {
                            continue;
                        }
                        let (Ok(n0), Ok(n2)) = (w[0].CurrentName(), w[2].CurrentName()) else {
                            continue;
                        };
                        let (Some(e_sec), Some(d_sec)) = (
                            parse_clock_secs(&n0.to_string()),
                            parse_clock_secs(&n2.to_string()),
                        ) else {
                            continue;
                        };
                        if d_sec.abs_diff(dur_secs) <= 2 && e_sec <= d_sec + 1 {
                            let dpi = GetDpiForWindow(hwnd).max(96) as f64;
                            let inset = (6.0 * dpi / 96.0).round() as i32;
                            let bx = (r1.left - origin.x) + inset;
                            let bw = (w1 - 2 * inset).max(1);
                            found_bar = Some((bx, cy, bw));
                            break;
                        }
                    }
                }
                if found_bar.is_some() {
                    break;
                }
                for child in elems {
                    visited += 1;
                    if visited >= 450 {
                        break;
                    }
                    let Ok(kind) = child.CurrentControlType() else {
                        continue;
                    };
                    if kind != UIA_PaneControlTypeId
                        && kind != UIA_GroupControlTypeId
                        && kind != UIA_CustomControlTypeId
                        && kind != UIA_WindowControlTypeId
                    {
                        continue;
                    }
                    if child.CurrentIsOffscreen().is_ok_and(|b| b.as_bool()) {
                        continue;
                    }
                    let Ok(r) = child.CurrentBoundingRectangle() else {
                        continue;
                    };
                    let w = r.right - r.left;
                    let h = r.bottom - r.top;
                    if w >= 100
                        && h > 5
                        && r.bottom >= origin.y + (ch * 9 / 10)
                        && r.top < origin.y + ch
                        && (h < ch / 2 || w >= cw * 35 / 100)
                    {
                        stack.push(child);
                    }
                }
            }

            let (bx, by, bw) = found_bar?;
            let frac = (target_ms as f64 / duration_ms as f64).clamp(0.0, 1.0);
            let px = bx + (bw as f64 * frac).round() as i32;
            Some(send_client_click(hwnd, px, by))
        })();
        if !prev_dpi.is_null() {
            SetThreadDpiAwarenessContext(prev_dpi);
        }
        drop(guard);
        ok.unwrap_or(false)
    }
}

unsafe fn send_client_click(hwnd: windows_sys::Win32::Foundation::HWND, px: i32, py: i32) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    };
    let lparam = ((py & 0xffff) << 16) | (px & 0xffff);
    let mut res = 0usize;
    unsafe {
        if SendMessageTimeoutW(
            hwnd,
            WM_MOUSEMOVE,
            0,
            lparam as isize,
            SMTO_ABORTIFHUNG,
            300,
            &mut res,
        ) == 0
        {
            return false;
        }
        let down = SendMessageTimeoutW(
            hwnd,
            WM_LBUTTONDOWN,
            1,
            lparam as isize,
            SMTO_ABORTIFHUNG,
            300,
            &mut res,
        ) != 0;
        let up = SendMessageTimeoutW(
            hwnd,
            WM_LBUTTONUP,
            0,
            lparam as isize,
            SMTO_ABORTIFHUNG,
            300,
            &mut res,
        ) != 0;
        down && up
    }
}

unsafe fn favorite_condition(
    uia: &windows::Win32::UI::Accessibility::IUIAutomation2,
) -> Option<windows::Win32::UI::Accessibility::IUIAutomationCondition> {
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Accessibility::*;
    unsafe {
        let btn = uia
            .CreatePropertyCondition(
                UIA_ControlTypePropertyId,
                &VARIANT::from(UIA_ButtonControlTypeId.0),
            )
            .ok()?;
        let like = uia
            .CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from("我喜欢"))
            .ok()?;
        let unlike = uia
            .CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from("取消喜欢"))
            .ok()?;
        let either = uia.CreateOrCondition(&like, &unlike).ok()?;
        uia.CreateAndCondition(&btn, &either).ok()
    }
}

/// 通过 UIA 只读检测 QQ 音乐当前歌曲是否已收藏（窗口最小化或隐藏至托盘时无需显露窗口）。
pub fn favorite_state() -> Option<bool> {
    use windows::Win32::{System::Com::*, UI::Accessibility::*};
    let pid = find_daemon_pid()?;
    process_exe(pid)?;
    let hwnd = find_main_window(pid)?;
    unsafe {
        let uia: IUIAutomation2 =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
        let _ = uia.SetConnectionTimeout(800);
        let _ = uia.SetTransactionTimeout(800);
        let root = uia
            .ElementFromHandle(windows::Win32::Foundation::HWND(hwnd as *mut c_void))
            .ok()?;
        let cond = favorite_condition(&uia)?;
        let arr = root.FindAll(TreeScope_Descendants, &cond).ok()?;
        let count = arr.Length().unwrap_or(0).min(16);
        let mut fallback = None;
        for idx in 0..count {
            let Ok(el) = arr.GetElement(idx) else {
                continue;
            };
            if !el.CurrentIsEnabled().is_ok_and(|b| b.as_bool()) {
                continue;
            }
            let Ok(name) = el.CurrentName() else {
                continue;
            };
            let liked = match name.to_string().as_str() {
                "取消喜欢" => true,
                "我喜欢" => false,
                _ => continue,
            };
            if el.CurrentIsOffscreen().is_ok_and(|b| !b.as_bool()) {
                return Some(liked);
            }
            if fallback.is_none() {
                fallback = Some(liked);
            }
        }
        fallback
    }
}

/// 通过 UIA 定位 QQ 音乐底栏“我喜欢 / 取消喜欢”按钮并点击切换，返回切换后的预期收藏状态。
pub fn toggle_favorite_uia() -> Option<bool> {
    use windows::Win32::{System::Com::*, UI::Accessibility::*};
    use windows_sys::Win32::{
        Foundation::{POINT, RECT},
        Graphics::Gdi::ClientToScreen,
        UI::{
            HiDpi::{GetWindowDpiAwarenessContext, SetThreadDpiAwarenessContext},
            WindowsAndMessaging::GetClientRect,
        },
    };
    let pid = find_daemon_pid()?;
    process_exe(pid)?;
    let hwnd = find_main_window(pid)?;
    let guard = BackgroundReveal::open(hwnd, pid)?;
    guard.notify_layout();

    unsafe {
        let prev_dpi = SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(hwnd));
        let res = (|| -> Option<bool> {
            let mut origin = POINT::default();
            let mut client = RECT::default();
            if ClientToScreen(hwnd, &mut origin) == 0 || GetClientRect(hwnd, &mut client) == 0 {
                return None;
            }
            let cw = client.right - client.left;
            let ch = client.bottom - client.top;
            if cw < 300 || ch < 200 {
                return None;
            }
            let uia: IUIAutomation2 =
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
            let _ = uia.SetConnectionTimeout(800);
            let _ = uia.SetTransactionTimeout(800);
            let root = uia
                .ElementFromHandle(windows::Win32::Foundation::HWND(hwnd as *mut c_void))
                .ok()?;
            let cond = favorite_condition(&uia)?;
            let arr = root.FindAll(TreeScope_Descendants, &cond).ok()?;
            let count = arr.Length().unwrap_or(0).min(16);
            for idx in 0..count {
                let Ok(el) = arr.GetElement(idx) else {
                    continue;
                };
                if !el.CurrentIsEnabled().is_ok_and(|b| b.as_bool())
                    || el.CurrentIsOffscreen().is_ok_and(|b| b.as_bool())
                {
                    continue;
                }
                let Ok(r) = el.CurrentBoundingRectangle() else {
                    continue;
                };
                let w = r.right - r.left;
                let h = r.bottom - r.top;
                let cx = (r.left + r.right) / 2 - origin.x;
                let cy = (r.top + r.bottom) / 2 - origin.y;
                if w <= 0 || h <= 0 || cx < 0 || cx >= cw || cy < ch * 3 / 4 || cy >= ch {
                    continue;
                }
                let Ok(name) = el.CurrentName() else {
                    continue;
                };
                let was_liked = match name.to_string().as_str() {
                    "取消喜欢" => true,
                    "我喜欢" => false,
                    _ => continue,
                };
                if send_client_click(hwnd, cx, cy) {
                    return Some(!was_liked);
                }
                return None;
            }
            None
        })();
        if !prev_dpi.is_null() {
            SetThreadDpiAwarenessContext(prev_dpi);
        }
        drop(guard);
        res
    }
}

// ============================================================================
// 5. 离线测试夹具与单元测试
// ============================================================================

pub fn fixture_qrc_xml() -> String {
    let qrc = r#"<?xml version="1.0" encoding="utf-8"?><QrcInfos><LyricInfo LyricCount="1"><Lyric_1 LyricType="1" LyricContent="[ti:QQNative]&#10;[0,3000]作词：测试&#10;[5000,2000]星(5000,600)光(5600,800)落(6400,600)&#10;[9000,2000]远(9000,1000)方(10000,1000)"/></LyricInfo></QrcInfos>"#;
    let roma = r#"<?xml version="1.0" encoding="utf-8"?><QrcInfos><LyricInfo LyricCount="1"><Lyric_1 LyricType="1" LyricContent="[5000,2000]xing (5000,600)guang (5600,800)luo (6400,600)&#10;[9000,2000]yuan (9000,1000)fang (10000,1000)"/></LyricInfo></QrcInfos>"#;
    let content_hex = encrypt_qrc(qrc);
    let roma_hex = encrypt_qrc(roma);
    format!(
        "<lyric><content><![CDATA[{content_hex}]]></content><contentts><![CDATA[[00:05.00]Starlight falls\n[00:09.00]Far away]]></contentts><contentroma><![CDATA[{roma_hex}]]></contentroma></lyric>"
    )
}

pub fn check() {
    assert!(is_qqmusic("Tencent.QQMusic"));
    assert!(is_qqmusic("https://y.qq.com/"));
    assert!(is_desktop("Tencent.QQMusic"));
    assert!(!is_desktop("y.qq.com"));
    assert!(!is_qqmusic("cloudmusic.exe"));

    // 1. QRC 3DES 往返加解密与逐字解析（含括号字面量与 XML 转义）
    let sample_xml = r#"<Lyric_1 LyricContent="[offset:0]&#10;[1000,2000]A(1000,400) ((1400,200)B(1600,200))(1800,200)&#10;[4000,1000]词(4000,500)：(4500,500)甲&#10;[6000,1500]星(6000,500)光(6500,1000)"/>"#;
    let encrypted = encrypt_qrc(sample_xml);
    let decrypted = decrypt_qrc(&encrypted).expect("qrc roundtrip");
    assert_eq!(decrypted, sample_xml);
    let (lines, rows) = parse_qrc(&decrypted);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0].t, "A (B)");
    assert_eq!(lines[0].ms, 1000);
    assert_eq!(rows[0].w.len(), 4);
    assert_eq!(
        (rows[0].w[0].o, rows[0].w[0].d, rows[0].w[0].t.as_str()),
        (0, 400, "A")
    );
    assert_eq!(
        (rows[0].w[1].o, rows[0].w[1].d, rows[0].w[1].t.as_str()),
        (400, 200, " (")
    );
    assert_eq!(
        (rows[0].w[2].o, rows[0].w[2].d, rows[0].w[2].t.as_str()),
        (600, 200, "B")
    );
    assert_eq!(
        (rows[0].w[3].o, rows[0].w[3].d, rows[0].w[3].t.as_str()),
        (800, 200, ")")
    );
    assert_eq!(lines[1].t, "星光");
    assert_eq!((rows[1].w[0].o, rows[1].w[1].o), (0, 500));

    // 2. SMTC 切歌交接防串台 + 暂停防回跳 + 百分之一秒微抖动平滑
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

    assert_eq!(parse_clock_secs("03:45"), Some(225));
    assert_eq!(parse_clock_secs("1:02:03"), Some(3723));
    assert_eq!(parse_clock_secs("bad"), None);
}
