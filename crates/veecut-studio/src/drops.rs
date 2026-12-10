//! Files dropped from the operating system. With a project open they are imported; otherwise
//! they are copied to the inbox.
use super::*;

impl Studio {
    pub(super) fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let paths = ctx.input_mut(|input| std::mem::take(&mut input.raw.dropped_files));
        if paths.is_empty() {
            return;
        }
        // egui 0.37 always gives a path; only native absolute ones are files on this computer.
        let paths = paths
            .iter()
            .map(|file| file.path().to_path_buf())
            .filter(|path| path.is_absolute())
            .collect::<Vec<_>>();
        if paths.is_empty() {
            self.notice("Save the files to your computer before dropping them here.");
        } else if self.document.is_some() {
            if let Err(error) = self.import_files(paths) {
                self.notice(format!("Could not import files: {error:#}"));
            }
        } else if self.inbox_copy.is_some() {
            self.post_status(
                StatusKind::Warning,
                "Wait for the current files, then drop the next batch.",
            );
        } else {
            let inbox = self.workspace.inbox();
            let (tx, rx) = mpsc::channel();
            let ctx = ctx.clone();
            thread::spawn(move || {
                let copies = paths
                    .into_iter()
                    .map(|path| {
                        copy_to_inbox(&path, &inbox).map_err(|error| {
                            format!("Could not add {} to the inbox: {error:#}", filename(&path))
                        })
                    })
                    .collect();
                let _ = tx.send(copies);
                ctx.request_repaint();
            });
            self.inbox_copy = Some(rx);
        }
    }
}

/// True while the operating system drags files over the window.
pub(super) fn files_hovering(ui: &egui::Ui) -> bool {
    ui.input(|input| !input.raw.hovered_files.is_empty())
}

fn copy_to_inbox(path: &Path, inbox: &Path) -> Result<(PathBuf, InboxKind)> {
    let kind = inbox_kind(path).context("choose a video, picture or audio file")?;
    let path = path.canonicalize()?;
    anyhow::ensure!(path.is_file(), "choose a file, not a folder");
    if path.parent() == Some(inbox.canonicalize()?.as_path()) {
        return Ok((path, kind));
    }
    let name = path.file_name().context("file has no name")?;
    let stem = path.file_stem().unwrap_or(name).to_string_lossy();
    let ext = path
        .extension()
        .context("file has no extension")?
        .to_string_lossy();
    let mut from = std::fs::File::open(&path)?;
    for index in 1.. {
        let destination = if index == 1 {
            inbox.join(name)
        } else {
            inbox.join(format!("{stem} ({index}).{ext}"))
        };
        let mut target = match std::fs::File::create_new(&destination) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        };
        if let Err(error) = std::io::copy(&mut from, &mut target) {
            drop(target);
            let _ = std::fs::remove_file(&destination);
            return Err(error.into());
        }
        return Ok((destination, kind));
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_inbox_original_and_existing_file_on_name_collision() {
        let temp = tempfile::tempdir().unwrap();
        let inbox = temp.path().join("inbox");
        std::fs::create_dir(&inbox).unwrap();
        let origin = temp.path().join("recording.mov");
        let existing = inbox.join("recording.mov");
        std::fs::write(&origin, b"new").unwrap();
        std::fs::write(&existing, b"existing").unwrap();
        let (copy, _) = copy_to_inbox(&origin, &inbox).unwrap();
        assert_eq!(copy, inbox.join("recording (2).mov"));
        assert_eq!(std::fs::read(copy).unwrap(), b"new");
        assert_eq!(std::fs::read(origin).unwrap(), b"new");
        assert_eq!(std::fs::read(existing).unwrap(), b"existing");
    }
}
