//! Compare the first caption track with the transcript before replacing any words.
use super::*;
use crate::timeline::fine_clock;
use veecut_engine::{captions, transcript::Transcript};

pub(super) struct Review {
    revision: u64,
    job: Job<Proposal>,
}

struct Proposal {
    transcript: Transcript,
    pages: Vec<Item>,
    rows: Vec<Row>,
    first_change: Option<usize>,
}

struct Row {
    current: Option<usize>,
    proposed: Option<usize>,
    change: &'static str,
}

// Align by cue time, not ordinal: inserting a replay must not make every later
// caption look like a replacement. Manual caption moves can reorder the old pages.
fn align(old: &[Item], pages: &[Item]) -> Vec<Row> {
    let mut order: Vec<_> = (0..old.len()).collect();
    order.sort_by(|&a, &b| old[a].start.total_cmp(&old[b].start));
    let mut left = order.into_iter().peekable();
    let mut rows = Vec::with_capacity(old.len().max(pages.len()));
    let removed = |i| Row {
        current: Some(i),
        proposed: None,
        change: "Removed",
    };
    for (i, page) in pages.iter().enumerate() {
        while let Some(j) = left.next_if(|&j| old[j].start < page.start - 1e-7) {
            rows.push(removed(j));
        }
        let current = left.next_if(|&j| old[j].start <= page.start + 1e-7);
        let change = match current {
            None => "Added",
            Some(j)
                if (old[j].duration - page.duration).abs() > 1e-7 || old[j].body != page.body =>
            {
                "Changed"
            }
            _ => "",
        };
        rows.push(Row {
            current,
            proposed: Some(i),
            change,
        });
    }
    rows.extend(left.map(removed));
    rows
}

fn current(project: &Project) -> &[Item] {
    project
        .track_of_kind(TrackKind::Captions)
        .map_or(&[], |i| &project.tracks[i].items)
}

impl Proposal {
    fn new(project: &Project, dir: &Path) -> Result<Self> {
        let path = dir.join("transcript.json");
        anyhow::ensure!(
            path.try_exists()?,
            "This edit has no transcript. Use Auto-edit on a spoken recording to create one."
        );
        let transcript = Transcript::load(&path).context("Could not read the main transcript")?;
        anyhow::ensure!(
            project.asset(&transcript.asset).is_some(),
            "The transcript belongs to a different recording."
        );
        let pages = captions::build(project, &transcript);
        anyhow::ensure!(
            !pages.is_empty(),
            "No transcribed words play in this edit. Your captions are unchanged."
        );
        let rows = align(current(project), &pages);
        let first_change = rows.iter().position(|row| !row.change.is_empty());
        Ok(Self {
            transcript,
            pages,
            rows,
            first_change,
        })
    }

    fn changes(self, doc: &Document, revision: u64) -> Result<Vec<Op>> {
        anyhow::ensure!(
            doc.revision == revision,
            "The edit changed. Review the captions again."
        );
        anyhow::ensure!(
            Transcript::load(&doc.dir().join("transcript.json"))? == self.transcript,
            "The transcript changed. Review the captions again."
        );
        captions::replacement_ops(&doc.project, self.pages)
    }

