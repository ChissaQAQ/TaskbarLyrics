use crate::config::wide;
use std::{
    ptr::{null, null_mut},
    sync::mpsc,
    time::Duration,
};
use windows_sys::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::Registry::*,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};
pub const ICON_MSG: u32 = WM_APP + 141;
pub fn panel(arg: &str) {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).arg(arg).spawn();
    }
}
pub fn high_contrast() -> bool {
    use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    let mut hc = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as _,
        ..Default::default()
    };
    unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cbSize,
            (&mut hc as *mut HIGHCONTRASTW).cast(),
            0,
        ) != 0
            && hc.dwFlags & HCF_HIGHCONTRASTON != 0
    }
}

// 从同一组 PE 图标中按缩放选取尺寸。共享句柄由系统管理。
fn app_icon(size: i32) -> HICON {
    unsafe {
        LoadImageW(
            windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(null()),
            101usize as *const u16,
            IMAGE_ICON,
            size,
            size,
            LR_SHARED,
        )
    }
}
pub fn frame(dark: bool) -> Option<(HWND, bool)> {
    use windows_sys::Win32::System::Threading::GetCurrentThreadId;
    unsafe extern "system" fn visit(hwnd: HWND, ctx: LPARAM) -> i32 {
        let mut title = [0u16; 64];
        unsafe {
            let n = GetWindowTextW(hwnd, title.as_mut_ptr(), 64);
            if !String::from_utf16_lossy(&title[..n as usize]).starts_with("任务栏歌词 - ") {
                return 1;
            }
            *(ctx as *mut HWND) = hwnd;
        }
        0
    }
    // 每个独立面板各有自己的 UI 线程。保留系统标题栏的贴靠、拖动、系统菜单。
    let mut h: HWND = null_mut();
    unsafe {
        EnumThreadWindows(
            GetCurrentThreadId(),
            Some(visit),
            (&mut h as *mut HWND) as _,
        );
    }
    if h.is_null() {
        return None;
    }
    Some((h, style(h, dark)))
}
fn style(hwnd: HWND, dark: bool) -> bool {
    use windows_sys::Win32::{Graphics::Dwm::*, UI::HiDpi::*};
    unsafe {
        let dpi = GetDpiForWindow(hwnd);
        for (kind, metric) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
            let icon = app_icon(GetSystemMetricsForDpi(metric, dpi));
            if !icon.is_null() {
                SendMessageW(hwnd, WM_SETICON, kind as _, icon as _);
            }
        }
        if high_contrast() {
            return true;
        }
        let mut ok = true;
        for (attr, value) in [
            (DWMWA_USE_IMMERSIVE_DARK_MODE, dark as i32),
            (DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND),
            (DWMWA_CAPTION_COLOR, if dark { 0x202020 } else { 0xf3f3f3 }),
            (DWMWA_TEXT_COLOR, if dark { 0xffffff } else { 0x1b1b1b }),
        ] {
            // 旧系统不支持的属性由 DWM 忽略。
            ok &= DwmSetWindowAttribute(hwnd, attr as _, (&value as *const i32).cast(), 4) >= 0;
        }
        ok
    }
}
pub fn light() -> bool {
    is_light(w!("SystemUsesLightTheme"))
}
pub fn apps_light() -> bool {
    is_light(w!("AppsUseLightTheme"))
}
fn is_light(key: *const u16) -> bool {
    unsafe {
        let mut value = 0u32;
        let mut size = 4;
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            key,
            RRF_RT_REG_DWORD,
            null_mut(),
            (&mut value as *mut u32).cast(),
            &mut size,
        ) == 0
            && value == 1
    }
}
pub fn taskbar(index: i32) -> HWND {
    unsafe {
        if index == 0 {
            return FindWindowW(w!("Shell_TrayWnd"), null());
        }
        let mut h = null_mut();
        for _ in 0..index {
            h = FindWindowExW(null_mut(), h, w!("Shell_SecondaryTrayWnd"), null());
            if h.is_null() {
                break;
            }
        }
        h
    }
}
pub fn full(hwnd: HWND) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.is_null() || fg == GetDesktopWindow() || fg == GetShellWindow() || fg == hwnd {
            return false;
        }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) != monitor {
            return false;
        }
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as _,
            ..Default::default()
        };
        let mut r = RECT::default();
        if GetMonitorInfoW(monitor, &mut info) == 0 || GetWindowRect(fg, &mut r) == 0 {
            return false;
        }
        let mut name = [0u16; 64];
        let n = GetClassNameW(fg, name.as_mut_ptr(), 64);
        if matches!(
            &*String::from_utf16_lossy(&name[..n.max(0) as usize]),
            "Progman" | "WorkerW" | "Shell_TrayWnd"
        ) {
            return false;
        }
        let b = info.rcMonitor;
        r.left <= b.left && r.top <= b.top && r.right >= b.right && r.bottom >= b.bottom
    }
}
pub struct Icon(NOTIFYICONDATAW);
impl Icon {
    pub fn tooltip(&mut self, title: &str, artist: &str, locked: bool) {
        let mut buf = [0u16; 128];
        let s = format!(
            "{}{}{}",
            if locked { "[锁] " } else { "" },
            if title.is_empty() {
                "任务栏歌词"
            } else {
                title
            },
            if artist.is_empty() {
                String::new()
            } else {
                format!(" - {artist}")
            }
        );
        for (i, c) in s.encode_utf16().take(62).enumerate() {
            buf[i] = c
        }
        if self.0.szTip != buf {
            self.0.szTip = buf;
            unsafe {
                Shell_NotifyIconW(NIM_MODIFY, &self.0);
            }
        }
    }
    pub fn new(hwnd: HWND) -> Option<Self> {
        unsafe {
            let mut v = NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as _,
                uID: 2,
                hWnd: hwnd,
                uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE,
                uCallbackMessage: ICON_MSG,
                hIcon: app_icon(GetSystemMetrics(SM_CXSMICON)),
                ..Default::default()
            };
            let tip = wide("任务栏歌词");
            v.szTip[..tip.len()].copy_from_slice(&tip);
            (Shell_NotifyIconW(NIM_ADD, &v) != 0).then_some(Self(v))
        }
    }
}
impl Drop for Icon {
    fn drop(&mut self) {
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &self.0);
        }
    }
}
pub fn gap(width: i32, used: Vec<(i32, i32)>, right: bool) -> Option<(i32, i32)> {
    pick(width, used, right, 280, None)
}
fn pick(
    width: i32,
    mut used: Vec<(i32, i32)>,
    right: bool,
    want: i32,
    previous: Option<(i32, i32)>,
) -> Option<(i32, i32)> {
    used.sort_unstable();
    used.push((width, width));
    let mut start = 0;
    let mut gaps = vec![];
    for (l, r) in used {
        let end = (l - 6).min(width);
        if end - start > 60 {
            gaps.push((start, end))
        }
        start = start.max(r + 6)
    }
    let overlaps = |(a, b): (i32, i32)| previous.is_some_and(|(l, r)| a < r && b > l);
    let home = |(a, b): (i32, i32)| if right { b > width / 2 } else { a < width / 2 };
    let center = if right { width * 3 / 4 } else { width / 4 };
    let home_min = if previous.is_some_and(|g| !home(g)) {
        160
    } else {
        60
    };
    let has_home = gaps.iter().any(|&g| home(g) && g.1 - g.0 > home_min);
    gaps.into_iter()
        .filter(|&g| !has_home || home(g) && g.1 - g.0 > home_min)
        .max_by_key(|&(a, b)| {
            let size = b - a + if overlaps((a, b)) { 12 } else { 0 };
            if has_home && size >= want {
                (true, overlaps((a, b)), -((a + b) / 2 - center).abs())
            } else {
                (false, false, size)
            }
        })
}
pub fn watch(
    tray: HWND,
    exclude: HWND,
    right: bool,
    want: i32,
) -> mpsc::Receiver<Option<(i32, i32)>> {
    let (tx, rx) = mpsc::channel();
    let tray = tray as usize;
    let exclude = exclude as usize;
    std::thread::spawn(move || unsafe {
        use windows::Win32::{System::Com::*, UI::Accessibility::*};
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return;
        }
        if let Ok(uia) =
            CoCreateInstance::<_, IUIAutomation2>(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
        {
            let _ = uia.SetConnectionTimeout(2000);
            let _ = uia.SetTransactionTimeout(2000);
            let mut pending = None;
            let mut previous = None;
            loop {
                let h = tray as HWND;
                let mut bounds = RECT::default();
                if GetWindowRect(h, &mut bounds) == 0 {
                    break;
                }
                let width = bounds.right - bounds.left;
                let result = (|| -> windows::core::Result<_> {
                    let root = uia.ElementFromHandle(windows::Win32::Foundation::HWND(h))?;
                    let children =
                        root.FindAll(TreeScope_Descendants, &uia.CreateTrueCondition()?)?;
                    let mut used = vec![];
                    for i in 0..children.Length()?.min(512) {
                        let Ok(item) = children.GetElement(i) else {
                            continue;
                        };
                        let Ok(r) = item.CurrentBoundingRectangle() else {
                            continue;
                        };
                        if r.bottom <= bounds.top
                            || r.top >= bounds.bottom
                            || r.right <= r.left
                            || r.right - r.left > width / 2
                        {
                            continue;
                        }
                        if item.CurrentIsOffscreen().is_ok_and(|b| b.as_bool())
                            || item
                                .CurrentNativeWindowHandle()
                                .is_ok_and(|v| v.0 as usize == exclude)
                        {
                            continue;
                        }
                        let kind = item.CurrentControlType()?;
                        if kind == UIA_PaneControlTypeId
                            || kind == UIA_ToolBarControlTypeId
                            || kind == UIA_GroupControlTypeId
                        {
                            continue;
                        }
                        used.push((
                            (r.left - bounds.left).max(0),
                            (r.right - bounds.left).min(width),
                        ));
                    }
                    Ok(if used.is_empty() {
                        None
                    } else {
                        Some(pick(width, used, right, want, previous))
                    })
                })();
                if let Ok(Some(value)) = result {
                    if pending.is_none() || pending == Some(value) {
                        previous = value;
                        if tx.send(value).is_err() {
                            break;
                        }
                    }
                    pending = Some(value);
                } else if tx.send(None).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_secs(2));
                if IsWindow(exclude as HWND) == 0 {
                    break;
                }
            }
        }
        CoUninitialize()
    });
    rx
}
const RUN: *const u16 = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE: *const u16 = w!("TaskbarLyrics");
pub fn autostart() -> bool {
    unsafe {
        let mut value = vec![0u16; 32768];
        let mut n = (value.len() * 2) as u32;
        if RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            VALUE,
            RRF_RT_REG_SZ,
            null_mut(),
            value.as_mut_ptr().cast(),
            &mut n,
        ) != 0
        {
            return false;
        }
        let path = String::from_utf16_lossy(&value[..n as usize / 2]);
        let path = path.trim_end_matches('\0').trim().trim_matches('"');
        std::env::current_exe().is_ok_and(|p| p.to_string_lossy().eq_ignore_ascii_case(path))
    }
}
// 沿用 1.x 启动项，只有用户切换开关时才写入。
pub fn set_autostart(enable: bool) -> std::io::Result<()> {
    let exe = std::env::current_exe()?;
    let path = wide(&format!("\"{}\"", exe.display()));
    let result = unsafe {
        if enable {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                VALUE,
                REG_SZ,
                path.as_ptr().cast(),
                (path.len() * 2) as u32,
            )
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, VALUE)
        }
    };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::from_raw_os_error(result as i32))
    }
}
