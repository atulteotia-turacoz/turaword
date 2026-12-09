//! `wordcraft-coauthor-server`: see `docs/coauthoring-server.md`.

use std::io::Write;

/// Log lines to standard error (systemd's journal reads them there). Levels: `RUST_LOG=warn|info|debug`.
struct Stderr;

static LOGGER: Stderr = Stderr;

impl log::Log for Stderr {
    fn enabled(&self, m: &log::Metadata<'_>) -> bool {
        m.level() <= log::max_level() && m.target().starts_with("wordcraft")
    }
    fn log(&self, r: &log::Record<'_>) {
        if self.enabled(r.metadata()) {
            let _ = writeln!(std::io::stderr(), "{} {}", r.level(), r.args());
        }
    }
    fn flush(&self) {}
}

fn main() -> std::process::ExitCode {
    let level = match std::env::var("RUST_LOG").unwrap_or_default().as_str() {
        "debug" => log::LevelFilter::Debug,
        "warn" => log::LevelFilter::Warn,
        "error" => log::LevelFilter::Error,
        _ => log::LevelFilter::Info,
    };
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(level);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cfg = match wordcraft_coauthor_server::config::from_args(&args, std::env::var("WORDCRAFT_COAUTHOR_SECRET").ok()) {
        Ok(c) => c,
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "{e}");
            return std::process::ExitCode::from(2);
        }
    };
    let data = cfg.data_dir.as_ref().map_or("memory only".to_string(), |d| d.display().to_string());
    match wordcraft_coauthor_server::start(cfg) {
        Ok(h) => {
            log::info!("listening on ws://{} (rooms: {data})", h.addr);
            h.wait();
            std::process::ExitCode::SUCCESS
        }
        Err(e) => {
            let _ = writeln!(std::io::stderr(), "can't listen: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
