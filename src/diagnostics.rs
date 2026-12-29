//! 只接受固定的事件描述。歌曲、播放器标识、路径和网络地址不进入日志。
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
    sync::{
        OnceLock,
        mpsc::{self, SyncSender},
    },
};
use windows_sys::Win32::{Foundation::SYSTEMTIME, System::SystemInformation::GetLocalTime};

const LIMIT: u64 = 64 * 1024;
static LOG: OnceLock<SyncSender<(SYSTEMTIME, &'static str)>> = OnceLock::new();

pub fn start() {
    let dir = crate::config::home().join("diagnostics");
    let (tx, rx) = mpsc::sync_channel(64);
    if std::thread::Builder::new()
        .name("diagnostics".into())
        .spawn(move || {
            for (at, message) in rx {
                let _ = append(&dir, at, message);
            }
        })
        .is_ok()
    {
        let _ = LOG.set(tx);
        event(concat!("启动任务栏歌词 ", env!("CARGO_PKG_VERSION")));
    }
}

pub fn event(message: &'static str) {
    if let Some(tx) = LOG.get() {
        let mut t = SYSTEMTIME::default();
        unsafe { GetLocalTime(&mut t) };
        let _ = tx.try_send((t, message));
    }
}

fn append(dir: &Path, t: SYSTEMTIME, message: &str) -> io::Result<()> {
    let line = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}  {message}\r\n",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    );
    fs::create_dir_all(dir)?;
    let log = dir.join("current.log");
    if log
        .metadata()
        .is_ok_and(|m| m.len() + line.len() as u64 > LIMIT)
    {
        fs::rename(&log, dir.join("previous.log"))?;
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)?
        .write_all(line.as_bytes())
}

pub fn open() -> io::Result<()> {
    let dir = crate::config::home().join("diagnostics");
    fs::create_dir_all(&dir)?;
    std::process::Command::new("explorer.exe")
        .arg(dir)
        .spawn()
        .map(|_| ())
}

pub fn check(dir: &Path) -> io::Result<()> {
    let dir = dir.join("diagnostics");
    fs::create_dir_all(&dir)?;
    let log = dir.join("current.log");
    for ch in [b'a', b'b'] {
        fs::write(&log, vec![ch; LIMIT as usize])?;
        append(&dir, SYSTEMTIME::default(), "测试")?;
        assert!(fs::read_to_string(&log)?.ends_with("测试\r\n"));
        assert_eq!(fs::read(dir.join("previous.log"))?[0], ch);
    }
    Ok(())
}
