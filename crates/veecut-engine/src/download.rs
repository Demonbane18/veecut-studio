//! Files VeeCut fetches once and keeps in its home folder: speech models, voices and the program
//! that runs them. Each one has a fixed size and SHA-256, so a changed, broken or tampered file is
//! never used.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};

use crate::generate::Stop;

/// One file at one version.
pub(crate) struct Pinned {
    /// What it is, in the words of a message: "large-v3-turbo whisper model".
    pub label: &'static str,
    /// Its name on disk.
    pub file: &'static str,
    pub bytes: u64,
    /// Lowercase hex.
    pub sha256: &'static str,
}

/// How long a server may say nothing before a connection counts as broken off.
const SILENCE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 30 });
/// How often in a row a connection may bring nothing before the download gives up.
const TRIES: u32 = 8;
/// How often something that waits looks at Cancel.
const MOMENT: Duration = Duration::from_millis(100);

impl Pinned {
    /// Whether the file is there, by its size alone: quick enough to ask for a list.
    pub(crate) fn is_at(&self, path: &Path) -> bool {
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() == self.bytes)
    }
}

/// Makes sure the pinned file is at `path`, downloading it from `url` when it is missing or not the
/// pinned one.
pub(crate) fn ensure_file(
    pin: &Pinned,
    url: &str,
    path: &Path,
    progress: &mut dyn FnMut(&str),
    cancel: &Stop,
) -> Result<()> {
    drop_old_parts(pin, path);
    if verified(path, pin.bytes, pin.sha256)? {
        return Ok(());
    }
    if path.exists() {
        progress(&format!(
            "{} does not match the pinned {} (size or SHA-256); downloading it again",
            path.display(),
            pin.label
        ));
    }
    download(pin, url, path, progress, cancel)
}

/// True when `path` has exactly `bytes` bytes and SHA-256 `sha256`. The size is checked on
/// every call; the digest once, then remembered in `<file>.sha256` (digest, size, mtime) so a
/// large model is not re-hashed on every run. Editing or replacing the file invalidates it.
pub(crate) fn verified(path: &Path, bytes: u64, sha256: &str) -> Result<bool> {
    let Ok(meta) = std::fs::metadata(path) else {
        return Ok(false);
    };
    if !meta.is_file() || meta.len() != bytes {
        return Ok(false);
    }
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let marker = marker(path);
    let want = format!("{sha256} {bytes} {mtime}");
    if std::fs::read_to_string(&marker).is_ok_and(|m| m.trim() == want) {
        return Ok(true);
    }
    let _ = std::fs::remove_file(&marker);
    if sha256_hex(std::fs::File::open(path)?)? != sha256 {
        return Ok(false);
    }
    let _ = std::fs::write(&marker, want); // best effort: only speeds up the next run
    Ok(true)
}

fn marker(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".sha256");
    name.into()
}

/// Deletes a downloaded file nobody needs any more.
pub(crate) fn discard(path: &Path) {
    for file in [path, &marker(path)] {
        let _ = std::fs::remove_file(file);
    }
}

pub(crate) fn sha256_hex(mut reader: impl std::io::Read) -> Result<String> {
    use sha2::{Digest, Sha256};

    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            return Ok(format!("{:x}", hash.finalize()));
        }
        hash.update(&buf[..n]);
    }
}

/// Where a download collects. The digest is in the name, so a new pinned version never goes on from
/// an old one's bytes.
fn part_path(pin: &Pinned, path: &Path) -> PathBuf {
    path.with_extension(format!("{}.part", &pin.sha256[..8]))
}

/// Removes parts of downloads that were given up: 0.2.0 left one of a random name each time it
/// was stopped. `pin`'s own part stays to be finished.
fn drop_old_parts(pin: &Pinned, path: &Path) {
    let own = part_path(pin, path);
    let dir = path.parent().unwrap_or(Path::new("."));
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let part = entry.path();
        if part.extension().is_some_and(|e| e == "part")
            && part != own
            && crate::fsutil::untouched(&part)
        {
            let _ = std::fs::remove_file(part);
        }
    }
}

