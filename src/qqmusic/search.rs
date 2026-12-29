//! 适配 PR #2 的 QQ 曲库搜索，获取普通 LRC，复用已有逐字补齐逻辑。
use crate::{
    config::Config,
    lyrics::{self, Cache, Key, Line, TrackHint},
    net::{escape, qq_search, query},
};
struct Candidate {
    score: i32,

    mid: String,
    album: Option<String>,
    cover: Option<String>,
    artists: Vec<[String; 2]>,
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
    let Some(resp) = qq_search(&body) else {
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
                mid: val_str(&v["mid"]),
                album: (!album_name.is_empty()).then_some(album_name),
                cover: (!album_mid.is_empty()).then(|| {
                    format!("https://y.gtimg.cn/music/photo_new/T002R300x300M000{album_mid}.jpg")
                }),
                artists: refs,
            });
        }
    }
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

        if mid.is_empty() {
            continue;
        }
        if let Some(sc) = score_candidate(k, hint, &name, &singer, "", 0, 0) {
            out.push(Candidate {
                score: sc,
                mid,
                album: None,
                cover: None,
                artists: vec![[singer, String::new()]],
            });
        }
    }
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
                mid: val_str(&v["songmid"]),
                album: (!album_name.is_empty()).then_some(album_name),
                cover: (!album_mid.is_empty()).then(|| {
                    format!("https://y.gtimg.cn/music/photo_new/T002R300x300M000{album_mid}.jpg")
                }),
                artists: refs,
            });
        }
    }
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
pub fn fetch_lyrics(
    k: &Key,
    hint: &TrackHint,
    c: &Config,
    current: &impl Fn() -> bool,
) -> Option<Cache> {
    let q = format!("{} {}", k.1, k.2);
    let simple = lyrics::simplified(q.clone());
    let mut tried = std::collections::HashSet::new();
    for stage in 0..4 {
        if !current() {
            return None;
        }
        let mut songs = match stage {
            0 => search_desktop_query(k, hint, &q),
            1 if simple == q => continue,
            1 => search_desktop_query(k, hint, &simple),
            2 => search_smartbox(k, hint),
            _ => search_legacy(k, hint),
        };
        songs.sort_by_key(|x| std::cmp::Reverse(x.score));
        for pick in songs
            .into_iter()
            .filter(|x| !x.mid.is_empty() && tried.insert(x.mid.clone()))
            .take(2)
        {
            if !current() {
                return None;
            }
            if let Some(lines) = fetch_legacy_lrc(&pick.mid, &c.second_line) {
                return Some(Cache {
                    lines,
                    src: "qq".into(),
                    cover: pick.cover,
                    album: pick.album,
                    id: Some(format!("qq:{}", pick.mid)),
                    artists: Some(pick.artists),
                    ..Default::default()
                });
            }
        }
    }
    None
}

pub(super) fn check() {
    let k = ("QQMusic.exe".into(), "夜色".into(), "北方".into(), 180);
    let hint = TrackHint {
        album: "车站".into(),
        track_number: 3,
    };
    let score =
        |album, track| score_candidate(&k, &hint, "夜色", "北方", album, 180, track).unwrap();
    assert!(score("车站", 3) > score("车站", 2));
    assert!(score("车站", 3) > score("旧专辑", 3));
}
