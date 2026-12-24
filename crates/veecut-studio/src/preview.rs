//! The preview picture with its transport buttons and timecode field.
use super::shortcuts::{Command, shortcut_tip};
use super::*;

impl Studio {
    pub(super) fn preview(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if let Some(at) = crate::inspector::take_play(&ctx) {
            if self.playback.playing {
                self.toggle_play(&ctx);
            }
            self.seek(at);
            self.toggle_play(&ctx);
        }
        egui::CentralPanel::default()
            .frame(panel_frame(ui).fill(theme::BG_APP))
            .show(ui, |ui| {
                self.drops.picture = Some(ui.max_rect());
                if let Some(trial) = &self.style_trial {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!("Trying {}", trial.title))
                                .color(theme::ACCENT),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&trial.title);
                    let (apply, cancel) = ui
                        .horizontal(|ui| {
                            let apply = ui.add(crate::kit::filled("Apply")).clicked();
                            (apply, ui.button("Cancel").clicked())
                        })
                        .inner;
                    if apply || cancel {
                        if apply {
                            self.apply(inspector::take_draft(&ctx));
                        }
                        self.finish_style_trial(apply);
                    }
                }
                let Some(doc) = &self.document else { return };
                let project = doc.preview_project(self.style_trial.as_ref());
                let canvas = &project.canvas;
                let fps = canvas.fps;
                let duration = project.duration();
                // Narrow, the clock and Point go under the buttons.
                let compact = ui.available_width() < 380.0;
                let controls = if compact { 66.0 } else { 34.0 };
                let available = egui::vec2(
                    ui.available_width(),
                    (ui.available_height() - controls).max(1.0),
                );
                let ratio = egui::vec2(canvas.width as f32, canvas.height as f32);
                let size = ratio * (available.x / ratio.x).min(available.y / ratio.y);
                if !self.playback.playing {
                    let (playing, paused) =
                        viewer_sizes(canvas, size, ctx.pixels_per_point(), self.expanded_preview);
                    self.preview_size = playing;
                    if self.still_size != paused {
                        self.still_size = paused;
                        self.preview_due = Some(Instant::now() + Duration::from_millis(120));
                    }
                }
                let (rect, _) = ui.allocate_exact_size(available, egui::Sense::hover());
                if let Some(texture) = self
                    .texture
                    .as_ref()
                    .filter(|texture| playback::matches_canvas(canvas, texture.size()))
                {
                    let picture = paint_texture(ui, rect, texture);
                    // The outline marks the edges of the exported picture against the dark
                    // space around it.
                    ui.painter().rect_stroke(
                        picture,
                        0.0,
                        egui::Stroke::new(1.0, theme::LINE_STRONG),
                        egui::StrokeKind::Outside,
                    );
                    if self.safe_guide {
                        draw_safe_area(ui, picture, canvas);
                    }
                    // Clicks and drags without a tab stop: the timeline does the same by keyboard.
                    let response = ui.interact(
                        picture,
                        ui.scope_id().with("picture"),
                        egui::Sense::CLICK | egui::Sense::DRAG,
                    );
                    if self.picture.point && !self.playback.playing {
                        self.circle(ui, &response, picture);
                    } else {
                        self.pick(ui, response, picture);
                    }
                    if !self.playback.playing
                        && self.style_trial.is_none()
                        && self.note_draft.section.is_none()
                    {
                        self.draw_circle(ui, picture);
                    }
                    if self.playback.playing {
                        if self.playback.player.is_none() {
                            message(ui, picture, "Starting playback…");
                        } else if self.playback.preparing_audio() {
                            message(ui, picture, "Preparing sound…");
                        }
                    }
                } else {
                    let mut placeholder =
                        ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(
                            egui::Layout::centered_and_justified(egui::Direction::TopDown),
                        ));
                    let missing = self.missing.as_ref().is_some_and(|(_, n)| !n.is_empty());
                    placeholder.horizontal(|ui| {
                        if missing {
                            ui.weak("No preview while media is missing.");
                        } else {
                            theme::busy(ui);
                            ui.label("Preparing preview...");
                        }
                    });
                }
                // A section previews in isolation. A full card still opens its inputs or applies.
                if let Some(style) = egui::DragAndDrop::payload::<crate::services::StyleDrop>(&ctx)
                {
                    let over = ui
                        .input(|i| i.pointer.interact_pos())
                        .is_some_and(|pos| rect.contains(pos));
                    let painter = ui.painter();
                    painter.rect_stroke(
                        rect.shrink(2.0),
                        6.0,
                        egui::Stroke::new(if over { 3.0 } else { 1.0 }, theme::ACCENT),
                        egui::StrokeKind::Inside,
                    );
                    painter.text(
                        rect.center_top() + egui::vec2(0.0, 12.0),
                        egui::Align2::CENTER_TOP,
                        style.hint(),
                        egui::FontId::proportional(14.0),
                        theme::ACCENT,
                    );
                    if over && ui.input(|i| i.pointer.any_released()) {
                        egui::DragAndDrop::take_payload::<crate::services::StyleDrop>(&ctx);
                        self.apply(inspector::take_draft(&ctx));
                        if let Err(error) = self.reload_external(false) {
                            self.notice(format!("Could not check the current edit: {error:#}"));
                        } else if !self.services.same_card(&style.dir, &style.pack) {
                            self.services.stale_style();
                        } else if self
                            .document
                            .as_ref()
                            .is_some_and(|doc| style.revision == (self.epoch, doc.revision))
                        {
                            if let Some(part) = style.section {
                                self.try_style(&style.title, &style.dir, Some(part));
                            } else {
                                self.configure_style(style.name.clone(), style.dir.clone());
                            }
                        } else {
                            self.post_status(
                                StatusKind::Warning,
                                "The edit changed. Drag the style again.",
                            );
                        }
                    }
                }
                ui.horizontal(|ui| {
                    let mut spare = ui.available_width() - CONTROLS;
                    if spare < 0.0 {
                        // Four points less at each of the six gaps.
                        ui.spacing_mut().item_spacing.x = 4.0;
                        spare += 24.0;
                    }
                    if !compact {
                        ui.add_space((spare * 0.5).max(0.0));
                    }
                    if transport_button(ui, Transport::Start) {
                        self.seek(0.0);
                    }
                    if transport_button(ui, Transport::Back) {
                        self.seek(self.playhead - 1.0 / fps);
                    }
                    if transport_button(ui, Transport::Play(self.playback.playing)) {
                        self.toggle_play(&ctx);
                    }
                    if transport_button(ui, Transport::Forward) {
                        self.seek(self.playhead + 1.0 / fps);
                    }
                    if !compact {
                        let end = crate::timeline::fine_clock(duration);
                        self.preview_clock(ui, &end, fps);
                        self.point_button(ui);
                    }
                });
                if compact {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let end = crate::timeline::format_clock(duration);
                        self.preview_clock(ui, &end, fps);
                        self.point_button(ui);
                    });
                }
            });
    }

    /// Turns circling a spot for the agent on and off. It goes off by itself after one circle.
    fn point_button(&mut self, ui: &mut egui::Ui) {
        let blocked = if self.style_trial.is_some() {
            Some("Apply or cancel the style first.")
        } else if self.note_draft.section.is_some() {
            Some("Send or clear the marked section first.")
        } else {
            None
        };
        self.picture.point &= blocked.is_none();
        let button = egui::Button::new("Point").selected(self.picture.point);
        if ui
            .add_enabled(blocked.is_none(), button)
            .on_hover_text("Circle part of the picture, then type your note.")
            .on_disabled_hover_text(blocked.unwrap_or_default())
            .clicked()
        {
            self.picture.point = !self.picture.point;
            if self.picture.point && self.playback.playing {
                self.toggle_play(ui.ctx());
            }
        }
    }

    fn preview_clock(&mut self, ui: &mut egui::Ui, end: &str, fps: f64) {
        let id = egui::Id::unique("preview_timecode");
        if !ui.memory(|memory| memory.has_focus(id)) {
            self.timecode = crate::timeline::fine_clock(self.playhead);
        }
        let response = ui
            .add(
                egui::TextEdit::singleline(&mut self.timecode)
                    .id(id)
                    .font(egui::TextStyle::Monospace)
                    .desired_width(76.0),
            )
            .on_hover_ui(|ui| {
                ui.label("Go to time (m:ss.hh or h:mm:ss:frames)");
                ui.monospace(format_timecode(self.playhead, fps));
            });
        if response.lost_focus() {
            match edited_time(&self.timecode, self.playhead, fps) {
                None => {}
                Some(Some(at)) => self.seek(at),
                Some(None) => self.post_status(StatusKind::Warning, "Enter a time like 0:04.25."),
            }
        }
        ui.monospace(format!("/ {end}"));
    }
}