/// Takes the lock file at `path`, waiting for another VeeCut that holds it: `waiting` runs once
/// when there is one, and Cancel ends the wait. The lock lasts until the file is dropped. A drive
/// without locks does without. Returns whether it had to wait, too.
pub(crate) fn take_turn(
    path: &Path,
    cancel: &Stop,
    waiting: &mut dyn FnMut(),
) -> Result<(std::fs::File, bool)> {
    let lock =
        std::fs::File::create(path).with_context(|| format!("creating {}", path.display()))?;
    let mut waited = false;
    while let Err(std::fs::TryLockError::WouldBlock) = lock.try_lock() {
        ensure!(
            !cancel.is_stopped(),
            "cancelled while waiting for another VeeCut"
        );
        if !waited {
            waiting();
            waited = true;
        }
        std::thread::sleep(MOMENT);
    }
    Ok((lock, waited))
}

/// Fetches a file into `path`. The bytes collect in a `.part` file beside it, which is checked
/// against the pinned size and SHA-256 before it is renamed into place, so an interrupted or
/// tampered download never looks complete. An interrupted one goes on where it stopped the next
/// time. `cancel` ends it within a moment, whatever the network does.
fn download(
    pin: &Pinned,
    url: &str,
    path: &Path,
    progress: &mut dyn FnMut(&str),
    cancel: &Stop,
) -> Result<()> {
    use std::io::{Seek, SeekFrom, Write};
    use std::sync::mpsc::{RecvTimeoutError, sync_channel};

    let cancelled = || -> Result<()> {
        ensure!(!cancel.is_stopped(), "the model download was cancelled");
        Ok(())
    };
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    // One VeeCut at a time writes the part.
    let (_lock, waited) = take_turn(&dir.join("download.lock"), cancel, &mut || {
        progress("Waiting for another VeeCut that is downloading a model")
    })?;
    if waited && verified(path, pin.bytes, pin.sha256)? {
        return Ok(());
    }
    progress(&format!(
        "Downloading the {} (about {} MB, first use only) to {}",
        pin.label,
        pin.bytes / 1_000_000,
        dir.display()
    ));
    let part = part_path(pin, path);
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&part)
        .with_context(|| format!("creating {}", part.display()))?;
    let mut done = file.metadata()?.len();
    let mut told = done * 100 / pin.bytes;
    let (send, chunks) = sync_channel(16);
    if done < pin.bytes {
        // Reads block, so they have a thread of their own: Cancel does not wait for them.
        let (url, bytes, from) = (url.to_string(), pin.bytes, done);
        std::thread::spawn(move || {
            let sent = fetch(&url, from, bytes, &mut |chunk| send.send(Ok(chunk)).is_ok());
            if let Err(e) = sent {
                let _ = send.send(Err(e));
            }
        });
    }
    while done < pin.bytes {
        cancelled()?;
        let percent = done * 100 / pin.bytes;
        let stopped = || {
            format!(
                "the {} download stopped at {percent}%; check your internet connection and try again, it goes on from there",
                pin.label
            )
        };
        let (at, bytes): (u64, Vec<u8>) = match chunks.recv_timeout(MOMENT) {
            Ok(chunk) => chunk.with_context(stopped)?,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => bail!(stopped()),
        };
        file.seek(SeekFrom::Start(at))?;
        file.write_all(&bytes)?;
        done = at + bytes.len() as u64;
        if done * 100 / pin.bytes > told {
            told = done * 100 / pin.bytes;
            progress(&format!("Model download {told}%"));
        }
    }
    file.sync_all()?;
    drop(file);
    if done != pin.bytes || sha256_hex(std::fs::File::open(&part)?)? != pin.sha256 {
        let _ = std::fs::remove_file(&part);
        bail!(
            "the {} download failed size/SHA-256 verification ({done} of {} bytes); run again to retry",
            pin.label,
            pin.bytes
        );
    }
    std::fs::rename(&part, path).with_context(|| format!("saving {}", path.display()))
}

