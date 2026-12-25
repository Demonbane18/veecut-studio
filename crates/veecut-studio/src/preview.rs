//! The player card: the picture, one row of controls, and room for the prompt box under them.
use super::shortcuts::{Command, keys};
use super::*;
use crate::{
    icons::{self, Icon},
    kit,
    notes::Step,
};
use veecut_engine::actions;

/// The row under the picture.
pub(super) const CONTROLS: f32 = 40.0;

impl Studio {
    pub(super) fn player(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if let Some(at) = crate::inspector::take_play(&ctx) {
            if self.playback.playing {
                self.toggle_play(&ctx);
            }
            self.seek(at);
            self.toggle_play(&ctx);
        }
        if let Some(at) = inspector::take_seek(&ctx) {
            self.seek(at);
        }
        let around = if self.expanded_preview {
            egui::Margin::same(theme::GAP)
        } else {
            egui::Margin {
                bottom: theme::GAP,
                ..egui::Margin::ZERO
            }
        };
        let margin = egui::Margin {
            left: 8,
            right: 8,
            top: 8,
            bottom: if self.expanded_preview { 0 } else { 8 },
        };
        egui::CentralPanel::default()
            .frame(theme::card(margin).outer_margin(around))
            .show(ui, |ui| {
                self.drops.picture = Some(ui.max_rect());
                self.trial_bar(ui);
                let Some(doc) = &self.document else { return };
                let project = doc.preview_project(self.style_trial.as_ref());
                let canvas = &project.canvas;
                let fps = canvas.fps;
                let duration = project.duration();
                ui.spacing_mut().item_spacing.y = 0.0;
                let ask = if self.expanded_preview {
                    0.0
                } else {
                    self.ask_height()
                };
                let available = egui::vec2(
                    ui.available_width(),
                    (ui.available_height() - CONTROLS - ask).max(1.0),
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
                let cropping = self.picture.source.is_some();
                if duration <= 0.0 && self.style_trial.is_none() {
                    self.browse.picture = None;
                    self.empty_stage(ui, rect);
                } else if cropping {
                    let size = egui::vec2(rect.width(), CONTROLS);
                    let row = egui::Rect::from_min_size(rect.left_bottom(), size);
                    self.footage(ui, rect, row);
                } else if let Some(texture) = self
                    .texture
                    .as_ref()
                    .filter(|texture| playback::matches_canvas(canvas, texture.size()))
                {
                    let picture = paint_texture(ui, rect, texture);
                    self.browse.picture = Some(picture);
                    // The outline marks the edges of the exported picture against the dark
                    // space around it.
                    ui.painter().rect_stroke(
                        picture,
                        0.0,
                        egui::Stroke::new(1.0, theme::LINE),
                        egui::StrokeKind::Outside,
                    );
                    if self.safe_guide {
                        draw_safe_area(ui, picture, canvas);
                    }
                    // Clicks and drags without a tab stop: the timeline does the same by keyboard.
                    let pointing = self.picture.point && !self.playback.playing;
                    let response = ui.interact(
                        // The handles of something large lie beside the picture.
                        if pointing { picture } else { rect },
                        ui.scope_id().with("picture"),
                        egui::Sense::CLICK | egui::Sense::DRAG,
                    );
                    if pointing {
                        self.circle(ui, &response, picture);
                    } else {
                        let mut bar = rect.translate(egui::vec2(0.0, rect.height()));
                        bar.set_height(CONTROLS + ask);
                        self.pick(ui, &response, picture, bar);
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
                    let missing = self.missing.as_ref().is_some_and(|(_, n)| !n.is_empty());
                    let place =
                        egui::Rect::from_center_size(rect.center(), egui::vec2(rect.width(), 60.0));
                    ui.place(place, |ui: &mut egui::Ui| {
                        ui.vertical_centered(|ui| {
                            if missing {
                                ui.weak("Some files are missing, so there is no picture.");
                            } else {
                                theme::busy(ui);
                                ui.weak("Preparing the picture");
                            }
                        })
                        .response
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
                        self.finish_typing();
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
                let size = egui::vec2(ui.available_width(), CONTROLS);
                let (row, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                // The open prompt box lies over them, and the words of a title stand there while
                // they are typed.
                let typing = self.picture.typed_in();
                if !cropping && typing.is_none() && (self.expanded_preview || !self.ask.is_open()) {
                    self.controls(ui, row, duration, fps);
                }
                if !self.expanded_preview {
                    let size = egui::vec2(ui.available_width(), ask);
                    let (slot, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                    // Several lines need its place too.
                    if typing.is_none_or(|field| field.bottom() <= slot.top()) {
                        self.ask_box(ui, slot);
                    }
                }
            });
    }

    /// A style on trial: what it is called, and to keep it or not.
    fn trial_bar(&mut self, ui: &mut egui::Ui) {
        let Some(trial) = &self.style_trial else {
            return;
        };
        let title = trial.title.clone();
        let (mut apply, mut cancel) = (false, false);
        let size = egui::vec2(ui.available_width(), 32.0);
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(size, layout, |ui| {
            apply = ui.add(kit::filled("Apply")).clicked();
            cancel = ui.add(kit::quiet("Cancel")).clicked();
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let words = egui::RichText::new(format!("Trying {title}")).color(theme::ACCENT);
                ui.add(egui::Label::new(words).truncate());
            });
        });
        ui.add_space(6.0);
        if apply {
            self.finish_typing();
        }
        if apply || cancel {
            self.finish_style_trial(apply);
        }
    }

    /// Where it is and how long at the left; previous cut, play and next cut in the middle;
    /// pointing, the ratio and the full screen at the right.
    fn controls(&mut self, ui: &mut egui::Ui, row: egui::Rect, duration: f64, fps: f64) {
        let narrow = row.width() < 380.0;
        let part = |ui: &mut egui::Ui, layout| {
            ui.new_child(egui::UiBuilder::new().max_rect(row).layout(layout))
        };
        let mut left = part(ui, egui::Layout::left_to_right(egui::Align::Center));
        left.spacing_mut().item_spacing.x = 4.0;
        self.preview_clock(&mut left, (!narrow).then_some(duration), fps);

        let mut right = part(ui, egui::Layout::right_to_left(egui::Align::Center));
        right.spacing_mut().item_spacing.x = 2.0;
        let (icon, name) = if self.expanded_preview {
            (Icon::CORNERS_IN, "Back to edit")
        } else {
            (Icon::CORNERS_OUT, "Full screen")
        };
        let full = kit::tool(icon, name).keys(keys(ui.ctx(), Command::ExpandPreview));
        if right.add(full).clicked() {
            self.expanded_preview = !self.expanded_preview;
        }
        if narrow {
            right.spacing_mut().button_padding.x = 6.0;
        }
        self.shape_menu(&mut right, row.width() >= 560.0);
        // In a narrow player the prompt box still has the pointing.
        if !narrow {
            self.point_tool(&mut right);
        }

        // In the middle of the picture, or of what the sides leave.
        let size = egui::vec2(100.0, 32.0);
        let half = size.x / 2.0 + 2.0;
        let from = left.min_rect().right() + half;
        let to = (right.min_rect().left() - half).max(from);
        let center = egui::pos2(row.center().x.clamp(from, to), row.center().y);
        let middle = egui::Rect::from_center_size(center, size);
        let layout = egui::Layout::left_to_right(egui::Align::Center);
        let place = egui::UiBuilder::new().max_rect(middle).layout(layout);
        let mut middle = ui.new_child(place);
        middle.spacing_mut().item_spacing.x = 4.0;
        for (icon, name, command) in [
            (Icon::SKIP_BACK, "Previous cut", Command::PreviousCut),
            (Icon::PLAY, "Play", Command::Play),
            (Icon::SKIP_FORWARD, "Next cut", Command::NextCut),
        ] {
            let keys = keys(ui.ctx(), command);
            let pressed = if command == Command::Play {
                play_button(&mut middle, self.playback.playing, &keys)
            } else {
                let cut = kit::tool(icon.filled(true), name).keys(keys);
                middle.add(cut).clicked()
            };
            if pressed {
                self.run_command(command, ui.ctx());
            }
        }
    }

    /// The ratio of the video, and the edges that phone apps cover.
    fn shape_menu(&mut self, ui: &mut egui::Ui, wide: bool) {
        let Some(doc) = &self.document else { return };
        let shape = doc.project.canvas.aspect_name();
        let caret = Icon::CARET_DOWN.size(12.0);
        let words = if wide {
            crate::shapes::name(&shape)
        } else {
            &shape
        };
        let button = ui.add(egui::Button::new((words, caret)));
        button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Ratio"));
        let mut chosen = None;
        kit::menu(&button, |ui| {
            chosen = crate::shapes::rows(ui, &shape);
            ui.separator();
            let on = self.safe_guide;
            let icon = if on {
                Icon::FRAME_CORNERS.tint(theme::ACCENT)
            } else {
                Icon::FRAME_CORNERS
            };
            let keys = keys(ui.ctx(), Command::SafeArea);
            if kit::menu_row(ui, icon, "Safe area", &keys).clicked() {
                self.safe_guide = !on;
            }
        });
        if let Some(shape) = chosen {
            self.change_shape(shape);
        }
    }

    /// Like asking for it: a screen stays whole, faces and captions keep their place.
    fn change_shape(&mut self, shape: &str) {
        let Some(doc) = &self.document else { return };
        if doc.project.duration() > 0.0 {
            self.finish_typing();
            self.run_step(Step {
                action: "change_shape".into(),
                inputs: actions::Inputs::from([("shape".into(), shape.into())]),
                text: crate::shapes::request(shape),
            });
            return;
        }
        // There is nothing to fit in yet.
        let shape = Canvas::from_aspect(shape).expect("listed aspect");
        let canvas = Canvas {
            width: shape.width,
            height: shape.height,
            ..doc.project.canvas.clone()
        };
        self.apply(vec![Op::Set {
            path: "/canvas".into(),
            value: json!(canvas),
        }]);
    }

    /// Turns circling a spot to ask about on and off. It goes off by itself after one circle.
    pub(super) fn point_tool(&mut self, ui: &mut egui::Ui) {
        let free = self.style_trial.is_none() && self.note_draft.section.is_none();
        self.picture.point &= free;
        let point = kit::tool(Icon::HAND_POINTING, "Point at a spot")
            .keys(keys(ui.ctx(), Command::Point))
            .on(self.picture.point);
        if ui.add_enabled(free, point).clicked() {
            self.run_command(Command::Point, ui.ctx());
        }
    }

    /// The time, to type another one over, and the length after it when there is room.
    fn preview_clock(&mut self, ui: &mut egui::Ui, end: Option<f64>, fps: f64) {
        let id = egui::Id::unique("preview_timecode");
        let typing = ui.memory(|memory| memory.has_focus(id));
        if !typing {
            self.timecode = crate::timeline::fine_clock(self.playhead);
        }
        let mut write = |ui: &egui::Ui, words: &dyn egui::TextBuffer, _: f32| {
            let font = egui::TextStyle::Body.resolve(ui.style());
            let job = kit::digits(ui.ctx(), words.as_str(), font, theme::TEXT);
            ui.fonts_mut(|fonts| fonts.layout_job(job))
        };
        let words = write(ui, &self.timecode, 0.0).size().x;
        let mut field = egui::TextEdit::singleline(&mut self.timecode)
            .id(id)
            .layouter(&mut write)
            .margin(egui::Margin::symmetric(6, 4))
            .align(egui::Align2::LEFT_CENTER)
            // Its margins count, and the cursor stands behind the last digit.
            .desired_width(words.max(48.0) + 14.0);
        if !typing {
            // At rest it reads as words, not as a field.
            field = field.frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(6, 4)));
        }
        let response = ui.add(field).accessible_name("Time").on_hover_ui(|ui| {
            ui.label("Go to a time");
            ui.weak(format_timecode(self.playhead, fps));
        });
        if response.lost_focus() {
            match edited_time(&self.timecode, self.playhead, fps) {
                None => {}
                Some(Some(at)) => self.seek(at),
                Some(None) => self.post_status(StatusKind::Warning, "Enter a time like 0:04.25."),
            }
        }
        if let Some(end) = end {
            let end = format!("/ {}", crate::timeline::fine_clock(end));
            kit::clock(ui, &end, theme::TEXT_MUTED);
        }
    }
}

/// The one round button, for what a person presses most.
fn play_button(ui: &mut egui::Ui, playing: bool, keys: &str) -> bool {
    let name = if playing { "Pause" } else { "Play" };
    let (rect, button) = ui.allocate_exact_size(egui::Vec2::splat(32.0), egui::Sense::click());
    button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    let fill = if button.is_pointer_button_down_on() {
        theme::TEXT_MUTED
    } else if button.hovered() {
        egui::Color32::WHITE
    } else {
        theme::TEXT
    };
    ui.painter().circle_filled(rect.center(), 16.0, fill);
    let icon = if playing { Icon::PAUSE } else { Icon::PLAY };
    icon.filled(true)
        .size(icons::ROW)
        .paint(ui.painter(), rect.center(), theme::BG_APP);
    kit::ring(ui, &button, rect.expand(3.0), 19);
    kit::tip(button, name, keys).clicked()
}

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
        studio.browse.tab = Tab::Looks;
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
                    s.browser(ui, side_panel::columns(1440.0).0);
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
        studio.browse.looks.part = looks::Part::Styles;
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
        // What a card can do besides trying it is in its menu, also on a right-click.
        let menu = |s: &mut Studio, card: &str| {
            let pos = frame(s, vec![])
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(t) if t.galley.text() == card => {
                        Some(egui::Rect::from_min_size(t.pos, t.galley.size()).center())
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {card}"));
            let press = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            frame(s, vec![Event::PointerMoved(pos), press(true)]);
            frame(s, vec![press(false)]);
            frame(s, vec![]);
        };
        menu(&mut studio, "Autumn");
        click(&mut studio, "Info");
        frame(&mut studio, vec![]);
        let info = frame(&mut studio, vec![]);
        assert!(info.iter().any(
            |shape| matches!(&shape.shape, egui::Shape::Text(t) if t.galley.text() == "Copy name")
        ));
        assert!(studio.style_trial.is_none());
        key(&mut studio, Key::Escape, Modifiers::NONE);
        key(&mut studio, Key::Escape, Modifiers::NONE);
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
        assert!(studio.browse.tab == Tab::Looks);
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

        // Entering a part leaves the styles without carrying a prior trial or its search.
        click(&mut studio, "What it changes");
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
        menu(&mut studio, "Daylight");
        click(&mut studio, "Apply");
        let doc = studio.document.as_ref().unwrap();
        assert_eq!(doc.project.canvas.aspect_name(), "1:1");
        assert_eq!(doc.project.style_parts["canvas"].name(), "daylight");
        assert_eq!(doc.project.style_parts.len(), 1);
        assert_eq!(doc.project.captions, original.captions);
        assert_eq!(doc.undo.len(), 1);
        studio.undo(false);
        assert_eq!(studio.document.as_ref().unwrap().project, original);
        frame(&mut studio, vec![]);
        click(&mut studio, "Daylight");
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
        assert!(out.iter().any(
            |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "For this video")
        ));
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
        studio.browse.tab = Tab::Looks;
        studio.browse.looks.part = looks::Part::Styles;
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
                    studio.browser(ui, side_panel::columns(1440.0).0);
                    studio.player(ui);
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
            frame(&mut studio, vec![]);
            let part = if browser {
                // Comparing one part, the card itself is what is dragged.
                find(&mut studio, "Arcade", 40.0)
            } else {
                let card = find(&mut studio, "Arcade", 40.0);
                let right = |pressed| Event::PointerButton {
                    pos: card,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                frame(&mut studio, vec![Event::PointerMoved(card), right(true)]);
                frame(&mut studio, vec![right(false)]);
                frame(&mut studio, vec![]);
                let menu = find(&mut studio, "Use only…", 0.0);
                frame(
                    &mut studio,
                    vec![Event::PointerMoved(menu), button(menu, true)],
                );
                frame(&mut studio, vec![button(menu, false)]);
                frame(&mut studio, vec![]);
                find(&mut studio, "Captions", 60.0)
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