/// The width of the transport buttons, the clock and Point in one row.
const CONTROLS: f32 = 390.0;

/// What playback is waiting for, over the bottom of the picture.
fn message(ui: &mut egui::Ui, picture: egui::Rect, text: &str) {
    let strip = egui::UiBuilder::new()
        .max_rect(picture.shrink(8.0))
        .layout(egui::Layout::bottom_up(egui::Align::Center));
    egui::Frame::NONE
        .fill(theme::IMAGE_BADGE)
        .corner_radius(4)
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(&mut ui.new_child(strip), |ui| {
            ui.add(egui::Label::new(text).selectable(false));
        });
}

/// A still can use the physical screen pixels. Keep the moving picture at the
/// logical size so a Retina screen doesn't multiply the per-frame decode cost.
fn viewer_sizes(
    canvas: &Canvas,
    size: egui::Vec2,
    pixels_per_point: f32,
    expanded: bool,
) -> ([u32; 2], [u32; 2]) {
    let limit = if expanded { 1280.0 } else { 640.0 };
    let edge = size.x.max(size.y);
    let playing = playback::preview_size(canvas, edge.clamp(64.0, limit) as u32);
    let paused = if pixels_per_point > 1.0 && edge < limit {
        playback::preview_size(canvas, (edge * pixels_per_point).clamp(64.0, limit) as u32)
    } else {
        playing
    };
    (playing, paused)
}