    fn show(&self, ui: &mut egui::Ui, project: &Project, first_pass: bool) {
        let old = current(project);
        if old.is_empty() {
            ui.label("Create captions from the spoken words kept in this edit.");
        } else {
            ui.colored_label(theme::WARN, "Rebuilding replaces the first caption track’s text, timing and effects, including manual edits. Undo restores them.");
        }
        if project.captions.mode == CaptionMode::Off {
            ui.label("Captions are off. Choose a mode in Caption settings to show them.");
        }
        ui.columns(2, |cols| {
            cols[0].strong(format!("Current ({})", old.len()));
            cols[1].strong(format!("From transcript ({})", self.pages.len()));
        });
        ui.separator();
        let height = ui.text_style_height(&egui::TextStyle::Small)
            + ui.text_style_height(&egui::TextStyle::Body)
            + ui.spacing().item_spacing.y;
        let gap = ui.spacing().item_spacing.y;
        let stride = height + gap;
        let visible = ((ui.ctx().content_rect().height() - 245.0) / stride)
            .floor()
            .clamp(2.0, 9.0);
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("caption_pages")
            .max_height(visible * stride - gap);
        if first_pass {
            let row = self.first_change.unwrap_or_default().saturating_sub(1);
            scroll = scroll.vertical_scroll_offset(row as f32 * stride);
        }
        scroll.show_rows(ui, height, self.rows.len(), |ui, range| {
            for row in &self.rows[range] {
                ui.columns(2, |cols| {
                    let pair = [
                        row.current.map(|i| &old[i]),
                        row.proposed.map(|i| &self.pages[i]),
                    ];
                    for (col, page) in cols.iter_mut().zip(pair) {
                        let Some(page) = page else { continue };
                        let ItemBody::Caption(caption) = &page.body else {
                            continue;
                        };
                        let clock =
                            format!("{} – {}", fine_clock(page.start), fine_clock(page.end()));
                        if row.change.is_empty() {
                            col.small(clock);
                        } else {
                            let color = if row.proposed.is_none() {
                                theme::WARN
                            } else {
                                theme::ACCENT
                            };
                            col.label(
                                egui::RichText::new(format!("{} · {clock}", row.change))
                                    .small()
                                    .color(color),
                            );
                        }
                        let mut text = String::new();
                        for word in &caption.words {
                            if !text.is_empty() {
                                text.push(' ');
                            }
                            text.push_str(&word.text);
                        }
                        col.add(egui::Label::new(&text).truncate())
                            .on_hover_text(text);
                    }
                });
            }
        });
    }
}

impl Review {
    pub(super) fn ready(&self) -> bool {
        self.job.result.is_some()
    }
}

impl Studio {
    pub(super) fn review_captions(&mut self) -> Result<()> {
        self.reload_external(false)?;
        let doc = self.document.as_ref().context("Open an edit first.")?;
        anyhow::ensure!(doc.locked.is_none(), "This project is read-only.");
        anyhow::ensure!(
            self.style_trial.is_none(),
            "Apply or cancel the style preview first."
        );
        anyhow::ensure!(
            !self.services.agent_busy,
            "Wait for the agent to finish before rebuilding captions."
        );
        let project = doc.project.clone();
        let dir = doc.dir().to_owned();
        self.caption_review = Some(Review {
            revision: doc.revision,
            job: Job::spawn(move |_| Proposal::new(&project, &dir)),
        });
        if self.playback.playing {
            self.invalidate_preview();
        }
        Ok(())
    }

