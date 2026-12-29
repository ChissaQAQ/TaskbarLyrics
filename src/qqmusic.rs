//! QQ 音乐适配，摘自 PoseidonLi0514 的 TaskbarLyrics PR #2（0c1ad34）。
//! 播放控制仅绑定选中的桌面会话，不唤起窗口或模拟鼠标操作。
mod search;
mod timeline;
use crate::config::wide;
pub use search::fetch_lyrics;
use std::{
    path::PathBuf,
    ptr::null,
    time::{Duration, Instant},
};
pub use timeline::{Reading, Timeline};

pub const DESKTOP_ID: &str = "Tencent.QQMusic";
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
        || std::path::Path::new(source_id)
            .file_name()
            .and_then(|f| f.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("QQMusic.exe"))
}

#[derive(Clone, Copy)]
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
pub fn check() {
    assert!(is_qqmusic(DESKTOP_ID) && is_desktop(DESKTOP_ID));
    assert!(is_qqmusic("y.qq.com") && !is_desktop("y.qq.com"));
    assert!(!is_qqmusic("cloudmusic.exe"));
    assert!(is_desktop(r"C:\Music\QQMusic.exe"));
    assert!(!is_desktop("other-qqmusic.exe"));
    timeline::check();
    search::check();
}
