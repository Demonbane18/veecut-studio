//! A part of the video, to look at before exporting all of it, or to ask about. It leaves the export
//! form as it is. Its two marks are frames that are both in it.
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
            return Err("The edit changed. Go back and choose the part again.");
        }
        if self.first == 0 && self.last + 1 == self.frames {
            return Err("This is the whole video. Drag an end to make it shorter.");
        }
        Ok((
            self.first as f64 / self.fps,
            ((self.last + 1) as f64 / self.fps).min(self.duration),
        ))
    }

    /// Puts the mark `last` or the first one on the frame at `at`, and the other one along when it
    /// would be on the wrong side.
    fn mark(&mut self, last: bool, at: f64) {
        let frame = ((at * self.fps).round().max(0.0) as u64).min(self.frames - 1);
        if last {
            self.last = frame;
            self.first = self.first.min(frame);
        } else {
            self.first = frame;
            self.last = self.last.max(frame);
        }
    }

    /// Where it starts and ends, to type or drag. I and O mark the frame in the picture.
    fn marks(&mut self, ui: &mut egui::Ui, at: &mut f64) {
        let fps = self.fps;
        let typing = ui
            .memory(|m| m.focused())
            .is_some_and(|id| egui::text_edit::TextEditState::load(ui.ctx(), id).is_some());
        ui.horizontal(|ui| {
            for (name, key, last) in [("From", egui::Key::I, false), ("To", egui::Key::O, true)] {
                let words = ui.weak(name);
                let mut frame = if last { self.last } else { self.first };
                let clock = egui::DragValue::new(&mut frame)
                    .range(0..=self.frames - 1)
                    .speed(0.25)
                    .custom_formatter(move |frame, _| fine_clock(frame / fps))
                    .custom_parser(move |s| {
                        preview::parse_timecode(s, fps).map(|t| (t * fps).round())
                    });
                let clock = ui.add(clock).labelled_by(words.id);
                if kit::tip(clock, "Mark this frame", key.name()).changed() {
                    *at = frame as f64 / fps;
                    self.mark(last, *at);
                }
                if !typing && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key)) {
                    self.mark(last, *at);
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let long = (self.last + 1 - self.first) as f64 / fps;
                ui.label(format!("{long:.1} s"));
            });
        });
    }

    /// The whole video as a bar with the part on it. Drag either end; elsewhere it looks at a moment.
    fn strip(&mut self, ui: &mut egui::Ui, at: &mut f64) {
        #[derive(Clone, Copy, PartialEq)]
        enum Held {
            First,
            Last,
            Moment,
        }
        let size = egui::vec2(ui.available_width(), 34.0);
        let (rect, bar) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
        bar.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Slider, true, "Part"));
        let track = rect.shrink2(egui::vec2(8.0, 4.0));
        let duration = self.duration;
        let x = |t: f64| egui::lerp(track.x_range(), (t / duration).clamp(0.0, 1.0) as f32);
        let ends = |part: &Self| {
            let last = (part.last + 1) as f64 / part.fps;
            [part.first as f64 / part.fps, last]
        };
        let [left, right] = ends(self).map(x);
        let held = bar.id.with("held");
        if let Some(pointer) = bar.interact_pointer_pos() {
            let near = |edge: f32| (pointer.x - edge).abs();
            let grabbed = || match (near(left), near(right)) {
                (a, b) if a.min(b) > 12.0 => Held::Moment,
                (a, b) if a <= b => Held::First,
                _ => Held::Last,
            };
            let now = if bar.drag_started() || bar.clicked() {
                grabbed()
            } else {
                ui.data(|data| data.get_temp(held)).unwrap_or_else(grabbed)
            };
            ui.data_mut(|data| data.insert_temp(held, now));
            let along = ((pointer.x - track.left()) / track.width()).clamp(0.0, 1.0);
            let time = f64::from(along) * self.duration;
            match now {
                Held::Moment => *at = time,
                // The last mark is the last frame that is in, one before the edge that is dragged.
                Held::First => self.mark(false, time),
                Held::Last => self.mark(true, (time - 1.0 / self.fps).max(0.0)),
            }
            if now != Held::Moment && !bar.clicked() {
                let edge = if now == Held::First {
                    self.first
                } else {
                    self.last
                };
                *at = edge as f64 / self.fps;
            }
        }
        if bar.hovered()
            && let Some(pointer) = ui.input(|input| input.pointer.hover_pos())
            && [left, right]
                .iter()
                .any(|edge| (pointer.x - edge).abs() <= 12.0)
        {
            ui.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        let [left, right] = ends(self).map(x);
        let painter = ui.painter();
        painter.rect_filled(track, theme::RADIUS, theme::BG_APP);
        let part = egui::Rect::from_x_y_ranges(left..=right.max(left + 2.0), track.y_range());
        painter.rect_filled(part, 3, theme::FILL.gamma_multiply(0.55));
        for edge in [left, right] {
            let handle = egui::Rect::from_center_size(
                egui::pos2(edge, track.center().y),
                egui::vec2(6.0, rect.height()),
            );
            painter.rect_filled(handle, 3, theme::ACCENT);
        }
        let line = egui::Stroke::new(2.0, theme::PLAYHEAD);
        painter.vline(x(*at), rect.y_range(), line);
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
            return Err("Send or clear what is in the prompt box first.".into());
        }
        self.reload_external(false)
            .map_err(|e| format!("Could not check the edit: {e:#}"))?;
        let doc = self.document.as_ref().ok_or("Open an edit first.")?;
        let (from, until) = self
            .export
            .section
            .ok_or("Mark a part first.")?
            .range(doc.revision)?;
        let canvas = self.export.output_canvas(&doc.project.canvas);
        self.note_draft =
            Draft::pin_section(&doc.project, from, until, [canvas.width, canvas.height]);
        self.export.resume = true;
        self.export.close_section();
        self.export.open = false;
        self.expanded_preview = false;
        self.ask.shown = None;
        self.seek(from);
        self.ask.edit();
        Ok(())
    }

    pub(super) fn section_dialog(&mut self, ctx: &egui::Context, mut section: Section) {
        let Some(doc) = &self.document else { return };
        let revision = doc.revision;
        let canvas = self.export.output_canvas(&doc.project.canvas);
        let height = (ctx.content_rect().height() - 250.0).clamp(130.0, 380.0);
        let (mut start, mut ask, mut back) = (false, false, false);
        let dialog = kit::dialog(ctx, "Only a part", 560.0, |ui| {
            self.shot_ui(ui, &canvas, height);
            section.strip(ui, &mut self.export.at);
            section.marks(ui, &mut self.export.at);
            let range = section.range(revision);
            if let Err(message) = range {
                kit::finding(ui, Tone::Warn, message, |_| {});
            }
            if let Some(problem) = &self.export.problem {
                error_ui(ui, problem);
            }
            kit::buttons(ui, |ui| {
                let export = kit::filled((Icon::EXPORT, "Export part"));
                start = ui.add_enabled(range.is_ok(), export).clicked();
                let change = egui::Button::new((Icon::CHAT_CIRCLE_DOTS, "Ask"));
                let change = ui.add_enabled(range.is_ok(), change);
                ask = change.on_hover_text("Ask for a change here").clicked();
                back = ui.add(kit::quiet("Back")).clicked();
            });
        });
        self.export.at = doc_time(&self.document, self.export.at);
        self.export.section = Some(section);
        if back || dialog.close {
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

fn doc_time(document: &Option<Document>, at: f64) -> f64 {
    document
        .as_ref()
        .map_or(at, |doc| playback::paused_frame_time(&doc.project, at))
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
        studio.export.level = Level::Draft;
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
        let media = veecut_engine::media::probe_export(out).unwrap();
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
        clip.last = 92;
        assert_eq!(clip.range(0).unwrap(), (3.0, 3.1));
        // An end marked before the start takes the start along, and the other way round.
        clip.mark(true, 1.5);
        assert_eq!((clip.first, clip.last), (45, 45));
        clip.mark(false, 60.0);
        assert_eq!((clip.first, clip.last), (119, 119));
    }
}