    pub(super) fn caption_dialog(&mut self, ctx: &egui::Context) {
        let Some((review, doc)) = self.caption_review.as_mut().zip(self.document.as_ref()) else {
            return;
        };
        let first_pass = !review.ready();
        if first_pass {
            review.job.poll();
        }
        let modal = egui::Modal::new(egui::Id::unique("caption_review")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 56.0).clamp(280.0, 650.0));
            ui.label(egui::RichText::new("Review captions").text_style(theme::title()));
            let mut can_apply = false;
            match &review.job.result {
                None => {
                    ui.label("Building pages from the transcript…");
                    ctx.request_repaint_after(Duration::from_millis(35));
                }
                Some(Err(error)) => {
                    ui.label(error);
                }
                Some(Ok(_)) if doc.revision != review.revision => {
                    ui.label("The edit changed. Close this review and rebuild again.");
                }
                Some(Ok(plan)) if plan.first_change.is_none() => {
                    ui.label("The caption words and timing already match. Nothing to replace.");
                }
                Some(Ok(plan)) => {
                    plan.show(ui, &doc.project, first_pass);
                    can_apply = !self.services.agent_busy && doc.locked.is_none();
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                let apply = can_apply && ui.add(theme::primary("Rebuild captions")).clicked();
                (
                    apply,
                    ui.button(if can_apply { "Cancel" } else { "Close" })
                        .clicked(),
                )
            })
            .inner
        });
        let (apply, cancel) = modal.inner;
        if cancel || modal.should_close() {
            self.caption_review = None;
        } else if apply {
            let revision = review.revision;
            let Some(Ok(plan)) = review.job.result.take() else {
                return;
            };
            self.caption_review = None;
            let count = plan.pages.len();
            let changes = self.reload_external(false).and_then(|_| {
                plan.changes(
                    self.document.as_ref().context("The edit was closed.")?,
                    revision,
                )
            });
            match changes {
                Ok(changes) => {
                    self.apply(changes);
                    if let Some(doc) = &self.document
                        && doc.revision != revision
                    {
                        // The same caption ID can now describe entirely different words.
                        if !self.selection.is_empty() {
                            for page in current(&doc.project) {
                                self.selection.remove(&page.id);
                            }
                        }
                        self.post_status(StatusKind::Success, format!("Rebuilt {count} caption pages. Undo restores the previous captions."));
                    }
                }
                Err(error) => self.notice(format!("Could not rebuild captions: {error:#}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use veecut_engine::transcript::TranscriptWord;

    #[test]
    fn inserted_and_removed_pages_do_not_misalign_later_words() {
        let page = |at| Item::new("cue", at, 1.0, ItemBody::Caption(Caption { words: vec![] }));
        let old = [page(6.0), page(0.0), page(3.0)];
        let new = [page(0.0), page(2.0), page(4.0), page(6.0 + 1e-12)];
        let rows = align(&old, &new);
        assert_eq!(
            rows.iter().map(|r| r.change).collect::<Vec<_>>(),
            ["", "Added", "Removed", "Added", ""]
        );
        assert_eq!((rows[4].current, rows[4].proposed), (Some(0), Some(3)));
    }

    #[test]
    fn caption_review_protects_hand_edits_from_empty_and_stale_replacements() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let mut project = Project::new("Review", VideoKind::default(), Canvas::vertical());
        project.assets.push(Asset {
            id: "voice".into(),
            path: "talk.mp4".into(),
            kind: AssetKind::Video,
            role: AssetRole::Source,
            duration: 4.0,
            width: 640,
            height: 360,
            fps: 30.0,
            has_audio: true,
        });
        project.main_mut().items.push(Item::new(
            "take",
            0.0,
            4.0,
            ItemBody::Clip(Clip::new("voice", 0.0)),
        ));
        let mut t = Transcript {
            asset: "voice".into(),
            provider: "test".into(),
            duration: 4.0,
            language: None,
            words: vec![TranscriptWord {
                text: "Manual".into(),
                start: 1.0,
                end: 1.6,
                confidence: None,
            }],
        };
        captions::apply(&mut project, &t).unwrap();
        let mut doc = Document {
            project,
            path: dir.join(PROJECT_FILE),
            modified: None,
            base: [0; 32],
            locked: None,
            dirty: None,
            revision: 0,
            undo: Vec::new(),
            redo: Vec::new(),
        };
        let path = dir.join("transcript.json");
        assert!(Proposal::new(&doc.project, dir).is_err());
        t.save(&path).unwrap();
        assert!(
            Proposal::new(&doc.project, dir)
                .unwrap()
                .first_change
                .is_none()
        );
        t.words[0].text = "Recorded".into();
        t.save(&path).unwrap();
        let ready = || Proposal::new(&doc.project, dir).unwrap();
        let plan = ready();
        assert_eq!(plan.first_change, Some(0));
        assert!(ready().changes(&doc, 1).is_err());
        let stale = ready();
        let ops = plan.changes(&doc, 0).unwrap();
        t.asset = "unknown".into();
        t.save(&path).unwrap();
        assert!(stale.changes(&doc, 0).is_err());
        assert!(Proposal::new(&doc.project, dir).is_err());
        t.asset = "voice".into();
        t.words.clear();
        t.save(&path).unwrap();
        assert!(Proposal::new(&doc.project, dir).is_err());
        assert!(captions::to_srt(&doc.project).contains("Manual"));
        assert!(doc.undo.is_empty());
        assert!(doc.apply(&ops).unwrap());
        assert!(captions::to_srt(&doc.project).contains("Recorded"));
        assert!(captions::to_srt(&doc.undo[0]).contains("Manual"));
    }
}
