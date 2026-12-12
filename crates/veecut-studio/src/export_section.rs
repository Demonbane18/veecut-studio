//! A test is separate from the full-export form. Its two marks are inclusive frames.
use super::*;
use crate::timeline::fine_clock;

#[derive(Clone, Copy)]
pub(super) struct Section {
    revision: u64,
    original_at: f64,
    duration: f64,
    fps: f64,
    frames: u64,
    first: u64,
    last: u64,
}

impl Section {
    fn around(revision: u64, at: f64, duration: f64, fps: f64) -> Option<Self> {
        let frames = (duration * fps).round() as u64;
        if frames < 2 {
            return None;
        }
        let five = (5.0 * fps).round() as u64;
        let count = if five < frames { five } else { frames / 2 };
        let center = (at * fps).round() as u64;
        let first = center.saturating_sub(count / 2).min(frames - count);
        Some(Self {
            revision,
            original_at: at,
            duration,
            fps,
            frames,
            first,
            last: first + count - 1,
        })
    }

    /// The renderer takes seconds and an exclusive end. Bound its last frame by
    /// the true duration of the edit, which may not be an exact number of frames.
    pub(super) fn range(self, revision: u64) -> Result<(f64, f64), &'static str> {
        if self.revision != revision {
            return Err("The edit changed. Go back and choose a section again.");
        }
        if self.first > self.last {
            return Err("Choose an end frame at or after the start.");
        }
        if self.first == 0 && self.last + 1 == self.frames {
            return Err(
                "This covers the whole video. Shorten it or go back to export the full edit.",
            );
        }
        Ok((
            self.first as f64 / self.fps,
            ((self.last + 1) as f64 / self.fps).min(self.duration),
        ))
    }

    fn marks(&mut self, ui: &mut egui::Ui, at: &mut f64) {
        let fps = self.fps;
        let limit = self.frames - 1;
        let typing = ui
            .memory(|m| m.focused())
            .is_some_and(|id| egui::text_edit::TextEditState::load(ui.ctx(), id).is_some());
        for (label, button, key, value) in [
            ("First frame", "Start here", egui::Key::I, &mut self.first),
            ("Last frame", "End here", egui::Key::O, &mut self.last),
        ] {
            ui.label(label);
            ui.horizontal(|ui| {
                let clock = egui::DragValue::new(value)
                    .range(0..=limit)
                    .speed(0.25)
                    .custom_formatter(move |frame, _| format_timecode(frame / fps, fps))
                    .custom_parser(move |s| {
                        preview::parse_timecode(s, fps).map(|t| (t * fps).round())
                    });
                if ui
                    .add(clock)
                    .on_hover_text(
                        "Drag to step by frame, or type a time like 0:04.25 or 00:00:04:08.",
                    )
                    .changed()
                {
                    *at = *value as f64 / fps;
                }
                if ui
                    .button(button)
                    .on_hover_text("Use the frame shown in the preview.")
                    .clicked()
                    || (!typing && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)))
                {
                    *value = ((*at * fps).round() as u64).min(limit);
                }
            });
        }
    }

    fn strip(self, ui: &mut egui::Ui, at: f64) {
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 14.0), egui::Sense::hover());
        let x = |t: f64| egui::lerp(rect.x_range(), (t / self.duration).clamp(0.0, 1.0) as f32);
        let painter = ui.painter();
        let track = rect.shrink2(egui::vec2(0.0, 4.0));
        painter.rect_filled(track, 2, theme::LINE_STRONG);
        let left = x(self.first as f64 / self.fps);
        let right = x((self.last + 1) as f64 / self.fps);
        painter.rect_filled(
            egui::Rect::from_x_y_ranges(left..=right, track.y_range()),
            1,
            theme::ACCENT,
        );
        for mark in [left, right] {
            painter.vline(mark, rect.y_range(), egui::Stroke::new(2.0, theme::ACCENT));
        }
        painter.vline(
            x(at),
            rect.y_range(),
            egui::Stroke::new(2.0, theme::PLAYHEAD),
        );
    }
}

impl Export {
    pub(in crate::app) fn close_section(&mut self) -> bool {
        if let Some(section) = self.section.take() {
            self.at = section.original_at;
            self.problem = None;
            return true;
        }
        false
    }
}

impl Studio {
    pub(in crate::app) fn open_section(&mut self) -> bool {
        let Some(doc) = &self.document else {
            return false;
        };
        self.export.section = Section::around(
            doc.revision,
            self.export.at,
            doc.project.duration(),
            doc.project.canvas.fps,
        );
        self.export.problem = None;
        self.export.section.is_some()
    }

