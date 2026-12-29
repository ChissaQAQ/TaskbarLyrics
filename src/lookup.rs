//! 本地命中直接交付。联网搜词和图片解码各自串行，不阻塞下一首的本地读取。
use crate::{
    art,
    config::{self, Config},
    diagnostics::event,
    lyrics::{self, Cache, Key},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    time::Duration,
};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};

pub struct Request {
    pub serial: u64,
    pub key: Key,
    pub config: Config,
    pub force: bool,
    pub hint: lyrics::TrackHint,
}
pub type ResultRow = (u64, Key, Cache, Option<Vec<u8>>);
type Picture = (u64, String);

#[derive(Default)]
pub struct Generation(Arc<AtomicU64>);
impl Generation {
    pub fn set(&self, serial: u64) {
        self.0.store(serial, Ordering::Relaxed);
    }
}
impl Drop for Generation {
    fn drop(&mut self) {
        self.set(u64::MAX);
    }
}

fn newest<T>(rx: &Receiver<T>) -> Option<T> {
    let first = rx.recv().ok()?;
    Some(rx.try_iter().last().unwrap_or(first))
}

pub struct Pictures {
    pub requests: Sender<Picture>,
    pub results: Receiver<(u64, String, Vec<u8>)>,
}
impl Pictures {
    pub fn start(generation: &Generation) -> Self {
        let (requests, work) = mpsc::channel::<Picture>();
        let (tx, results) = mpsc::channel();
        let latest = generation.0.clone();
        std::thread::spawn(move || {
            if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
                return;
            }
            while let Some((serial, url)) = newest(&work) {
                if latest.load(Ordering::Relaxed) == serial
                    && let Some(pixels) = art::download(&url)
                    && latest.load(Ordering::Relaxed) == serial
                    && tx.send((serial, url, pixels)).is_err()
                {
                    break;
                }
            }
            unsafe { RoUninitialize() }
        });
        Self { requests, results }
    }
}

pub fn start(generation: &Generation) -> (Sender<Request>, Receiver<ResultRow>) {
    let (requests, work) = mpsc::channel::<Request>();
    let (tx, results) = mpsc::channel::<ResultRow>();
    let (online, search) = mpsc::channel::<Request>();
    let latest = generation.0.clone();
    let reply = tx.clone();
    std::thread::spawn(move || {
        while let Some(job) = newest(&work) {
            let serial = job.serial;
            let key = &job.key;
            let c = &job.config;
            if serial != latest.load(Ordering::Relaxed) {
                continue;
            }
            let cache = lyrics::load(key, c, &job.hint);
            let refresh = c.online
                && (job.force
                    || cache.lines.is_empty()
                    || config::now().saturating_sub(cache.at) >= 30 * 86400);
            let cover = if c.show_cover || c.stats_enabled && c.stats_images {
                let album = (!job.hint.album.is_empty()).then_some(job.hint.album.as_str());
                let id = art::track_key(&key.1, &key.2, album);
                // 已知专辑时，只有曲库也确认专辑一致才复用未区分专辑的旧图。
                if album.is_some()
                    && !album
                        .zip(cache.album.as_deref())
                        .is_some_and(|(a, b)| lyrics::norm(a) == lyrics::norm(b))
                {
                    art::read_exact(&id)
                } else {
                    art::read(&id)
                }
            } else {
                None
            }
            .filter(|p| art::usable(p));
            if serial != latest.load(Ordering::Relaxed) {
                continue;
            }
            event(if cache.lines.is_empty() {
                "未命中歌词缓存"
            } else {
                "已载入本地歌词"
            });
            if reply.send((serial, key.clone(), cache, cover)).is_err() {
                break;
            }
            if refresh {
                let _ = online.send(job);
            }
        }
    });
    let latest = generation.0.clone();
    std::thread::spawn(move || {
        while let Some(Request {
            serial,
            key,
            config: c,
            force,
            hint,
        }) = newest(&search)
        {
            let current = || latest.load(Ordering::Relaxed) == serial;
            // 连续切歌只为停留的歌曲发起查询，手动刷新不等待。
            if !force && current() {
                std::thread::sleep(Duration::from_millis(200));
            }
            if !current() {
                continue;
            }
            let Some(data) = lyrics::fetch_hinted(&key, &c, &hint, current) else {
                if current() {
                    event("未取得匹配歌词");
                }
                continue;
            };
            if !current() {
                continue;
            }
            lyrics::store(&key, &c, &hint, &data);
            if current() {
                event("已取得在线歌词");
                if tx.send((serial, key, data, None)).is_err() {
                    break;
                }
            }
        }
    });
    (requests, results)
}

pub fn check() {
    let (tx, rx) = mpsc::channel();
    for i in 1..=100 {
        tx.send(i).unwrap();
    }
    assert_eq!(newest(&rx), Some(100));
    drop(tx);
    assert_eq!(newest(&rx), None);
    let generation = Generation::default();
    generation.set(7);
    let clock = generation.0.clone();
    assert_eq!(clock.load(Ordering::Relaxed), 7);
    drop(generation);
    assert_ne!(clock.load(Ordering::Relaxed), 7);
}
