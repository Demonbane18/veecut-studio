//! The left panel: media files and import, found footage, rights, text presets, captions, styles
//! and audio.
use super::*;
use crate::services::{Card, KeyService, StyleAction};

const MEDIA_WIDTH: f32 = 280.0;
const FILE_ROW: f32 = 88.0;
pub(super) const FILE_SEARCH: &str = "media_file_search";

#[derive(Default)]
pub(super) struct FileFilter {
    pub(super) query: String,
    revision: Option<u64>,
    matches: Vec<usize>,
}

impl FileFilter {
    fn update(&mut self, project: &Project, revision: u64, changed: bool) {
        if !changed && self.revision == Some(revision) {
            return;
        }
        self.revision = Some(revision);
        self.matches.clear();
        let query = self.query.trim().to_lowercase();
        if query.is_empty() {
            return;
        }
        for (index, asset) in project.assets.iter().enumerate() {
            let prompt = generated_prompt(project, asset);
            if filename(&asset.path).to_lowercase().contains(&query)
                || prompt.is_some_and(|text| text.to_lowercase().contains(&query))
            {
                self.matches.push(index);
            }
        }
    }
}

fn generated_prompt<'a>(project: &'a Project, asset: &Asset) -> Option<&'a str> {
    let source = project.sources.get(&asset.id)?;
    source.provider.eq_ignore_ascii_case("higgsfield").then(|| {
        source
            .credit
            .as_deref()
            .unwrap_or("AI-generated with Higgsfield")
    })
}

