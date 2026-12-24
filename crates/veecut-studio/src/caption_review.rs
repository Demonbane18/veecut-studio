//! Listen again: the captions as they are next to those that what is said would give, before any
//! word is replaced.
use super::*;
use crate::timeline::fine_clock;
use veecut_engine::{
    captions::{self, PageChange, PageRow},
    recipes,
    transcript::Transcript,
};

pub(super) struct Review {
    revision: u64,
    job: Job<Proposal>,
}

struct Proposal {
    transcripts: Vec<Transcript>,
    pages: Vec<Item>,
    rows: Vec<Row>,
    changes: usize,
    matching: usize,
    kept: usize,
}

struct Row {
    page: PageRow,
    /// Only on a `PageChange::Words` row: keep the current words at this occurrence.
    keep: bool,
}

impl Row {
    fn label(&self) -> &'static str {
        if self.keep {
            "Not applied"
        } else {
            self.page.change.label()
        }
    }
}

impl Proposal {
    fn new(project: &Project, dir: &Path) -> Result<Self> {
        anyhow::ensure!(
            !Transcript::paths(dir)?.is_empty(),
            "VeeCut has not listened to this edit. Remove its captions and add them again."
        );
        let transcripts = recipes::heard(dir, project).context("Could not read the transcript")?;
        anyhow::ensure!(
            !transcripts.is_empty(),
            "The transcript belongs to a different recording."
        );
        let pages = captions::build_all(project, &transcripts);
        anyhow::ensure!(
            !pages.is_empty(),
            "No transcribed words play in this edit. Your captions are unchanged."
        );
        let rows: Vec<_> = captions::compare(captions::current(project), &pages)
            .into_iter()
            .map(|page| Row { page, keep: false })
            .collect();
        let changes = rows
            .iter()
            .filter(|r| r.page.change != PageChange::Same)
            .count();
        let matching = rows
            .iter()
            .filter(|r| matches!(r.page.change, PageChange::Words(_)))
            .count();
        Ok(Self {
            transcripts,
            pages,
            rows,
            changes,
            matching,
            kept: 0,
        })
    }

    fn keep_matching(&mut self, keep: bool) {
        for row in &mut self.rows {
            if matches!(row.page.change, PageChange::Words(_)) {
                row.keep = keep;
            }
        }
        self.kept = if keep { self.matching } else { 0 };
    }

    fn changes(mut self, doc: &Document, revision: u64) -> Result<Vec<Op>> {
        anyhow::ensure!(
            doc.revision == revision,
            "The edit changed. Review the captions again."
        );
        anyhow::ensure!(
            recipes::heard(doc.dir(), &doc.project)? == self.transcripts,
            "The transcript changed. Review the captions again."
        );
        if self.kept == self.changes {
            return Ok(Vec::new());
        }
        captions::keep_words(
            captions::current(&doc.project),
            &mut self.pages,
            self.rows.iter().filter(|r| r.keep).map(|r| r.page),
        );
        captions::replacement_ops(&doc.project, self.pages)
    }