    pub(in crate::app) fn ask_section(&mut self) -> Result<(), String> {
        if self.note_draft.at.is_some() || !self.services.prompt.trim().is_empty() {
            return Err("Send or clear your existing note in Agent first.".into());
        }
        self.reload_external(false)
            .map_err(|e| format!("Could not check the edit: {e:#}"))?;
        let doc = self.document.as_ref().ok_or("Open an edit first.")?;
        let (from, until) = self
            .export
            .section
            .ok_or("Mark a section first.")?
            .range(doc.revision)?;
        let canvas = self.export.output_canvas(&doc.project.canvas);
        self.note_draft =
            Draft::pin_section(&doc.project, from, until, [canvas.width, canvas.height]);
        self.export.resume_tab = Some(self.right_tab);
        self.export.close_section();
        self.export.open = false;
        self.expanded_preview = false;
        self.shown_note = None;
        self.seek(from);
        self.right_tab = RightTab::Agent;
        self.focus_note = true;
        Ok(())
    }

    pub(super) fn section_dialog(&mut self, ctx: &egui::Context, mut section: Section) {
        let Some(doc) = &self.document else { return };
        let revision = doc.revision;
        let canvas = self.export.output_canvas(&doc.project.canvas);
        let modal = egui::Modal::new(egui::Id::unique("export_section")).show(ctx, |ui| {
            ui.set_width((ctx.content_rect().width() - 56.0).clamp(280.0, 660.0));
            ui.label(egui::RichText::new("Test a section").text_style(theme::title()));
            ui.label("Scrub the preview. Press I to mark the start and O for the end, or use the buttons.");
            let mut valid = false;
            egui::ScrollArea::vertical().max_height((ctx.content_rect().height() - 155.0).max(150.0)).show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    let width = ui.available_width();
                    ui.vertical(|ui| {
                        ui.set_width(width * 0.50);
                        section.marks(ui, &mut self.export.at);
                        ui.small("Hours : minutes : seconds : frames. Both frames are included.");
                        ui.separator();
                        match section.range(revision) {
                            Ok((from, until)) => {
                                valid = true;
                                section.strip(ui, self.export.at);
                                let count = section.last - section.first + 1;
                                let unit = if count == 1 { "frame" } else { "frames" };
                                ui.strong(format!("Test length: {}  ·  {count} {unit}", fine_clock(until - from)));
                            }
                            Err(message) => { ui.colored_label(theme::WARN, message); }
                        }
                        let quality = if self.export.quality == Quality::Draft { "Quick draft" } else { "Best quality" };
                        ui.label(format!("{} × {}  ·  {quality}", canvas.width, canvas.height));
                        ui.small("Saves a separate test in outbox. Your full video settings stay the same.");
                    });
                    ui.vertical(|ui| {
                        ui.set_width(ui.available_width());
                        self.shape_preview_ui(ui, &canvas);
                    });
                });
                if let Some(problem) = &self.export.problem { error_ui(ui, problem); }
            });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                let start = ui.add_enabled(valid, theme::primary("Export section")).clicked();
                let ask = ui.add_enabled(valid, egui::Button::new("Ask agent…"))
                    .on_hover_text("Pin these frames to an empty note. Nothing is exported or sent.")
                    .clicked();
                (start, ask, ui.button("Back to export").clicked())
            }).inner
        });
        self.export.section = Some(section);
        let (start, ask, back) = modal.inner;
        if back || modal.should_close() {
            self.export.close_section();
        } else if ask {
            if let Err(problem) = self.ask_section() {
                self.export.problem = Some(problem);
            }
        } else if start && let Err(problem) = self.start_export(ctx) {
            self.export.problem = Some(problem);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_section_stays_inside_the_edit_and_includes_both_marked_frames() {
        for fps in [1.0_f64, 24.0, 29.97, 60.0, 120.0] {
            let duration = 17.61;
            let frames = (duration * fps).round() as u64;
            let start = Section::around(4, 0.0, duration, fps).unwrap();
            assert_eq!(start.first, 0);
            let middle = Section::around(4, 8.0, duration, fps).unwrap();
            let (from, to) = middle.range(4).unwrap();
            assert!(from < 8.0 && to > 8.0);
            assert_eq!(((to - from) * fps).round(), (5.0 * fps).round());
            let mut end = Section::around(4, duration, duration, fps).unwrap();
            assert_eq!(end.last, frames - 1);
            assert!(end.range(4).unwrap().1 <= duration);
            end.first = end.last;
            let (a, b) = end.range(4).unwrap();
            assert_eq!(((b - a) * fps).round(), 1.0);
            assert!(end.range(5).is_err());
        }
    }

    #[test]
    #[ignore = "renders the synthetic sample with ffmpeg and isolated Studio services"]
    fn section_render_uses_the_marked_frames_and_never_completes_the_guide() {
        use veecut_engine::recipes::{self, EditRequest};
        let temp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(temp.path()).unwrap();
        let source = recipes::sample::install(&ws, &mut |_| {}).unwrap();
        let request = EditRequest {
            sources: vec![source],
            render: false,
            ..EditRequest::new(VideoKind::TalkingHeadShort)
        };
        let edit = recipes::edit(&ws, &request, &mut |_| {}, &mut |_| {
            panic!("offline sample")
        })
        .unwrap();
        let path = edit.projects[0].join(PROJECT_FILE);
        let before = std::fs::read(&path).unwrap();
        let mut studio = Studio::new(StudioOptions {
            workspace: ws.root.clone(),
            project: Some(path.clone()),
        })
        .unwrap();
        let ctx = egui::Context::default();
        studio.seek(4.0);
        studio.open_export();
        studio.export.preset = Some([1080, 1080]);
        studio.export.quality = Quality::Draft;
        let full_name = ws.outbox().join("my-full-video.mp4");
        studio.export.set_path(&full_name);
        studio.export.custom_path = true;
        assert!(studio.open_section());
        let section = studio.export.section.as_mut().unwrap();
        section.first = 90;
        section.last = 119;
        studio.start_export(&ctx).unwrap();
        let started = Instant::now();
        while studio.export.outcome().is_none() {
            studio.poll(&ctx);
            assert!(started.elapsed() < Duration::from_secs(30));
            thread::sleep(Duration::from_millis(10));
        }
        let (out, report) = studio.export.outcome().unwrap().unwrap();
        assert!(filename(out).ends_with("-v1-section.mp4"));
        assert_eq!(studio.export.test_range, Some((3.0, 4.0)));
        assert!((report.duration - 1.0).abs() < 0.05);
        let media = media::probe_export(out).unwrap();
        assert_eq!(
            (media.width, media.height, media.has_audio),
            (1080, 1080, true)
        );
        assert_eq!(studio.export.path(), full_name);
        assert!(!full_name.exists());
        assert_eq!(studio.playhead, 4.0);
        assert_eq!(studio.export.at, 4.0);
        assert!(studio.guide.exported.is_none());
        assert!(studio.export.section.is_none());
        let slug = edit.projects[0].file_name().unwrap().to_str().unwrap();
        assert!(filename(&ws.next_draft_path(slug).unwrap()).ends_with("-v2.mp4"));
        let saved = std::fs::read(out).unwrap();
        let first = out.to_owned();

        // A cancelled second test cannot erase the first file or the user's full-video receipt.
        studio.guide.exported = Some(ws.outbox().join("previous-full.mp4"));
        assert!(studio.open_section());
        studio.start_export(&ctx).unwrap();
        studio.export.cancel.store(true, Ordering::Relaxed);
        let started = Instant::now();
        while studio.export.running {
            studio.poll(&ctx);
            assert!(started.elapsed() < Duration::from_secs(30));
            thread::sleep(Duration::from_millis(10));
        }
        assert!(matches!(studio.export.result, Some(Err(_))));
        assert_eq!(
            studio.guide.exported,
            Some(ws.outbox().join("previous-full.mp4"))
        );
        assert_eq!(std::fs::read(first).unwrap(), saved);
        assert!(!full_name.exists());
        assert_eq!(std::fs::read(path).unwrap(), before);
    }

    #[test]
    fn a_short_preview_cannot_become_an_accidental_whole_export() {
        assert!(Section::around(0, 0.0, 0.0, 30.0).is_none());
        assert!(Section::around(0, 0.0, 1.0 / 30.0, 30.0).is_none());
        let mut clip = Section::around(0, 4.0, 4.0, 30.0).unwrap();
        assert_eq!(clip.range(0).unwrap(), (2.0, 4.0));
        clip.first = 0;
        assert!(clip.range(0).is_err());
        clip.first = 90;
        clip.last = 45;
        assert!(clip.range(0).is_err());
        clip.last = 92;
        assert_eq!(clip.range(0).unwrap(), (3.0, 3.1));
    }
}