pub(super) fn safe_area_toggle(ui: &mut egui::Ui, show: &mut bool) {
    ui.checkbox(show, "Safe area").on_hover_ui(|ui| {
        ui.label(shortcut_tip(ui.ctx(), Command::SafeArea));
        ui.label("Keep important text inside the outline. The guide stays out of the video.");
    });
}

fn safe_rect(picture: egui::Rect, canvas: &Canvas) -> egui::Rect {
    picture::on_screen(picture, veecut_engine::graphics::safe_area(canvas))
}

/// Paint on the fitted picture, never on the rendered pixels or the note hit target.
pub(super) fn draw_safe_area(ui: &egui::Ui, picture: egui::Rect, canvas: &Canvas) {
    let safe = safe_rect(picture, canvas);
    let painter = ui.painter().with_clip_rect(picture);
    for (min, max) in [
        (picture.min, egui::pos2(picture.right(), safe.top())),
        (egui::pos2(picture.left(), safe.bottom()), picture.max),
        (egui::pos2(picture.left(), safe.top()), safe.left_bottom()),
        (safe.right_top(), egui::pos2(picture.right(), safe.bottom())),
    ] {
        painter.rect_filled(
            egui::Rect::from_min_max(min, max),
            0.0,
            egui::Color32::from_black_alpha(92),
        );
    }
    for (width, color) in [(3.0, theme::IMAGE_BADGE), (1.0, theme::ACCENT)] {
        painter.rect_stroke(
            safe,
            0.0,
            egui::Stroke::new(width, color),
            egui::StrokeKind::Middle,
        );
    }
}

enum Transport {
    Start,
    Back,
    Play(bool),
    Forward,
}

