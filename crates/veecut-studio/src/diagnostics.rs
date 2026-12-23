//! What a person can send when something breaks: a crash log on this computer, and a short text
//! about the installation to copy into a bug report. VeeCut sends nothing by itself.

use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::time::SystemTime;

use eframe::egui;
use veecut_engine::config::{self, Config};
use veecut_engine::media;

pub(crate) const VERSION: &str =
    concat!(env!("CARGO_PKG_VERSION"), " (", env!("VEECUT_COMMIT"), ")");

const ISSUES: &str = "https://github.com/Demonbane18/veecut-studio/issues/new/choose";

/// A crash log not shown yet. Once shown it becomes `seen-<time>.txt`.
const CRASH: &str = "crash-";
/// A worker that failed while the app went on.
const WORKER: &str = "worker-";
/// Logs of each kind that stay.
const KEEP: usize = 5;

fn folder() -> PathBuf {
    config::home().join("logs")
}

/// Writes a log for every panic from now on, besides the usual output.
pub(crate) fn log_crashes() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            write_log(&folder(), info);
            before(info);
        }));
    });
}

fn write_log(folder: &Path, info: &PanicHookInfo<'_>) {
    let thread = std::thread::current();
    // The window runs on the main thread; a panic there ends the app.
    let kind = if thread.name() == Some("main") {
        CRASH
    } else {
        WORKER
    };
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs());
    let text = without_home(&format!(
        "VeeCut Studio {VERSION} on {} {}\nthread {}: {info}\n\n{}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        thread.name().unwrap_or("without a name"),
        std::backtrace::Backtrace::force_capture()
    ));
    // Nothing more can be done about a log that cannot be written.
    let _ = std::fs::create_dir_all(folder);
    let _ = std::fs::write(folder.join(format!("{kind}{stamp}.txt")), text);
}

/// The logs in `folder` whose names start with `kind`, oldest first.
fn logs(folder: &Path, kind: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| {
            path.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with(kind) && name.ends_with(".txt"))
        })
        .collect();
    found.sort();
    found
}

/// Whether the app crashed since it last asked. Drops all but the newest logs.
pub(crate) fn crashed_last_time() -> bool {
    crashed_in(&folder())
}

fn crashed_in(folder: &Path) -> bool {
    let crashes = logs(folder, CRASH);
    for path in &crashes {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let _ = std::fs::rename(path, path.with_file_name(name.replacen(CRASH, "seen-", 1)));
    }
    for kind in ["seen-", WORKER] {
        let old = logs(folder, kind);
        for path in old.iter().rev().skip(KEEP) {
            let _ = std::fs::remove_file(path);
        }
    }
    !crashes.is_empty()
}

/// `text` with the person's home folder, and so their user name, left out.
fn without_home(text: &str) -> String {
    match std::env::home_dir() {
        Some(home) if home.as_os_str().len() > 1 => text.replace(&*home.to_string_lossy(), "~"),
        _ => text.to_owned(),
    }
}

/// The text for a bug report: versions, connected agents by name, the last error and the newest
/// log. No keys, notes, transcripts or project content.
fn details(last_error: Option<&str>) -> String {
    let ffmpeg = match media::ffmpeg() {
        Ok(path) => path.display().to_string(),
        Err(error) => format!("{error:#}"),
    };
    let config = Config::load().unwrap_or_default();
    let agents: Vec<&str> = config
        .agent
        .connected()
        .into_iter()
        .map(|kind| kind.name())
        .collect();
    let folder = folder();
    let log = ["seen-", WORKER]
        .iter()
        .filter_map(|kind| logs(&folder, kind).pop())
        .max_by_key(|path| {
            std::fs::metadata(path)
                .and_then(|meta| meta.modified())
                .ok()
        })
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map_or_else(
            || "none".into(),
            |text| text.lines().take(40).collect::<Vec<_>>().join("\n"),
        );
    without_home(&format!(
        "VeeCut Studio {VERSION}\nSystem: {} {}\nffmpeg: {ffmpeg}\nConnected agents: {}\nLast error: {}\nLast crash log:\n{log}\n",
        std::env::consts::OS,
        std::env::consts::ARCH,
        if agents.is_empty() {
            "none".into()
        } else {
            agents.join(", ")
        },
        last_error.unwrap_or("none"),
    ))
}

/// The version and the two buttons a bug report needs.
pub(crate) fn footer(ui: &mut egui::Ui, last_error: Option<&str>) {
    ui.separator();
    ui.label(format!("VeeCut Studio {VERSION}"));
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("Copy details for a bug report")
            .on_hover_text(
                "Versions, the last error and the last crash log. No keys, notes or project content.",
            )
            .clicked()
        {
            ui.ctx().copy_text(details(last_error));
        }
        ui.hyperlink_to("Report a problem", ISSUES);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crash_is_reported_once_and_old_logs_go() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!crashed_in(dir.path()), "no folder yet is no crash");
        for time in 10..18 {
            std::fs::write(dir.path().join(format!("worker-{time}.txt")), "w").unwrap();
        }
        assert!(
            !crashed_in(dir.path()),
            "a failed worker did not end the app"
        );
        std::fs::write(dir.path().join("crash-20.txt"), "c").unwrap();
        assert!(crashed_in(dir.path()));
        assert!(!crashed_in(dir.path()), "shown once");
        assert_eq!(logs(dir.path(), "seen-").len(), 1);
        let left = logs(dir.path(), WORKER);
        assert_eq!(left.len(), KEEP);
        assert!(left[0].ends_with("worker-13.txt"), "the newest stay");
    }

    #[test]
    fn a_panic_in_a_worker_leaves_a_log_without_the_user_name() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().to_owned();
        let before = std::panic::take_hook();
        // Other tests may panic on purpose meanwhile.
        std::panic::set_hook(Box::new(move |info| {
            if std::thread::current().name() == Some("waveform") {
                write_log(&folder, info);
            }
        }));
        let home = std::env::home_dir().unwrap();
        let secret = home.join("video.mp4").display().to_string();
        let result = std::thread::Builder::new()
            .name("waveform".into())
            .spawn(move || panic!("could not read {secret}"))
            .unwrap()
            .join();
        std::panic::set_hook(before);
        assert!(result.is_err());
        let log = std::fs::read_to_string(&logs(dir.path(), WORKER)[0]).unwrap();
        assert!(
            log.contains("thread waveform") && log.contains("could not read ~"),
            "{log}"
        );
        assert!(log.starts_with(&format!("VeeCut Studio {VERSION}")));
        assert!(!log.contains(&*home.to_string_lossy()));
    }
}
