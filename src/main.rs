#![windows_subsystem = "windows"]
mod art;
mod bench;
mod config;
mod cover;
mod dashboard;
mod desktop;
mod flyout;
mod history;
mod host;
mod lyrics;
mod media;
mod menu;
mod motion;
mod net;
mod panel;
mod qqmusic;
mod stats;
mod update;
mod view;

fn main() {
    let args: Vec<_> = std::env::args().collect();
    if args.get(1).is_some_and(|s| s == "--apply-update") {
        if let Err(e) = update::apply(&args[2..]) {
            if let Ok(exe) = std::env::current_exe() {
                let _ = config::write(
                    &exe.with_file_name("update-error.log"),
                    e.to_string().as_bytes(),
                );
            }
            std::process::exit(1);
        }
        return;
    }
    if let Some(path) = args.get(2).filter(|_| args[1] == "--cover-audit") {
        if media::audit(std::path::Path::new(path)).is_err() {
            std::process::exit(2);
        }
        return;
    }
    if let Some(path) = args.get(2).filter(|_| args[1] == "--frame-probe") {
        let log = std::path::PathBuf::from(path);
        std::panic::set_hook(Box::new(move |err| {
            let _ = std::fs::write(&log, err.to_string());
            std::process::exit(1);
        }));
        panel::frame_probe(path.into());
        return;
    }
    if let Some(path) = args.get(2).filter(|_| args[1] == "--photo-counts") {
        dashboard::photo_counts(std::path::Path::new(path));
        return;
    }
    if let Some(path) = args
        .get(2)
        .filter(|_| args[1] == "--menu-shots" || args[1] == "--menu-probe")
    {
        let dir = std::path::Path::new(path);
        std::fs::create_dir_all(dir).unwrap();
        let log = dir.join("error.log");
        std::panic::set_hook(Box::new(move |e| {
            let _ = std::fs::write(&log, e.to_string());
        }));
        if args[1] == "--menu-shots" {
            menu::samples(dir)
        } else {
            menu::probe()
        }
        return;
    }
    if let Some(path) = args.get(2).filter(|_| args[1] == "--flyout-shots") {
        let dir = std::path::Path::new(path);
        std::fs::create_dir_all(dir).unwrap();
        let log = dir.join("error.log");
        std::panic::set_hook(Box::new(move |e| {
            let _ = std::fs::write(&log, e.to_string());
        }));
        flyout::samples(dir);
        return;
    }
    if let Some(path) = args.get(2).filter(|_| args[1] == "--alignment-shots") {
        bench::alignment(std::path::Path::new(path));
        return;
    }
    if let Some(path) = args.get(2).filter(|_| args[1] == "--parity") {
        bench::parity(std::path::Path::new(path));
        return;
    }
    if let Some(path) = args.get(2).filter(|_| args[1] == "--motion-test") {
        bench::motion(std::path::Path::new(path));
        return;
    }
    if let Some(path) = args.get(2).filter(|_| args[1] == "--online-test") {
        lyrics::online_check(std::path::Path::new(path));
        return;
    }
    if args.get(1).is_some_and(|s| s == "--adopt") {
        if history::migrate().is_err() {
            std::process::exit(1);
        }
        return;
    }
    if let Some(dir) = args.get(2).filter(|_| args[1] == "--history-test") {
        history::check(std::path::Path::new(dir)).unwrap();
        art::check_track(std::path::Path::new(dir));
        update::test(&std::path::Path::new(dir).join("relay")).unwrap();
        return;
    }
    if let Some(dir) = args.get(2).filter(|_| args[1] == "--shots") {
        let file = std::path::Path::new(dir).join("render-error.log");
        std::panic::set_hook(Box::new(move |err| {
            let _ = std::fs::write(&file, err.to_string());
        }));
        panel::shots(std::path::Path::new(dir));
        return;
    }
    if let Some(page) = args.get(1).and_then(|arg| match arg.as_str() {
        "--settings" => Some(0),
        "--stats" => Some(4),
        "--year" => Some(5),
        _ => None,
    }) {
        if history::migrate().is_err() || panel::run(page).is_err() {
            std::process::exit(2)
        }
        return;
    }
    if args.get(1).is_some_and(|s| s == "--test") {
        qqmusic::check();
        lyrics::check();
        stats::check();
        media::check();
        host::check();
        menu::check();
        flyout::check();
        return;
    }
    if let Some(dir) = args.get(2).filter(|_| args[1] == "--bench") {
        bench::run(dir);
        return;
    }
    if let Some(dir) = args.get(2).filter(|_| args[1] == "--samples") {
        bench::samples(dir);
        return;
    }
    if let Err(e) = host::run(&args[1..]) {
        if let Some(path) = args.windows(2).find(|a| a[0] == "--probe") {
            let _ = std::fs::write(
                &path[1],
                serde_json::json!({"error":e.to_string()}).to_string(),
            );
        } else {
            let _ = config::write(
                &config::home().join("last-error.log"),
                format!("{}  {e}", config::now()).as_bytes(),
            );
        }
        std::process::exit(1);
    }
}