/// One transport button. Play is the main action: filled, and named in words beside its icon.
/// The frame steps are a triangle with a bar on the side they step from, so neither looks like
/// Play or Start.
fn transport_button(ui: &mut egui::Ui, kind: Transport) -> bool {
    let (label, command) = match kind {
        Transport::Start => ("Start", Command::Start),
        Transport::Back => ("Back one frame", Command::BackFrame),
        Transport::Play(false) => ("Play", Command::Play),
        Transport::Play(true) => ("Pause", Command::Play),
        Transport::Forward => ("Forward one frame", Command::ForwardFrame),
    };
    let response = match kind {
        Transport::Play(_) => ui.add_sized([64.0, 26.0], crate::kit::filled("")),
        _ => ui.add_sized([28.0, 26.0], egui::Button::new("")),
    }
    .on_hover_ui(|ui| {
        ui.label(shortcut_tip(ui.ctx(), command));
    });
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    let center = response.rect.center();
    let painter = ui.painter();
    let stroke = egui::Stroke::new(1.5, theme::TEXT);
    let line = |a, b| painter.line_segment([center + a, center + b], stroke);
    // A triangle with its base at x = `base` and its tip at x = `tip`, from the centre.
    let triangle = |base: f32, tip: f32| {
        line(egui::vec2(base, -5.0), egui::vec2(tip, 0.0));
        line(egui::vec2(tip, 0.0), egui::vec2(base, 5.0));
        line(egui::vec2(base, 5.0), egui::vec2(base, -5.0));
    };
    let bar = |x: f32| line(egui::vec2(x, -5.0), egui::vec2(x, 5.0));
    match kind {
        Transport::Start => {
            triangle(4.0, -3.5);
            bar(-6.0);
        }
        Transport::Back => {
            triangle(1.5, -6.0);
            bar(5.0);
        }
        Transport::Forward => {
            bar(-5.0);
            triangle(-1.5, 6.0);
        }
        Transport::Play(playing) => {
            let ink = egui::Color32::WHITE;
            let icon = response.rect.left_center() + egui::vec2(15.0, 0.0);
            if playing {
                for x in [-2.5, 2.5] {
                    painter.line_segment(
                        [icon + egui::vec2(x, -5.0), icon + egui::vec2(x, 5.0)],
                        egui::Stroke::new(2.0, ink),
                    );
                }
            } else {
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        icon + egui::vec2(-4.0, -5.5),
                        icon + egui::vec2(5.0, 0.0),
                        icon + egui::vec2(-4.0, 5.5),
                    ],
                    ink,
                    egui::Stroke::NONE,
                ));
            }
            painter.text(
                icon + egui::vec2(11.0, 0.0),
                egui::Align2::LEFT_CENTER,
                label,
                egui::TextStyle::Button.resolve(ui.style()),
                ink,
            );
        }
    }
    response.clicked()
}

pub(super) fn parse_timecode(text: &str, fps: f64) -> Option<f64> {
    let text = text.trim();
    let parts: Vec<&str> = text.split(':').collect();
    let number = |part: &str| {
        part.parse::<f64>()
            .ok()
            .filter(|value| value.is_finite() && *value >= 0.0)
    };
    match parts.as_slice() {
        [minutes, seconds] => {
            let minutes = number(minutes)?;
            let seconds = number(seconds)?;
            (seconds < 60.0).then_some(minutes * 60.0 + seconds)
        }
        [hours, minutes, seconds] => {
            let hours = number(hours)?;
            let minutes = number(minutes)?;
            let seconds = number(seconds)?;
            (minutes < 60.0 && seconds < 60.0).then_some(hours * 3600.0 + minutes * 60.0 + seconds)
        }
        [hours, minutes, seconds, frames] => {
            let hours = hours.parse::<u64>().ok()?;
            let minutes = minutes.parse::<u64>().ok()?;
            let seconds = seconds.parse::<u64>().ok()?;
            let frames = frames.parse::<u64>().ok()?;
            let nominal = fps.round().max(1.0) as u64;
            if minutes >= 60 || seconds >= 60 || frames >= nominal {
                return None;
            }
            let frames = hours
                .checked_mul(3600)?
                .checked_add(minutes * 60)?
                .checked_add(seconds)?
                .checked_mul(nominal)?
                .checked_add(frames)?;
            Some(frames as f64 / fps)
        }
        _ => None,
    }
}