    fn show(&mut self, ui: &mut egui::Ui, project: &Project, first_pass: bool) {
        let old = captions::current(project);
        if !old.is_empty() {
            let words = if self.matching > 0 {
                "These take the place of your captions. Tick what should stay as it is."
            } else {
                "These take the place of your captions."
            };
            ui.add(egui::Label::new(egui::RichText::new(words).color(theme::TEXT_MUTED)).wrap());
        }
        if self.matching > 1 {
            ui.horizontal(|ui| {
                ui.label(format!("{} of {} stay", self.kept, self.matching));
                let keep = self.kept != self.matching;
                let words = if keep { "Keep all" } else { "Keep none" };
                if ui.small_button(words).clicked() {
                    self.keep_matching(keep);
                }
            });
        }
        if project.captions.mode == CaptionMode::Off {
            ui.label("Captions are hidden. Choose a style to show them.");
        }
        ui.columns(2, |cols| {
            cols[0].strong(format!("Now ({})", old.len()));
            cols[1].strong(format!("New ({})", self.pages.len()));
        });
        ui.separator();
        let gap = ui.spacing().item_spacing.y;
        let line = ui.spacing().interact_size.y;
        let height = line + ui.text_style_height(&egui::TextStyle::Body) + gap;
        let stride = height + gap;
        let extra = if self.matching > 0 { line + gap } else { 0.0 };
        let visible = ((ui.ctx().content_rect().height() - 245.0 - extra) / stride)
            .floor()
            .clamp(2.0, 9.0);
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("caption_pages")
            .max_height(visible * stride - gap);
        if first_pass {
            let row = self
                .rows
                .iter()
                .position(|r| r.page.change != PageChange::Same)
                .unwrap_or_default()
                .saturating_sub(1);
            scroll = scroll.vertical_scroll_offset(row as f32 * stride);
        }
        scroll.show_rows(ui, height, self.rows.len(), |ui, range| {
            for row in &mut self.rows[range] {
                ui.columns(2, |cols| {
                    let pair = [
                        row.page.current.map(|i| &old[i]),
                        row.page.proposed.map(|i| &self.pages[i]),
                    ];
                    for (side, (col, page)) in cols.iter_mut().zip(pair).enumerate() {
                        let Some(page) = page else { continue };
                        let ItemBody::Caption(caption) = &page.body else {
                            continue;
                        };
                        let clock =
                            format!("{} – {}", fine_clock(page.start), fine_clock(page.end()));
                        col.horizontal(|ui| {
                            if side == 0 && matches!(row.page.change, PageChange::Words(_)) {
                                if ui
                                    .checkbox(&mut row.keep, "Keep")
                                    .on_hover_text(
                                        "Keep these words, their times and what is marked.",
                                    )
                                    .changed()
                                {
                                    if row.keep {
                                        self.kept += 1;
                                    } else {
                                        self.kept -= 1;
                                    }
                                }
                                ui.small(clock);
                            } else if row.page.change == PageChange::Same {
                                ui.small(clock);
                            } else {
                                let color = match row.page.change {
                                    PageChange::Removed => theme::WARN,
                                    _ if row.keep => theme::TEXT_MUTED,
                                    _ => theme::ACCENT,
                                };
                                ui.label(
                                    egui::RichText::new(format!("{} · {clock}", row.label()))
                                        .small()
                                        .color(color),
                                );
                            }
                        });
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
        anyhow::ensure!(!self.services.agent_busy, "Wait for the agent to finish.");
        let (ws, project) = (self.workspace.clone(), doc.project.clone());
        let dir = doc.dir().to_owned();
        // Nothing is downloaded without a word about its size, which Add captions has.
        let ready = self.readiness.result.as_ref();
        let able = |ready: &Readiness| ready.speech.is_none() && ready.download.is_none();
        let listen = ready.is_some_and(|ready| ready.as_ref().is_ok_and(able));
        self.caption_review = Some(Review {
            revision: doc.revision,
            job: Job::spawn_cancellable(move |tell, stop| {
                if listen {
                    // Clips that came later have no words yet. The others are not heard twice.
                    recipes::listen(&ws, &dir, &project, stop, tell)?;
                }
                Proposal::new(&project, &dir)
            }),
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
        let width = ctx.content_rect().width().clamp(320.0, 690.0) - 40.0;
        let dialog = crate::kit::dialog(ctx, "New captions", width, |ui| {
            let mut can_apply = false;
            match &mut review.job.result {
                None => review.job.show(ui, "Listening"),
                Some(Err(error)) => {
                    crate::kit::finding(ui, crate::kit::Tone::Bad, error, |_| {});
                }
                Some(Ok(_)) if doc.revision != review.revision => {
                    ui.label("The edit changed meanwhile. Close this and listen again.");
                }
                Some(Ok(plan)) if plan.changes == 0 => {
                    ui.label("Your captions already say what is said.");
                }
                Some(Ok(plan)) => {
                    plan.show(ui, &doc.project, first_pass);
                    if plan.changes == plan.kept {
                        ui.label("All of them stay. There is nothing to replace.");
                    } else {
                        can_apply = !self.services.agent_busy && doc.locked.is_none();
                    }
                }
            }
            if review.job.result.is_none() {
                return (false, false);
            }
            crate::kit::buttons(ui, |ui| {
                let button = crate::kit::filled("Replace captions");
                let apply = can_apply && ui.add(button).clicked();
                let words = if can_apply { "Cancel" } else { "Close" };
                (apply, ui.button(words).clicked())
            })
        });
        let stopped = review.job.cancelling() && review.ready();
        let (apply, cancel) = dialog.inner;
        if cancel || dialog.close || stopped {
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
                            for page in captions::current(&doc.project) {
                                self.selection.remove(&page.id);
                            }
                        }
                        let said = format!("{count} captions. Undo brings the old ones back.");
                        self.post_status(StatusKind::Success, said);
                    }
                }
                Err(error) => self.notice(format!("Could not replace the captions: {error:#}")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use veecut_engine::transcript::TranscriptWord;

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
        captions::apply(&mut project, std::slice::from_ref(&t)).unwrap();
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
        assert_eq!(Proposal::new(&doc.project, dir).unwrap().changes, 0);
        t.words[0].text = "Recorded".into();
        t.save(&path).unwrap();
        let ready = || Proposal::new(&doc.project, dir).unwrap();
        let mut plan = ready();
        assert_eq!((plan.changes, plan.matching), (1, 1));
        let mut keep = ready();
        keep.keep_matching(true);
        assert!(keep.changes(&doc, 0).unwrap().is_empty());
        plan.keep_matching(true);
        plan.keep_matching(false);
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

        // Rebuild a replay, but don't transfer a correction to the second occurrence.
        doc.apply(&[Op::Duplicate {
            item: "take".into(),
        }])
        .unwrap();
        t.asset = "voice".into();
        t.words = vec![TranscriptWord {
            text: "Source".into(),
            start: 1.0,
            end: 1.6,
            confidence: None,
        }];
        t.save(&path).unwrap();
        let mut replay = Proposal::new(&doc.project, dir).unwrap();
        assert_eq!((replay.changes, replay.matching), (2, 1));
        replay.keep_matching(true);
        let ops = replay.changes(&doc, doc.revision).unwrap();
        doc.apply(&ops).unwrap();
        let srt = captions::to_srt(&doc.project);
        assert_eq!(srt.matches("Recorded").count(), 1);
        assert_eq!(srt.matches("Source").count(), 1);
    }
}
