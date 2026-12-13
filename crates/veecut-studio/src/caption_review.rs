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
    changes: usize,
    matching: usize,
    kept: usize,
}

struct Row {
    current: Option<usize>,
    proposed: Option<usize>,
    change: Change,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Same,
    Added,
    Removed,
    Retimed,
    Words { keep: bool, reason: &'static str },
}

impl Change {
    fn label(self) -> &'static str {
        match self {
            Self::Same => "",
            Self::Added => "Added",
            Self::Removed => "Removed",
            Self::Retimed => "Retimed",
            Self::Words {
                keep: false,
                reason,
            } => reason,
            Self::Words { keep: true, .. } => "Not applied",
        }
    }
}

// A ripple shifts both edges; subtracting the new start can change the last
// few bits of an otherwise identical relative word time.
const TIME_EPS: f64 = 1e-7;

fn compare_words(a: &ItemBody, b: &ItemBody) -> Change {
    let (ItemBody::Caption(a), ItemBody::Caption(b)) = (a, b) else {
        unreachable!("only caption items are valid on the captions track")
    };
    let mut reason = None;
    if a.words.len() != b.words.len() {
        reason = Some("Wording");
    } else {
        for (left, right) in a.words.iter().zip(&b.words) {
            if left.text != right.text {
                reason = Some("Wording");
                break;
            }
            if (left.start - right.start).abs() > TIME_EPS
                || (left.end - right.end).abs() > TIME_EPS
            {
                reason = Some("Word timing");
            } else if reason.is_none() && left.emphasis != right.emphasis {
                reason = Some("Emphasis");
            }
        }
    }
    reason.map_or(Change::Same, |reason| Change::Words {
        keep: false,
        reason,
    })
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
        change: Change::Removed,
    };
    for (i, page) in pages.iter().enumerate() {
        while let Some(j) = left.next_if(|&j| old[j].start < page.start - TIME_EPS) {
            rows.push(removed(j));
        }
        let current = left.next_if(|&j| old[j].start <= page.start + TIME_EPS);
        let change = match current {
            None => Change::Added,
            Some(j) if (old[j].end() - page.end()).abs() > TIME_EPS => Change::Retimed,
            Some(j) => compare_words(&old[j].body, &page.body),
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
        let changes = rows.iter().filter(|r| r.change != Change::Same).count();
        let matching = rows
            .iter()
            .filter(|r| matches!(r.change, Change::Words { .. }))
            .count();
        Ok(Self {
            transcript,
            pages,
            rows,
            changes,
            matching,
            kept: 0,
        })
    }

    fn keep_matching(&mut self, keep: bool) {
        for row in &mut self.rows {
            if let Change::Words { keep: value, .. } = &mut row.change {
                *value = keep;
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
            Transcript::load(&doc.dir().join("transcript.json"))? == self.transcript,
            "The transcript changed. Review the captions again."
        );
        if self.kept == self.changes {
            return Ok(Vec::new());
        }
        if self.kept > 0 {
            let old = current(&doc.project);
            for row in self.rows {
                if let (Some(i), Some(j), Change::Words { keep: true, .. }) =
                    (row.current, row.proposed, row.change)
                {
                    // Preserve this occurrence's wording, timing and emphasis, not the
                    // old ID: a replay may now occupy that ID in the rebuilt track.
                    self.pages[j].body.clone_from(&old[i].body);
                }
            }
        }
        captions::replacement_ops(&doc.project, self.pages)
    }

    fn show(&mut self, ui: &mut egui::Ui, project: &Project, first_pass: bool) {
        let old = current(project);
        if old.is_empty() {
            ui.label("Create captions from the spoken words kept in this edit.");
        } else {
            ui.colored_label(theme::WARN, "Rebuilding replaces the first caption track, including manual edits. Undo restores it.");
        }
        if self.matching > 0 {
            ui.horizontal_wrapped(|ui| {
                ui.label(format!(
                    "Matching pages kept: {} of {}",
                    self.kept, self.matching
                ));
                if self.matching > 1 {
                    let keep = self.kept != self.matching;
                    if ui
                        .small_button(if keep {
                            "Keep all matching"
                        } else {
                            "Use transcript"
                        })
                        .clicked()
                    {
                        self.keep_matching(keep);
                    }
                }
            });
        }
        if project.captions.mode == CaptionMode::Off {
            ui.label("Captions are off. Choose a mode in Caption settings to show them.");
        }
        ui.columns(2, |cols| {
            cols[0].strong(format!("Current ({})", old.len()));
            cols[1].strong(format!("From transcript ({})", self.pages.len()));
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
                .position(|r| r.change != Change::Same)
                .unwrap_or_default()
                .saturating_sub(1);
            scroll = scroll.vertical_scroll_offset(row as f32 * stride);
        }
        scroll.show_rows(ui, height, self.rows.len(), |ui, range| {
            for row in &mut self.rows[range] {
                ui.columns(2, |cols| {
                    let pair = [
                        row.current.map(|i| &old[i]),
                        row.proposed.map(|i| &self.pages[i]),
                    ];
                    for (side, (col, page)) in cols.iter_mut().zip(pair).enumerate() {
                        let Some(page) = page else { continue };
                        let ItemBody::Caption(caption) = &page.body else {
                            continue;
                        };
                        let clock =
                            format!("{} – {}", fine_clock(page.start), fine_clock(page.end()));
                        col.horizontal(|ui| {
                            if side == 0
                                && let Change::Words { keep, .. } = &mut row.change
                            {
                                if ui
                                    .checkbox(keep, "Keep")
                                    .on_hover_text(
                                        "Keep this page’s current words, word timing and emphasis.",
                                    )
                                    .changed()
                                {
                                    if *keep {
                                        self.kept += 1;
                                    } else {
                                        self.kept -= 1;
                                    }
                                }
                                ui.small(clock);
                            } else if row.change == Change::Same {
                                ui.small(clock);
                            } else {
                                let color = match row.change {
                                    Change::Removed => theme::WARN,
                                    Change::Words { keep: true, .. } => theme::TEXT_MUTED,
                                    _ => theme::ACCENT,
                                };
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{} · {clock}",
                                        row.change.label()
                                    ))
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
            match &mut review.job.result {
                None => {
                    ui.label("Building pages from the transcript…");
                    ctx.request_repaint_after(Duration::from_millis(35));
                }
                Some(Err(error)) => {
                    ui.label(error.as_str());
                }
                Some(Ok(_)) if doc.revision != review.revision => {
                    ui.label("The edit changed. Close this review and rebuild again.");
                }
                Some(Ok(plan)) if plan.changes == 0 => {
                    ui.label("The caption words and timing already match. Nothing to replace.");
                }
                Some(Ok(plan)) => {
                    plan.show(ui, &doc.project, first_pass);
                    if plan.changes == plan.kept {
                        ui.label("All current pages kept. Nothing to replace.");
                    } else {
                        can_apply = !self.services.agent_busy && doc.locked.is_none();
                    }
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
    fn ripple_rounding_does_not_hide_real_timing_or_emphasis_edits() {
        let caption = |start, emphasis| {
            ItemBody::Caption(Caption {
                words: vec![Word {
                    text: "hello".into(),
                    start,
                    end: 0.4,
                    emphasis,
                }],
            })
        };
        let current = caption(0.1, false);
        assert_eq!(
            compare_words(&current, &caption(0.1 + 3.6e-15, false)),
            Change::Same
        );
        assert_eq!(
            compare_words(&current, &caption(0.101, false)).label(),
            "Word timing"
        );
        assert_eq!(
            compare_words(&current, &caption(0.1, true)).label(),
            "Emphasis"
        );
    }

    #[test]
    fn inserted_and_removed_pages_do_not_misalign_later_words() {
        let page = |at| Item::new("cue", at, 1.0, ItemBody::Caption(Caption { words: vec![] }));
        let old = [page(6.0), page(0.0), page(3.0)];
        let new = [page(0.0), page(2.0), page(4.0), page(6.0 + 1e-12)];
        let rows = align(&old, &new);
        assert_eq!(
            rows.iter().map(|r| r.change).collect::<Vec<_>>(),
            [
                Change::Same,
                Change::Added,
                Change::Removed,
                Change::Added,
                Change::Same
            ]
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
        let old = current(&doc.project);
        let mut retimed = old[0].clone();
        retimed.duration += 0.1;
        assert_eq!(align(old, &[retimed])[0].change, Change::Retimed);
    }
}
