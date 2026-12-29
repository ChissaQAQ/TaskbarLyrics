//! SMTC 更新标题和缩略图的时间并不一致。轮询线程负责补读，界面线程判断图片归属。
use crate::{
    art,
    lyrics::{Key, norm},
};
use std::time::Instant;

#[derive(Default)]
pub struct Poll {
    key: Option<Key>,
    start: Option<Instant>,
    last: Option<Instant>,
    attempt: usize,
    notified: bool,
    confirm: bool,
}
impl Poll {
    pub fn due(&mut self, key: &Key, at: Instant, notified: bool) -> bool {
        // 进度事件可能很密集，按真实时间而不是事件数消耗重试机会。
        const TIMES: [u128; 8] = [0, 450, 950, 1450, 2450, 3950, 5950, 8950];
        if self.key.as_ref() != Some(key) {
            *self = Self {
                key: Some(key.clone()),
                start: Some(at),
                ..Self::default()
            };
        }
        self.notified |= notified;
        let elapsed = at.duration_since(self.start.unwrap()).as_millis();
        let due = TIMES.get(self.attempt).is_some_and(|&ms| elapsed >= ms);
        let since = self
            .last
            .map_or(u128::MAX, |t| at.duration_since(t).as_millis());
        if !due && !((self.notified || self.confirm) && since >= 1000) {
            return false;
        }
        self.attempt = TIMES.partition_point(|&ms| ms <= elapsed);
        // 最后一次计划补读之后才收到换图事件时，再采样一次以验证缓存。
        self.confirm = self.notified && self.attempt == TIMES.len();
        self.last = Some(at);
        self.notified = false;
        true
    }
}

struct Previous {
    key: Key,
    album: String,
    pixels: Vec<u8>,
}
#[derive(Default)]
pub struct Display {
    previous: Option<Previous>,
    player_since: Option<Instant>,
    repeated: bool,
    saved: bool,
    checked: bool,
}
impl Display {
    pub fn clear(&mut self, shown: &mut Option<Vec<u8>>, key: &Key, album: &str) {
        if let Some(pixels) = shown.take() {
            self.previous = Some(Previous {
                key: key.clone(),
                album: norm(album),
                pixels,
            });
        }
        self.player_since = None;
        self.repeated = false;
        self.checked = false;
        self.saved = false;
    }
    pub fn accept(
        &mut self,
        shown: &mut Option<Vec<u8>>,
        key: &Key,
        album: &str,
        pixels: Vec<u8>,
        player_at: Option<Instant>,
    ) -> bool {
        if (player_at.is_none() && shown.is_some()) || !art::usable(&pixels) {
            return false;
        }
        if let Some(prev) = &self.previous
            && prev.pixels == pixels
        {
            // 临时掉线、时长晚到不算换歌。合辑允许不同歌手共用同一封面。
            let same = prev.key.0 == key.0 && prev.key.1 == key.1 && prev.key.2 == key.2;
            if !same && (prev.album.is_empty() || prev.album != norm(album)) {
                return false;
            }
        }
        if shown.as_ref() == Some(&pixels) {
            if let Some(at) = player_at {
                self.repeated = self.player_since.is_some();
                self.player_since.get_or_insert(at);
            }
            return false;
        }
        *shown = Some(pixels);
        self.player_since = player_at;
        self.repeated = false;
        self.checked = false;
        self.saved = false;
        true
    }
    pub fn from_player(&self) -> bool {
        self.player_since.is_some()
    }
    pub fn save(
        &mut self,
        shown: &Option<Vec<u8>>,
        key: &Key,
        album: Option<&str>,
        at: Instant,
        qualified: bool,
    ) {
        let Some(pixels) = shown else { return };
        if self.saved {
            return;
        }
        if !qualified && (!self.repeated || self.checked) {
            return;
        }
        let id = art::track_key(&key.1, &key.2, album);
        if let Some(t) = self.player_since {
            if at.duration_since(t).as_millis() < 1400 {
                return;
            }
            // 旧版可能已经存入旧封面。暂停时仅修正已有记录，不为没听满的歌新建缓存。
            self.checked = true;
            if qualified || art::read(&id).is_some() {
                art::save_track(&id, pixels);
            } else {
                return;
            }
        } else if qualified {
            art::save(&id, pixels);
        } else {
            return;
        }
        self.saved = true;
    }
}