impl Studio {
    pub(super) fn left_panel(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("library")
            .default_size(MEDIA_WIDTH)
            .size_range(280.0..=(ui.available_width() - 422.0).clamp(280.0, 420.0))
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
                if self.tab == Tab::Captions {
                    compact_tabs(ui, &mut self.speech.open, [(false, "Caption settings"), (true, "Find speech")]);
                    if self.speech.open {
                        self.speech_ui(ui);
                        return;
                    }
                }
                self.speech.confirming = false;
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
                if self.tab == Tab::Media && self.media_tab == MediaTab::Files {
                    self.media_ui(ui);
                    return;
                }
                if self.tab == Tab::Media && self.media_tab == MediaTab::Generate {
                    if !self.services.higgsfield_connected() {
                        if crate::generate_panel::invitation(ui) {
                            self.services.open_connections(Some(Card::Higgsfield));
                        }
                    } else if let Some(doc) = &self.document {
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
                let mut scroll = egui::ScrollArea::vertical()
                    .id_salt(("library_scroll", self.tab, self.media_tab))
                    .auto_shrink([false, false]);
                let nav = if self.tab == Tab::Styles {
                    self.services.style_search(ui)
                } else {
                    Default::default()
                };
                if nav.reset {
                    scroll = scroll.vertical_scroll_offset(0.0);
                }
                scroll.show(ui, |ui| match self.tab {
                        Tab::Media => match self.media_tab {
                            MediaTab::Files => {}
                            MediaTab::Footage => {
                                match self.footage.show(
                                    ui,
                                    KeyService::Pexels.usable(),
                                    self.doc_work.is_none(),
                                ) {
                                    Some(footage_panel::Ask::Fetch(id, at_playhead)) => {
                                        self.fetch_footage(id, at_playhead);
                                    }
                                    Some(footage_panel::Ask::ConnectPexels) => {
                                        let card = Card::Key(KeyService::Pexels);
                                        self.services.open_connections(Some(card));
                                    }
                                    None => {}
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
                            if self.has_captions() {
                                self.caption_word_bar(ui);
                            } else {
                                self.add_captions_ui(ui);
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
                                    nav,
                                ) {
                                    Some(StyleAction::Browse(only)) => {
                                        // A whole-style Apply must never sit beside a part-only browser.
                                        self.finish_style_trial(false);
                                        self.services.browse_part(only, String::new());
                                        ui.ctx().request_repaint();
                                    }
                                    Some(StyleAction::Apply(name, dir)) => {
                                        self.apply(inspector::take_draft(ui.ctx()));
                                        self.configure_style(name, dir);
                                    }
                                    Some(StyleAction::Try(title, dir, only)) => {
                                        self.apply(inspector::take_draft(ui.ctx()));
                                        self.try_style(&title, &dir, only)
                                    }
                                    Some(StyleAction::Section(name, dir, section)) => {
                                        let Some(pack) = self.services.checked_style(&dir) else { return };
                                        let planned = veecut_engine::look::section_ops_for(
                                            &self.workspace,
                                            &doc.project,
                                            doc.dir(),
                                            &dir,
                                            &pack,
                                            section,
                                        );
                                        match planned {
                                            Ok(ops) => {
                                                let revision = doc.revision;
                                                self.apply(ops);
                                                if self.document.as_ref().is_some_and(|doc| {
                                                    doc.revision != revision
                                                }) {
                                                    self.post_status(
                                                        StatusKind::Success,
                                                        format!(
                                                            "Used {}'s {section} section. Undo takes it back.",
                                                            crate::services::style_title(&name)
                                                        ),
                                                    );
                                                }
                                            }
                                            Err(error) => self.notice(format!(
                                                "Could not use that {section} section: {error:#}"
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
                            self.music_ui(ui);
                            if let Some(doc) = &self.document {
                                let changes = inspector::audio(ui, &doc.project);
                                self.apply(changes);
                                ui.separator();
                                egui::CollapsingHeader::new("Built-in sounds")
                                    .default_open(true)
                                    .show(ui, |ui| self.kit_ui(ui));
                            }
                        }
                    });
            });
    }

    fn media_ui(&mut self, ui: &mut egui::Ui) {
        let mut changed = ui
            .horizontal(|ui| {
                if ui.button("Import files…").clicked()
                    && let Some(paths) = rfd::FileDialog::new()
                        .add_filter("Media", MEDIA_EXTENSIONS)
                        .pick_files()
                {
                    self.import_files(&ui.ctx().clone(), paths);
                }
                ui.add(
                    egui::TextEdit::singleline(&mut self.file_filter.query)
                        .id(egui::Id::unique(FILE_SEARCH))
                        .desired_width(f32::INFINITY)
                        .hint_text("Search files"),
                )
                .on_hover_text("Search filenames and Higgsfield prompts")
                .changed()
            })
            .inner;
        let Some(doc) = &self.document else { return };
        let project = &doc.project;
        if project.assets.is_empty() {
            ui.label("Nothing here yet. Import files or drag them in.");
            return;
        }
        let reveal = self.reveal_file.as_ref().and_then(|path| {
            let path = path.canonicalize().ok()?;
            project.assets.iter().position(|asset| {
                let candidate = doc.dir().join(&asset.path);
                candidate == path || candidate.canonicalize().ok().as_ref() == Some(&path)
            })
        });
        if let Some(index) = reveal {
            self.selected_file = Some(project.assets[index].id.clone());
            self.file_filter.query.clear();
            changed = true;
        }
        self.file_filter.update(project, doc.revision, changed);
        let filtered = !self.file_filter.query.trim().is_empty();
        let count = if filtered {
            self.file_filter.matches.len()
        } else {
            project.assets.len()
        };
        if filtered {
            let clear = ui
                .horizontal(|ui| {
                    ui.small(format!("{count} of {} files", project.assets.len()));
                    ui.small_button("Clear search").clicked()
                })
                .inner;
            if clear {
                self.file_filter = FileFilter::default();
                ui.ctx().request_discard("showing the full file list");
                return;
            }
        } else if ui.available_height() > FILE_ROW + 28.0 {
            ui.weak("Drag onto a track or add at the playhead.");
        }
        if count == 0 {
            ui.label("No files match this search.");
            return;
        }
        let mut add = None;
        let mut select = None;
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt(("media_files", self.epoch))
            .auto_shrink([false, false]);
        if let Some(index) = reveal {
            scroll = scroll
                .vertical_scroll_offset(index as f32 * (FILE_ROW + ui.spacing().item_spacing.y));
        } else if changed {
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll.show_rows(ui, FILE_ROW, count, |ui, range| {
            for row in range {
                let index = if filtered {
                    self.file_filter.matches[row]
                } else {
                    row
                };
                let asset = &project.assets[index];
                let selected = self.selected_file.as_deref() == Some(asset.id.as_str());
                let prompt = generated_prompt(project, asset);
                let stroke =
                    egui::Stroke::new(1.0, if selected { theme::ACCENT } else { theme::LINE });
                let card = ui
                    .push_id(&asset.id, |ui| {
                        egui::Frame::new()
                            .inner_margin(egui::Margin::same(6))
                            .fill(theme::BG_RAISED)
                            .corner_radius(theme::CARD_RADIUS)
                            .stroke(stroke)
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal_top(|ui| {
                                    let (area, response) = ui.allocate_exact_size(
                                        egui::vec2(74.0, FILE_ROW - 14.0),
                                        egui::Sense::click_and_drag(),
                                    );
                                    ui.painter().rect_filled(area, 4.0, theme::BG_APP);
                                    let missing =
                                        self.missing.as_ref().is_some_and(|(_, names)| {
                                            names.iter().any(|(id, _)| *id == asset.id)
                                        });
                                    let audio = asset.kind == AssetKind::Audio;
                                    if missing
                                        || audio
                                        || !self.services.file_preview(
                                            ui,
                                            area,
                                            &self.workspace,
                                            self.epoch,
                                            doc.dir(),
                                            asset,
                                        )
                                    {
                                        let label = if missing {
                                            "Offline"
                                        } else if audio {
                                            "Audio"
                                        } else if asset.kind == AssetKind::Image {
                                            "Picture"
                                        } else {
                                            "Video"
                                        };
                                        ui.painter().text(
                                            area.center(),
                                            egui::Align2::CENTER_CENTER,
                                            label,
                                            egui::FontId::proportional(12.0),
                                            if missing {
                                                theme::WARN
                                            } else {
                                                theme::TEXT_MUTED
                                            },
                                        );
                                    }
                                    if response.clicked() {
                                        select = Some(asset.id.clone());
                                    }
                                    response
                                        .on_hover_cursor(egui::CursorIcon::Grab)
                                        .on_hover_text(prompt.unwrap_or("Drag onto a track"))
                                        .dnd_set_drag_payload(asset.id.clone());
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 3.0;
                                        let name = filename(&asset.path);
                                        let title = ui
                                            .add(
                                                egui::Label::new(
                                                    egui::RichText::new(&name).strong(),
                                                )
                                                .truncate()
                                                .sense(egui::Sense::click_and_drag()),
                                            )
                                            .on_hover_cursor(egui::CursorIcon::Grab)
                                            .on_hover_text(&name);
                                        title.dnd_set_drag_payload(asset.id.clone());
                                        if title.clicked() {
                                            select = Some(asset.id.clone());
                                        }
                                        let details = asset_details(asset);
                                        if let Some(prompt) = prompt {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(
                                                        "Higgsfield · AI-generated",
                                                    )
                                                    .small()
                                                    .color(theme::ACCENT),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_ui(|ui| {
                                                ui.label(&details);
                                                ui.label(prompt);
                                            });
                                        } else {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(&details).small().weak(),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(details);
                                        }
                                        if ui
                                            .add_enabled(
                                                !missing,
                                                egui::Button::new("Add at playhead"),
                                            )
                                            .on_disabled_hover_text("Relink this file first.")
                                            .clicked()
                                        {
                                            add = Some(asset.id.clone());
                                        }
                                    });
                                });
                            })
                            .response
                    })
                    .inner;
                if reveal == Some(index) && card.rect.intersects(ui.clip_rect()) {
                    self.reveal_file = None;
                }
            }
        });
        if let Some(id) = select {
            self.selected_file = Some(id);
        }
        if let Some(asset) = add {
            self.apply(vec![add_clip(asset, self.playhead)]);
        }
    }

    fn caption_word_bar(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.document else { return };
        let [prev, here, next] =
            self.caption_bar
                .neighbors(&doc.project, doc.revision, self.playhead);
        let mut pick = None;
        ui.horizontal_wrapped(|ui| {
            for (label, page, seek) in [
                ("Previous", prev, true),
                ("Next", next, true),
                ("Edit words", here, false),
            ] {
                if ui
                    .add_enabled(page.is_some(), egui::Button::new(label))
                    .clicked()
                {
                    pick = page.map(|page| (page, seek));
                }
            }
        });
        if let Some(Item {
            body: ItemBody::Caption(caption),
            ..
        }) = here
        {
            ui.weak(format!("At the playhead: {}", caption_phrase(caption)));
        } else {
            ui.weak("No caption at the playhead.");
        }
        let rebuild = ui.button("Rebuild from transcript…")
            .on_hover_text("Compare the current captions with the words in this edit before replacing anything.")
            .clicked();
        if let Some((cap, seek)) = pick {
            self.selection.clear();
            self.selection.insert(cap.id.clone());
            self.right_tab = RightTab::Inspector;
            if seek {
                self.seek(cap.start);
            }
        } else if rebuild {
            self.apply(inspector::take_draft(ui.ctx()));
            if let Err(error) = self.review_captions() {
                self.notice(format!("{error:#}"));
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
        AssetKind::Lut => "Color file".into(),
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

/// Rebuild the timeline index once per edit. Only the visible label needs formatting.
#[derive(Default)]
pub(super) struct CaptionBar {
    revision: Option<u64>,
    pages: Vec<(usize, usize)>,
}

impl CaptionBar {
    fn neighbors<'a>(
        &mut self,
        project: &'a Project,
        revision: u64,
        at: f64,
    ) -> [Option<&'a Item>; 3] {
        let item = |&(track, page): &(usize, usize)| &project.tracks[track].items[page];
        if self.revision != Some(revision) {
            self.pages.clear();
            for (track, t) in project.tracks.iter().enumerate() {
                if t.kind == TrackKind::Captions {
                    self.pages.extend((0..t.items.len()).map(|i| (track, i)));
                }
            }
            self.pages.sort_unstable_by(|a, b| {
                let (a, b) = (item(a), item(b));
                a.start.total_cmp(&b.start).then_with(|| a.id.cmp(&b.id))
            });
            self.revision = Some(revision);
        }
        let past = self.pages.partition_point(|p| item(p).start <= at);
        // A shorter overlapping page may already have ended.
        let here = self.pages[..past].iter().rposition(|p| at < item(p).end());
        let prev = here.unwrap_or(past).checked_sub(1);
        let next = here.map_or(past, |i| i + 1);
        [
            prev.map(|i| item(&self.pages[i])),
            here.map(|i| item(&self.pages[i])),
            self.pages.get(next).map(item),
        ]
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn stop(id: &str, start: f64, end: f64) -> Item {
        Item::new(
            id,
            start,
            end - start,
            ItemBody::Caption(Caption {
                words: vec![Word {
                    text: id.into(),
                    start: 0.0,
                    end: end - start,
                    emphasis: false,
                }],
            }),
        )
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
    fn file_search_follows_renames_and_newly_imported_pictures() {
        let mut project = Project::new("Library", VideoKind::Explainer, Canvas::vertical());
        let picture = |id: &str, path: &str| Asset {
            id: id.into(),
            path: path.into(),
            kind: AssetKind::Image,
            role: AssetRole::Source,
            width: 80,
            height: 80,
            fps: 0.0,
            duration: 0.0,
            has_audio: false,
        };
        project.assets.push(picture("1", "inbox/PINES.jpg"));
        project.assets.push(picture("2", "inbox/Tent.png"));
        let mut filter = FileFilter {
            query: "  Pines ".into(),
            ..Default::default()
        };
        filter.update(&project, 0, true);
        assert_eq!(filter.matches, [0]);
        project.assets[0].path = "inbox/Path.jpg".into();
        project.assets.push(picture("3", "footage/shot-4.jpg"));
        project.sources.insert(
            "3".into(),
            Source {
                provider: "Higgsfield".into(),
                credit: Some("Prompt: moonlit pines".into()),
                ..Default::default()
            },
        );
        filter.update(&project, 1, false);
        assert_eq!(filter.matches, [2]);
        filter.query = "tent".into();
        filter.update(&project, 1, true);
        assert_eq!(filter.matches, [1]);
        project.assets.clear();
        filter.update(&project, 2, false);
        assert!(filter.matches.is_empty());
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
        let mut project = Project::new("captions", VideoKind::default(), Canvas::vertical());
        let ti = project.track_of_kind(TrackKind::Captions).unwrap();
        project.tracks[ti].items = vec![
            stop("c", 5.0, 6.0),
            stop("b", 2.0, 4.0),
            stop("a", 0.0, 2.0),
        ];
        let mut bar = CaptionBar::default();
        let mut ids = |t| {
            bar.neighbors(&project, 0, t)
                .map(|page| page.map(|p| p.id.as_str()))
        };
        assert_eq!(ids(0.0), [None, Some("a"), Some("b")]);
        assert_eq!(ids(1.9), [None, Some("a"), Some("b")]);
        assert_eq!(ids(2.0), [Some("a"), Some("b"), Some("c")]);
        assert_eq!(ids(4.5), [Some("b"), None, Some("c")]);
        assert_eq!(ids(5.5), [Some("b"), Some("c"), None]);
        project.tracks[ti].items = vec![stop("long", 0.0, 5.0), stop("short", 1.0, 2.0)];
        assert_eq!(bar.neighbors(&project, 1, 1.0)[1].unwrap().id, "short");
        assert_eq!(bar.neighbors(&project, 1, 2.0)[1].unwrap().id, "long");
        project.tracks[ti].items.clear();
        assert_eq!(bar.neighbors(&project, 2, 2.0), [None; 3]);
    }

    #[test]
    #[ignore = "timing probe for a long caption track"]
    fn caption_navigation_cost() {
        let mut project = Project::new("captions", VideoKind::default(), Canvas::vertical());
        let ti = project.track_of_kind(TrackKind::Captions).unwrap();
        project.tracks[ti].items = (0..4000)
            .map(|i| stop(&format!("p{i}"), i as f64, (i + 1) as f64))
            .collect();
        let mut bar = CaptionBar::default();
        for warm in [false, true] {
            let start = Instant::now();
            for n in 0..500 {
                let revision = if warm { 499 } else { n };
                let pages = bar.neighbors(&project, revision, std::hint::black_box(n as f64 * 7.5));
                assert!(pages[1].is_some());
            }
            eprintln!(
                "Caption navigation 4000 pages warm={warm}: {:?} per lookup",
                start.elapsed() / 500
            );
        }
    }
}
