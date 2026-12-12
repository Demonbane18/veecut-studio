//! Local, read-only comparison of the two edits saved with an agent note.
use super::*;
use crate::timeline::fine_clock;

struct Frame {
    duration: f64,
    at: f64,
    picture: Option<egui::TextureHandle>,
}

impl Frame {
    fn render(project: &Project, dir: &Path, at: f64, ctx: &egui::Context) -> Result<Self> {
        let duration = project.duration();
        // Never hold the last frame of a shortened edit next to a later frame of the original.
        if at >= duration {
            return Ok(Self {
                duration,
                at,
                picture: None,
            });
        }
        let at = playback::paused_frame_time(project, at);
        let [width, height] = playback::preview_size(&project.canvas, 640);
        let frame = render::render_frame(project, dir, at, width, height)?;
        Ok(Self {
            duration,
            at,
            picture: Some(ctx.load_texture(
                "note comparison",
                pixmap_image(&frame),
                egui::TextureOptions::LINEAR,
            )),
        })
    }

    fn show(&self, ui: &mut egui::Ui, label: &str, height: f32) {
        ui.horizontal(|ui| {
            ui.strong(label);
            ui.weak(format!(
                "{} / {}",
                fine_clock(self.at.min(self.duration)),
                fine_clock(self.duration)
            ));
        });
        let (area, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), height),
            egui::Sense::hover(),
        );
        ui.painter().rect_filled(area, 4.0, theme::BG_APP);
        if let Some(picture) = &self.picture {
            paint_texture(ui, area, picture);
        } else {
            ui.painter().text(
                area.center(),
                egui::Align2::CENTER_CENTER,
                "End of edit",
                egui::FontId::proportional(14.0),
                theme::TEXT_MUTED,
            );
        }
    }
}

pub(super) struct Comparison {
    note: String,
    pinned: f64,
    at: f64,
    requested: Option<f64>,
    request: mpsc::Sender<(f64, egui::Context)>,
    replies: mpsc::Receiver<Result<[Frame; 2]>>,
    frames: Option<Result<[Frame; 2]>>,
    loading: bool,
}

