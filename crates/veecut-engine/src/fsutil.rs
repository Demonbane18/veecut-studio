//! How VeeCut writes user data to disk, and the advisory locks that keep two writers from
//! interleaving.

use std::fs;
use std::io::{self, ErrorKind, Read, Write};
use std::path::Path;

use anyhow::{Context, Result, bail};
use tempfile::{PathPersistError, TempPath};

/// Replaces `path` with `bytes` so a reader or a crash sees the old file or the new one, never
/// part of either: the bytes go to a uniquely named temp file in the same folder, reach the disk,
/// and only then take the place of `path`. When any step fails the temp file is removed and
/// `path` is left as it was. Once the new file is in place, nothing makes this report a failure,
/// so a caller never undoes a save that happened.
///
/// A leaf symlink at `path`, including a dangling link, is replaced without touching its target.
/// An existing regular file must be one this user could rewrite in place, and on Unix it keeps
/// its permissions. A folder that cannot create a sibling temp file is refused; there is no
/// non-atomic in-place fallback.
// ponytail: a replaced file keeps its mode bits but not hard links, owner, ACLs or extended
// attributes; copy those onto the temp file before the rename if someone depends on them.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    replace(path, bytes, kept(path))
}

/// [`write_atomic`] for a new file that gets the permissions of `like`, as a copy of it would.
/// Undo snapshots use it, so a private project's history stays private.
pub(crate) fn write_atomic_like(path: &Path, bytes: &[u8], like: &Path) -> Result<()> {
    replace(path, bytes, kept(like))
}

/// [`write_atomic`] for a file with keys in it: on Unix only its owner may ever read it, whatever was
/// at `path` before.
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    #[cfg(unix)]
    let private = {
        use std::os::unix::fs::PermissionsExt;
        Some(fs::Permissions::from_mode(0o600))
    };
    #[cfg(not(unix))]
    let private = None;
    replace(path, bytes, private)
}

/// The permissions the next version of `path` keeps: those of a regular file there. Windows has only
/// a read-only flag, and `ensure_writable` refuses such a file.
fn kept(path: &Path) -> Option<fs::Permissions> {
    let meta = fs::symlink_metadata(path).ok()?;
    (cfg!(unix) && meta.is_file()).then(|| meta.permissions())
}

fn replace(path: &Path, bytes: &[u8], permissions: Option<fs::Permissions>) -> Result<()> {
    let new = finished(path, bytes, permissions)?;
    rename(&new, path).with_context(|| format!("saving {}", path.display()))?;
    sync_dir(folder(path));
    Ok(())
}

fn folder(path: &Path) -> &Path {
    match path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    }
}

/// The next version of `path`, complete and on the disk beside it, for a caller that gives it the
/// name with [`rename_now`]. It goes when it is dropped.
pub(crate) fn next_version(path: &Path, bytes: &[u8]) -> Result<TempPath> {
    finished(path, bytes, kept(path))
}

fn finished(path: &Path, bytes: &[u8], permissions: Option<fs::Permissions>) -> Result<TempPath> {
    let dir = folder(path);
    ensure_writable(path)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let prefix = format!(".{name}.");
    let mut builder = tempfile::Builder::new();
    builder.prefix(&prefix).suffix(".tmp");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // From the start, so nobody else can open private contents. A new file gets what `fs::write`
        // gives it (0666 less the umask), not tempfile's 0600.
        let new = || fs::Permissions::from_mode(0o666);
        builder.permissions(permissions.clone().unwrap_or_else(new));
    }
    let mut tmp = builder
        .tempfile_in(dir)
        .with_context(|| format!("creating a temp file in {}", dir.display()))?;
    // Again, because the umask took some of them.
    if let Some(permissions) = permissions {
        tmp.as_file()
            .set_permissions(permissions)
            .with_context(|| format!("setting the permissions of {}", path.display()))?;
    }
    tmp.write_all(bytes)
        .and_then(|()| sync(tmp.as_file()))
        .with_context(|| format!("writing {}", path.display()))?;
    // `fs::rename` rather than `persist`: on Windows it falls back to POSIX semantics, which
    // replace a file that Studio, a virus scanner or a sync client holds open for reading.
    let (file, kept) = tmp
        .keep()
        .map_err(|e| e.error)
        .with_context(|| format!("saving {}", path.display()))?;
    drop(file);
    TempPath::try_from_path(&kept).with_context(|| format!("saving {}", path.display()))
}

