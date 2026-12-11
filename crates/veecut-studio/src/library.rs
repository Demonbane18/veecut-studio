//! The left panel: media files and import, found footage, rights, text presets, captions, styles
//! and audio.
use super::*;
use crate::services::StyleAction;

const MEDIA_WIDTH: f32 = 280.0;

impl Studio {
    pub(super) fn left_panel(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("library")
            .default_size(MEDIA_WIDTH)
            .size_range(280.0..=420.0)
            .resizable(true)
            .frame(panel_frame(ui))
            .show(ui, |ui| {
                self.drops.files = Some(ui.max_rect());
                compact_tabs(
                    ui,
                    &mut self.tab,
                    [
                        (Tab::Media, "Media"),
                        (Tab::Text, "Text"),
                        (Tab::Captions, "Captions"),
                        (Tab::Styles, "Styles"),
                        (Tab::Audio, "Audio"),
                    ],
                );
                ui.separator();
                if self.tab == Tab::Media {
                    let flagged = self.document.as_ref().map_or(0, |doc| {
                        doc.project
                            .sources
                            .values()
                            .filter(|source| source.blocks_final())
                            .count()
                    });
                    let rights = if flagged == 0 {
                        "Rights".into()
                    } else {
                        format!("Rights ({flagged})")
                    };
                    compact_tabs(
                        ui,
                        &mut self.media_tab,
                        [
                            (MediaTab::Files, "Files"),
                            (MediaTab::Footage, "Find footage"),
                            (MediaTab::Generate, "Generate"),
                            (MediaTab::Rights, rights.as_str()),
                        ],
                    );
                }
                if self.tab == Tab::Media && self.media_tab == MediaTab::Generate {
                    if let Some(doc) = &self.document {
                        let action = self
                            .services
                            .generate
                            .show(ui, &doc.project, doc.dir(), &doc.path)
                            .or_else(|| self.services.generate.automatic_action());
                        if let Some(action) = action {
                            if matches!(action, crate::generate_panel::Action::Frame) {
                                self.services.generate_frame(
                                    doc.preview_project(self.style_trial.as_ref()),
                                    doc.path.clone(),
                                    self.playhead,
                                    ui.ctx(),
                                );
                            } else {
                                self.services.generate_action(
                                    action,
                                    &self.workspace,
                                    &doc.project,
                                    &doc.path,
                                    self.playhead,
                                    ui.ctx(),
                                );
                            }
                        }
                    }
                    return;
                }
                egui::ScrollArea::vertical()
                    .id_salt("library_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| match self.tab {
                        Tab::Media => match self.media_tab {
                            MediaTab::Files => self.media_ui(ui),
                            MediaTab::Footage => {
                                if let Some((id, at_playhead)) =
                                    self.footage.show(ui, self.doc_work.is_none())
                                {
                                    self.fetch_footage(id, at_playhead);
                                }
                            }
                            MediaTab::Generate => {}
                            MediaTab::Rights => {
                                if self.sources_ui(ui) {
                                    self.media_tab = MediaTab::Footage;
                                }
                            }
                        },
                        Tab::Text => {
                            ui.heading("Text presets");
                            ui.label("Pick a preset to add text at the playhead.");
                            ui.horizontal_wrapped(|ui| {
                                for &preset in TextPreset::ALL {
                                    let label = preset.label();
                                    if ui.button(label).clicked() {
                                        self.apply(vec![Op::AddText {
                                            text: format!("Your {} here", label.to_lowercase()),
                                            start: self.playhead,
                                            duration: 3.0,
                                            preset,
                                            position: None,
                                            style: None,
                                            anim_in: None,
                                            anim_out: None,
                                            track: None,
                                        }]);
                                    }
                                }
                            });
                        }
                        Tab::Captions => {
                            if let Some(doc) = &self.document {
                                let changes = inspector::captions(ui, &doc.project, doc.dir());
                                self.apply(changes);
                            }
                        }
                        Tab::Styles => {
                            if let Some(doc) = &self.document {
                                match self.services.styles_tab(
                                    ui,
                                    &self.workspace,
                                    doc.style_shot(self.epoch, self.playhead),
                                ) {
                                    Some(StyleAction::Apply(name, dir)) => {
                                        self.apply(inspector::take_draft(ui.ctx()));
                                        self.configure_style(name, dir);
                                    }
                                    Some(StyleAction::Try(name, dir)) => {
                                        self.try_style(&name, &dir)
                                    }
                                    None => {}
                                }
                            }
                            egui::CollapsingHeader::new("Adjust")
                                .default_open(false)
                                .show(ui, |ui| {
                                    if let Some(doc) = &self.document {
                                        let changes = inspector::adjust(ui, &doc.project);
                                        self.apply(changes);
                                    }
                                });
                        }
                        Tab::Audio => {
                            if let Some(doc) = &self.document {
                                let changes = inspector::audio(ui, &doc.project);
                                self.apply(changes);
                            }
                        }
                    });
            });
    }

    fn media_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("Files");
        if ui.button("Import files...").clicked()
            && let Some(paths) = rfd::FileDialog::new()
                .add_filter("Media", MEDIA_EXTENSIONS)
                .pick_files()
        {
            self.import_files(&ui.ctx().clone(), paths);
        }
        if self
            .document
            .as_ref()
            .is_some_and(|doc| doc.project.assets.is_empty())
        {
            ui.label("Nothing here yet. Import files or drag them in.");
        } else {
            ui.weak("Drag a file onto a track, or add it at the playhead.");
        }
        let mut add = None;
        let mut select = None;
        if let Some(doc) = &self.document {
            let reveal = self.reveal_file.as_ref().and_then(|path| {
                let path = path.canonicalize().ok()?;
                doc.project
                    .assets
                    .iter()
                    .find(|asset| {
                        doc.dir().join(&asset.path).canonicalize().ok().as_ref() == Some(&path)
                    })
                    .map(|asset| asset.id.clone())
            });
            if let Some(id) = &reveal {
                self.selected_file = Some(id.clone());
            }
            for asset in &doc.project.assets {
                let selected = self.selected_file.as_deref() == Some(asset.id.as_str());
                let stroke = if selected {
                    ui.visuals().selection.stroke
                } else {
                    ui.visuals().widgets.noninteractive.bg_stroke
                };
                let card = egui::Frame::group(ui.style())
                    .stroke(stroke)
                    .show(ui, |ui| {
                        ui.dnd_drag_source(
                            egui::Id::unique(("asset", &asset.id)),
                            asset.id.clone(),
                            |ui| {
                                if ui
                                    .selectable_label(selected, filename(&asset.path))
                                    .clicked()
                                {
                                    select = Some(asset.id.clone());
                                }
                            },
                        );
                        ui.weak(asset_details(asset));
                        if let Some(source) = doc.project.sources.get(&asset.id)
                            && source.provider.eq_ignore_ascii_case("higgsfield")
                        {
                            ui.label(
                                egui::RichText::new("Made with Higgsfield").color(theme::ACCENT),
                            )
                            .on_hover_text(
                                source
                                    .credit
                                    .as_deref()
                                    .unwrap_or("AI-generated with Higgsfield"),
                            );
                            ui.small("AI-generated");
                        }
                        if ui.button("Add at playhead").clicked() {
                            add = Some(asset.id.clone());
                        }
                    });
                if reveal.as_deref() == Some(asset.id.as_str()) {
                    card.response.scroll_to_me_animation(
                        Some(egui::Align::Center),
                        egui::style::ScrollAnimation::none(),
                    );
                    let visible = card.response.rect.intersect(ui.clip_rect()).height();
                    if visible + 1.0 >= card.response.rect.height().min(ui.clip_rect().height()) {
                        self.reveal_file = None;
                    } else {
                        ui.ctx().request_discard("revealing the generated file");
                    }
                }
            }
        }
        if let Some(id) = select {
            self.selected_file = Some(id);
        }
        if let Some(asset) = add {
            self.apply(vec![add_clip(asset, self.playhead)]);
        }
    }
}

fn asset_details(asset: &Asset) -> String {
    match asset.kind {
        AssetKind::Image => format!("Picture, {}x{}", asset.width, asset.height),
        AssetKind::Video => format!(
            "Video, {}, {}x{}",
            short_duration(asset.duration),
            asset.width,
            asset.height
        ),
        AssetKind::Audio => format!("Audio, {}", short_duration(asset.duration)),
    }
}
