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
    pub show_progress: bool,
    pub progress_color_mode: String,
    pub progress_color: String,
    pub progress_track_color: String,
    pub progress_track_opacity: i32,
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
            show_progress: true,
            progress_color_mode: "auto".into(),
            progress_color: "#0067C0".into(),
            progress_track_color: "#8A8A8A".into(),
            progress_track_opacity: 35,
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
        let mut cfg: Self = fs::read(home().join("config.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_else(|| Self {
                mode: "taskbar".into(),
                show_guide: true,
                ..Self::default()
            });
        cfg.width = cfg.width.clamp(100, 2000);
        cfg.font_size = cfg.font_size.clamp(8, 24);
        cfg.monitor = cfg.monitor.clamp(0, 15);
        cfg.offset_ms = cfg.offset_ms.clamp(-15000, 15000);
        cfg.progress_track_opacity = cfg.progress_track_opacity.clamp(10, 100);
        cfg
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
        let qq = crate::qqmusic::is_qqmusic(&id);
        !self
            .player_blocklist
            .iter()
            .any(|b| !b.trim().is_empty() && id.contains(&b.trim().to_lowercase()))
            && match self.player_source.as_str() {
                "netease" => cloud,
                "qqmusic" => qq,
                "others" => !cloud,
                _ => true,
            }
    }
}
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