/// The bytes of a regular file that has at most `most` of them. A device or a pipe says that it is
/// empty and never ends, so a file that a project from somebody else names is read with this.
pub(crate) fn read_up_to(path: &Path, most: u64) -> Result<Vec<u8>> {
    let reading = || format!("reading {}", path.display());
    let meta = fs::metadata(path).with_context(reading)?;
    if !meta.is_file() {
        bail!("{} is not a file", path.display());
    }
    let mut bytes = Vec::new();
    if meta.len() <= most {
        bytes.reserve_exact(meta.len() as usize);
        let file = fs::File::open(path).with_context(reading)?;
        file.take(most + 1)
            .read_to_end(&mut bytes)
            .with_context(reading)?;
    }
    if meta.len().max(bytes.len() as u64) > most {
        bail!(
            "{} is too large; it can have {} MB",
            path.display(),
            most >> 20
        );
    }
    Ok(bytes)
}

/// A file in `folder` to make a new file in before it gets its name. It goes when it is dropped,
/// and has the permissions of any new file, not tempfile's 0600.
pub(crate) fn part_file(
    folder: &Path,
    prefix: &str,
    suffix: &str,
) -> Result<tempfile::NamedTempFile> {
    fs::create_dir_all(folder).with_context(|| format!("creating {}", folder.display()))?;
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix).suffix(suffix);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o666));
    }
    builder
        .tempfile_in(folder)
        .with_context(|| format!("creating a file in {}", folder.display()))
}

/// What Windows answers when another program has a file open and lets nobody rename it
/// (`ERROR_SHARING_VIOLATION`). No other system fails a rename with this number.
const HELD: i32 = 32;
/// Two seconds in all.
const TRIES: u32 = 40;
const PAUSE: std::time::Duration = std::time::Duration::from_millis(50);

pub(crate) fn held(error: &io::Error) -> bool {
    error.raw_os_error() == Some(HELD)
}

/// Whether another program has `path` open and lets nobody replace it. Windows answers a rename onto
/// it with "access denied", as it does for a file the person may not change. Asked for the right to
/// delete it, Windows says which of the two it is.
#[cfg(windows)]
pub fn in_use(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{DELETE, FILE_FLAG_OPEN_REPARSE_POINT};
    fs::OpenOptions::new()
        .access_mode(DELETE)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .is_err_and(|error| held(&error))
}

/// Only Windows keeps a file that is open from being replaced.
#[cfg(not(windows))]
pub fn in_use(_: &Path) -> bool {
    false
}

/// Gives the finished file `part` its name through `persist`. On Windows a virus scanner, or an
/// ffmpeg whose launcher has ended before it, can hold a new file for a moment, so this tries for
/// two seconds. An error has the file in it, and dropping that deletes it.
pub(crate) fn put_in_place(
    mut part: TempPath,
    persist: impl Fn(TempPath) -> Result<(), PathPersistError>,
) -> Result<(), PathPersistError> {
    for _ in 0..TRIES {
        match persist(part) {
            Err(refused) if held(&refused.error) => part = refused.path,
            done => return done,
        }
        std::thread::sleep(PAUSE);
    }
    persist(part)
}

/// Does `action` again, as long as [`put_in_place`] does, while another program holds its file.
pub(crate) fn once_free(action: impl Fn() -> io::Result<()>) -> io::Result<()> {
    for _ in 0..TRIES {
        match action() {
            Err(e) if held(&e) => std::thread::sleep(PAUSE),
            done => return done,
        }
    }
    action()
}