impl Comparison {
    pub(super) fn new(note: &notes::Note, dir: &Path) -> Self {
        let (before, after) = (note.before(dir), note.after(dir));
        let dir = dir.to_owned();
        let (request, requests) = mpsc::channel::<(f64, egui::Context)>();
        let (send, replies) = mpsc::channel();
        thread::spawn(move || {
            // The edits are immutable for the lifetime of this dialog. Their relative media
            // paths start in the project folder, not the hidden folder containing the JSON.
            let load = || -> Result<_> {
                Ok((
                    Project::load(&before)
                        .context("Could not open the saved edit before this note")?,
                    Project::load(&after)
                        .context("Could not open the saved edit after this note")?,
                ))
            };
            let (before, after) = match load() {
                Ok(edits) => edits,
                Err(error) => {
                    let _ = send.send(Err(error));
                    return;
                }
            };
            while let Ok((at, ctx)) = requests.recv() {
                let pair = || -> Result<_> {
                    Ok([
                        Frame::render(&before, &dir, at, &ctx)
                            .context("Could not draw the Before frame")?,
                        Frame::render(&after, &dir, at, &ctx)
                            .context("Could not draw the After frame")?,
                    ])
                };
                if send.send(pair()).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        let pinned = note.marker.at.max(0.0);
        Self {
            note: note.marker.note.clone(),
            pinned,
            at: pinned,
            requested: None,
            request,
            replies,
            frames: None,
            loading: false,
        }
    }

    pub(super) fn ready(&self) -> bool {
        self.frames.is_some() && !self.loading
    }

    /// At most one pair in flight. Scrubbing replaces the next requested time, never a queue.
    fn poll(&mut self, ctx: &egui::Context) {
        if self.loading || self.frames.is_none() {
            match self.replies.try_recv() {
                Ok(pair) => {
                    self.loading = false;
                    self.frames = Some(pair);
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.loading = false;
                    self.frames = Some(Err(anyhow::anyhow!("Comparison worker stopped.")));
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if !self.loading && self.requested != Some(self.at) && !matches!(self.frames, Some(Err(_)))
        {
            self.requested = Some(self.at);
            let _ = self.request.send((self.at, ctx.clone()));
            self.loading = true;
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> bool {
        self.poll(ctx);
        let window = ctx.content_rect();
        let modal = egui::Modal::new(egui::Id::unique("note_comparison")).show(ctx, |ui| {
            ui.set_width((window.width() - 72.0).clamp(240.0, 920.0));
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Compare saved edits").text_style(theme::title()));
                if self.loading {
                    ui.spinner();
                }
            });
            ui.add(egui::Label::new(&self.note).truncate())
                .on_hover_text(&self.note);
            ui.separator();
            match &self.frames {
                None => {
                    ui.weak("Preparing both frames…");
                }
                Some(Err(error)) => {
                    ui.colored_label(theme::BAD, format!("{error}."));
                    ui.collapsing("Details", |ui| {
                        ui.label(format!("{error:#}"));
                    });
                }
                Some(Ok([before, after])) => {
                    let height = (window.height() - 235.0).clamp(80.0, 540.0);
                    ui.columns(2, |sides| {
                        before.show(&mut sides[0], "Before", height);
                        after.show(&mut sides[1], "After", height);
                    });
                    let end = before.duration.max(after.duration);
                    ui.horizontal(|ui| {
                        if ui.button("Note time").clicked() {
                            self.at = self.pinned.min(end);
                        }
                        ui.spacing_mut().slider_width = (ui.available_width() - 108.0).max(60.0);
                        ui.add(
                            egui::Slider::new(&mut self.at, 0.0..=end)
                                .show_value(false)
                                .smart_aim(false),
                        )
                        .on_hover_text("Scrub both saved edits at the same time");
                        ui.monospace(fine_clock(self.at));
                    });
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.weak("Preview only. Your timeline stays as it is.");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add(theme::primary("Done")).clicked()
                })
                .inner
            })
            .inner
        });
        modal.inner || modal.should_close()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrubbing_compares_saved_edits_even_when_the_current_edit_is_different() {
        use veecut_engine::agent::{AgentKind, Selection};
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let mut project = Project::new("Note", VideoKind::default(), Canvas::square());
        ops::apply(
            &mut project,
            &crate::timeline::preset_text(TextPreset::Hook, 0.0),
        )
        .unwrap();
        let mut notes = Notes::default();
        let id = notes
            .enqueue(
                dir,
                &project,
                Marker {
                    at: 1.0,
                    note: "Cut the title".into(),
                    done: false,
                    region: None,
                    items: vec![],
                },
                None,
                true,
                AgentKind::Codex,
                Selection::default(),
                None,
                false,
            )
            .unwrap();
        let note = notes.get(id).unwrap();
        project.save(&note.before(dir)).unwrap();
        ops::apply(
            &mut project,
            &Op::Set {
                path: "/tracks/2/items/0/duration".into(),
                value: json!(1.5),
            },
        )
        .unwrap();
        project.save(&note.after(dir)).unwrap();
        Project::new("Other edit", VideoKind::default(), Canvas::vertical())
            .save(&dir.join(PROJECT_FILE))
            .unwrap();

        let mut view = Comparison::new(note, dir);
        let ctx = egui::Context::default();
        view.poll(&ctx);
        let pair = view
            .replies
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert!(
            pair.iter()
                .all(|frame| frame.at == 1.0 && frame.picture.is_some())
        );
        view.request.send((2.0, ctx)).unwrap();
        let [before, after] = view
            .replies
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap();
        assert_eq!((before.duration, after.duration), (3.0, 1.5));
        assert!(before.picture.is_some() && after.picture.is_none());
    }

    #[test]
    fn comparison_uses_each_cuts_own_last_frame_and_duration() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = Project::new("Cut", VideoKind::default(), Canvas::landscape());
        ops::apply(
            &mut project,
            &crate::timeline::preset_text(TextPreset::Hook, 0.0),
        )
        .unwrap();
        let ctx = egui::Context::default();
        let frame = Frame::render(&project, dir.path(), 2.999, &ctx).unwrap();
        assert!(frame.at < 3.0 && frame.picture.is_some());
        let end = Frame::render(&project, dir.path(), 3.0, &ctx).unwrap();
        assert!(end.picture.is_none());
    }
}
