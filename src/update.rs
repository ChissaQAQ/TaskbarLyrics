//! 更新只从官方仓库解析版本。检查不下载，安装时重新查询并校验摘要。
use crate::config::{hash, home, now, wide, write};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use windows_sys::Win32::{Foundation::*, System::Threading::*};

const EXE: &str = "TaskbarLyrics.exe";
const NEW: &str = "TaskbarLyrics-new.exe";
const REPO: &str = "https://github.com/ChissaQAQ/TaskbarLyrics/releases/download/";
type Version = [u32; 4];
fn version(s: &str) -> Option<Version> {
    let (s, rc) = match s.split_once("-rc.") {
        Some((s, n)) => (s, n.parse::<u32>().ok()?.min(u32::MAX - 1)),
        None => (s, u32::MAX),
    };
    let mut p = s.split('.');
    let v = [
        p.next()?.parse().ok()?,
        p.next()?.parse().ok()?,
        p.next()?.parse().ok()?,
        rc,
    ];
    p.next().is_none().then_some(v)
}
struct Release {
    tag: String,
    url: String,
    digest: String,
    size: u64,
}
fn select(list: &[Value], current: Version) -> Option<Release> {
    list.iter()
        .filter_map(|r| {
            let tag = r["tag_name"].as_str()?;
            let v = version(tag.strip_prefix('v')?)?;
            if v <= current
                || r["draft"] != false
                || (current[3] == u32::MAX && (r["prerelease"] != false || v[3] != u32::MAX))
            {
                return None;
            }
            let file = r["assets"].as_array()?.iter().find(|a| a["name"] == EXE)?;
            let url = format!("{REPO}{tag}/{EXE}");
            if file["browser_download_url"] != url {
                return None;
            }
            Some((
                v,
                Release {
                    tag: tag.into(),
                    url,
                    digest: file["digest"].as_str().unwrap_or("").into(),
                    size: file["size"].as_u64().unwrap_or(0),
                },
            ))
        })
        .max_by_key(|x| x.0)
        .map(|x| x.1)
}
fn latest() -> io::Result<Option<Release>> {
    let data = crate::net::query("https://api.github.com/repos/ChissaQAQ/TaskbarLyrics/releases")
        .ok_or_else(|| io::Error::other("检查失败，请检查网络"))?;
    Ok(select(
        data.as_array()
            .ok_or_else(|| io::Error::other("发布信息无效"))?,
        version(env!("CARGO_PKG_VERSION")).unwrap(),
    ))
}
pub fn check(manual: bool) -> Option<std::thread::JoinHandle<String>> {
    let path = home().join("update.txt");
    if !manual
        && fs::metadata(&path)
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|d| d.as_secs() < 86400))
    {
        return None;
    }
    Some(std::thread::spawn(move || {
        let text = match latest() {
            Ok(Some(r)) => format!("发现新版本 {}", r.tag),
            Ok(None) => "当前已是最新版本".into(),
            Err(e) => e.to_string(),
        };
        let _ = write(&path, format!("{text}\n检查时间 {}", now()).as_bytes());
        text
    }))
}
fn verified(r: &Release, data: &[u8]) -> bool {
    data.starts_with(b"MZ")
        && data.len() >= 1024 * 1024
        && r.size == data.len() as u64
        && r.digest == format!("sha256:{:x}", Sha256::digest(data))
}
pub struct Download(PathBuf, Release);
pub fn download() -> io::Result<Download> {
    let r = latest()?.ok_or_else(|| io::Error::other("没有可用的更新"))?;
    let bytes =
        crate::net::get(&r.url).ok_or_else(|| io::Error::other("下载失败，请从发布页手动更新"))?;
    if !verified(&r, &bytes) {
        return Err(io::Error::other("文件校验失败，已取消安装"));
    }
    let path = home().join("updates").join(NEW);
    write(&path, &bytes)?;
    Ok(Download(path, r))
}

// 设置和歌词条分属不同进程。只通知同一安装路径的歌词条正常退出。
pub struct ExitEvent(HANDLE);
impl ExitEvent {
    pub fn open() -> io::Result<Self> {
        let exe = std::env::current_exe()?;
        let name = wide(&format!(
            "Local\\TaskbarLyrics.Update.{}",
            hash(&exe.to_string_lossy().to_lowercase())
        ));
        let h = unsafe { CreateEventW(std::ptr::null(), 0, 0, name.as_ptr()) };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Self(h))
    }
    pub fn signaled(&self) -> bool {
        unsafe { WaitForSingleObject(self.0, 0) == WAIT_OBJECT_0 }
    }
}
impl Drop for ExitEvent {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}

