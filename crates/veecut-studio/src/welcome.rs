//! The welcome screen, shown when no project is open: project cards, new-edit steps and the inbox.
use veecut_engine::recipes::{self, EditReport, EditRequest};

use super::drops::files_hovering;
use super::*;
use crate::services::style_title;

pub(super) struct ProjectCard {
    pub(super) path: PathBuf,
    name: String,
    kind: Option<VideoKind>,
    duration: f64,
    pub(super) modified: Option<SystemTime>,
    pub(super) thumbnail: Thumbnail,
}

pub(super) enum Thumbnail {
    Pending,
    Loading,
    Ready(egui::TextureHandle),
    Unavailable,
}

/// A recipe running on a worker thread from the welcome screen.
pub(super) struct AutoEdit {
    pub(super) rx: mpsc::Receiver<AutoMessage>,
    pub(super) last: String,
}

pub(super) enum AutoMessage {
    Progress(String),
    Done(Result<EditReport, String>),
}

impl Studio {
    /// A look's first suited kind becomes the default kind of a new edit.
    fn suit_kind(&mut self) {
        let kind = self
            .new_skill
            .as_deref()
            .and_then(|name| self.services.look_skills().find(|skill| skill.name == name))
            .and_then(|skill| look::load(&skill.dir).ok())
            .and_then(|pack| pack.kinds.first().copied());
        if let Some(kind) = kind {
            self.new_kind = kind;
        }
    }

