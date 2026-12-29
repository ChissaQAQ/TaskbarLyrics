use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
pub fn hash(s: &str) -> String {
    use std::fmt::Write;
    let mut v = String::new();
    for b in &Sha256::digest(s)[..16] {
        let _ = write!(v, "{b:02X}");
    }
    v
}
fn portable() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    ["TaskbarLyrics-data", "LyricsCPUI-data"]
        .iter()
        .map(|name| exe.with_file_name(name))
        .find(|p| p.is_dir())
}
fn local() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}
pub fn home() -> PathBuf {
    portable()
        .unwrap_or_else(|| local().join("TaskbarLyrics"))
        .join("v2")
}
// 便携版不读取主机账户的配置或播放历史。旧目录始终只读。
pub fn legacy(cache: bool) -> Vec<PathBuf> {
    if let Some(p) = portable() {
        return vec![p];
    }
    let old = if cache {
        local()
    } else {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(local)
    };
    vec![local().join("LyricsCPUI-Next"), old.join("TaskbarLyrics")]
}
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&tmp, bytes)?;
    fs::rename(tmp, path)
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Config {
    pub font_family: String,
    pub font_size: i32,
    pub font_bold: bool,
    pub shadow: bool,
    pub text_color_mode: String,
    pub text_color: String,
    pub trans_color: String,
    pub width: i32,
    pub fixed_width: bool,
    pub text_align: String,
    pub show_controls: bool,
    pub mode: String,
    pub position: String,
    pub auto_position: bool,
    pub auto_side: String,
    pub auto_align: String,
    pub x_offset: Option<i32>,
    pub x_center: Option<i32>,
    pub float_cx: Option<i32>,
    pub show_guide: bool,
    pub float_x: Option<i32>,
    pub float_y: Option<i32>,
    pub monitor: i32,
    pub locked: bool,
    pub show_cover: bool,
    pub second_line: String,
    pub karaoke: bool,
    pub offset_ms: i32,
    pub hide_on_fullscreen: bool,
    pub stats_enabled: bool,
    pub stats_images: bool,
    pub player_source: String,
    pub player_blocklist: Vec<String>,
    pub online: bool,
    pub update_check: bool,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            font_family: "Microsoft YaHei UI".into(),
            font_size: 12,
            font_bold: false,
            shadow: true,
            text_color_mode: "auto".into(),
            text_color: "#FFFFFF".into(),
            trans_color: "#C8C8C8".into(),
            width: 280,
            fixed_width: false,
            text_align: "left".into(),
            show_controls: true,
            mode: "floating".into(),
            position: "custom".into(),
            auto_position: true,
            auto_side: "right".into(),
            auto_align: "left".into(),
            x_offset: None,
            x_center: None,
            float_cx: None,
            show_guide: false,
            float_x: None,
            float_y: None,
            monitor: 0,
            locked: false,
            show_cover: true,
            second_line: "translation".into(),
            karaoke: true,
            offset_ms: 0,
            hide_on_fullscreen: true,
            stats_enabled: true,
            stats_images: true,
            player_source: "auto".into(),
            player_blocklist: vec!["chrome".into(), "msedge".into(), "firefox".into()],
            online: false,
            update_check: false,
        }
    }
}
impl Config {
    pub fn load() -> Self {
        Self::read().unwrap_or_else(|_| Self::initial())
    }
    fn initial() -> Self {
        Self {
            mode: "taskbar".into(),
            show_guide: true,
            ..Self::default()
        }
    }
    pub(crate) fn read() -> io::Result<Self> {
        let mut cfg: Self = match fs::read(home().join("config.json")) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Self::initial(),
            Err(e) => return Err(e),
        };
        cfg.width = cfg.width.clamp(100, 2000);
        cfg.font_size = cfg.font_size.clamp(8, 24);
        cfg.monitor = cfg.monitor.clamp(0, 15);
        cfg.offset_ms = cfg.offset_ms.clamp(-15000, 15000);
        Ok(cfg)
    }
    // 设置窗口和歌词条分属不同进程。只用窗口内改过的字段覆盖最新配置，
    // 包括显式改成 None 的坐标；同一字段两边都改过时，以本次应用为准。
    pub(crate) fn merged(&self, baseline: &Self, latest: &Self) -> io::Result<Self> {
        let before = serde_json::to_value(baseline)?;
        let mut result = serde_json::to_value(latest)?;
        let edits = serde_json::to_value(self)?;
        for (key, value) in edits.as_object().expect("Config object") {
            if before[key] != *value {
                result[key] = value.clone();
            }
        }
        Ok(serde_json::from_value(result)?)
    }
    pub fn apply(&mut self, baseline: Option<&Self>) -> io::Result<()> {
        // 仅用户明确恢复默认时整份替换。读取失败不能用默认值覆盖磁盘文件。
        if let Some(before) = baseline {
            let next = self.merged(before, &Self::read()?)?;
            next.save()?;
            *self = next;
            Ok(())
        } else {
            self.save()
        }
    }
    pub fn save(&self) -> io::Result<()> {
        write(
            &home().join("config.json"),
            &serde_json::to_vec_pretty(self)?,
        )
    }
    pub fn allows(&self, id: &str) -> bool {
        let id = id.to_lowercase();
        let cloud = id.contains("cloudmusic") || id.contains("netease");
        !self
            .player_blocklist
            .iter()
            .any(|b| !b.trim().is_empty() && id.contains(&b.trim().to_lowercase()))
            && match self.player_source.as_str() {
                "netease" => cloud,
                "qqmusic" => crate::qqmusic::is_qqmusic(&id),
                "others" => !cloud,
                _ => true,
            }
    }
}
pub fn check() {
    let mut only_qq = Config {
        player_source: "qqmusic".into(),
        ..Default::default()
    };
    assert!(only_qq.allows("Tencent.QQMusic"));
    assert!(!only_qq.allows("cloudmusic.exe"));
    only_qq.player_blocklist.push("QQMusic".into());
    assert!(!only_qq.allows("Tencent.QQMusic"));
    let before = Config {
        float_x: Some(10),
        ..Config::default()
    };
    let latest = Config {
        offset_ms: -500,
        locked: true,
        auto_position: false,
        x_offset: Some(720),
        second_line: "romaji".into(),
        float_x: Some(100),
        ..before.clone()
    };
    let edited = Config {
        font_size: 18,
        float_x: None,
        ..before.clone()
    };
    let saved = edited.merged(&before, &latest).unwrap();
    assert_eq!(
        saved,
        Config {
            font_size: 18,
            float_x: None,
            ..latest
        }
    );
    let changed_again = Config {
        offset_ms: 250,
        ..saved.clone()
    };
    assert_eq!(saved.merged(&saved, &changed_again).unwrap(), changed_again);
}
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