pub fn install(Download(file, r): Download) -> io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let _lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(&file)?;
    if fs::metadata(&file)?.len() != r.size || !verified(&r, &fs::read(&file)?) {
        return Err(io::Error::other("更新文件已变更"));
    }
    let target = std::env::current_exe()?;
    if !valid_name(&target, EXE) {
        return Err(io::Error::other("程序已改名，请手动更新"));
    }
    let event = ExitEvent::open()?;
    Command::new(file)
        .arg("--apply-update")
        .arg(target)
        .arg(std::process::id().to_string())
        .spawn()?;
    unsafe {
        SetEvent(event.0);
    }
    Ok(())
}
fn valid_name(p: &Path, name: &str) -> bool {
    p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(name))
}
fn wait_for_exit(pid: u32) -> io::Result<()> {
    if pid == 0 || pid == std::process::id() {
        return Err(io::Error::other("进程号无效"));
    }
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if h.is_null() {
            let e = io::Error::last_os_error();
            return if e.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
                Ok(())
            } else {
                Err(e)
            };
        }
        let status = WaitForSingleObject(h, 30000);
        CloseHandle(h);
        if status != WAIT_OBJECT_0 {
            return Err(io::Error::other("旧进程未退出"));
        }
    }
    Ok(())
}
fn copy_new(from: &Path, to: &Path) -> io::Result<()> {
    let mut file = fs::File::create_new(to)?;
    io::copy(&mut fs::File::open(from)?, &mut file)?;
    file.sync_all()
}
// 兼容 1.x 的 --apply-update <原路径> <进程号>。在目标卷准备完整文件再替换。
fn replace(
    source: &Path,
    target: &Path,
    launch: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    if !valid_name(source, NEW)
        || !valid_name(target, EXE)
        || !target.is_absolute()
        || !fs::symlink_metadata(target)?.is_file()
        || source.parent().is_none_or(|p| !valid_name(p, "updates"))
    {
        return Err(io::Error::other("更新路径无效"));
    }
    let suffix = format!("{}-{}", now(), std::process::id());
    let backup = target.with_extension(format!("{suffix}.old"));
    let staged = target.with_extension(format!("{suffix}.tmp"));
    copy_new(source, &staged)?;
    copy_new(target, &backup)?;
    for attempt in 0..60 {
        match fs::rename(&staged, target) {
            Ok(()) => break,
            Err(e) if attempt < 59 && matches!(e.raw_os_error(), Some(5 | 32)) => {
                std::thread::sleep(Duration::from_millis(250))
            }
            Err(e) => return Err(e),
        }
    }
    if let Err(e) = launch(target) {
        fs::rename(backup, target)?;
        return Err(e);
    }
    Ok(())
}
pub fn apply(args: &[String]) -> io::Result<()> {
    let [target, pid] = args else {
        return Err(io::Error::other("更新参数无效"));
    };
    let pid = pid.parse().map_err(|_| io::Error::other("进程号无效"))?;
    wait_for_exit(pid)?;
    let path = Path::new(target);
    replace(&std::env::current_exe()?, path, |p| {
        let mut child = Command::new(p).current_dir(p.parent().unwrap()).spawn()?;
        for _ in 0..20 {
            std::thread::sleep(Duration::from_millis(100));
            if let Some(code) = child.try_wait()? {
                if !code.success() {
                    return Err(io::Error::other("新版启动失败"));
                }
                break;
            }
        }
        Ok(())
    })
}
pub fn test(dir: &Path) -> io::Result<()> {
    let release = |tag: &str, pre: bool| {
        serde_json::json!({"tag_name":tag,"draft":false,"prerelease":pre,
        "assets":[{"name":EXE,"browser_download_url":format!("{REPO}{tag}/{EXE}")}]})
    };
    let list = [
        release("v1.0.32", false),
        release("v2.1.0-rc.2", true),
        release("v2.0.0", false),
    ];
    // 同版本的正式版应能覆盖候选版，正式版用户继续跳过后续预发布。
    assert_eq!(
        select(&list[2..], version("2.0.0-rc.1").unwrap())
            .unwrap()
            .tag,
        "v2.0.0"
    );
    assert_eq!(
        select(&list, version("2.0.0-rc.1").unwrap()).unwrap().tag,
        "v2.1.0-rc.2"
    );
    assert_eq!(
        select(&list, version("1.0.32").unwrap()).unwrap().tag,
        "v2.0.0"
    );
    assert!(select(&list, version("2.0.0").unwrap()).is_none());
    let stable = [release("v2.0.1", false)];
    assert_eq!(
        select(&stable, version("2.0.0").unwrap()).unwrap().tag,
        "v2.0.1"
    );
    assert!(select(&stable, version("2.0.1").unwrap()).is_none());
    let mut bad = release("v2.0.1", false);
    bad["assets"][0]["browser_download_url"] = "https://example.org/a".into();
    assert!(select(&[bad], version("2.0.0").unwrap()).is_none());
    let mut data = vec![0; 1024 * 1024];
    data[..2].copy_from_slice(b"MZ");
    let mut r = select(&list, version("1.0.0").unwrap()).unwrap();
    r.size = data.len() as u64;
    r.digest = format!("sha256:{:x}", Sha256::digest(&data));
    assert!(verified(&r, &data));
    data[99] = 1;
    assert!(!verified(&r, &data));
    fs::create_dir(dir)?;
    let src = dir.join("updates").join(NEW);
    fs::create_dir_all(src.parent().unwrap())?;
    copy_new(&std::env::current_exe()?, &src)?;
    for fail in [true, false] {
        let dst = dir
            .join(if fail { "rollback" } else { "upgrade" })
            .join(EXE);
        fs::create_dir_all(dst.parent().unwrap())?;
        fs::write(&dst, b"original")?;
        let result = replace(&src, &dst, |p| {
            if fail {
                Err(io::Error::other("模拟启动失败"))
            } else {
                if !Command::new(p).arg("--test").status()?.success() {
                    return Err(io::Error::other("新版本自测失败"));
                }
                Ok(())
            }
        });
        assert_eq!(result.is_err(), fail);
        assert_eq!(fs::read(&dst)? == b"original", fail);
    }
    Ok(())
}
