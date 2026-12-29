//! LRC、译文、KRC 与原版 v14 缓存。所有磁盘写入都落在实验目录。
use crate::{
    config::{Config, hash, home, now, write},
    net::{escape, query},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{fs, path::PathBuf};
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Line {
    pub ms: u64,
    pub t: String,
    pub tr: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Row {
    pub ms: u64,
    pub w: Vec<Word>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Word {
    pub o: u64,
    pub d: u64,
    pub t: String,
}
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Cache {
    #[serde(rename = "L")]
    pub lines: Vec<Line>,
    #[serde(rename = "K")]
    pub rows: Vec<Row>,
    #[serde(rename = "At")]
    pub at: u64,
    #[serde(rename = "Src")]
    pub src: String,
    #[serde(rename = "Cv")]
    pub cover: Option<String>,
    #[serde(rename = "Al")]
    pub album: Option<String>,
    #[serde(rename = "Id")]
    pub id: Option<String>,
    #[serde(rename = "Ars")]
    pub artists: Option<Vec<[String; 2]>>,
}
pub type Key = (String, String, String, u64);

#[derive(Default)]
pub struct TrackHint {
    pub album: String,
    pub track_number: i32,
}
fn filename(k: &Key, dur: u64, karaoke: bool, sub: &str, hint: Option<&TrackHint>) -> String {
    if let Some(hint) = hint {
        return format!(
            "{}.json",
            hash(&format!(
                "v15|qq|{}|{}|{dur}|{}|{sub}|{}|{}",
                k.1,
                k.2,
                karaoke as u8,
                norm(&hint.album),
                hint.track_number
            ))
        );
    }
    format!(
        "{}.json",
        hash(&format!(
            "v14|{}|{}|{dur}|{}|{sub}",
            k.1, k.2, karaoke as u8
        ))
    )
}
fn dir() -> PathBuf {
    home().join("lyrics-cache")
}
pub fn load(k: &Key, c: &Config, hint: &TrackHint) -> Cache {
    if !crate::qqmusic::is_qqmusic(&k.0) {
        return read_cached(k, c, None);
    }
    let cache = read_cached(k, c, Some(hint));
    if !cache.lines.is_empty() {
        return cache;
    }
    // 旧版跨播放器缓存仅用于临时显示，联网时重新核对版本。
    let mut old = read_cached(k, c, None);
    if !hint.album.is_empty()
        && old
            .album
            .as_deref()
            .is_some_and(|al| !al.is_empty() && norm(al) != norm(&hint.album))
    {
        return Cache::default();
    }
    old.at = 0;
    old
}
fn read_cached(k: &Key, c: &Config, hint: Option<&TrackHint>) -> Cache {
    let mut stale = None;
    let mut fallback = None;
    for base in std::iter::once(dir()).chain(
        crate::config::legacy(true)
            .into_iter()
            .map(|p| p.join("lyrics-cache")),
    ) {
        for dur in [k.3, 0] {
            for karaoke in [c.karaoke, !c.karaoke] {
                for sub in ["translation", "romaji", "off"] {
                    if fallback.is_some() && sub != c.second_line {
                        continue;
                    }
                    let path = base.join(filename(k, dur, karaoke, sub, hint));
                    if !fs::metadata(&path).is_ok_and(|m| m.len() < 4 * 1024 * 1024) {
                        continue;
                    }
                    if let Ok(bytes) = fs::read(path)
                        && let Ok(mut data) = serde_json::from_slice::<Cache>(&bytes)
                        && !data.lines.is_empty()
                        && data.lines.windows(2).all(|w| w[0].ms <= w[1].ms)
                        && data.lines.iter().all(|l| l.t.len() < 4096)
                    {
                        trim_line_edges(&mut data.lines, &mut data.rows);
                        if sub != c.second_line {
                            // 其他模式只能复用原文，不能把无副行的缓存当成已命中译文。
                            for l in &mut data.lines {
                                l.tr = None;
                            }
                            if c.second_line != "off" {
                                data.at = 0;
                            }
                            fallback = Some(data);
                            continue;
                        }
                        if now().saturating_sub(data.at) < 30 * 86400 {
                            return data;
                        }
                        if stale.is_none() {
                            stale = Some(data)
                        }
                    }
                }
            }
            if k.3 == 0 {
                break;
            }
        }
    }
    stale.or(fallback).unwrap_or_default()
}
pub fn store(k: &Key, c: &Config, hint: &TrackHint, d: &Cache) {
    if d.lines.is_empty() {
        return;
    }
    let path = dir().join(filename(
        k,
        k.3,
        c.karaoke,
        &c.second_line,
        crate::qqmusic::is_qqmusic(&k.0).then_some(hint),
    ));
    if let Ok(bytes) = serde_json::to_vec(d)
        && write(&path, &bytes).is_ok()
    {
        let mut files: Vec<_> = fs::read_dir(dir())
            .into_iter()
            .flatten()
            .flatten()
            .filter(|p| {
                let n = p.file_name();
                let s = n.to_string_lossy();
                s.len() == 37
                    && s.ends_with(".json")
                    && s.as_bytes()[..32].iter().all(u8::is_ascii_hexdigit)
            })
            .collect();
        if files.len() > 400 {
            files.sort_by_key(|p| p.metadata().and_then(|m| m.modified()).ok());
            for p in &files[..files.len() - 400] {
                let _ = fs::remove_file(p.path());
            }
        }
    }
}
fn fold_width(c: char) -> char {
    if ('！'..='～').contains(&c) {
        char::from_u32(c as u32 - 0xfee0).unwrap_or(c)
    } else {
        c
    }
}
pub fn norm(s: &str) -> String {
    let t: String = s
        .chars()
        .map(fold_width)
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    simplified(t)
}
pub(crate) fn simplified(t: String) -> String {
    if t.is_ascii() {
        return t;
    }
    use windows_sys::Win32::Globalization::*;
    let wide: Vec<_> = t.encode_utf16().collect();
    let mut dest = vec![0; wide.len() * 2];
    let n = unsafe {
        LCMapStringW(
            0x0804,
            LCMAP_SIMPLIFIED_CHINESE,
            wide.as_ptr(),
            wide.len() as i32,
            dest.as_mut_ptr(),
            dest.len() as i32,
        )
    };
    if n > 0 {
        String::from_utf16_lossy(&dest[..n as usize])
    } else {
        t
    }
}
fn credit(text: &str) -> bool {
    let Some((head, _)) = text.split_once([':', '：']) else {
        return false;
    };
    matches!(
        norm(head).as_str(),
        "作词"
            | "作曲"
            | "编曲"
            | "作詞"
            | "词"
            | "曲"
            | "制作人"
            | "词曲"
            | "录音"
            | "混音"
            | "监制"
            | "和声"
            | "吉他"
            | "母带"
            | "制作"
            | "演唱"
            | "出品"
            | "发行"
            | "策划"
            | "lyricsby"
            | "composedby"
            | "arrangedby"
            | "producedby"
            | "vocal"
            | "翻译"
    )
}
fn stamp(s: &str) -> Option<u64> {
    let (a, b) = s.split_once(':')?;
    let (b, c) = b.split_once(['.', ':']).unwrap_or((b, ""));
    let m = a.parse::<u64>().ok()?;
    let sec = b.parse::<u64>().ok()?;
    if m > 1440 || sec >= 60 || !c.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let frac = c
        .bytes()
        .chain([b'0'; 3])
        .take(3)
        .fold(0u64, |v, b| v * 10 + (b - b'0') as u64);
    Some(m * 60000 + sec * 1000 + frac)
}
fn edge_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{feff}' | '\u{200b}')
}

// 分句后，分隔符可能单独占一个词，也可能粘在首尾词上。
// 正文和逐字文本须保持一致，否则播放时无法按字节位置高亮。
fn trim_line_edges(lines: &mut [Line], rows: &mut [Row]) {
    fn trim_start(s: &mut String) {
        let n = s.len() - s.trim_start_matches(edge_space).len();
        if n > 0 {
            s.drain(..n);
        }
    }
    fn trim_end(s: &mut String) {
        s.truncate(s.trim_end_matches(edge_space).len());
    }
    for line in lines {
        for text in std::iter::once(&mut line.t).chain(line.tr.iter_mut()) {
            trim_start(text);
            trim_end(text);
        }
    }
    for row in rows {
        for word in &mut row.w {
            trim_start(&mut word.t);
            if !word.t.is_empty() {
                break;
            }
        }
        for word in row.w.iter_mut().rev() {
            trim_end(&mut word.t);
            if !word.t.is_empty() {
                break;
            }
        }
        row.w.retain(|word| !word.t.is_empty());
    }
}

pub fn lrc(s: &str) -> Vec<Line> {
    let mut lines = vec![];
    let mut shift = 0i64;
    for raw in s.lines().take(5000) {
        let mut rest = raw.trim_matches(edge_space);
        let mut times = vec![];
        while let Some((tag, r)) = rest.strip_prefix('[').and_then(|t| t.split_once(']')) {
            if let Some(v) = tag.strip_prefix("offset:") {
                shift = v.trim().parse::<i64>().unwrap_or(0).clamp(-60000, 60000)
            } else if let Some(ms) = stamp(tag) {
                times.push(ms)
            } else {
                break;
            }
            rest = r.trim_matches(edge_space);
        }
        if rest.is_empty() || rest.len() > 2048 || credit(rest) {
            continue;
        }
        for ms in times.into_iter().take(32) {
            lines.push(Line {
                ms,
                t: rest.into(),
                tr: None,
            });
        }
        if lines.len() > 5000 {
            break;
        }
    }
    for l in &mut lines {
        l.ms = l.ms.saturating_add_signed(shift)
    }
    lines.sort_by_key(|l| l.ms);
    lines.dedup_by(|a, b| a.ms == b.ms && a.t == b.t);
    lines
}
pub fn merge(lines: &mut [Line], sub: &[Line]) {
    let mut cursor = 0;
    for line in lines {
        while cursor < sub.len() && sub[cursor].ms + 450 < line.ms {
            cursor += 1
        }
        if let Some((i, other)) = sub[cursor..]
            .iter()
            .take_while(|l| l.ms <= line.ms + 450)
            .enumerate()
            .min_by_key(|(_, l)| l.ms.abs_diff(line.ms))
        {
            if other.t != line.t && other.t != "//" {
                line.tr = Some(other.t.clone());
            }
            cursor += i + 1;
        }
    }
}
pub fn parse_krc(raw: &str) -> Vec<Row> {
    let mut rows = vec![];
    for line in raw.lines().take(5000) {
        let Some((tag, text)) = line.strip_prefix('[').and_then(|s| s.split_once(']')) else {
            continue;
        };
        let Some(ms) = tag
            .split(',')
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|&x| x < 86400000)
        else {
            continue;
        };
        let mut w = vec![];
        for word in text.split('<').skip(1).take(512) {
            let Some((tag, t)) = word.split_once('>') else {
                continue;
            };
            let mut parts = tag.split(',').filter_map(|s| s.parse::<u64>().ok());
            if let (Some(o), Some(d)) = (parts.next(), parts.next())
                && o < 120000
                && d < 60000
                && !t.is_empty()
            {
                w.push(Word { o, d, t: t.into() })
            }
        }
        if !w.is_empty() {
            rows.push(Row { ms, w })
        }
    }
    rows
}
// 在文本归一化后以最长公共子序列判断相似度。限制候选长度，避免异常歌词拖慢工作线程。
fn similarity(a: &str, b: &str) -> f32 {
    if a == b {
        return 1.;
    }
    let a: Vec<_> = a.chars().take(256).collect();
    let b: Vec<_> = b.chars().take(256).collect();
    if a.len().min(b.len()) * 2 < a.len().max(b.len()) {
        return 0.;
    }
    let mut d = [0u16; 257];
    for x in &a {
        let mut prev = 0;
        for (j, y) in b.iter().enumerate() {
            let old = d[j + 1];
            d[j + 1] = if x == y { prev + 1 } else { d[j].max(old) };
            prev = old;
        }
    }
    2. * d[b.len()] as f32 / (a.len() + b.len()).max(1) as f32
}
pub fn attach(lines: &mut [Line], mut rows: Vec<Row>) -> Vec<Row> {
    rows.sort_by_key(|r| r.ms);
    let text: Vec<_> = rows
        .iter()
        .map(|r| norm(&r.w.iter().map(|w| w.t.as_str()).collect::<String>()))
        .collect();
    let original: Vec<_> = lines.iter().map(|l| norm(&l.t)).collect();
    let mut anchors = vec![];
    for (l, key) in lines.iter().zip(&original) {
        if key.chars().count() < 4 {
            continue;
        }
        let start = rows.partition_point(|r| r.ms + 15000 < l.ms);
        if let Some((_, row)) = rows
            .iter()
            .enumerate()
            .skip(start)
            .take(64)
            .take_while(|(_, r)| r.ms <= l.ms + 15000)
            .filter(|(j, _)| text[*j] == *key)
            .min_by_key(|(_, r)| r.ms.abs_diff(l.ms))
        {
            anchors.push(row.ms as i64 - l.ms as i64)
        }
    }
    anchors.sort_unstable();
    let mut shift = anchors.get(anchors.len() / 2).copied().unwrap_or_default();
    let mut cursor = 0;
    let mut out = vec![];
    let mut i = 0;
    while i < lines.len() {
        let ms = lines[i].ms;
        let target = ms.saturating_add_signed(shift);
        let key = &original[i];
        if key.is_empty() {
            i += 1;
            continue;
        }
        let mut best = None;
        let mut quality = 0.;
        let from = cursor.max(rows.partition_point(|r| r.ms + 4000 < target));
        for j in from..(from + 18).min(rows.len()) {
            let distance = rows[j].ms.abs_diff(target);
            if rows[j].ms > target + 4000 {
                break;
            }
            let mut combined = String::new();
            for end in j..(j + 4).min(rows.len()) {
                if rows[end].ms > rows[j].ms + 12000 {
                    break;
                }
                combined.push_str(&text[end]);
                let sim = similarity(key, &combined);
                let threshold = if j == end && distance <= 1600 {
                    0.76
                } else {
                    0.88
                };
                let q = sim - distance as f32 / 24000. - 0.015 * (end - j) as f32;
                if sim >= threshold && q > quality {
                    quality = q;
                    best = Some((j, end))
                }
                if sim >= 0.999 || combined.len() > key.len() * 2 {
                    break;
                }
            }
        }
        // 一个 KRC 行覆盖两个原文行时，按词边界拆开，保留各自的译文。
        if best.is_none() && i + 1 < lines.len() {
            let pair = format!("{key}{}", original[i + 1]);
            if let Some(j) = (from..(from + 12).min(rows.len()))
                .find(|&j| rows[j].ms.abs_diff(target) < 3000 && text[j] == pair)
            {
                let r = &rows[j];
                let mut prefix = String::new();
                if let Some(cut) =
                    r.w.iter()
                        .position(|w| {
                            prefix.push_str(&norm(&w.t));
                            prefix == *key
                        })
                        .map(|n| n + 1)
                        .filter(|&n| n < r.w.len())
                {
                    for (index, words) in [(i, &r.w[..cut]), (i + 1, &r.w[cut..])] {
                        let mut w = words.to_vec();
                        let base = if index == i { 0 } else { w[0].o };
                        for x in &mut w {
                            x.o = x.o.saturating_sub(base)
                        }
                        lines[index].t = w.iter().map(|w| w.t.as_str()).collect();
                        out.push(Row {
                            ms: lines[index].ms,
                            w,
                        })
                    }
                    cursor = j + 1;
                    i += 2;
                    continue;
                }
            }
        }
        if let Some((j, end)) = best {
            let mut w = vec![];
            for row in &rows[j..=end] {
                for word in &row.w {
                    let mut item = word.clone();
                    item.o += row.ms - rows[j].ms;
                    w.push(item);
                }
            }
            let joined: String = w.iter().map(|w| w.t.as_str()).collect();
            if joined.len() <= 2048 && w.len() <= 512 {
                // 模糊匹配仅转移时间，不以近似文本覆盖原文。
                if norm(&joined) == *key {
                    lines[i].t = joined;
                } else {
                    let start = w[0].o;
                    let last = w.last().unwrap();
                    let span = (last.o + last.d).saturating_sub(start);
                    let n = lines[i].t.chars().count().max(1) as u64;
                    w = lines[i]
                        .t
                        .chars()
                        .enumerate()
                        .map(|(j, c)| Word {
                            o: start + j as u64 * span / n,
                            d: span / n,
                            t: c.to_string(),
                        })
                        .collect();
                }
                shift = rows[j].ms as i64 - ms as i64;
                out.push(Row { ms, w });
                cursor = end + 1;
            }
        }
        i += 1
    }
    trim_line_edges(lines, &mut out);
    out
}
fn decode(b64: &str) -> Option<String> {
    use windows_sys::Win32::Security::Cryptography::*;
    let mut buf = vec![0; b64.len()];
    let mut len = buf.len() as u32;
    if unsafe {
        CryptStringToBinaryA(
            b64.as_ptr(),
            len,
            CRYPT_STRING_BASE64,
            buf.as_mut_ptr(),
            &mut len,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    } == 0
        || len < 5
        || !buf.starts_with(b"krc1")
    {
        return None;
    }
    let body = &mut buf[4..len as usize];
    for (i, b) in body.iter_mut().enumerate() {
        *b ^= b"@Gaw^2tGQ61-\xce\xd2ni"[i % 16];
    }
    String::from_utf8(
        miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(body, 4 * 1024 * 1024).ok()?,
    )
    .ok()
}
fn strval(v: &Value) -> String {
    v.as_str()
        .map(str::to_owned)
        .or_else(|| v.as_u64().map(|n| n.to_string()))
        .unwrap_or_default()
}
// 合作曲只要求有一位重合，但不把短歌手名当成另一个名字的子串。
fn artists(s: &str) -> Vec<String> {
    s.to_lowercase()
        .replace(" feat.", "/")
        .replace(" ft.", "/")
        .split([
            '、', '/', '／', '&', '＆', ',', '，', ';', '；', '(', ')', '（', '）',
        ])
        .map(norm)
        .filter(|s| {
            !matches!(
                s.as_str(),
                "" | "unknown" | "unknownartist" | "未知歌手" | "未知艺术家"
            )
        })
        .collect()
}

// 仅允许括注、合作歌手等附加信息。直接匹配前缀会把“星光大道”当作“星光”。
fn decorated(title: &str, base: &str) -> bool {
    let lower: String = title
        .chars()
        .map(fold_width)
        .flat_map(char::to_lowercase)
        .collect();
    let Some(i) = lower
        .find(['(', '[', '【', '《', '「'])
        .into_iter()
        .chain(
            [" - ", " feat.", " ft."]
                .into_iter()
                .filter_map(|sep| lower.find(sep)),
        )
        .min()
    else {
        return false;
    };
    if norm(&lower[..i]) != base {
        return false;
    }
    // 只检查额外的版本说明，不能把 Alive、Discover 等标题本身当作版本标记。
    let suffix = &lower[i..];
    if suffix
        .split(|c: char| !c.is_ascii_alphabetic())
        .any(|word| {
            matches!(
                word,
                "live" | "livever" | "remix" | "cover" | "acoustic" | "instrumental"
            )
        })
    {
        return false;
    }
    let extra = norm(suffix);
    ![
        "现场",
        "伴奏",
        "纯音乐",
        "加速版",
        "慢速版",
        "翻唱",
        "tvsize",
        "shortver",
        "livesession",
        "liveversion",
        "remix",
    ]
    .iter()
    .any(|tag| extra.contains(tag))
}
pub(crate) fn score(k: &Key, name: &str, artist: &str, dur: u64) -> Option<i32> {
    let a = norm(&k.1);
    let b = norm(name);
    if a.is_empty() || b.is_empty() || k.3 > 0 && dur > 0 && k.3.abs_diff(dur) > 20 {
        return None;
    }
    let expected = artists(&k.2);
    let actual = artists(artist);
    let hit = expected.iter().any(|s| actual.contains(s))
        || !expected.is_empty() && norm(&k.2) == norm(artist);
    if !hit && !expected.is_empty() && !actual.is_empty() {
        return None;
    }
    let base = if a == b {
        150
    } else if hit && (decorated(name, &a) || decorated(&k.1, &b)) {
        70
    } else {
        return None;
    };
    // 未知时长不能比误差一秒的可靠候选排序更靠前。
    let timing = if k.3 > 0 && dur > 0 {
        8 - k.3.abs_diff(dur) as i32
    } else {
        0
    };
    Some(base + if hit { 100 } else { 0 } + timing)
}

fn kugou(k: &Key, query: &impl Fn(&str) -> Option<Value>) -> Option<Vec<Row>> {
    let key = escape(&if k.2.is_empty() {
        k.1.clone()
    } else {
        format!("{} - {}", k.2, k.1)
    });
    let duration = k.3.saturating_mul(1000);
    let list = query(&format!(
        "https://lyrics.kugou.com/search?ver=1&man=yes&client=pc&keyword={key}&duration={duration}"
    ))?;
    let c = list["candidates"]
        .as_array()?
        .iter()
        .filter_map(|v| {
            let title = v["song"].as_str()?;
            let artist = v["singer"].as_str().unwrap_or_default();
            let seconds = v["duration"].as_u64().unwrap_or(0) / 1000;
            Some((score(k, title, artist, seconds)?, v))
        })
        .max_by_key(|(s, _)| *s)?
        .1;
    let data = query(&format!(
        "https://lyrics.kugou.com/download?ver=1&client=pc&id={}&accesskey={}&fmt=krc&charset=utf8",
        escape(&strval(&c["id"])),
        escape(c["accesskey"].as_str()?)
    ))?;
    Some(parse_krc(&decode(data["content"].as_str()?)?))
}
fn songs(k: &Key, c: &Config, qq: bool, query: &impl Fn(&str) -> Option<Value>) -> Option<Cache> {
    let key = escape(&format!("{} {}", k.1, k.2));
    let search = if qq {
        query(&format!(
            "https://c.y.qq.com/soso/fcgi-bin/client_search_cp?w={key}&format=json&n=8"
        ))?
    } else {
        query(&format!(
            "https://music.163.com/api/search/get/web?s={key}&type=1&limit=10"
        ))
        .filter(|v| v["result"]["songs"].is_array())
        .or_else(|| {
            query(&format!(
                "https://music.163.com/api/cloudsearch/pc?s={key}&type=1&limit=10"
            ))
        })?
    };
    let list = if qq {
        &search["data"]["song"]["list"]
    } else {
        &search["result"]["songs"]
    };
    let mut candidates = vec![];
    for v in list.as_array()?.iter().take(20) {
        let name = strval(&v[if qq { "songname" } else { "name" }]);
        let artists = &v[if qq {
            "singer"
        } else if v["ar"].is_array() {
            "ar"
        } else {
            "artists"
        }];
        let mut refs = vec![];
        for a in artists.as_array().into_iter().flatten() {
            let id = if qq {
                format!(
                    "https://y.gtimg.cn/music/photo_new/T001R300x300M000{}.jpg",
                    strval(&a["mid"])
                )
            } else {
                strval(&a["id"])
            };
            refs.push([strval(&a["name"]), id]);
        }
        let names = refs
            .iter()
            .map(|s| s[0].as_str())
            .collect::<Vec<_>>()
            .join("/");
        let dur = if qq {
            v["interval"].as_u64().unwrap_or(0)
        } else {
            v["dt"]
                .as_u64()
                .or_else(|| v["duration"].as_u64())
                .unwrap_or(0)
                / 1000
        };
        if let Some(sc) = score(k, &name, &names, dur) {
            candidates.push((sc, v, refs));
        }
    }
    candidates.sort_by_key(|x| -x.0);
    for (_, v, refs) in candidates.into_iter().take(3) {
        let id = escape(&strval(&v[if qq { "songmid" } else { "id" }]));
        if id.is_empty() {
            continue;
        }
        let url = if qq {
            format!(
                "https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg?songmid={id}&format=json&nobase64=1&g_tk=5381"
            )
        } else {
            format!("https://music.163.com/api/song/lyric?id={id}&lv=1&kv=1&tv=-1&rv=-1")
        };
        let Some(d) = query(&url) else { continue };
        let mut lines = lrc(if qq { &d["lyric"] } else { &d["lrc"]["lyric"] }
            .as_str()
            .unwrap_or(""));
        if lines.is_empty() {
            continue;
        }
        let sub = match &*c.second_line {
            "romaji" => d["romalrc"]["lyric"].as_str(),
            "translation" if qq => d["trans"].as_str(),
            "translation" => d["tlyric"]["lyric"].as_str(),
            _ => None,
        };
        if let Some(sub) = sub {
            merge(&mut lines, &lrc(sub))
        }
        let album = &v[if v["al"].is_object() { "al" } else { "album" }];
        let cover = if qq {
            v["albummid"]
                .as_str()
                .map(|id| format!("https://y.gtimg.cn/music/photo_new/T002R300x300M000{id}.jpg"))
        } else {
            album["picUrl"]
                .as_str()
                .map(|s| s.replace("http://", "https://"))
        };
        let src = if qq { "qq" } else { "ne" };
        return Some(Cache {
            lines,
            src: src.into(),
            album: if qq { &v["albumname"] } else { &album["name"] }
                .as_str()
                .map(str::to_owned),
            cover,
            artists: Some(refs),
            id: Some(format!("{src}:{id}")),
            ..Default::default()
        });
    }
    None
}
pub fn fetch(k: &Key, c: &Config) -> Option<Cache> {
    fetch_while(k, c, || true)
}
pub fn fetch_while(k: &Key, c: &Config, current: impl Fn() -> bool) -> Option<Cache> {
    fetch_hinted(k, c, &TrackHint::default(), current)
}
pub fn fetch_hinted(
    k: &Key,
    c: &Config,
    hint: &TrackHint,
    current: impl Fn() -> bool,
) -> Option<Cache> {
    if !c.online || k.1.trim().is_empty() || !current() {
        return None;
    }
    // 切歌或切换第二行后，不再为过期请求查询下一个候选、备用曲库或逐字歌词。
    let request = |url: &str| {
        if !current() {
            return None;
        }
        let data = query(url)?;
        current().then_some(data)
    };
    let mut result = if crate::qqmusic::is_qqmusic(&k.0) {
        crate::qqmusic::fetch_lyrics(k, hint, c, &current).or_else(|| songs(k, c, false, &request))
    } else {
        songs(k, c, false, &request).or_else(|| songs(k, c, true, &request))
    }
    .or_else(|| {
        let mut url = format!(
            "https://lrclib.net/api/get?track_name={}&artist_name={}",
            escape(&k.1),
            escape(&k.2)
        );
        if k.3 > 0 {
            url.push_str(&format!("&duration={}", k.3))
        }
        let d = request(&url)?;
        let duration = d["duration"].as_f64().unwrap_or_default().round() as u64;
        score(
            k,
            d["trackName"].as_str().unwrap_or(&k.1),
            d["artistName"].as_str().unwrap_or_default(),
            duration,
        )?;
        Some(Cache {
            lines: lrc(d["syncedLyrics"].as_str()?),
            id: Some(format!("lrc:{}", strval(&d["id"]))),
            src: "lrclib".into(),
            album: d["albumName"].as_str().map(str::to_owned),
            ..Default::default()
        })
    })?;
    if result.lines.is_empty() || !current() {
        return None;
    }
    if c.karaoke
        && let Some(rows) = kugou(k, &request)
    {
        result.rows = attach(&mut result.lines, rows);
    }
    result.at = now();
    current().then_some(result)
}
pub fn online_check(path: &std::path::Path) {
    let c = Config {
        online: true,
        ..Default::default()
    };
    let mut report = vec![];
    for (title, artist, duration) in [
        ("晴天", "周杰伦", 269),
        ("Lemon", "米津玄師", 255),
        ("Yellow", "Coldplay", 267),
    ] {
        let k = ("fixture".into(), title.into(), artist.into(), duration);
        let start = std::time::Instant::now();
        let data = fetch(&k, &c).unwrap_or_default();
        report.push(serde_json::json!({"song":title,"provider":data.src,"lines":data.lines.len(),"translated":data.lines.iter().filter(|l|l.tr.is_some()).count(),"timed":data.rows.len(),"ms":start.elapsed().as_millis()}));
        let _ = std::fs::write(path, serde_json::to_vec(&report).unwrap());
    }
}
pub fn check() {
    assert_eq!(norm("聲音 ＡＢ"), "声音ab");
    let mut joined = lrc("[00:01]春风又绿江南岸");
    assert_eq!(
        attach(
            &mut joined,
            parse_krc("[1000,1000]<0,400,0>春风又绿\n[2000,900]<0,600,0>江南岸")
        )[0]
        .w[1]
            .o,
        1000
    );
    for separator in ["", " ", "\u{3000}\t", "\u{a0}\u{200b}"] {
        let mut split = lrc("[00:01]燕子\n[00:02]回家");
        let rows = attach(
            &mut split,
            parse_krc(&format!(
                "[1000,2000]<0,300,0>燕子 <1000,300,0>{separator}回家"
            )),
        );
        assert_eq!(rows.len(), 2);
        assert_eq!((split[0].t.as_str(), split[1].t.as_str()), ("燕子", "回家"));
        for (row, line) in rows.iter().zip(&split) {
            assert_eq!(row.ms, line.ms);
            assert_eq!(row.w[0].t, line.t);
            assert_eq!((row.w[0].o, row.w[0].d), (0, 300));
        }
    }
    // 旧缓存可能包含单独计时的空格，保留句内分隔以及实际单词的时间。
    let mut cached = lrc("[00:02]go home");
    cached[0].t = "  go home ".into();
    cached[0].tr = Some("\u{feff} 回家　".into());
    let mut timed =
        parse_krc("[2000,900]<0,50,0> <50,250,0> go<300,25,0> <325,500,0>home<825,75,0> ");
    trim_line_edges(&mut cached, &mut timed);
    assert_eq!(cached[0].t, "go home");
    assert_eq!(cached[0].tr.as_deref(), Some("回家"));
    assert_eq!(
        timed[0]
            .w
            .iter()
            .map(|w| (w.t.as_str(), w.o, w.d))
            .collect::<Vec<_>>(),
        [("go", 50, 250), (" ", 300, 25), ("home", 325, 500)]
    );
    let mut l = lrc("[00:01]作词：甲\n[00:02.3][00:09.123]星光\n[00:15.05]路口");
    assert_eq!(
        l.iter().map(|l| l.ms).collect::<Vec<_>>(),
        [2300, 9123, 15050]
    );
    merge(&mut l, &lrc("[00:02.32]starlight"));
    assert_eq!(l[0].tr.as_deref(), Some("starlight"));
    let rows = attach(&mut l, parse_krc("[2299,900]<0,200,0>星<200,700,0>光"));
    assert_eq!(rows[0].w[1].o, 200);
    let k = ("app".into(), "星光".into(), "甲".into(), 200);
    for wrong in [
        "星光大道",
        "星光 (Live)",
        "星光（ＬＩＶＥ）",
        "星光（現場版）",
        "星光 - Remix",
        "星光 (伴奏)",
    ] {
        assert!(score(&k, wrong, "甲", 200).is_none());
    }
    assert!(score(&k, "星光", "乙", 200).is_none());
    assert!(score(&k, "星光", "甲乙", 200).is_none());
    assert!(score(&k, "星光", "乙 / 甲", 201).is_some());
    assert!(score(&k, "星光 (feat. 乙)", "甲", 201).is_some());
    assert!(score(&k, "星光", "甲", 221).is_none());
    assert!(score(&k, "星光", "甲", 201) > score(&k, "星光", "甲", 0));
    assert!(score(&k, "星光", "甲", 201) > score(&k, "星光", "甲", 215));
    let alive = ("app".into(), "Alive".into(), "Cloud".into(), 200);
    assert!(score(&alive, "Alive (Live)", "Cloud", 200).is_none());
    assert!(score(&alive, "Alive (feat. Oliver)", "Cloud", 200).is_some());
    assert!(score(&alive, "Alive", "", 200).is_some());
    assert!(decode("not-base64").is_none());
    crate::net::FIXTURES.store(true, std::sync::atomic::Ordering::Relaxed);
    let mut cfg = Config {
        online: true,
        ..Default::default()
    };
    let qq = (
        "Tencent.QQMusic".into(),
        "QQNative".into(),
        "Cloud".into(),
        200,
    );
    let hint = TrackHint {
        album: "Sky".into(),
        track_number: 3,
    };
    let data = fetch_hinted(&qq, &cfg, &hint, || true).unwrap();
    assert_eq!(data.src, "qq");
    assert_eq!(data.album.as_deref(), Some("Sky"));
    assert_eq!(data.lines[0].tr.as_deref(), Some("雨"));
    let edition = TrackHint {
        album: "Live".into(),
        track_number: 3,
    };
    assert_ne!(
        filename(&qq, 200, true, "off", Some(&hint)),
        filename(&qq, 200, true, "off", Some(&edition))
    );
    assert!(fetch_hinted(&qq, &cfg, &hint, || false).is_none());
    let key = ("test".into(), "Netease".into(), "Cloud".into(), 200);
    let checks = std::cell::Cell::new(0);
    assert!(
        fetch_while(&key, &cfg, || {
            checks.set(checks.get() + 1);
            checks.get() <= 3
        })
        .is_none()
    );
    for (song, src, sub) in [
        ("Netease", "ne", Some("蓝色")),
        ("QQTest", "qq", Some("雨")),
        ("Third", "lrclib", None),
    ] {
        let result = fetch(&("test".into(), song.into(), "Cloud".into(), 200), &cfg).unwrap();
        assert_eq!(result.src, src);
        assert_eq!(result.lines[0].tr.as_deref(), sub);
    }
    cfg.second_line = "romaji".into();
    assert_eq!(
        fetch(
            &("test".into(), "Netease".into(), "Cloud".into(), 200),
            &cfg
        )
        .unwrap()
        .lines[0]
            .tr
            .as_deref(),
        Some("Buru")
    );
    assert!(fetch(&("app".into(), "none".into(), "".into(), 0), &cfg).is_none());
    assert_eq!(escape("A+B &"), "A%2BB%20%26");
}