/// `fs::rename` that waits while another program holds the new file `from`. It does not wait for one
/// that has `to` open: that one may be writing, and most callers made `from` out of what `to` was.
pub(crate) fn rename(from: &Path, to: &Path) -> io::Result<()> {
    once_free(|| fs::rename(from, to))
}

/// `fs::rename` as long as `to` is `same` as when the caller read it, for [`once_free`] and
/// [`when_free`]: where it is not, or another program has it open, the error is one that [`held`]
/// knows. A program that let go between the rename and the look at it leaves only "access denied", so
/// that counts as a real refusal when it comes several times in a row.
pub(crate) fn rename_now(
    from: &Path,
    to: &Path,
    same: impl Fn() -> io::Result<bool>,
) -> io::Result<()> {
    const REFUSALS: u32 = 6;
    let mut refused = 0;
    loop {
        if !same()? {
            return Err(in_the_way());
        }
        match fs::rename(from, to) {
            Err(error) if cfg!(windows) && error.kind() == ErrorKind::PermissionDenied => {
                if in_use(to) {
                    return Err(in_the_way());
                }
                refused += 1;
                if refused == REFUSALS {
                    return Err(error);
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            done => return done,
        }
    }
}

/// The error for a file that another program holds.
pub(crate) fn in_the_way() -> io::Error {
    io::Error::from_raw_os_error(HELD)
}

/// Does all of `action` again, as long as [`put_in_place`] does, while another program has `file`
/// open. After a wait `file` can be another one than before it, so what reads it, compares it and
/// replaces it is one `action`, and nothing it read is used after a wait. An open file may be half
/// written, so `action` never sees one.
pub(crate) fn when_free<T>(file: &Path, mut action: impl FnMut() -> Result<T>) -> Result<T> {
    let until = std::time::Instant::now() + PAUSE * TRIES;
    loop {
        let last = std::time::Instant::now() >= until;
        let done = match in_use(file) {
            true => Err(in_the_way()).with_context(|| format!("waiting for {}", file.display())),
            false => action(),
        };
        match done {
            Err(e) if !last && e.chain().any(|e| e.downcast_ref().is_some_and(held)) => {}
            done => return done,
        }
        std::thread::sleep(PAUSE);
    }
}

/// Puts the finished file `part` in the place of `to` and waits for programs that hold either, for a
/// file that is replaced whatever it holds. It also replaces one that another program has open and
/// lets others delete, which `persist` cannot on Windows. An error has the file in it.
pub(crate) fn replace_with(part: TempPath, to: &Path) -> Result<(), PathPersistError> {
    once_free(|| rename_now(&part, to, || Ok(true)))
        .map_err(|error| PathPersistError { error, path: part })
}

/// Refuses a regular file marked read-only or one this user has no write access to. Replacing it
/// through its folder would bypass that protection. Missing files and non-regular entries,
/// including leaf symlinks, pass without following them.
pub(crate) fn ensure_writable(path: &Path) -> Result<()> {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    if !meta.is_file() {
        return Ok(());
    }
    if meta.permissions().readonly() {
        bail!("{} is read-only", path.display());
    }
    let mut options = fs::OpenOptions::new();
    options.write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    match options.open(path) {
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            Err(e).with_context(|| format!("{} is not writable", path.display()))
        }
        _ => Ok(()),
    }
}

/// Flushes `file` so a rename that follows cannot reach the disk before its data. A file system
/// that cannot flush (some network shares and virtual mounts) is carried on past, as saves were
/// before VeeCut flushed them; only a real I/O error, such as a full disk, fails.
fn sync(file: &fs::File) -> io::Result<()> {
    #[cfg(target_vendor = "apple")]
    {
        use std::os::fd::AsRawFd;
        let fd = file.as_raw_fd();
        let done = |status: libc::c_int| {
            if status == -1 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            }
        };
        // A barrier orders the data before the rename, which is all temp-plus-rename needs, and
        // costs far less than F_FULLFSYNC, which flushes the drive's whole cache.
        // SAFETY: `fd` belongs to `file`, which stays open for both calls.
        let barrier = done(unsafe { libc::fcntl(fd, libc::F_BARRIERFSYNC) });
        settle(match barrier {
            // SMB and some virtual mounts refuse the barrier but take a plain fsync.
            Err(e) if unsupported(&e) => done(unsafe { libc::fsync(fd) }),
            result => result,
        })
    }
    #[cfg(not(target_vendor = "apple"))]
    {
        settle(file.sync_all())
    }
}

