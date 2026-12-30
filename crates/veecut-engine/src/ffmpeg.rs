//! A ready-made ffmpeg for a computer without one. VeeCut runs the ffmpeg that is installed. When
//! there is none, or only an old one, the person can let it fetch a build with a fixed address, size
//! and SHA-256. Only VeeCut uses that one.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};

use crate::config;
use crate::download::{self, Pinned};
use crate::fsutil;
use crate::generate::Stop;

/// The version of every build here.
const VERSION: &str = "9.1";

struct Archive {
    pin: Pinned,
    url: &'static str,
    programs: &'static [&'static str],
}

// https://ffmpeg.martin-riedl.de, signed by Martin Riedl. Each program is an archive of its own.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const ARCHIVES: &[Archive] = &[
    Archive {
        pin: Pinned {
            label: "ffmpeg program",
            file: "ffmpeg.zip",
            bytes: 28_623_086,
            sha256: "1f66e9a690a7f1c9e60b012379f8869c11818d1797f45b21dbb2f2564ba61ae1",
        },
        url: "https://ffmpeg.martin-riedl.de/download/macos/arm64/1795207104_9.1/ffmpeg.zip",
        programs: &["ffmpeg"],
    },
    Archive {
        pin: Pinned {
            label: "ffprobe program",
            file: "ffprobe.zip",
            bytes: 28_541_295,
            sha256: "6ef2df5f575042923a28537ab37adf936f28bf3e7b85de23a1447ed447ec1dbd",
        },
        url: "https://ffmpeg.martin-riedl.de/download/macos/arm64/1795207104_9.1/ffprobe.zip",
        programs: &["ffprobe"],
    },
];

#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
const ARCHIVES: &[Archive] = &[
    Archive {
        pin: Pinned {
            label: "ffmpeg program",
            file: "ffmpeg.zip",
            bytes: 34_064_287,
            sha256: "35b3d82cccc2c1d644d49d15f5e57eb913a08ef68f798042c90eecec62c51f1e",
        },
        url: "https://ffmpeg.martin-riedl.de/download/macos/amd64/1795212433_9.1/ffmpeg.zip",
        programs: &["ffmpeg"],
    },
    Archive {
        pin: Pinned {
            label: "ffprobe program",
            file: "ffprobe.zip",
            bytes: 33_959_464,
            sha256: "41ca7b7cba7992e33f1da3f1bf54db8ec103a4d387b1bfac3162062e8b1074ad",
        },
        url: "https://ffmpeg.martin-riedl.de/download/macos/amd64/1795212433_9.1/ffprobe.zip",
        programs: &["ffprobe"],
    },
];

// https://www.gyan.dev/ffmpeg/builds, the build that `winget install Gyan.FFmpeg` installs.
#[cfg(all(windows, target_arch = "x86_64"))]
const ARCHIVES: &[Archive] = &[Archive {
    pin: Pinned {
        label: "ffmpeg program",
        file: "ffmpeg.zip",
        bytes: 119_467_219,
        sha256: "b9bbbb3acece000cbeec994f856649354e52c773807841e78908374b24d658fd",
    },
    url: "https://github.com/GyanD/codexffmpeg/releases/download/9.1/ffmpeg-9.1-essentials_build.zip",
    programs: &PROGRAMS,
}];

/// Linux has it in its package managers.
#[cfg(not(any(
    all(
        target_os = "macos",
        any(target_arch = "aarch64", target_arch = "x86_64")
    ),
    all(windows, target_arch = "x86_64")
)))]
const ARCHIVES: &[Archive] = &[];

const PROGRAMS: [&str; 2] = ["ffmpeg", "ffprobe"];

fn folder() -> PathBuf {
    let tools = config::home().join("tools");
    tools.join(format!("ffmpeg-{VERSION}"))
}

fn file_name(program: &str) -> String {
    format!("{program}{}", std::env::consts::EXE_SUFFIX)
}

/// `ffmpeg` or `ffprobe` as VeeCut fetched it, when it is here.
pub(crate) fn fetched(program: &str) -> Option<PathBuf> {
    let file = folder().join(file_name(program));
    file.is_file().then_some(file)
}

/// How many bytes [`fetch`] downloads. None where there is no build for this computer.
pub fn download_size() -> Option<u64> {
    let size = ARCHIVES.iter().map(|archive| archive.pin.bytes).sum();
    (size > 0).then_some(size)
}

/// Downloads ffmpeg and ffprobe for VeeCut alone. Ask first, with [`download_size`].
pub fn fetch(progress: &mut dyn FnMut(&str), cancel: &Stop) -> Result<()> {
    ensure!(
        !ARCHIVES.is_empty(),
        "VeeCut has no ffmpeg for this computer. Install it with your package manager."
    );
    let folder = folder();
    let total: u64 = ARCHIVES.iter().map(|archive| archive.pin.bytes).sum();
    let mut done = 0;
    for Archive { pin, url, programs } in ARCHIVES {
        // From a download that was stopped after the first of them.
        if programs.iter().all(|program| fetched(program).is_some()) {
            done += pin.bytes;
            continue;
        }
        let archive = folder.join(pin.file);
        // "Model download 40%" of this archive is less of both.
        let mut tell = |line: &str| {
            let percent = line
                .strip_suffix('%')
                .and_then(|line| line.rsplit(' ').next());
            match percent.and_then(|percent| percent.parse::<u64>().ok()) {
                Some(percent) => {
                    let percent = (done * 100 + pin.bytes * percent) / total;
                    progress(&format!("Getting ffmpeg {percent}%"));
                }
                None => progress(line),
            }
        };
        download::ensure_file(pin, url, &archive, &mut tell, cancel)?;
        done += pin.bytes;
        unpack(&archive, &folder).with_context(|| format!("unpacking {}", archive.display()))?;
        download::discard(&archive);
    }
    ensure!(
        PROGRAMS.iter().all(|program| fetched(program).is_some()),
        "the download had no ffmpeg in it; try again"
    );
    Ok(())
}

/// Takes the two programs out of `archive`, wherever they are in it.
fn unpack(archive: &Path, folder: &Path) -> Result<()> {
    let mut archive = zip::ZipArchive::new(fs::File::open(archive)?)?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i)?;
        let name = entry.name().rsplit('/').next().unwrap_or_default();
        let Some(program) = PROGRAMS.iter().find(|p| file_name(p) == name) else {
            continue;
        };
        let mut file = tempfile::NamedTempFile::new_in(folder)?;
        std::io::copy(&mut entry, &mut file)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let runs = fs::Permissions::from_mode(0o755);
            file.as_file().set_permissions(runs)?;
        }
        let place = folder.join(file_name(program));
        fsutil::put_in_place(file.into_temp_path(), |file| file.persist(&place))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    #[test]
    fn both_programs_come_out_of_an_archive_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        let plain = zip::write::SimpleFileOptions::default();
        for name in [
            "build/README.txt".to_string(),
            format!("build/bin/{}", file_name("ffmpeg")),
            format!("build/bin/{}", file_name("ffprobe")),
            "../outside".to_string(),
        ] {
            zip.start_file(name, plain).unwrap();
            zip.write_all(b"program").unwrap();
        }
        zip.finish().unwrap();
        let folder = dir.path().join("tools");
        fs::create_dir(&folder).unwrap();
        unpack(&path, &folder).unwrap();
        let mut found: Vec<_> = fs::read_dir(&folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        found.sort();
        assert_eq!(found, PROGRAMS.map(file_name));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(folder.join("ffmpeg")).unwrap().permissions();
            assert_eq!(mode.mode() & 0o777, 0o755);
        }
    }
}