/// Reads `url` from byte `from` to `end` and hands over each chunk with its place in the file,
/// until `take` returns false. Some networks lose every other connection, so a broken one is
/// followed by the next, which goes on from there.
fn fetch(
    url: &str,
    from: u64,
    end: u64,
    take: &mut dyn FnMut((u64, Vec<u8>)) -> bool,
) -> Result<()> {
    use ureq::config::IpFamily;

    let (mut at, mut furthest, mut failed) = (from, from, 0);
    let mut heard = std::time::Instant::now();
    loop {
        // The addresses of a server share the time to connect, and those of IPv6 come first. Where
        // they lead nowhere, nothing would be left for the others.
        let family = [IpFamily::Ipv4Only, IpFamily::Any][failed as usize % 2];
        let agent = ureq::Agent::config_builder()
            .ip_family(family)
            .timeout_resolve(Some(SILENCE))
            .timeout_connect(Some(SILENCE / 6))
            .timeout_per_read(Some(SILENCE))
            .build()
            .into();
        let broken = match read_on(&agent, url, &mut at, take) {
            Ok(true) => return Ok(()),
            Ok(false) if at >= end => return Ok(()),
            Ok(false) => anyhow::anyhow!("the server closed the connection"),
            // It answered, and will answer the same again.
            Err(error @ ureq::Error::StatusCode(_)) => return Err(error.into()),
            Err(error) => error.into(),
        };
        if at > furthest {
            (furthest, failed, heard) = (at, 0, std::time::Instant::now());
        }
        failed += 1;
        if failed == TRIES || heard.elapsed() > SILENCE * 3 / 2 {
            return Err(broken);
        }
        std::thread::sleep(SILENCE / 30);
    }
}