/// A flush the file system does not support counts as done; any other error stands.
fn settle(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(e) if unsupported(&e) => Ok(()),
        result => result,
    }
}

/// Flushes the folder `dir`, so an entry just renamed or created in it survives a power cut. Best
/// effort: the entry is already in place, and a folder that cannot be flushed only weakens that.
/// Windows cannot flush a folder this way; NTFS writes a rename to its journal within seconds.
pub(crate) fn sync_dir(dir: &Path) {
    if cfg!(unix)
        && let Ok(dir) = fs::File::open(dir)
    {
        let _ = sync(&dir);
    }
}

/// Takes an exclusive advisory lock on the file at `path`, creating the file when missing, and
/// holds it until the returned file is dropped. Every VeeCut thread and process that locks the
/// same path waits its turn; other programs are not held back. `None` means this file system has
/// no locks at all.
// ponytail: without locks (some network shares) callers go ahead as they did before locking
// existed, and only a digest check catches a stale save there; a lock folder made with
// `create_dir`, which is atomic on every file system, would cover those shares too.
pub(crate) fn lock(path: &Path) -> Result<Option<fs::File>> {
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .with_context(|| format!("opening the lock file {}", path.display()))?;
    match file.lock() {
        Ok(()) => Ok(Some(file)),
        Err(e) if unsupported(&e) => Ok(None),
        Err(e) => Err(e).with_context(|| format!("locking {}", path.display())),
    }
}

/// Whether nobody wrote to `path` for a day: what a program that was killed left behind, not a
/// file somebody is still making.
pub(crate) fn untouched(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .and_then(|m| m.modified())
        .is_ok_and(|at| at.elapsed().is_ok_and(|age| age.as_secs() > 24 * 3600))
}

/// OS error codes for a flush or lock the file system cannot do at all: ENOTSUP and EOPNOTSUPP
/// (SMB, some FUSE mounts), ENOTTY, and ENOLCK (NFS without its lock service).
#[cfg(unix)]
const UNSUPPORTED: &[i32] = &[libc::ENOTSUP, libc::EOPNOTSUPP, libc::ENOTTY, libc::ENOLCK];
#[cfg(windows)]
const UNSUPPORTED: &[i32] = &[
    windows_sys::Win32::Foundation::ERROR_INVALID_FUNCTION as i32,
    windows_sys::Win32::Foundation::ERROR_NOT_SUPPORTED as i32,
];
#[cfg(not(any(unix, windows)))]
const UNSUPPORTED: &[i32] = &[];

