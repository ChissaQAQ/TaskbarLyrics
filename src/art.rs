use crate::{
    config::{hash, home, write},
    lyrics::Cache,
    net::{get, query},
};
use windows::{
    Graphics::Imaging::*,
    Storage::Streams::{DataWriter, IRandomAccessStream, InMemoryRandomAccessStream},
    core::Interface,
};
pub const SIZE: u32 = 96;
pub fn decode(stream: &IRandomAccessStream) -> windows::core::Result<Vec<u8>> {
    scaled(stream, SIZE)
}
fn scaled(stream: &IRandomAccessStream, size: u32) -> windows::core::Result<Vec<u8>> {
    let decoder = BitmapDecoder::CreateAsync(stream)?.join()?;
    if decoder.PixelWidth()?.saturating_mul(decoder.PixelHeight()?) > 32000000 {
        return Ok(vec![]);
    }
    let t = BitmapTransform::new()?;
    t.SetScaledWidth(size)?;
    t.SetScaledHeight(size)?;
    let data = decoder
        .GetPixelDataTransformedAsync(
            BitmapPixelFormat::Rgba8,
            BitmapAlphaMode::Ignore,
            &t,
            ExifOrientationMode::RespectExifOrientation,
            ColorManagementMode::DoNotColorManage,
        )?
        .join()?
        .DetachPixelData()?;
    Ok(data.to_vec())
}
fn from_bytes(bytes: &[u8], size: u32) -> windows::core::Result<Vec<u8>> {
    let s = InMemoryRandomAccessStream::new()?;
    let w = DataWriter::CreateDataWriter(&s.GetOutputStreamAt(0)?)?;
    w.WriteBytes(bytes)?;
    w.StoreAsync()?.join()?;
    w.DetachStream()?;
    s.Seek(0)?;
    scaled(&s.cast()?, size)
}
pub fn key(title: &str, artist: &str) -> String {
    hash(&format!("{title}|{artist}"))
}
// 新封面按专辑区分。前半段仍是旧键，便于统计页面复用已有图片。
pub fn track_key(title: &str, artist: &str, album: Option<&str>) -> String {
    let mut id = key(title, artist);
    if let Some(name) = album
        .map(crate::lyrics::norm)
        .filter(|name| !name.is_empty())
    {
        id.push('-');
        id.push_str(&hash(&name));
    }
    id
}
fn path(key: &str) -> std::path::PathBuf {
    home().join("art-cache").join(format!("{key}.png"))
}
pub fn save(key: &str, pixels: &[u8]) {
    if pixels.len() == (SIZE * SIZE * 4) as usize && !path(key).exists() {
        let _ = write(&path(key), &cpui_render::png::encode(SIZE, SIZE, pixels));
    }
}
// 播放器迟到的真实封面可以纠正旧版写错的单曲缓存。相同的像素不重复写盘。
pub fn save_track(key: &str, pixels: &[u8]) {
    save_track_to(&path(key), pixels);
}
fn save_track_to(file: &std::path::Path, pixels: &[u8]) {
    if usable(pixels) && read_from(file).as_deref() != Some(pixels) {
        let _ = write(file, &cpui_render::png::encode(SIZE, SIZE, pixels));
    }
}
// 沿用原版对亮度、波动和色度的判断，保留极简纯色封面。
pub fn usable(pixels: &[u8]) -> bool {
    if pixels.len() != (SIZE * SIZE * 4) as usize {
        return false;
    }
    let (mut sum, mut squares, mut chroma) = (0., 0., 0.);
    for p in pixels.chunks_exact(4) {
        let (r, g, b) = (p[0] as f64, p[1] as f64, p[2] as f64);
        let gray = r * 0.299 + g * 0.587 + b * 0.114;
        sum += gray;
        squares += gray * gray;
        chroma += r.max(g).max(b) - r.min(g).min(b);
    }
    let count = (SIZE * SIZE) as f64;
    let mean = sum / count;
    !(mean > 180. && chroma / count < 12. && squares / count - mean * mean < 64.)
}
pub fn check_track(dir: &std::path::Path) {
    assert_eq!(track_key("A", "B", None), key("A", "B"));
    assert_ne!(
        track_key("A", "B", Some("初版")),
        track_key("A", "B", Some("合辑"))
    );
    assert_eq!(
        track_key("A", "B", Some("Album 1")),
        track_key("A", "B", Some("album1"))
    );
    let file = dir.join("test-cover.png");
    let pic = |color: [u8; 4]| color.repeat((SIZE * SIZE) as usize);
    let old = pic([24, 125, 210, 255]);
    let new = pic([215, 101, 65, 255]);
    save_track_to(&file, &old);
    assert!(read_from(&file) == Some(old));
    save_track_to(&file, &new);
    save_track_to(&file, &pic([252, 252, 252, 255]));
    assert!(read_from(&file) == Some(new));
}
pub fn read(key: &str) -> Option<Vec<u8>> {
    read_exact(key).or_else(|| key.split_once('-').and_then(|(old, _)| read_exact(old)))
}
pub fn read_exact(key: &str) -> Option<Vec<u8>> {
    read_from(&path(key)).or_else(|| {
        crate::config::legacy(true)
            .iter()
            .find_map(|base| read_from(&base.join("art-cache").join(format!("{key}.png"))))
    })
}
fn read_from(file: &std::path::Path) -> Option<Vec<u8>> {
    let bytes = std::fs::read(file).ok()?;
    let (w, h, data) = cpui_render::png::decode(&bytes, (SIZE * SIZE) as usize).ok()?;
    (w == SIZE && h == SIZE).then_some(data)
}
pub fn download(url: &str) -> Option<Vec<u8>> {
    let bytes = get(&url.replace("http://", "https://"))?;
    from_bytes(&bytes, SIZE)
        .ok()
        .filter(|p| p.len() == (SIZE * SIZE * 4) as usize)
}
pub fn portraits(cache: &Cache) {
    for [name, id] in cache.artists.iter().flatten().take(5) {
        let key = key("", name);
        if path(&key).is_file() {
            continue;
        }
        let url = if let Ok(n) = id.parse::<u64>() {
            query(&format!("https://music.163.com/api/artist/{n}"))
                .and_then(|j| j["artist"]["picUrl"].as_str().map(str::to_owned))
        } else {
            Some(id.clone())
        };
        if let Some(rgba) = url.as_deref().and_then(download) {
            save(&key, &rgba)
        }
    }
}
// 与 WPF ArtistSeparatorRegex 一致，组合名中的 & 不拆开。
pub fn artists(raw: &str) -> Vec<String> {
    let mut list = Vec::new();
    for part in raw.split(['、', '/', '／', ',', '，', ';', '；', '|', '｜']) {
        let mut start = 0;
        for (i, _) in part.char_indices() {
            if part[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                continue;
            }
            if let Some(len) = ["feat.", "ft.", "feat", "ft", "featuring"]
                .iter()
                .find_map(|sep| {
                    let end = i + sep.len();
                    (part.get(i..end)?.eq_ignore_ascii_case(sep)
                        && part[end..].starts_with(char::is_whitespace))
                    .then_some(sep.len())
                })
            {
                list.push(part[start..i].trim().to_owned());
                start = i + len;
            }
        }
        list.push(part[start..].trim().to_owned());
    }
    let mut seen = std::collections::BTreeSet::new();
    list.retain(|a| !a.is_empty() && seen.insert(a.to_lowercase()));
    list
}
pub fn album(s: &crate::stats::Segment) -> Option<&str> {
    [s.al.as_str(), s.lal.as_deref().unwrap_or_default()]
        .into_iter()
        .map(str::trim)
        .find(|v| {
            !v.is_empty()
                && !matches!(
                    crate::lyrics::norm(v).as_str(),
                    "未知专辑" | "未知" | "unknown" | "unknownalbum" | "noalbum" | "无专辑"
                )
        })
}
// 复用原版缩略图。仅查询当前榜单需要的散列键，不枚举或改动原版缓存。
pub fn legacy_keys(s: &crate::stats::Segment, kind: usize, name: &str) -> String {
    let norm = |v: &str| {
        let n = crate::lyrics::norm(v);
        if n.is_empty() {
            v.trim().to_lowercase()
        } else {
            n
        }
    };
    let mut names = artists(&s.ar).iter().map(|a| norm(a)).collect::<Vec<_>>();
    let raw = match kind {
        0 => {
            names.sort();
            names.dedup();
            format!("so|{}\u{1}{}", norm(&s.ti), names.join("\u{1}"))
        }
        2 => {
            let first = if s.aa.trim().is_empty() {
                names.first().cloned().unwrap_or_default()
            } else {
                artists(&s.aa).first().map(|a| norm(a)).unwrap_or_default()
            };
            format!("al|{}\u{1}{}", norm(name), first)
        }
        _ => format!("ar|{}", norm(name)),
    };
    hash(&raw)
}
pub fn old_photos(
    keys: Vec<(String, Vec<String>)>,
    sleeve: Option<String>,
) -> Vec<(String, Vec<u8>)> {
    use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
    if keys.is_empty() {
        return vec![];
    }
    std::thread::spawn(move || {
        let dir = crate::config::legacy(true).pop().unwrap().join("art-cache");
        if !dir.is_dir() || unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
            return vec![];
        }
        let result = keys
            .into_iter()
            .filter_map(|(key, legacy)| {
                let size = if sleeve.as_ref() == Some(&key) {
                    256
                } else {
                    SIZE
                };
                legacy
                    .into_iter()
                    .find_map(|id| {
                        let file = dir.join(format!("{id}.jpg"));
                        if file.metadata().ok()?.len() > 2 * 1024 * 1024 {
                            return None;
                        }
                        let data = from_bytes(&std::fs::read(file).ok()?, size).ok()?;
                        (data.len() == (size * size * 4) as usize).then_some(data)
                    })
                    .map(|data| (key, data))
            })
            .collect();
        unsafe { RoUninitialize() };
        result
    })
    .join()
    .unwrap_or_default()
}
