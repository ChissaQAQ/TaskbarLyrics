//! 兼容原版以月份归档的 JSONL。导入只追加到当前版本目录，不解压任何用户提供的路径。
use crate::{
    config::{self, home},
    stats::{self, Segment, date, day},
};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{self, Cursor, Read, Write},
    path::{Path, PathBuf},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};
const LIMIT: u64 = 128 * 1024 * 1024;
pub fn parse(line: &str) -> Option<Segment> {
    let mut v: serde_json::Value =
        serde_json::from_str(line.trim_matches(['\u{feff}', '\0', ' ', '\r', '\t'])).ok()?;
    let data = v.as_object_mut()?;
    let mut clean = serde_json::Map::new();
    for (k, val) in std::mem::take(data) {
        if val.is_null() {
            continue;
        }
        let k = k.to_ascii_lowercase();
        if k == "d" {
            clean.insert(
                k,
                serde_json::Value::from(val.as_f64()?.clamp(0., 86400.) as u64),
            );
        } else {
            clean.insert(k, val);
        }
    }
    let s: Segment = serde_json::from_value(clean.into()).ok()?;
    if !(946684800..=7258118400).contains(&s.t)
        || s.o.unsigned_abs() > 840
        || s.s <= 0.
        || s.s > 86400.
        || s.ti.trim().is_empty()
        || s.p > 10000
    {
        return None;
    }
    Some(s)
}
pub fn files(dir: &Path) -> Vec<PathBuf> {
    let mut all: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|p| p.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl") && p.is_file() && !p.is_symlink())
        .collect();
    all.sort();
    all
}
fn collect(paths: &[PathBuf]) -> io::Result<Vec<Segment>> {
    let mut out = vec![];
    let mut remaining = LIMIT;
    for p in paths {
        let file = fs::File::open(p)?;
        if file.metadata()?.len() > LIMIT {
            return Err(io::Error::other("备份过大"));
        }
        let mut read = |input: &mut dyn Read| -> io::Result<()> {
            let mut bytes = vec![];
            input.take(remaining + 1).read_to_end(&mut bytes)?;
            remaining = remaining
                .checked_sub(bytes.len() as u64)
                .ok_or_else(|| io::Error::other("解压内容超过 128 MiB"))?;
            for row in bytes.split(|&c| c == 10).filter(|b| b.len() < 65536) {
                if let Some(s) = std::str::from_utf8(row).ok().and_then(parse) {
                    out.push(s)
                }
            }
            Ok(())
        };
        if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
            let mut archive = ZipArchive::new(file)?;
            if archive.len() > 2048 {
                return Err(io::Error::other("文件过多"));
            }
            for i in 0..archive.len() {
                let mut entry = archive.by_index(i)?;
                if entry.name().ends_with(".jsonl") {
                    read(&mut entry)?
                }
            }
        } else {
            read(&mut { file })?
        }
    }
    Ok(out)
}
fn identity(s: &Segment) -> (u64, String, String, String, u64) {
    (
        s.t,
        s.ti.clone(),
        s.ar.clone(),
        s.src.clone(),
        (s.s * 1000.).round() as u64,
    )
}
fn merge_to(paths: &[PathBuf], dir: &Path) -> io::Result<usize> {
    let mut seen: HashSet<_> = collect(&files(dir))?.iter().map(identity).collect();
    let mut months = BTreeMap::<String, Vec<u8>>::new();
    let mut n = 0;
    for row in collect(paths)? {
        if !seen.insert(identity(&row)) {
            continue;
        }
        let dt = date(day(row.t, row.o));
        let name = format!("{:04}-{:02}.jsonl", dt.wYear, dt.wMonth);
        let bytes = months.entry(name).or_default();
        serde_json::to_writer(&mut *bytes, &row)?;
        bytes.push(10);
        n += 1
    }
    fs::create_dir_all(dir)?;
    for (name, bytes) in months {
        let p = dir.join(name);
        let mut f = fs::OpenOptions::new().append(true).create(true).open(&p)?;
        if f.metadata()?.len() > 0 {
            f.write_all(b"\n")?
        }
        f.write_all(&bytes)?;
        f.sync_data()?;
    }
    Ok(n)
}
pub fn merge(paths: &[PathBuf]) -> io::Result<usize> {
    merge_to(paths, &stats::dir())
}
fn export_from(dir: &Path, dst: &Path) -> io::Result<()> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for path in files(dir) {
        zip.start_file(
            path.file_name().unwrap().to_string_lossy().to_string(),
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
        )?;
        io::copy(&mut fs::File::open(path)?, &mut zip)?;
    }
    let bytes = zip.finish()?.into_inner();
    config::write(dst, &bytes)
}
pub fn export(dst: &Path) -> io::Result<()> {
    export_from(&stats::dir(), dst)
}
// 标记最后落盘，失败后可以重试。合并按片段去重，不覆盖已有设置。
fn migrate_from(sources: &[PathBuf], dst: &Path) -> io::Result<usize> {
    let marker = dst.join("migration-v2.done");
    if marker.try_exists()? {
        return Ok(0);
    }
    let cfg = dst.join("config.json");
    if !cfg.try_exists()? {
        let mut configs = Vec::new();
        for source in sources {
            let file = source.join("config.json");
            if file.try_exists()? {
                configs.push((fs::metadata(&file)?.modified()?, file));
            }
        }
        if let Some((_, file)) = configs.into_iter().max_by_key(|x| x.0) {
            let bytes = fs::read(&file)?;
            let mut value: serde_json::Value =
                serde_json::from_slice(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(&bytes))?;
            let obj = value
                .as_object_mut()
                .ok_or_else(|| io::Error::other("旧版配置格式错误"))?;
            obj.retain(|_, v| !v.is_null());
            // WPF 默认联网，实验版有独立的联网开关。
            obj.entry("online").or_insert(true.into());
            obj.entry("mode").or_insert("taskbar".into());
            let parsed: config::Config = serde_json::from_value(value)?;
            config::write(&cfg, &serde_json::to_vec_pretty(&parsed)?)?;
        }
    }
    let mut paths = vec![];
    for source in sources {
        let dir = source.join("stats");
        if dir.try_exists()? {
            for entry in fs::read_dir(&dir)? {
                let entry = entry?;
                if entry.file_type()?.is_file()
                    && entry.path().extension().is_some_and(|s| s == "jsonl")
                {
                    paths.push(entry.path())
                }
            }
        }
    }
    let n = if paths.is_empty() {
        0
    } else {
        merge_to(&paths, &dst.join("stats"))?
    };
    config::write(&marker, n.to_string().as_bytes())?;
    Ok(n)
}
pub fn migrate() -> io::Result<usize> {
    let dst = home();
    if dst.join("migration-v2.done").try_exists()? {
        return Ok(0);
    }
    fs::create_dir_all(&dst)?;
    // 设置和主窗口可以同时启动，首次迁移期间只允许一个写入者。
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dst.join("migration.lock"))?;
    lock.lock()?;
    migrate_from(&config::legacy(false), &dst)
}
pub fn check(dir: &Path) -> io::Result<()> {
    let a = dir.join("source");
    let b = dir.join("imported");
    let v2 = dir.join("v2");
    let zip = dir.join("backup.zip");
    config::write(
        &a.join("2025-01.jsonl"),
        br#"{"t":1735812800,"o":480,"ti":"Demo","s":2.4,"d":3.4,"ar":null}
invalid
{"t":-1,"ti":"invalid"}
"#,
    )?;
    let old = dir.join("legacy");
    let source = old.join("config.json");
    let before = br#"{"offset_ms":-150,"monitor":1,"auto_align":"right","float_x":null}"#;
    config::write(&source, before)?;
    config::write(
        &old.join("stats/2024-01.jsonl"),
        &fs::read(a.join("2025-01.jsonl"))?,
    )?;
    assert_eq!(migrate_from(std::slice::from_ref(&old), &v2)?, 1);
    let cfg: config::Config = serde_json::from_slice(&fs::read(v2.join("config.json"))?)?;
    assert_eq!(
        (cfg.offset_ms, cfg.monitor, cfg.auto_align.as_str()),
        (-150, 1, "right")
    );
    assert!(cfg.online);
    assert_eq!(migrate_from(std::slice::from_ref(&old), &v2)?, 0);
    assert_eq!(collect(&files(&v2.join("stats")))?.len(), 1);
    assert_eq!(fs::read(source)?, before);
    export_from(&a, &zip)?;
    assert_eq!(merge_to(&[zip], &b)?, 1);
    assert_eq!(merge_to(&files(&a), &b)?, 0);
    assert_eq!(collect(&files(&b))?[0].d, 3);
    config::write(
        &b.join("mixed.jsonl"),
        br#"{"t":1735812800,"ti":"Video","src":"app.minipane.desktop","ty":"music","s":600}
{"t":1735812900,"ti":"MV","src":"cloudmusic.exe","ty":"video","ar":"A","s":300}
{"t":1735812950,"ti":"index.html#?lang=zh-cn&app_test=1","src":"launcher","ty":"music","ar":"Publisher","s":100}
{"t":1735813000,"ti":"Song","src":"cloudmusic.exe","s":200,"p":1}
"#,
    )?;
    let mut index = stats::History::default();
    let mut rows = vec![];
    assert_eq!(index.refresh(&b, &mut rows), 2);
    assert_eq!(index.refresh(&b, &mut rows), 0);
    assert_eq!(rows.len(), 1);
    assert_eq!(stats::report(&rows, 5, 2025, "", 0, true).secs, 200.);
    assert_eq!(collect(&files(&b))?.len(), 5);
    assert!(serde_json::to_value(&rows[0])?.get("fileId").is_none());
    let earlier = b.join("2025-01.jsonl");
    let original = fs::read(&earlier)?;
    let mut changed = original.clone();
    changed.extend_from_slice(br#"{"t":1735812860,"ti":"Earlier","src":"cloudmusic.exe","s":18}"#);
    config::write(&earlier, &changed)?;
    assert_eq!(index.refresh(&b, &mut rows), 1);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].ti, "Earlier");
    config::write(&earlier, &original)?;
    assert_eq!(index.refresh(&b, &mut rows), 1);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].ti, "Song");
    Ok(())
}
