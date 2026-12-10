//! The left panel: media files and import, found footage, rights, text presets, captions, styles
//! and audio.
use super::*;
use crate::services::StyleAction;

const MEDIA_WIDTH: f32 = 260.0;

impl Studio {
    pub(super) fn left_panel(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("library")
            .exact_size(MEDIA_WIDTH)
            .resizable(false)
            .frame(panel_frame(ui))
            .show(ui, |ui| {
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
                            (MediaTab::Rights, rights.as_str()),
                        ],
                    );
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
        if ui.button("Import files...").clicked() {
            if let Some(paths) = rfd::FileDialog::new()
                .add_filter("Media", MEDIA_EXTENSIONS)
                .pick_files()
            {
                if let Err(error) = self.import_files(paths) {
                    self.notice(format!("Could not import files: {error:#}"));
                }
            }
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
        if let Some(doc) = &self.document {
            for asset in &doc.project.assets {
                ui.group(|ui| {
                    ui.dnd_drag_source(
                        egui::Id::unique(("asset", &asset.id)),
                        asset.id.clone(),
                        |ui| {
                            ui.strong(filename(&asset.path));
                        },
                    );
                    ui.weak(asset_details(asset));
                    if ui.button("Add at playhead").clicked() {
                        add = Some(asset.id.clone());
                    }
                });
            }
        }
        if let Some(asset) = add {
            self.apply(vec![add_clip(asset, self.playhead)]);
        }
    }

    pub(super) fn import_files(&mut self, paths: Vec<PathBuf>) -> Result<()> {
        let Some(doc) = &self.document else {
            return Ok(());
        };
        let mut next = doc.project.clone();
        for path in paths {
            let role = match inbox_kind(&path) {
                Some(InboxKind::Audio) => AssetRole::Music,
                Some(InboxKind::Image) => AssetRole::Image,
                _ => AssetRole::Source,
            };
            self.workspace
                .add_asset(&mut next, doc.dir(), &path, role)?;
        }
        // add_asset also imports a fetched file's `.source.json` licence record into sources.
        self.apply(vec![
            Op::Set {
                path: "/assets".into(),
                value: json!(next.assets),
            },
            Op::Set {
                path: "/sources".into(),
                value: json!(next.sources),
            },
        ]);
        Ok(())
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