/// One connection of [`fetch`], which moves `at` along. Returns whether `take` had enough. A
/// server that cannot start in the middle sends the file from its beginning.
fn read_on(
    agent: &ureq::Agent,
    url: &str,
    at: &mut u64,
    take: &mut dyn FnMut((u64, Vec<u8>)) -> bool,
) -> Result<bool, ureq::Error> {
    use std::io::Read;

    let mut request = agent.get(url);
    if *at > 0 {
        request = request.header("Range", format!("bytes={at}-"));
    }
    let reply = request.call()?;
    if reply.status() != 206 {
        *at = 0;
    }
    let mut body = reply.into_body().into_reader();
    loop {
        let mut bytes = vec![0; 1 << 16];
        let n = body.read(&mut bytes)?;
        if n == 0 {
            return Ok(false);
        }
        bytes.truncate(n);
        if !take((*at, bytes)) {
            return Ok(true);
        }
        *at += n as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELLO_SHA: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

    #[test]
    fn a_kept_file_must_match_the_pinned_size_and_digest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ggml-test.bin");
        std::fs::write(&path, b"hello").unwrap();
        assert!(verified(&path, 5, HELLO_SHA).unwrap());
        assert!(dir.path().join("ggml-test.bin.sha256").is_file());
        // Same size, wrong digest (also after the marker exists), and wrong size.
        let wrong = "0".repeat(64);
        assert!(!verified(&path, 5, &wrong).unwrap());
        assert!(!verified(&path, 6, HELLO_SHA).unwrap());
        // Tampering with same-size content invalidates the remembered digest.
        std::fs::write(&path, b"jello").unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(later)
            .unwrap();
        assert!(!verified(&path, 5, HELLO_SHA).unwrap());
        assert!(!verified(&dir.path().join("missing.bin"), 5, HELLO_SHA).unwrap());
    }

    const HELLO: Pinned = Pinned {
        label: "test model",
        file: "ggml-test.bin",
        bytes: 5,
        sha256: HELLO_SHA,
    };

    /// Answers one request with each of `answers` in turn, and says nothing to one with an empty
    /// answer. Returns its address and the requests it gets.
    fn server(answers: Vec<&'static str>) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/model", listener.local_addr().unwrap());
        let (tell, requests) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut silent = Vec::new();
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 2048];
                let n = stream.read(&mut request).unwrap();
                let _ = tell.send(String::from_utf8_lossy(&request[..n]).to_lowercase());
                stream.write_all(answer.as_bytes()).unwrap();
                if answer.is_empty() {
                    silent.push(stream);
                }
            }
            // Its connection stays open until nobody asks any more.
            let _ = listener.accept();
        });
        (url, requests)
    }

    #[test]
    fn an_interrupted_model_download_goes_on_where_it_stopped_by_itself() {
        const CUT_OFF: &str = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhe";
        const REST: &str = "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 2-4/5\r\nContent-Length: 3\r\n\r\nllo";
        const WHOLE: &str = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello";
        const WRONG: &str = "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\njello";
        let go = Stop::default();
        // The last server cannot start in the middle and sends everything again.
        for rest in [REST, WHOLE] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join(HELLO.file);
            let (url, requests) = server(vec![CUT_OFF, rest]);
            let mut lines = Vec::new();
            ensure_file(&HELLO, &url, &path, &mut |l| lines.push(l.to_string()), &go).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), b"hello");
            assert!(!requests.recv().unwrap().contains("range:"));
            assert!(requests.recv().unwrap().contains("range: bytes=2-"));
            assert!(!part_path(&HELLO, &path).exists());
            assert_eq!(lines.last().unwrap(), "Model download 100%");
        }
        // So does one that VeeCut was closed in the middle of.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(HELLO.file);
        std::fs::write(part_path(&HELLO, &path), "he").unwrap();
        let (url, requests) = server(vec![REST]);
        ensure_file(&HELLO, &url, &path, &mut |_| {}, &go).unwrap();
        assert!(requests.recv().unwrap().contains("range: bytes=2-"));
        // A file that is not the pinned one is thrown away, so the next try starts over.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(HELLO.file);
        let (url, _requests) = server(vec![WRONG]);
        let error = download(&HELLO, &url, &path, &mut |_| {}, &go).unwrap_err();
        assert!(error.to_string().contains("SHA-256"), "{error}");
        assert!(!path.exists() && !part_path(&HELLO, &path).exists());
    }

    #[test]
    fn a_silent_server_fails_the_model_download_and_cancel_does_not_wait_for_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(HELLO.file);
        let (url, requests) = server(vec!["", "", ""]);
        let get = |cancel: &Stop| download(&HELLO, &url, &path, &mut |_| {}, cancel);
        let error = format!("{:#}", get(&Stop::default()).unwrap_err());
        assert!(
            error.contains("stopped at 0%") && error.contains("timeout"),
            "{error}"
        );
        for _ in 0..2 {
            requests.recv().unwrap();
        }
        let cancel = Stop::default();
        let button = cancel.clone();
        let click = std::thread::spawn(move || {
            requests.recv().unwrap();
            button.stop();
            std::time::Instant::now()
        });
        let error = get(&cancel).unwrap_err().to_string();
        let waited = click.join().unwrap().elapsed();
        assert!(error.contains("cancelled"), "{error}");
        assert!(waited < SILENCE / 2, "Cancel took {waited:?}");
    }

    #[test]
    fn cancel_ends_the_wait_for_another_download() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(HELLO.file);
        let (_held, _) = take_turn(
            &dir.path().join("download.lock"),
            &Stop::default(),
            &mut || {},
        )
        .unwrap();
        let cancel = Stop::default();
        let mut lines = Vec::new();
        let error = download(
            &HELLO,
            "http://127.0.0.1:1/model",
            &path,
            &mut |line| {
                lines.push(line.to_string());
                cancel.stop();
            },
            &cancel,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains("cancelled"), "{error}");
        assert_eq!(lines.len(), 1, "it says once that it waits: {lines:?}");
    }

    #[test]
    fn parts_nobody_goes_on_with_are_removed_after_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(HELLO.file);
        let day = Duration::from_secs(24 * 3600);
        let part = |name: &str, age: u32| {
            let part = dir.path().join(name);
            let file = std::fs::File::create(&part).unwrap();
            let at = std::time::SystemTime::now() - day * age;
            file.set_modified(at).unwrap();
            part
        };
        let (old, young) = (part("whisper-Ab12.part", 9), part("whisper-Cd34.part", 0));
        let own = part("ggml-test.2cf24dba.part", 9);
        let model = part("ggml-base.bin", 9);
        drop_old_parts(&HELLO, &path);
        assert!(!old.exists());
        assert!(young.exists() && own.exists() && model.exists());
    }
}
