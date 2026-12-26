//! 所有请求使用系统 TLS 和代理，限制来源、响应大小和等待时间。
use crate::config::wide;
use serde_json::Value;
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
};
use windows_sys::{Win32::Networking::WinHttp::*, core::w};
struct Handle(*mut c_void);
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}
fn checked(p: *mut c_void) -> Option<Handle> {
    (!p.is_null()).then_some(Handle(p))
}
fn request(
    method: &str,
    url: &str,
    content_type: Option<&str>,
    body: Option<&[u8]>,
) -> Option<Vec<u8>> {
    let (host, path) = url.strip_prefix("https://")?.split_once('/')?;
    let update = method == "GET"
        && host == "github.com"
        && path.starts_with("ChissaQAQ/TaskbarLyrics/releases/download/")
        && path.ends_with("/TaskbarLyrics.exe");
    let referer = match host {
        "github.com" if update => "",
        "music.163.com" => "https://music.163.com/",
        "c.y.qq.com" | "u.y.qq.com" => "https://y.qq.com/portal/player.html",
        "api.github.com"
        | "lrclib.net"
        | "mobilecdn.kugou.com"
        | "krcs.kugou.com"
        | "lyrics.kugou.com"
        | "y.gtimg.cn" => "",
        _ if host.ends_with(".music.126.net") => "",
        _ => return None,
    };
    if url.len() > 4096 || url.chars().any(char::is_control) {
        return None;
    }
    unsafe {
        let sess = checked(WinHttpOpen(
            w!("Mozilla/5.0 (Windows NT 10.0; Win64; x64) TaskbarLyrics/2.0"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            null(),
            null(),
            0,
        ))?;
        WinHttpSetTimeouts(sess.0, 2800, 3500, 3500, 4500);
        let conn = checked(WinHttpConnect(sess.0, wide(host).as_ptr(), 443, 0))?;
        let req = checked(WinHttpOpenRequest(
            conn.0,
            wide(method).as_ptr(),
            wide(&format!("/{path}")).as_ptr(),
            null(),
            wide(referer).as_ptr(),
            null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        let no_redirect = WINHTTP_DISABLE_REDIRECTS;
        if !update
            && WinHttpSetOption(
                req.0,
                WINHTTP_OPTION_DISABLE_FEATURE,
                (&no_redirect as *const u32).cast(),
                4,
            ) == 0
        {
            return None;
        }
        let header_wide = content_type.map(|ct| wide(&format!("Content-Type: {ct}\r\n")));
        let (hdr_ptr, hdr_len) = match &header_wide {
            Some(h) => (h.as_ptr(), (h.len() - 1) as u32),
            None => (null(), 0),
        };
        let (body_ptr, body_len) = match body {
            Some(b) => (b.as_ptr() as *mut c_void, b.len() as u32),
            None => (null_mut(), 0),
        };
        if WinHttpSendRequest(req.0, hdr_ptr, hdr_len, body_ptr, body_len, body_len, 0) == 0
            || WinHttpReceiveResponse(req.0, null_mut()) == 0
        {
            return None;
        }
        let mut code = 0u32;
        let mut len = 4;
        if WinHttpQueryHeaders(
            req.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&mut code as *mut u32).cast(),
            &mut len,
            null_mut(),
        ) == 0
            || code != 200
        {
            return None;
        }
        let mut out = vec![];
        let mut buf = [0u8; 16384];
        loop {
            let mut n = 0;
            if WinHttpReadData(req.0, buf.as_mut_ptr().cast(), buf.len() as _, &mut n) == 0 {
                return None;
            }
            if n == 0 {
                return Some(out);
            }
            out.extend_from_slice(&buf[..n as usize]);
            if out.len() > (if update { 32 } else { 4 }) * 1024 * 1024 {
                return None;
            }
        }
    }
}
pub fn get(url: &str) -> Option<Vec<u8>> {
    request("GET", url, None, None)
}
pub fn post(url: &str, content_type: &str, body: &[u8]) -> Option<Vec<u8>> {
    if FIXTURES.load(std::sync::atomic::Ordering::Relaxed) {
        let payload = std::str::from_utf8(body).unwrap_or("");
        if url.contains("u.y.qq.com/cgi-bin/musicu.fcg") && payload.contains("QQNative") {
            let v = serde_json::json!({
                "code": 0,
                "req": {
                    "code": 0,
                    "data": {
                        "body": {
                            "song": {
                                "list": [{
                                    "id": 99001,
                                    "mid": "QQNAT01",
                                    "title": "QQNative",
                                    "name": "QQNative",
                                    "interval": 200,
                                    "index_album": 3,
                                    "singer": [{"name": "Cloud", "title": "Cloud", "mid": "S01"}],
                                    "album": {"name": "Sky", "title": "Sky", "mid": "ALB01"}
                                }]
                            }
                        }
                    }
                }
            });
            return Some(v.to_string().into_bytes());
        }
        if url.contains("lyric_download.fcg") && payload.contains("musicid=99001") {
            let xml = crate::qqmusic::fixture_qrc_xml();
            return Some(xml.into_bytes());
        }
        return None;
    }
    request("POST", url, Some(content_type), Some(body))
}
pub fn post_json(url: &str, body: &Value) -> Option<Value> {
    let raw = post(url, "application/json", body.to_string().as_bytes())?;
    serde_json::from_slice(&raw).ok()
}
// 进程内离线自测只使用固定应答。即使缺失夹具也不允许联网。
pub static FIXTURES: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn query(url: &str) -> Option<Value> {
    if FIXTURES.load(std::sync::atomic::Ordering::Relaxed) {
        use serde_json::json;
        if url.contains("music.163.com/api/search")
            && (url.contains("Netease") || url.contains("QQNative"))
        {
            let name = if url.contains("QQNative") {
                "QQNative"
            } else {
                "Netease"
            };
            return Some(
                json!({"result":{"songs":[{"id":25,"name":name,"artists":[{"id":42,"name":"Cloud"}],"duration":200000}]}}),
            );
        }
        if url.contains("song/lyric?") {
            return Some(
                json!({"lrc":{"lyric":"[00:02]Blue"},"tlyric":{"lyric":"[00:02]蓝色"},"romalrc":{"lyric":"[00:02]Buru"}}),
            );
        }
        if url.contains("client_search") && url.contains("QQTest") {
            return Some(
                json!({"data":{"song":{"list":[{"songname":"QQTest","songmid":"A01","interval":200,"singer":[{"name":"Cloud"}]}]}}}),
            );
        }
        if url.contains("fcg_query_lyric") {
            return Some(json!({"lyric":"[00:01]Rain","trans":"[00:01]雨"}));
        }
        if url.contains("lrclib.net") && url.contains("Third") {
            return Some(json!({"id":30,"syncedLyrics":"[00:03]Third line"}));
        }
        return None;
    }
    let raw = get(url)?;
    let s = std::str::from_utf8(&raw).ok()?.trim();
    let s = if s.starts_with("MusicJsonCallback") {
        s.split_once('(')?.1.rsplit_once(')')?.0
    } else {
        s
    };
    serde_json::from_str(s).ok()
}
pub fn escape(s: &str) -> String {
    use std::fmt::Write;
    let mut t = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            t.push(b as char)
        } else {
            let _ = write!(t, "%{b:02X}");
        }
    }
    t
}