    pub(super) fn welcome(&mut self, ui: &mut egui::Ui) {
        egui::CentralPanel::default()
            .frame(panel_frame(ui))
            .show(ui, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("Your editing workspace")
                                .text_style(theme::title()),
                        );
                        if ui.button("Manage skills").clicked() {
                            self.services.open_manage_skills();
                        }
                    });
                    ui.separator();
                    if self.projects.is_empty() {
                        self.new_edit_ui(ui);
                        // First run has no empty Projects column.
                        self.open_other_project(ui);
                    } else {
                        ui.columns(2, |columns| {
                            self.projects_ui(&mut columns[0]);
                            self.new_edit_ui(&mut columns[1]);
                        });
                    }
                });
            });
    }

    fn open_other_project(&mut self, ui: &mut egui::Ui) {
        if ui.button("Open a project from another folder...").clicked() {
            if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                if let Err(error) = self.open_project(folder) {
                    self.notice(format!("Could not open the project: {error:#}"));
                }
            }
        }
    }

    fn projects_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new("Projects").text_style(theme::title()));
        self.open_other_project(ui);
        let mut open = None;
        let width = ui.available_width().min(340.0);
        let gap = ui.spacing().item_spacing.x;
        let columns = ((ui.available_width() + gap) / (width + gap))
            .floor()
            .max(1.0) as usize;
        let body_width = width - 2.0 * (f32::from(theme::PANEL_MARGIN) + 1.0);
        for row in self.projects.chunks_mut(columns) {
            ui.horizontal_top(|ui| {
                for card in row {
                    let shown = egui::Frame::new()
                        .fill(theme::BG_RAISED)
                        .stroke(egui::Stroke::new(1.0, theme::LINE_STRONG))
                        .corner_radius(theme::CARD_RADIUS)
                        .inner_margin(egui::Margin::same(theme::PANEL_MARGIN))
                        .show(ui, |ui| {
                            ui.set_width(body_width);
                            ui.horizontal(|ui| {
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::vec2(112.0, 72.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter()
                                    .rect_filled(rect, theme::CARD_RADIUS, theme::BG_APP);
                                match &card.thumbnail {
                                    Thumbnail::Ready(texture) => {
                                        paint_texture(ui, rect, texture);
                                    }
                                    state => {
                                        let text = match state {
                                            Thumbnail::Unavailable => "No preview",
                                            _ => "Loading preview...",
                                        };
                                        ui.painter().text(
                                            rect.center(),
                                            egui::Align2::CENTER_CENTER,
                                            text,
                                            egui::TextStyle::Small.resolve(ui.style()),
                                            theme::TEXT_MUTED,
                                        );
                                    }
                                }
                                ui.vertical(|ui| {
                                    if ui
                                        .add(egui::Button::new(&card.name).truncate())
                                        .on_hover_text(&card.name)
                                        .clicked()
                                    {
                                        open = Some(card.path.clone());
                                    }
                                    if let Some(kind) = card.kind {
                                        ui.add(egui::Label::new(kind.label()).truncate())
                                            .on_hover_text(kind.label());
                                        ui.label(short_duration(card.duration));
                                    } else {
                                        ui.colored_label(
                                            theme::WARN,
                                            "Project details unavailable.",
                                        );
                                    }
                                    ui.weak(edited_label(
                                        card.modified.and_then(|time| time.elapsed().ok()),
                                    ));
                                });
                            });
                        });
                    if matches!(card.thumbnail, Thumbnail::Pending)
                        && ui.is_rect_visible(shown.response.rect)
                    {
                        card.thumbnail = if self
                            .card_tx
                            .send((card.path.clone(), card.modified))
                            .is_ok()
                        {
                            Thumbnail::Loading
                        } else {
                            Thumbnail::Unavailable
                        };
                    }
                }
            });
        }
        if let Some(path) = open {
            if let Err(error) = self.open_project(path) {
                self.notice(format!("Could not open the project: {error:#}"));
            }
        }
    }

    fn new_edit_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new("New edit").text_style(theme::title()));
        let narration = self.new_kind == VideoKind::Explainer;
        ui.heading(if narration {
            "1. Choose narration"
        } else {
            "1. Choose a recording"
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(if narration { "Narration" } else { "Recording" });
            if ui
                .button(if narration {
                    "Choose narration..."
                } else {
                    "Choose recording..."
                })
                .clicked()
            {
                let mut dialog = rfd::FileDialog::new().add_filter("Video", &MEDIA_EXTENSIONS[..5]);
                if accepts_recording(self.new_kind, InboxKind::Audio) {
                    dialog = dialog.add_filter("Audio or video", &MEDIA_EXTENSIONS[..12]);
                }
                if let Some(path) = dialog.pick_file() {
                    if inbox_kind(&path).is_some_and(|kind| accepts_recording(self.new_kind, kind))
                    {
                        self.new_source = Some(path);
                    } else {
                        self.notice("This kind of video cannot use that recording.");
                    }
                }
            }
            if let Some(path) = &self.new_source {
                ui.label(filename(path))
                    .on_hover_text(path.display().to_string());
            }
        });
        if self.projects.is_empty() {
            let hovering = files_hovering(ui);
            egui::Frame::new()
                .fill(if hovering {
                    theme::BG_HOVER
                } else {
                    theme::BG_RAISED
                })
                .stroke(egui::Stroke::new(
                    1.0,
                    if hovering {
                        theme::ACCENT
                    } else {
                        theme::LINE_STRONG
                    },
                ))
                .corner_radius(theme::CARD_RADIUS)
                .inner_margin(egui::Margin::same(theme::PANEL_MARGIN))
                .show(ui, |ui| {
                    ui.strong("Drop files here");
                    ui.weak(
                        "VeeCut copies them to your inbox. Your originals stay where they are.",
                    );
                });
        }
        self.inbox_ui(ui);

        ui.heading("2. Choose a kind and style");
        ui.label("Kind of video");
        egui::ComboBox::from_id_salt("new_kind")
            .selected_text(self.new_kind.label())
            .show_ui(ui, |ui| {
                for &kind in VideoKind::ALL.iter() {
                    ui.selectable_value(&mut self.new_kind, kind, kind.label());
                }
            });
        ui.label(recipe_summary(self.new_kind));
        ui.horizontal_wrapped(|ui| {
            ui.label("Shape");
            canvas_combo(ui, "new_canvas", &mut self.new_canvas);
            ui.label("Style");
            let chosen = self.new_skill.clone();
            egui::ComboBox::from_id_salt("new_skill")
                .selected_text(
                    self.new_skill
                        .as_deref()
                        .map_or_else(|| "No style".into(), style_title),
                )
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.new_skill, None, "No style");
                    for skill in self.services.look_skills() {
                        ui.selectable_value(
                            &mut self.new_skill,
                            Some(skill.name.clone()),
                            style_title(&skill.name),
                        );
                    }
                });
            if self.new_skill != chosen {
                self.suit_kind();
            }
        });
        ui.horizontal(|ui| {
            ui.label("Project name");
            ui.text_edit_singleline(&mut self.new_name);
        });
        if self
            .new_source
            .as_deref()
            .and_then(inbox_kind)
            .is_some_and(|kind| !accepts_recording(self.new_kind, kind))
        {
            self.new_source = None;
        }
        if matches!(self.new_kind, VideoKind::Documentary | VideoKind::Explainer) {
            egui::CollapsingHeader::new("More editing options")
                .default_open(!self.new_broll.is_empty())
                .show(ui, |ui| self.recipe_options(ui));
        }

        ui.heading("3. Make the edit");
        let blocked = if self.auto.is_some() {
            Some("Auto-edit is already running.")
        } else if self.inbox_copy.is_some() {
            Some("Wait for the inbox files to finish copying.")
        } else if self.new_source.is_none() {
            Some("Choose a recording first.")
        } else if self.new_name.trim().is_empty() {
            Some("Name your project first.")
        } else {
            None
        };
        ui.horizontal(|ui| {
            if ui
                .add_enabled(blocked.is_none(), theme::primary("Auto-edit"))
                .clicked()
            {
                self.start_auto_edit();
            }
            if ui
                .add_enabled(blocked.is_none(), egui::Button::new("Start empty"))
                .on_hover_text("Open the recording without automatic cuts or captions.")
                .clicked()
            {
                if let Err(error) = self.create_project() {
                    self.notice(format!("Could not start the edit: {error:#}"));
                }
            }
        });
        if let Some(auto) = &self.auto {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("Auto-editing: {}", auto.last));
            });
        } else if let Some(reason) = blocked {
            ui.label(reason);
        } else {
            ui.weak("Auto-edit opens a draft in the editor. Longer recordings take more time.");
        }
    }

    fn inbox_ui(&mut self, ui: &mut egui::Ui) {
        let explainer = self.new_kind == VideoKind::Explainer;
        let pictures = explainer || self.new_kind == VideoKind::Documentary;
        let mut hidden_pictures = 0;
        ui.horizontal(|ui| {
            ui.strong("Inbox");
            if ui.button("Refresh").clicked() {
                self.inbox = inbox_files(&self.workspace);
            }
        });
        if self.inbox.is_empty() {
            ui.weak("No files in your inbox yet.");
            return;
        }
        let mut shown = false;
        egui::ScrollArea::vertical()
            .id_salt("welcome_inbox")
            .max_height(126.0)
            .show(ui, |ui| {
                for (path, kind) in &self.inbox {
                    let kind = *kind;
                    let recording = accepts_recording(self.new_kind, kind);
                    if !recording && !(pictures && kind == InboxKind::Image) {
                        hidden_pictures += usize::from(kind == InboxKind::Image);
                        continue;
                    }
                    shown = true;
                    ui.horizontal_wrapped(|ui| {
                        ui.label(filename(path));
                        if recording {
                            let selected = self.new_source.as_ref() == Some(path);
                            let label = if selected {
                                "Selected"
                            } else if explainer {
                                "Use as narration"
                            } else {
                                "Use as recording"
                            };
                            if ui
                                .add_enabled(!selected, egui::Button::new(label))
                                .on_disabled_hover_text("This is already your recording.")
                                .clicked()
                            {
                                self.new_source = Some(path.clone());
                            }
                        }
                        if pictures && kind != InboxKind::Audio {
                            let already_added = self.new_broll.contains(path);
                            if ui
                                .add_enabled(
                                    !already_added,
                                    egui::Button::new(if kind == InboxKind::Image {
                                        "Add as picture"
                                    } else {
                                        "Add as footage"
                                    }),
                                )
                                .on_disabled_hover_text("Already in the edit's visuals.")
                                .clicked()
                            {
                                self.new_broll.push(path.clone());
                            }
                        }
                        if explainer && kind == InboxKind::Audio {
                            let selected = self.new_music.as_ref() == Some(path);
                            if ui
                                .add_enabled(!selected, egui::Button::new("Use as music"))
                                .on_disabled_hover_text("This is already your music.")
                                .clicked()
                            {
                                self.new_music = Some(path.clone());
                            }
                        }
                    });
                }
            });
        if !shown {
            ui.weak("No recordings in the inbox for this kind of video.");
        }
        if hidden_pictures > 0 {
            let noun = if hidden_pictures == 1 {
                "picture"
            } else {
                "pictures"
            };
            ui.weak(format!("{hidden_pictures} {noun} not used by this kind"));
        }
    }

    fn recipe_options(&mut self, ui: &mut egui::Ui) {
        let ordered = self.new_kind == VideoKind::Explainer;
        if !ordered {
            ui.checkbox(&mut self.new_find, "Find free footage online");
        }
        ui.label(if ordered {
            "Pictures and footage in playback order"
        } else {
            "Extra footage"
        });
        if ui.button("Choose videos or pictures...").clicked() {
            if let Some(paths) = rfd::FileDialog::new()
                .add_filter(
                    "Videos and pictures",
                    &[
                        "mp4", "mov", "mkv", "webm", "m4v", "png", "jpg", "jpeg", "webp",
                    ],
                )
                .pick_files()
            {
                self.new_broll.extend(paths);
            }
        }
        let mut remove = None;
        let mut reorder = None;
        for (index, path) in self.new_broll.iter().enumerate() {
            ui.horizontal_wrapped(|ui| {
                ui.label(if ordered {
                    format!("{}. {}", index + 1, filename(path))
                } else {
                    filename(path)
                });
                if ordered {
                    if ui
                        .add_enabled(index > 0, egui::Button::new("Up").small())
                        .on_disabled_hover_text("Already first.")
                        .clicked()
                    {
                        reorder = Some((index, index - 1));
                    }
                    if ui
                        .add_enabled(
                            index + 1 < self.new_broll.len(),
                            egui::Button::new("Down").small(),
                        )
                        .on_disabled_hover_text("Already last.")
                        .clicked()
                    {
                        reorder = Some((index, index + 1));
                    }
                }
                if ui.small_button("Remove").clicked() {
                    remove = Some(index);
                }
            });
        }
        if let Some(index) = remove {
            self.new_broll.remove(index);
        } else if let Some((from, to)) = reorder {
            self.new_broll.swap(from, to);
        }
        if ordered {
            ui.label("Music (optional)");
            if ui.button("Choose music...").clicked() {
                if let Some(path) = rfd::FileDialog::new()
                    .add_filter("Audio", &MEDIA_EXTENSIONS[5..12])
                    .pick_file()
                {
                    self.new_music = Some(path);
                }
            }
            if let Some(path) = &self.new_music {
                if ui
                    .horizontal_wrapped(|ui| {
                        ui.label(filename(path));
                        ui.small_button("Remove music").clicked()
                    })
                    .inner
                {
                    self.new_music = None;
                }
            }
            ui.label("Picture movement");
            egui::ComboBox::from_id_salt("new_motion")
                .selected_text(self.new_motion.map_or("Automatic", |motion| motion.label()))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.new_motion, None, "Automatic");
                    for motion in ExplainerMotion::ALL {
                        ui.selectable_value(&mut self.new_motion, Some(motion), motion.label());
                    }
                });
        }
    }

    pub(super) fn poll_inbox_copy(&mut self) {
        let Some(rx) = &self.inbox_copy else { return };
        let result = match rx.try_recv() {
            Ok(copies) => Ok(copies),
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("Copying stopped before the files reached the inbox.")
            }
        };
        self.inbox_copy = None;
        self.inbox = inbox_files(&self.workspace);
        match result {
            Ok(copies) => {
                let mut copied = false;
                for copy in copies {
                    match copy {
                        Ok((destination, kind)) => {
                            copied = true;
                            if self.new_source.is_none() && accepts_recording(self.new_kind, kind) {
                                self.new_source = Some(destination);
                            }
                        }
                        Err(error) => self.notice(error),
                    }
                }
                if copied {
                    self.post_status(StatusKind::Success, "Files are in the inbox.");
                }
            }
            Err(message) => self.notice(message),
        }
    }

    fn create_project(&mut self) -> Result<()> {
        let source = self.new_source.as_ref().context("choose a recording")?;
        let (dir, mut project) = self.workspace.create_project(
            self.new_name.trim(),
            self.new_kind,
            self.new_canvas.clone(),
        )?;
        let asset = self
            .workspace
            .add_asset(&mut project, &dir, source, AssetRole::Source)?;
        ops::apply(&mut project, &add_clip(asset, 0.0))?;
        if let Some(name) = &self.new_skill {
            let skill = self
                .services
                .look_skills()
                .find(|skill| &skill.name == name)
                .with_context(|| {
                    format!("the {} style is no longer installed", style_title(name))
                })?;
            look::apply(
                &self.workspace,
                &mut project,
                &dir,
                &skill.dir,
                &look::ApplyInput::default(),
            )?;
        }
        self.workspace.save_project(&dir, &project)?;
        self.open_project(dir)
    }

    /// Runs the recipe for the chosen kind on a worker thread; `poll` opens the result.
    fn start_auto_edit(&mut self) {
        let Some(source) = self.new_source.clone() else {
            return;
        };
        let mut request = EditRequest::new(self.new_kind);
        request.sources = vec![source];
        request.canvas = Some(self.new_canvas.clone());
        request.skill = self.new_skill.clone();
        request.name = Some(self.new_name.trim().to_string());
        if self.new_kind == VideoKind::Documentary {
            request.find = self.new_find;
        }
        if matches!(self.new_kind, VideoKind::Documentary | VideoKind::Explainer) {
            request.broll = self.new_broll.clone();
        }
        if self.new_kind == VideoKind::Explainer {
            request.music = self.new_music.clone();
            request.motion = self.new_motion;
        }
        // The editor previews in place; render from Export when the edit looks right.
        request.render = false;
        let workspace = self.workspace.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let progress_tx = tx.clone();
            let result = recipes::edit(&workspace, &request, &mut |line| {
                let _ = progress_tx.send(AutoMessage::Progress(line.to_string()));
            })
            .map_err(|error| format!("{error:#}"));
            let _ = tx.send(AutoMessage::Done(result));
        });
        self.auto = Some(AutoEdit {
            rx,
            last: "starting".into(),
        });
    }

    /// Collects the running auto-edit's progress and, when it ends, opens its first draft.
    pub(super) fn poll_auto_edit(&mut self, ctx: &egui::Context) {
        let auto = self.auto.as_mut().map(|auto| {
            let mut done = None;
            while let Ok(message) = auto.rx.try_recv() {
                match message {
                    AutoMessage::Progress(line) => auto.last = line,
                    AutoMessage::Done(result) => done = Some(result),
                }
            }
            done
        });
        if let Some(Some(result)) = auto {
            self.auto = None;
            self.refresh_projects();
            match result {
                Ok(report) => {
                    let mut error = None;
                    if let Some(dir) = report.projects.first() {
                        let result = self.open_project(dir.clone()).and_then(|_| {
                            if let Some(doc) = &mut self.document {
                                doc.add_reviews(&report.review)?;
                            }
                            self.save()
                        });
                        if let Err(failure) = result {
                            error = Some(format!(
                                "Could not open the draft or save its review notes: {failure:#}"
                            ));
                        }
                    }
                    if let Some(error) = error {
                        self.notice(error);
                    } else if !report.review.is_empty() {
                        self.post_status(
                            StatusKind::Warning,
                            "Draft ready. Check Needs review in the Inspector.",
                        );
                    } else {
                        self.post_status(StatusKind::Success, "Draft ready.");
                    }
                }
                Err(error) => self.notice(format!("Auto-edit failed: {error}")),
            }
        }
        if self.auto.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }
}