/// Whether `error` says the file system cannot do the call at all, as opposed to a real failure.
/// EINVAL counts: it is how a mount without flushes or locks usually answers.
fn unsupported(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::Unsupported | ErrorKind::InvalidInput
    ) || error
        .raw_os_error()
        .is_some_and(|code| UNSUPPORTED.contains(&code))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_finished_file_waits_for_a_program_that_holds_it() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tmp.path().join("clip.mov");
        let part = part_file(tmp.path(), ".making-", ".mov").unwrap();
        fs::write(&part, "clip").unwrap();
        let tries = std::cell::Cell::new(0);
        // Refuses with `code` as often as `times` says, then gives the file its name.
        let refuse = |code: i32, times: u32| {
            let (tries, out) = (&tries, &out);
            move |part: TempPath| {
                tries.set(tries.get() + 1);
                if tries.get() > times {
                    return part.persist(out);
                }
                let error = io::Error::from_raw_os_error(code);
                Err(PathPersistError { error, path: part })
            }
        };
        // Access denied will not pass by waiting. The file is still there for the caller.
        let refused = put_in_place(part.into_temp_path(), refuse(5, 1)).unwrap_err();
        assert_eq!((tries.get(), out.exists()), (1, false));
        assert_eq!(fs::read(&refused.path).unwrap(), b"clip");
        tries.set(0);
        put_in_place(refused.path, refuse(HELD, 3)).unwrap();
        assert_eq!(tries.get(), 4);
        assert_eq!(fs::read(&out).unwrap(), b"clip");
        assert_eq!(names(tmp.path()), ["clip.mov"]);
    }

    #[test]
    fn only_a_held_file_is_worth_another_try() {
        for (code, after) in [(HELD, 3), (5, 1)] {
            let tries = std::cell::Cell::new(0);
            let done = once_free(|| {
                tries.set(tries.get() + 1);
                match tries.get() < 3 {
                    true => Err(io::Error::from_raw_os_error(code)),
                    false => Ok(()),
                }
            });
            assert_eq!((tries.get(), done.is_ok()), (after, code == HELD));
        }
    }

    #[test]
    fn all_of_a_save_is_done_again_after_a_wait() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("project.json");
        fs::write(&path, "ours").unwrap();
        let mut seen = Vec::new();
        when_free(&path, || {
            seen.push(fs::read_to_string(&path)?);
            if seen.len() == 1 {
                // Another program writes during the wait.
                fs::write(&path, "theirs")?;
                return Err(in_the_way()).context("saving").context("an edit");
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, ["ours", "theirs"]);
        let mut tries = 0;
        let refused: Result<()> = when_free(&path, || {
            tries += 1;
            anyhow::bail!("no")
        });
        assert!(refused.is_err() && tries == 1);
    }

    #[test]
    fn replaces_the_file_and_leaves_no_temp_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("project.json");
        write_atomic(&path, b"first").unwrap();
        write_atomic(&path, b"second").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert_eq!(names(tmp.path()), ["project.json"]);
    }

    #[test]
    fn a_failed_write_keeps_what_was_there_and_removes_its_temp_file() {
        let tmp = tempfile::tempdir().unwrap();
        // A folder where the file should go makes the final rename fail on every system.
        let path = tmp.path().join("project.json");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("kept.txt"), "old").unwrap();
        let error = write_atomic(&path, b"new").unwrap_err();
        assert!(format!("{error:#}").contains("saving"), "{error:#}");
        assert_eq!(fs::read_to_string(path.join("kept.txt")).unwrap(), "old");
        assert_eq!(names(tmp.path()), ["project.json"]);
    }

    #[test]
    fn a_read_only_file_is_refused_and_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("transcript.json");
        fs::write(&path, "checked by hand").unwrap();
        let writable = fs::metadata(&path).unwrap().permissions();
        let mut read_only = writable.clone();
        read_only.set_readonly(true);
        fs::set_permissions(&path, read_only).unwrap();
        assert!(write_atomic(&path, b"new").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"checked by hand");
        assert!(fs::metadata(&path).unwrap().permissions().readonly());
        assert_eq!(names(tmp.path()), ["transcript.json"]);
        fs::set_permissions(&path, writable).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn write_atomic_keeps_existing_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("my-style.toml");
        fs::write(&path, "old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        write_atomic(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }

    #[cfg(unix)]
    #[test]
    fn hf_download_001_write_atomic_replaces_leaf_symlink_without_touching_target() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("private.toml");
        fs::write(&target, b"outside bytes").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        let link = tmp.path().join("my-style.toml");
        symlink(&target, &link).unwrap();

        write_atomic(&link, b"new workspace bytes").unwrap();

        assert_eq!(fs::read(&target).unwrap(), b"outside bytes");
        assert!(!fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read(&link).unwrap(), b"new workspace bytes");
        assert_eq!(
            fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(names(tmp.path()), ["my-style.toml"]);
    }

    #[cfg(unix)]
    #[test]
    fn hf_download_001_write_atomic_replaces_dangling_leaf_symlink() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("missing.toml");
        let link = tmp.path().join("config.toml");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        write_atomic(&link, b"new").unwrap();

        assert!(!target.exists());
        assert!(!fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read(&link).unwrap(), b"new");
        assert_eq!(names(tmp.path()), ["config.toml"]);
    }

    #[cfg(unix)]
    #[test]
    fn hf_download_001_write_atomic_never_follows_leaf_symlink_from_read_only_folder() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("private.toml");
        fs::write(&target, b"outside bytes").unwrap();
        let dir = tmp.path().join("locked");
        fs::create_dir(&dir).unwrap();
        let link = dir.join("my-style.toml");
        symlink(&target, &link).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();

        let result = write_atomic(&link, b"new");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();

        assert_eq!(fs::read(&target).unwrap(), b"outside bytes");
        if result.is_ok() {
            // Root may replace the link even in a read-only folder.
            assert!(!fs::symlink_metadata(&link).unwrap().is_symlink());
            assert_eq!(fs::read(&link).unwrap(), b"new");
        } else {
            assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        }
        assert_eq!(names(&dir), ["my-style.toml"]);
    }

    #[cfg(unix)]
    #[test]
    fn hf_download_001_write_atomic_refuses_nonatomic_read_only_folder_fallback() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("shared");
        fs::create_dir(&dir).unwrap();
        let path = dir.join("my-style.toml");
        fs::write(&path, "old").unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
        let can_create = tempfile::NamedTempFile::new_in(&dir).is_ok();
        let written = write_atomic(&path, b"new");
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        if can_create {
            written.unwrap();
            assert_eq!(fs::read(&path).unwrap(), b"new");
        } else {
            assert!(written.is_err());
            assert_eq!(fs::read(&path).unwrap(), b"old");
        }
        assert_eq!(names(&dir), ["my-style.toml"]);
    }

    /// A program that opened the new file without delete sharing, for a moment and for good.
    #[cfg(windows)]
    #[test]
    fn a_new_file_that_is_really_held_gets_its_name_once_it_is_free() {
        use std::os::windows::fs::OpenOptionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let at = |name: &str| tmp.path().join(name);
        // Reading and writing are shared, deleting and renaming are not.
        let hold = |path: &Path| fs::OpenOptions::new().read(true).share_mode(3).open(path);
        let let_go = |file: fs::File| {
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(300));
                drop(file);
            })
        };
        let clip = part_file(tmp.path(), ".making-", ".mov").unwrap();
        fs::write(&clip, "clip").unwrap();
        let clip = clip.into_temp_path();
        let waiting = let_go(hold(&clip).unwrap());
        put_in_place(clip, |part| part.persist(at("clip.mov"))).unwrap();
        waiting.join().unwrap();
        assert_eq!(fs::read(at("clip.mov")).unwrap(), b"clip");

        fs::write(at("record.tmp"), "record").unwrap();
        let waiting = let_go(hold(&at("record.tmp")).unwrap());
        rename(&at("record.tmp"), &at("clip.json")).unwrap();
        waiting.join().unwrap();
        assert_eq!(fs::read(at("clip.json")).unwrap(), b"record");

        fs::write(at("stuck.tmp"), "new").unwrap();
        let file = hold(&at("stuck.tmp")).unwrap();
        assert!(held(
            &rename(&at("stuck.tmp"), &at("clip.json")).unwrap_err()
        ));
        drop(file);
        assert_eq!(fs::read(at("clip.json")).unwrap(), b"record");
        assert_eq!(fs::read(at("stuck.tmp")).unwrap(), b"new");
    }

    /// A program that has the file to replace open without delete sharing. Only a file that is
    /// replaced whatever it holds is waited for; another save fails at once, as the program may write.
    #[cfg(windows)]
    #[test]
    fn a_file_that_is_really_held_is_replaced_once_it_is_free() {
        use std::os::windows::fs::OpenOptionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("project.json");
        fs::write(&path, "old").unwrap();
        let hold = || fs::OpenOptions::new().read(true).share_mode(3).open(&path);
        assert!(!in_use(&path));
        let file = hold().unwrap();
        assert!(in_use(&path));
        let start = std::time::Instant::now();
        assert!(write_atomic(&path, b"newer").is_err());
        assert!(start.elapsed() < std::time::Duration::from_millis(400));
        let waiting = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(500));
            drop(file);
        });
        let new = || next_version(&path, b"new").unwrap();
        replace_with(new(), &path).unwrap();
        waiting.join().unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");

        let file = hold().unwrap();
        let refused = replace_with(new(), &path).unwrap_err();
        assert!(held(&refused.error));
        drop((file, refused));
        assert_eq!(names(tmp.path()), ["project.json"]);

        // Nobody holds a folder in the way, so there is nothing to wait for.
        let folder = tmp.path().join("folder");
        fs::create_dir(&folder).unwrap();
        let start = std::time::Instant::now();
        assert!(!in_use(&folder) && replace_with(new(), &folder).is_err());
        assert!(start.elapsed() < std::time::Duration::from_secs(1));
    }

    /// A program that opens and closes the file all the time, such as one that watches it.
    #[cfg(windows)]
    #[test]
    fn a_file_that_is_opened_again_and_again_is_replaced_every_time() {
        use std::os::windows::fs::OpenOptionsExt;
        use std::sync::atomic::{AtomicBool, Ordering};
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("project.json");
        fs::write(&path, "old").unwrap();
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    let file = fs::OpenOptions::new().read(true).share_mode(3).open(&path);
                    std::thread::sleep(std::time::Duration::from_micros(200));
                    drop(file);
                    std::thread::sleep(std::time::Duration::from_micros(200));
                }
            });
            let replaced: Vec<_> = (0..100)
                .map(|n: u32| {
                    let new = next_version(&path, n.to_string().as_bytes()).unwrap();
                    replace_with(new, &path).map_err(|refused| refused.error.to_string())
                })
                .collect();
            done.store(true, Ordering::Relaxed);
            assert_eq!(replaced, vec![Ok(()); 100]);
        });
        assert_eq!(fs::read(&path).unwrap(), b"99");
    }

    #[cfg(windows)]
    #[test]
    fn a_file_another_handle_reads_is_still_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("project.json");
        fs::write(&path, "old").unwrap();
        // Studio and virus scanners hold files open like this, with delete sharing.
        let reader = fs::File::open(&path).unwrap();
        write_atomic(&path, b"new").unwrap();
        drop(reader);
        assert_eq!(fs::read(&path).unwrap(), b"new");
    }

    #[cfg(unix)]
    #[test]
    fn a_flush_the_file_system_cannot_do_is_skipped_and_a_real_error_fails() {
        let failed = |code| Err(io::Error::from_raw_os_error(code));
        for code in [
            libc::ENOTSUP,
            libc::EOPNOTSUPP,
            libc::ENOTTY,
            libc::EINVAL,
            libc::ENOSYS,
        ] {
            assert!(settle(failed(code)).is_ok(), "os error {code}");
        }
        for code in [libc::EIO, libc::ENOSPC] {
            assert!(settle(failed(code)).is_err(), "os error {code}");
        }
        assert!(settle(Ok(())).is_ok());
    }
}