/// The time to seek to when the clock field loses focus: `None` when its text is still the
/// playhead's (leaving the field without typing must not round the playhead to a whole second),
/// `Some(None)` when it cannot be read.
fn edited_time(text: &str, playhead: f64, fps: f64) -> Option<Option<f64>> {
    (text.trim() != crate::timeline::fine_clock(playhead)).then(|| parse_timecode(text, fps))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dense_displays_sharpen_only_the_paused_picture_and_respect_viewer_limits() {
        let vertical = Canvas::vertical();
        let size = egui::vec2(78.0, 139.0);
        let (moving, still) = viewer_sizes(&vertical, size, 2.6, false);
        assert_eq!(moving, [72, 128]);
        assert_eq!(still, [198, 352]);
        assert_eq!(viewer_sizes(&vertical, size, 1.0, false), (moving, moving));
        let wide = Canvas::landscape();
        let large = egui::vec2(800.0, 450.0);
        assert_eq!(
            viewer_sizes(&wide, large, 2.0, false),
            ([640, 360], [640, 360])
        );
        assert_eq!(
            viewer_sizes(&wide, large, 2.0, true),
            ([800, 450], [1280, 720])
        );
    }

    #[test]
    fn safe_area_tracks_the_fitted_picture_including_the_asymmetric_phone_margins() {
        let offset = egui::pos2(227.0, 31.0);
        for scale in [0.125, 0.5, 1.25] {
            for (canvas, insets) in [
                (Canvas::vertical(), [90.0, 200.0, 150.0, 320.0]),
                (Canvas::landscape(), [96.0, 54.0, 96.0, 54.0]),
                (Canvas::square(), [54.0, 54.0, 54.0, 108.0]),
                (Canvas::portrait(), [54.0, 67.5, 54.0, 135.0]),
            ] {
                let picture = egui::Rect::from_min_size(
                    offset,
                    egui::vec2(canvas.width as f32, canvas.height as f32) * scale,
                );
                let guide = safe_rect(picture, &canvas);
                let [left, top, right, bottom] = insets;
                assert!(
                    guide
                        .min
                        .distance(picture.min + egui::vec2(left, top) * scale)
                        < 0.001
                );
                assert!(
                    guide
                        .max
                        .distance(picture.max - egui::vec2(right, bottom) * scale)
                        < 0.001
                );
            }
        }
    }

    #[test]
    #[ignore = "starts Studio services; run with an isolated VEECUT_HOME"]
    fn replaced_style_cannot_commit_a_stale_card_or_audition() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let (dir, mut source) = ws
            .create_project("Trial", VideoKind::Vlog, Canvas::vertical())
            .unwrap();
        let path = dir.join(PROJECT_FILE);
        let before = std::fs::read(&path).unwrap();
        ops::apply(
            &mut source,
            &Op::Set {
                path: "/captions/size".into(),
                value: json!(0.08),
            },
        )
        .unwrap();
        let skill = veecut_engine::skills::new_skill(
            &ws,
            "test-style",
            "Test",
            Some(look::capture(&source)),
        )
        .unwrap();
        let mut studio = Studio::new(StudioOptions {
            workspace: ws.root.clone(),
            project: Some(path.clone()),
        })
        .unwrap();
        let ctx = egui::Context::default();
        let settle = |studio: &mut Studio| {
            let start = Instant::now();
            loop {
                studio.poll(&ctx);
                if studio.services.styles_ready() {
                    break;
                }
                assert!(start.elapsed() < Duration::from_secs(10));
                thread::yield_now();
            }
        };
        settle(&mut studio);
        studio.try_style("Test", &skill, Some("captions"));
        assert_eq!(
            studio.style_trial.as_ref().unwrap().project.captions.size,
            0.08
        );
        std::fs::write(skill.join("SKILL.md"), "The pack was edited").unwrap();
        studio.finish_style_trial(true);
        assert!(studio.style_trial.is_none() && studio.document.as_ref().unwrap().undo.is_empty());
        settle(&mut studio);
        studio.try_style("Test", &skill, None);
        let old = studio.services.checked_style(&skill).unwrap();
        std::fs::write(
            skill.join(look::LOOK_FILE),
            "schema = 2\n[captions]\nsize = 0.12\n",
        )
        .unwrap();
        studio.apply_look("test-style", &skill, &look::ApplyInput::default());
        assert!(studio.document.as_ref().unwrap().undo.is_empty());
        settle(&mut studio);
        assert!(!studio.services.same_card(&skill, &old));
        assert!(studio.style_trial.is_none());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        studio.try_style("Test", &skill, Some("captions"));
        studio
            .services
            .skill_job(&ws, crate::services::SkillJob::Refresh);
        settle(&mut studio);
        studio.finish_style_trial(true);
        let doc = studio.document.as_ref().unwrap();
        assert_eq!(doc.project.captions.size, 0.12);
        assert_eq!(doc.undo.len(), 1);
        studio.undo(false);
        studio.try_style("Test", &skill, Some("captions"));
        let (other, _) = ws
            .create_project("Different", VideoKind::Vlog, Canvas::square())
            .unwrap();
        studio.open_project(other).unwrap();
        assert!(studio.style_trial.is_none());
        studio.finish_style_trial(true);
        assert!(studio.document.as_ref().unwrap().undo.is_empty());
    }

    #[test]
    #[ignore = "starts Studio services; run with an isolated VEECUT_HOME"]
    fn browse_saved_mixes_by_keyboard_and_refresh_without_touching_the_project() {
        use egui::{Event, Key, Modifiers};
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let (dir, mut project) = ws
            .create_project("Demo", VideoKind::Vlog, Canvas::vertical())
            .unwrap();
        let path = dir.join(PROJECT_FILE);
        let before = std::fs::read(&path).unwrap();
        for (name, size) in [("autumn", 0.09), ("spring", 0.13)] {
            ops::apply(
                &mut project,
                &Op::Set {
                    path: "/captions/size".into(),
                    value: json!(size),
                },
            )
            .unwrap();
            let pack = look::MixCapture::new(&ws, &project, &dir)
                .select(&["captions".into()])
                .unwrap();
            veecut_engine::skills::new_skill(&ws, name, "Seasonal", Some(pack)).unwrap();
        }
        let mut full = look::capture(&project);
        full.aspect = Some("1:1".into());
        veecut_engine::skills::new_skill(&ws, "daylight", "Full style", Some(full)).unwrap();
        let mut studio = Studio::new(StudioOptions {
            workspace: ws.root.clone(),
            project: Some(path.clone()),
        })
        .unwrap();
        studio.tab = Tab::Styles;
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let frame = |s: &mut Studio, events| {
            s.services.poll(&ctx, &s.workspace);
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(960.0, 520.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    s.shortcuts(&ctx);
                    s.left_panel(ui);
                },
            );
            output.textures_delta.clear();
            output.shapes
        };
        let wait_ready = |s: &mut Studio| {
            let start = Instant::now();
            while !s.services.styles_ready() {
                assert!(start.elapsed() < Duration::from_secs(15));
                s.services.poll(&ctx, &s.workspace);
                thread::yield_now();
            }
        };
        let key = |s: &mut Studio, key, modifiers| {
            let event = |pressed| Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            };
            frame(s, vec![event(true), event(false)]);
        };
        wait_ready(&mut studio);
        studio.services.set_style_search(String::new(), true);
        frame(&mut studio, vec![]);
        let click = |s: &mut Studio, label: &str| {
            let output = frame(s, vec![]);
            let pos = output
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(t) if t.galley.text() == label => {
                        Some(egui::Rect::from_min_size(t.pos, t.galley.size()).center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {label}"));
            let press = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(s, vec![Event::PointerMoved(pos), press(true)]);
            frame(s, vec![press(false)]);
        };
        click(&mut studio, "Info");
        frame(&mut studio, vec![]);
        let info = frame(&mut studio, vec![]);
        assert!(info.iter().any(
            |shape| matches!(&shape.shape, egui::Shape::Text(t) if t.galley.text() == "Copy name")
        ));
        assert!(studio.style_trial.is_none());
        click(&mut studio, "Info");
        key(&mut studio, Key::F, Modifiers::COMMAND);
        frame(&mut studio, vec![Event::Text("SEASONAL captions".into())]);
        key(&mut studio, Key::Enter, Modifiers::NONE);
        let first = studio.style_trial.as_ref().unwrap().project.captions.size;
        key(&mut studio, Key::ArrowDown, Modifiers::NONE);
        key(&mut studio, Key::Enter, Modifiers::NONE);
        let next = studio.style_trial.as_ref().unwrap().project.captions.size;
        assert_ne!(first, next);
        key(&mut studio, Key::ArrowUp, Modifiers::NONE);
        key(&mut studio, Key::Enter, Modifiers::NONE);
        assert_eq!(
            studio.style_trial.as_ref().unwrap().project.captions.size,
            first
        );
        key(&mut studio, Key::Escape, Modifiers::NONE);
        assert!(studio.tab == Tab::Styles);
        studio.finish_style_trial(false);
        let removed = ws.skill_dirs()[0].join("autumn");
        std::fs::rename(removed, tmp.path().join("set-aside")).unwrap();
        studio
            .services
            .skill_job(&ws, crate::services::SkillJob::Refresh);
        wait_ready(&mut studio);
        key(&mut studio, Key::F, Modifiers::COMMAND);
        frame(&mut studio, vec![Event::Text("autumn".into())]);
        key(&mut studio, Key::Enter, Modifiers::NONE);
        assert!(studio.style_trial.is_none());
        key(&mut studio, Key::Escape, Modifiers::NONE);
        key(&mut studio, Key::F, Modifiers::COMMAND);
        key(&mut studio, Key::Enter, Modifiers::NONE);
        assert_eq!(
            studio.style_trial.as_ref().unwrap().project.captions.size,
            0.13
        );
        assert!(studio.document.as_ref().unwrap().undo.is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), before);

        // Entering a part leaves Saved mixes without carrying a prior trial or its search.
        click(&mut studio, "Parts");
        frame(&mut studio, vec![]);
        click(&mut studio, "Canvas");
        assert!(studio.style_trial.is_none());
        key(&mut studio, Key::F, Modifiers::COMMAND);
        frame(&mut studio, vec![Event::Text("spring".into())]);
        key(&mut studio, Key::Enter, Modifiers::NONE);
        assert!(
            studio.style_trial.is_none(),
            "a captions-only mix has no canvas"
        );
        key(&mut studio, Key::Escape, Modifiers::NONE);
        key(&mut studio, Key::F, Modifiers::COMMAND);
        frame(&mut studio, vec![Event::Text("daylight".into())]);
        key(&mut studio, Key::Enter, Modifiers::NONE);
        let original = studio.document.as_ref().unwrap().project.clone();
        let preview = &studio.style_trial.as_ref().unwrap().project;
        assert_eq!(preview.canvas.aspect_name(), "1:1");
        assert_eq!(preview.style, original.style);
        assert_eq!(preview.captions, original.captions);
        assert_eq!(std::fs::read(&path).unwrap(), before);
        studio.finish_style_trial(false);
        click(&mut studio, "Apply");
        let doc = studio.document.as_ref().unwrap();
        assert_eq!(doc.project.canvas.aspect_name(), "1:1");
        assert_eq!(doc.project.style_parts["canvas"].name(), "daylight");
        assert_eq!(doc.project.style_parts.len(), 1);
        assert_eq!(doc.project.captions, original.captions);
        assert_eq!(doc.undo.len(), 1);
        studio.undo(false);
        assert_eq!(studio.document.as_ref().unwrap().project, original);
        click(&mut studio, "Try");
        assert_eq!(
            studio
                .style_trial
                .as_ref()
                .unwrap()
                .project
                .canvas
                .aspect_name(),
            "1:1"
        );
        click(&mut studio, "Canvas only ×");
        assert!(studio.style_trial.is_none());
        let out = frame(&mut studio, vec![]);
        assert!(
            out.iter().any(
                |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "Saved mixes")
            )
        );
    }

    /// Exercise egui's scoped popup, drag payload and actual picture drop zone together.
    #[test]
    #[ignore = "needs VEECUT_PLAY_PROJECT in a fresh workspace with built-in styles"]
    fn dragging_a_caption_part_previews_without_saving_and_rejects_a_stale_drop() {
        use egui::{Event, Pos2};
        let path = PathBuf::from(std::env::var_os("VEECUT_PLAY_PROJECT").unwrap());
        let original = std::fs::read(&path).unwrap();
        let mut studio = Studio::new(StudioOptions {
            workspace: path.ancestors().nth(3).unwrap().to_owned(),
            project: Some(path.clone()),
        })
        .unwrap();
        studio.tab = Tab::Styles;
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let frame = |studio: &mut Studio, events| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        Pos2::ZERO,
                        egui::vec2(960.0, 520.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    studio.left_panel(ui);
                    studio.preview(ui);
                },
            );
            out.textures_delta.clear();
            out.shapes
        };
        let start = Instant::now();
        while !studio.services.styles_ready() {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "styles not loaded"
            );
            studio.services.poll(&ctx, &studio.workspace);
            thread::yield_now();
        }
        let button = |pos, pressed| Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let target = egui::pos2(580.0, 190.0);
        for (browser, stale) in [(false, false), (true, false), (false, true)] {
            studio
                .services
                .browse_part(browser.then_some("captions"), String::new());
            let find = |studio: &mut Studio, label, below| {
                frame(studio, vec![])
                    .iter()
                    .find_map(|s| match &s.shape {
                        egui::Shape::Text(t) if t.galley.text() == label && t.pos.y > below => {
                            Some(egui::Rect::from_min_size(t.pos, t.galley.size()).center())
                        }
                        _ => None,
                    })
                    .unwrap_or_else(|| panic!("missing {label}"))
            };
            let part = if browser {
                // The thumbnail sits immediately to the left of the Try button.
                find(&mut studio, "Try", 0.0) - egui::vec2(52.0, 0.0)
            } else {
                let menu = find(&mut studio, "Use only…", 0.0);
                frame(
                    &mut studio,
                    vec![Event::PointerMoved(menu), button(menu, true)],
                );
                frame(&mut studio, vec![button(menu, false)]);
                frame(&mut studio, vec![]);
                find(&mut studio, "Captions", 40.0)
            };
            frame(
                &mut studio,
                vec![Event::PointerMoved(part), button(part, true)],
            );
            frame(&mut studio, vec![Event::PointerMoved(target)]);
            assert_eq!(
                egui::DragAndDrop::payload::<crate::services::StyleDrop>(&ctx)
                    .unwrap()
                    .section,
                Some("captions")
            );
            if stale {
                studio.apply(vec![Op::AddMarker {
                    at: 1.0,
                    note: "New edit".into(),
                }]);
            }
            frame(&mut studio, vec![button(target, false)]);
            let doc = studio.document.as_ref().unwrap();
            if stale {
                assert!(studio.style_trial.is_none());
                assert_eq!(doc.undo.len(), 1);
            } else {
                let trial = studio.style_trial.as_ref().expect("preview after drop");
                assert_ne!(trial.project.captions, doc.project.captions);
                assert_eq!(trial.project.tracks, doc.project.tracks);
                assert!(doc.undo.is_empty());
                studio.finish_style_trial(false);
            }
            assert_eq!(std::fs::read(&path).unwrap(), original);
        }
    }

    #[test]
    fn timecode_round_trip_and_invalid_fields() {
        for fps in [24.0, 29.97, 30.0, 60.0] {
            let at = 3_661.0 + 7.0 / fps;
            let roundtrip = parse_timecode(&format_timecode(at, fps), fps).unwrap();
            assert!((roundtrip - at).abs() <= 0.5 / fps + 1e-6);
        }
        assert_eq!(parse_timecode("0:03", 30.0), Some(3.0));
        assert_eq!(parse_timecode("1:02:03", 30.0), Some(3723.0));
        assert_eq!(parse_timecode("90:05", 30.0), Some(5405.0));
        assert_eq!(parse_timecode("00:60:00:00", 30.0), None);
        assert_eq!(parse_timecode("00:00:00:30", 30.0), None);
        assert_eq!(parse_timecode("0:60", 30.0), None);
        assert_eq!(parse_timecode("invalid", 30.0), None);
    }

    #[test]
    fn leaving_the_clock_unchanged_keeps_the_frame() {
        let at = 10.0 / 30.0;
        let shown = crate::timeline::fine_clock(at);
        assert_eq!(shown, "0:00.33");
        assert_eq!(edited_time(&shown, at, 30.0), None);
        assert_eq!(edited_time("0:00.37", at, 30.0), Some(Some(0.37)));
        assert_eq!(edited_time("0:03", at, 30.0), Some(Some(3.0)));
        assert_eq!(edited_time("soon", at, 30.0), Some(None));
    }
}