pub(super) fn project_cards(workspace: &Workspace) -> Result<Vec<ProjectCard>> {
    Ok(workspace
        .list_projects()?
        .into_iter()
        .map(|(slug, path)| {
            let file = path.join(PROJECT_FILE);
            let project = Project::load(&file).ok();
            let duration = project.as_ref().map_or(0.0, Project::duration);
            let kind = project.as_ref().map(|project| project.kind);
            ProjectCard {
                path,
                name: project.map_or(slug, |project| project.name),
                kind,
                duration,
                modified: mtime(&file),
                thumbnail: if duration > 0.0 {
                    Thumbnail::Pending
                } else {
                    Thumbnail::Unavailable
                },
            }
        })
        .collect())
}

fn edited_label(elapsed: Option<Duration>) -> String {
    let Some(minutes) = elapsed.map(|elapsed| elapsed.as_secs() / 60) else {
        return "Last edit unknown".into();
    };
    let hours = minutes / 60;
    let days = hours / 24;
    match (minutes, hours, days) {
        (0, _, _) => "Edited just now".into(),
        (_, 0, _) => format!("Edited {minutes} min ago"),
        (_, _, 0) => format!("Edited {hours} h ago"),
        (_, _, 1) => "Edited yesterday".into(),
        (_, _, 2..=13) => format!("Edited {days} days ago"),
        _ => format!("Edited {} weeks ago", days / 7),
    }
}

