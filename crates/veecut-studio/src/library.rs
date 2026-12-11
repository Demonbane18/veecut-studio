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
                            ui.label("Click a preset to add text at the playhead, or drag it onto the timeline. Hover a name to see what it does.");
                            for &preset in TextPreset::ALL {
                                let mut clicked = false;
                                ui.dnd_drag_source(
                                    egui::Id::unique(("text_preset", preset.label())),
                                    preset,
                                    |ui| {
                                        clicked = ui
                                            .button(preset.label())
                                            .on_hover_text(preset_hint(preset))
                                            .clicked();
                                    },
                                );
                                if clicked {
                                    self.apply(vec![crate::timeline::preset_text(
                                        preset,
                                        self.playhead,
                                    )]);
                                }
                            }
                        }
                        Tab::Captions => {
                            if self.document.is_some() {
                                self.caption_word_bar(ui);
                            }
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
                                    Some(
                                        action @ (StyleAction::Captions(..)
                                        | StyleAction::Music(..)),
                                    ) => {
                                        let (part, planned, name) = match action {
                                            StyleAction::Captions(name, dir) => (
                                                "captions",
                                                veecut_engine::look::caption_plan(&doc.project, &dir),
                                                name,
                                            ),
                                            StyleAction::Music(name, dir) => (
                                                "music",
                                                veecut_engine::look::music_plan(
                                                    &self.workspace,
                                                    &doc.project,
                                                    doc.dir(),
                                                    &dir,
                                                ),
                                                name,
                                            ),
                                            _ => unreachable!("matched above"),
                                        };
                                        match planned {
                                            Ok(ops) => {
                                                self.apply(ops);
                                                self.post_status(
                                                    StatusKind::Success,
                                                    format!(
                                                        "Used {}'s {part}. Undo takes it back.",
                                                        crate::services::style_title(&name)
                                                    ),
                                                );
                                            }
                                            Err(error) => self.notice(format!(
                                                "Could not use that {part}: {error:#}"
                                            )),
                                        }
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

    fn caption_word_bar(&mut self, ui: &mut egui::Ui) {
        let caps = self
            .document
            .as_ref()
            .map(|doc| caption_stops(&doc.project))
            .unwrap_or_default();
        let at = self.playhead;
        let here = caption_index_at(&caps, at);
        let prev = caption_previous(&caps, at);
        let next = caption_next(&caps, at);
        let mut pick = None;
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(here.is_some(), egui::Button::new("Edit caption words"))
                .on_hover_text("Open the caption at the playhead in the inspector.")
                .clicked()
            {
                pick = here.map(|index| (index, false));
            }
            if ui
                .add_enabled(prev.is_some(), egui::Button::new("Previous"))
                .clicked()
            {
                pick = prev.map(|index| (index, true));
            }
            if ui
                .add_enabled(next.is_some(), egui::Button::new("Next"))
                .clicked()
            {
                pick = next.map(|index| (index, true));
            }
        });
        if let Some((index, seek)) = pick {
            let cap = &caps[index];
            self.selection.clear();
            self.selection.insert(cap.id.clone());
            self.right_tab = RightTab::Inspector;
            if seek {
                self.seek(cap.start);
            }
        }
        match here {
            Some(index) => {
                ui.weak(format!("At the playhead: {}", caps[index].label));
            }
            None if caps.is_empty() => {
                ui.weak("No captions in this video.");
            }
            None => {
                ui.weak("No caption at the playhead.");
            }
        }
    }
}

fn asset_details(asset: &Asset) -> String {
    match asset.kind {
        AssetKind::Image => format!("Picture, {}x{}", asset.width, asset.height),
        AssetKind::Video => format!(
            "Video, {}, {}x{}",
            media_length(asset.duration),
            asset.width,
            asset.height
        ),
        AssetKind::Audio => format!("Audio, {}", media_length(asset.duration)),
    }
}

/// Sub-second media used to round to `0:00` and look empty.
fn media_length(seconds: f64) -> String {
    if seconds.is_finite() && seconds > 0.0 && seconds < 1.0 {
        "under 1 s".into()
    } else {
        short_duration(seconds)
    }
}

