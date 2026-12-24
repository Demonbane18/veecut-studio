//! Documentary imports run away from the UI; completed edits use its undo path.
use super::*;
use veecut_engine::footage;

pub(super) struct Work {
    path: PathBuf,
    before: Project,
    rx: mpsc::Receiver<Message>,
    pub(super) progress: String,
}
enum Message {
    Progress(String),
    Done(Box<Result<Project, String>>),
}

pub(super) fn source_set(asset: &str, field: &str, value: serde_json::Value) -> Op {
    Op::Set {
        path: format!(
            "/sources/{}/{field}",
            asset.replace('~', "~0").replace('/', "~1")
        ),
        value,
    }
}

// Merge only worker-owned fields. Editing while a download runs never overwrites newer work.
fn completed_ops(before: &Project, current: &Project, next: &Project) -> Result<Vec<Op>> {
    let mut changes = Vec::new();
    for (field, old, now, new) in [
        (
            "assets",
            json!(before.assets),
            json!(current.assets),
            json!(next.assets),
        ),
        (
            "sources",
            json!(before.sources),
            json!(current.sources),
            json!(next.sources),
        ),
        (
            "tracks",
            json!(before.tracks),
            json!(current.tracks),
            json!(next.tracks),
        ),
    ] {
        if old != new {
            anyhow::ensure!(
                old == now,
                "The {field} changed meanwhile, so nothing was added. Your edit is safe. Try again; what was downloaded is kept."
            );
            changes.push(Op::Set {
                path: format!("/{field}"),
                value: new,
            });
        }
    }
    Ok(changes)
}

impl Studio {
    fn start_documentary(
        &mut self,
        label: &str,
        work: impl FnOnce(Workspace, Project, PathBuf, &mut dyn FnMut(&str)) -> Result<Project>
        + Send
        + 'static,
    ) {
        if self.doc_work.is_some() {
            return;
        }
        if let Err(error) = self.save() {
            self.notice(format!("{error:#}"));
            return;
        }
        let Some(doc) = &self.document else {
            return;
        };
        let before = doc.project.clone();
        let project = before.clone();
        let dir = doc.dir().to_owned();
        let workspace = self.workspace.clone();
        let (tx, rx) = mpsc::channel();
        self.doc_work = Some(Work {
            path: doc.path.clone(),
            before,
            rx,
            progress: label.into(),
        });
        thread::spawn(move || {
            let result = work(workspace, project, dir, &mut |line| {
                let _ = tx.send(Message::Progress(line.into()));
            })
            .map_err(|error| format!("{error:#}"));
            let _ = tx.send(Message::Done(Box::new(result)));
        });
    }

    pub(super) fn poll_documentary(&mut self) {
        let mut done = None;
        if let Some(work) = &mut self.doc_work {
            loop {
                match work.rx.try_recv() {
                    Ok(Message::Progress(line)) => work.progress = line,
                    Ok(Message::Done(result)) => {
                        done = Some(*result);
                        break;
                    }
                    Err(mpsc::TryRecvError::Disconnected) => {
                        done = Some(Err("Background job stopped before completing".into()));
                        break;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
        }
        let Some(result) = done else {
            return;
        };
        let work = self.doc_work.take().expect("completed job");
        let result = result.map_err(anyhow::Error::msg).and_then(|next| {
            self.reload_external(false)?;
            let doc = self
                .document
                .as_mut()
                .context("The project was closed. What was downloaded is kept.")?;
            anyhow::ensure!(
                doc.path == work.path,
                "This was for another project. Open it and try again; what was downloaded is kept."
            );
            let changes = completed_ops(&work.before, &doc.project, &next)?;
            // Document::apply is the inspector's validated undo/autosave path.
            if doc.apply(&changes)? {
                self.selection.retain(|id| doc.project.find(id).is_some());
                self.playhead = self.playhead.min(doc.project.duration());
                self.invalidate_preview();
                self.queue_waveforms();
            }
            self.save()?;
            self.reload_external(true)?;
            Ok(())
        });
        match result {
            Ok(()) => {
                self.post_status(
                    StatusKind::Success,
                    "Project updated. You can undo the change.",
                );
            }
            Err(error) => self.notice(format!("{error:#}")),
        }
    }

    pub(super) fn fetch_footage(&mut self, id: String, at_playhead: bool) {
        let start = self.playhead;
        self.start_documentary(
            "Downloading footage",
            move |workspace, mut project, dir, progress| {
                progress("Downloading and checking footage");
                let fetched = footage::fetch(&workspace, &id)?;
                progress("Saving the source and licence");
                let asset = footage::add_to_project(
                    &workspace,
                    &mut project,
                    &dir,
                    &fetched,
                    AssetRole::Broll,
                )?;
                if at_playhead {
                    let media = project
                        .asset(&asset)
                        .context("Downloaded asset is missing")?;
                    let duration = if media.kind == AssetKind::Image {
                        2.0
                    } else {
                        media.duration.min(3.0)
                    };
                    let track = project
                        .tracks
                        .iter()
                        .find(|t| t.id == "broll" && t.kind == TrackKind::Overlay)
                        .or_else(|| project.tracks.iter().find(|t| t.kind == TrackKind::Overlay))
                        .map(|t| t.id.clone());
                    let track = match track {
                        Some(track) => track,
                        None => ops::apply(
                            &mut project,
                            &Op::AddTrack {
                                kind: TrackKind::Overlay,
                                name: Some("B-roll".into()),
                            },
                        )?
                        .items
                        .first()
                        .cloned()
                        .context("B-roll track was not created")?,
                    };
                    let mut op = add_clip(asset, start);
                    if let Op::AddClip {
                        track: target,
                        duration: length,
                        ..
                    } = &mut op
                    {
                        *target = Some(track);
                        *length = Some(duration);
                    }
                    ops::apply(&mut project, &op)?;
                }
                Ok(project)
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn worker_merge_keeps_newer_edits() {
        let before = Project::new("test", VideoKind::Documentary, Canvas::vertical());
        let mut next = before.clone();
        next.sources.insert("asset".into(), Source::default());
        let mut current = before.clone();
        current.name = "new name".into();
        let changes = completed_ops(&before, &current, &next).unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!(current.name, "new name");
        current.sources.insert(
            "asset".into(),
            Source {
                approved: true,
                ..Source::default()
            },
        );
        assert!(completed_ops(&before, &current, &next).is_err());
    }
}