fn recipe_summary(kind: VideoKind) -> &'static str {
    match kind {
        VideoKind::TalkingHeadShort => {
            "Cuts pauses and retakes, adds punch-ins, a hook and captions."
        }
        VideoKind::TalkingHeadLong => "Cuts naturally, adds occasional punch-ins and captions.",
        VideoKind::Tutorial => "Speeds up long silences and keeps captions low on the screen.",
        VideoKind::Podcast => {
            "Adds gentle punch-ins or syncs several cameras and cuts to the speaker."
        }
        VideoKind::Clips => "Finds strong moments and turns each into a short vertical video.",
        VideoKind::Vlog => "Cuts footage to the beat and adds movement to pictures.",
        VideoKind::Explainer => {
            "Pairs pictures and footage with narration, or uses large captions on their own."
        }
        VideoKind::Promo => "Times your copy to the beat and ends with a call to action.",
        VideoKind::MusicVideo => "Cuts footage to the beat and can add lyrics.",
        VideoKind::Documentary => {
            "Cuts between the speaker and found footage, with captions and sound effects."
        }
    }
}

fn accepts_recording(kind: VideoKind, file: InboxKind) -> bool {
    match file {
        InboxKind::Video => true,
        InboxKind::Image => false,
        InboxKind::Audio => matches!(
            kind,
            VideoKind::Explainer | VideoKind::Vlog | VideoKind::Promo | VideoKind::MusicVideo
        ),
    }
}

pub(super) fn canvas_combo(ui: &mut egui::Ui, id: &str, canvas: &mut Canvas) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt(id)
        .width(52.0)
        .selected_text(canvas.aspect_name())
        .show_ui(ui, |ui| {
            for aspect in ["9:16", "16:9", "4:5", "1:1"] {
                if ui
                    .selectable_label(canvas.aspect_name() == aspect, aspect)
                    .clicked()
                {
                    let fps = canvas.fps;
                    let background = canvas.background;
                    *canvas = Canvas::from_aspect(aspect).expect("listed aspect");
                    canvas.fps = fps;
                    canvas.background = background;
                    changed = true;
                }
            }
        });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_card_age_is_readable() {
        let label = |seconds| edited_label(Some(Duration::from_secs(seconds)));
        assert_eq!(label(59), "Edited just now");
        assert_eq!(label(60), "Edited 1 min ago");
        assert_eq!(label(86_400), "Edited yesterday");
        assert_eq!(label(1_209_600), "Edited 2 weeks ago");
    }
}