fn preset_hint(preset: TextPreset) -> &'static str {
    match preset {
        TextPreset::Hook => "Big opening line. Tells people why to keep watching.",
        TextPreset::Title => "Large title, centered.",
        TextPreset::Card => "Rounded card with a short line or two.",
        TextPreset::LowerThird => "Name and role along the bottom.",
        TextPreset::Callout => "A label pointing at something on screen.",
        TextPreset::Counter => "A big number or step, such as 1 or STEP 2/5.",
        TextPreset::Label => "Small tag.",
        TextPreset::Quote => "A pull quote.",
        TextPreset::List => "A bullet list. One line of text per bullet.",
        TextPreset::Kinetic => "One or two words, full screen.",
        TextPreset::Cta => "End card. Asks people to do something.",
        TextPreset::Keyword => "The stressed word of a line, big and white.",
        TextPreset::Chapter => "A chapter name in italic serif.",
        TextPreset::Shock => "One shocking word in red. Use it rarely.",
        TextPreset::BlackCard => "A small word alone on a black frame.",
        TextPreset::Mega => "A huge word behind the speaker.",
        TextPreset::Marker => "Dark text on a highlighter band.",
        TextPreset::Meter => "A story progress bar, with an optional label.",
        TextPreset::Plain => "Just the letters. No box, shadow or animation.",
    }
}

struct CaptionStop {
    id: String,
    start: f64,
    end: f64,
    label: String,
}

fn caption_stops(project: &Project) -> Vec<CaptionStop> {
    let mut caps = Vec::new();
    for track in &project.tracks {
        for item in &track.items {
            let ItemBody::Caption(caption) = &item.body else {
                continue;
            };
            caps.push(CaptionStop {
                id: item.id.clone(),
                start: item.start,
                end: item.end(),
                label: caption_phrase(caption),
            });
        }
    }
    caps.sort_by(|a, b| a.start.total_cmp(&b.start).then_with(|| a.id.cmp(&b.id)));
    caps
}

fn caption_phrase(caption: &Caption) -> String {
    let mut text = String::new();
    for (index, word) in caption.words.iter().take(6).enumerate() {
        if index > 0 {
            text.push(' ');
        }
        text.extend(word.text.chars().filter(|c| *c != '*'));
    }
    if caption.words.len() > 6 {
        text.push('…');
    }
    if text.is_empty() {
        "Caption".into()
    } else {
        text
    }
}

fn caption_index_at(caps: &[CaptionStop], t: f64) -> Option<usize> {
    caps.iter().rposition(|cap| t >= cap.start && t < cap.end)
}

fn caption_previous(caps: &[CaptionStop], t: f64) -> Option<usize> {
    match caption_index_at(caps, t) {
        Some(index) => index.checked_sub(1),
        None => caps.iter().rposition(|cap| cap.end <= t),
    }
}

fn caption_next(caps: &[CaptionStop], t: f64) -> Option<usize> {
    match caption_index_at(caps, t) {
        Some(index) if index + 1 < caps.len() => Some(index + 1),
        Some(_) => None,
        None => caps.iter().position(|cap| cap.start > t),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stop(id: &str, start: f64, end: f64) -> CaptionStop {
        CaptionStop {
            id: id.into(),
            start,
            end,
            label: id.into(),
        }
    }

    #[test]
    fn every_text_preset_has_a_hint() {
        let mut seen = HashSet::new();
        for &preset in TextPreset::ALL {
            let hint = preset_hint(preset);
            assert!(!hint.is_empty(), "{}", preset.label());
            assert!(seen.insert(hint), "duplicate hint for {}", preset.label());
        }
        assert_eq!(seen.len(), TextPreset::ALL.len());
    }

    #[test]
    fn short_sounds_do_not_read_as_empty() {
        assert_eq!(media_length(0.025), "under 1 s");
        assert_eq!(media_length(0.9), "under 1 s");
        assert_eq!(media_length(0.0), "0:00");
        assert_eq!(media_length(1.0), "0:01");
        assert_eq!(media_length(65.0), "1:05");
    }

    #[test]
    fn caption_navigation_follows_the_playhead() {
        let caps = vec![
            stop("a", 0.0, 2.0),
            stop("b", 2.0, 4.0),
            stop("c", 5.0, 6.0),
        ];
        assert_eq!(caption_index_at(&caps, 0.0), Some(0));
        assert_eq!(caption_index_at(&caps, 1.9), Some(0));
        assert_eq!(caption_index_at(&caps, 2.0), Some(1));
        assert_eq!(caption_index_at(&caps, 4.5), None);
        assert_eq!(caption_previous(&caps, 0.5), None);
        assert_eq!(
            caption_previous(&caps, 2.5).map(|i| caps[i].id.as_str()),
            Some("a")
        );
        assert_eq!(
            caption_previous(&caps, 4.5).map(|i| caps[i].id.as_str()),
            Some("b")
        );
        assert_eq!(
            caption_next(&caps, 0.5).map(|i| caps[i].id.as_str()),
            Some("b")
        );
        assert_eq!(
            caption_next(&caps, 4.5).map(|i| caps[i].id.as_str()),
            Some("c")
        );
        assert_eq!(caption_next(&caps, 5.5), None);
    }
}
