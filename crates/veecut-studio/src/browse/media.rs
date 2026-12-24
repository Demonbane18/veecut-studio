//! Media: the project's files, free footage to find, pictures to generate, and the rights of what
//! was found.
use super::*;
use crate::services::{Card, KeyService};

/// The id of the search field over the files.
pub(in crate::app) const SEARCH: &str = "media_file_search";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app) enum Part {
    #[default]
    Files,
    Footage,
    Generate,
    Rights,
}

#[derive(Default)]
pub(in crate::app) struct Media {
    pub part: Part,
    pub filter: FileFilter,
    pub selected: Option<String>,
    /// A file to scroll to and select once it is listed.
    pub reveal: Option<PathBuf>,
}

impl Media {
    /// For another project: the part stays, its files are new.
    pub fn reopen(&mut self) {
        *self = Self {
            part: self.part,
            ..Self::default()
        };
    }
}

#[derive(Default)]
pub(in crate::app) struct FileFilter {
    pub query: String,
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
    pub(super) fn media(&mut self, ui: &mut egui::Ui) {
        let flagged = self.document.as_ref().map_or(0, |doc| {
            let sources = doc.project.sources.values();
            sources.filter(|source| source.blocks_final()).count()
        });
        let rights = match flagged {
            0 => "Rights".to_owned(),
            count => format!("Rights ({count})"),
        };
        let all = [
            (Part::Files, "Files"),
            (Part::Footage, "Footage"),
            (Part::Generate, "Generate"),
            (Part::Rights, rights.as_str()),
        ];
        let mut room = parts(ui, &mut self.browse.media.part, &all);
        match self.browse.media.part {
            Part::Files => self.files(&mut room),
            Part::Footage => scroll(&mut room, "footage", |ui| self.find_footage(ui)),
            Part::Generate => self.generate(&mut room),
            Part::Rights => {
                if scroll(&mut room, "rights", |ui| self.sources_ui(ui)) {
                    self.browse.media.part = Part::Footage;
                }
            }
        }
    }

    fn find_footage(&mut self, ui: &mut egui::Ui) {
        let pexels = KeyService::Pexels.usable();
        match self.footage.show(ui, pexels, self.doc_work.is_none()) {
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

    fn generate(&mut self, ui: &mut egui::Ui) {
        if !self.services.higgsfield_connected() {
            if crate::generate_panel::invitation(ui) {
                self.services.open_connections(Some(Card::Higgsfield));
            }
            return;
        }
        let Some(doc) = &self.document else { return };
        let action = self
            .services
            .generate
            .show(ui, &doc.project, doc.dir(), &doc.path)
            .or_else(|| self.services.generate.automatic_action());
        match action {
            Some(crate::generate_panel::Action::Frame) => self.services.generate_frame(
                doc.preview_project(self.style_trial.as_ref()),
                doc.path.clone(),
                self.playhead,
                ui.ctx(),
            ),
            Some(action) => self.services.generate_action(
                action,
                &self.workspace,
                &doc.project,
                &doc.path,
                self.playhead,
                ui.ctx(),
            ),
            None => {}
        }
    }

    /// The project's files as pictures. One goes in at the playhead, or on the track it is
    /// dragged to.
    fn files(&mut self, ui: &mut egui::Ui) {
        let (mut import, mut changed) = (false, false);
        let none = self
            .document
            .as_ref()
            .is_none_or(|doc| doc.project.assets.is_empty());
        if none {
            let words = "Drop videos, pictures or music here";
            import = kit::empty(ui, Icon::FILM_STRIP, words, Some("Import"));
        } else {
            ui.horizontal(|ui| {
                import = ui.button((Icon::PLUS, "Import")).clicked();
                let query = &mut self.browse.media.filter.query;
                let id = egui::Id::unique(SEARCH);
                changed = kit::search(ui, id, query, "Search files").changed();
            });
            ui.add_space(4.0);
        }
        if import
            && let Some(paths) = rfd::FileDialog::new()
                .add_filter("Media", MEDIA_EXTENSIONS)
                .pick_files()
        {
            self.import_files(&ui.ctx().clone(), paths);
        }
        let Some(doc) = &self.document else { return };
        let project = &doc.project;
        if none {
            return;
        }
        let media = &mut self.browse.media;
        let reveal = media.reveal.as_ref().and_then(|path| {
            let path = path.canonicalize().ok()?;
            project.assets.iter().position(|asset| {
                let candidate = doc.dir().join(&asset.path);
                candidate == path || candidate.canonicalize().ok().as_ref() == Some(&path)
            })
        });
        if let Some(index) = reveal {
            media.selected = Some(project.assets[index].id.clone());
            media.filter.query.clear();
            changed = true;
        }
        media.filter.update(project, doc.revision, changed);
        let filtered = !media.filter.query.trim().is_empty();
        let count = if filtered {
            media.filter.matches.len()
        } else {
            project.assets.len()
        };
        if count == 0 {
            kit::empty(ui, Icon::MAGNIFYING_GLASS, "No files by that name", None);
            return;
        }
        let mut add = None;
        let (epoch, services, missing) = (self.epoch, &mut self.services, &self.missing);
        scroll(ui, ("files", epoch), |ui| {
            kit::card_grid(ui, count, 1.05, reveal, |ui, row| {
                let index = if filtered {
                    media.filter.matches[row]
                } else {
                    row
                };
                let asset = &project.assets[index];
                let missing = missing
                    .as_ref()
                    .is_some_and(|(_, names)| names.iter().any(|(id, _)| *id == asset.id));
                let prompt = generated_prompt(project, asset);
                let note = match asset.kind {
                    _ if missing => "Missing".into(),
                    _ if prompt.is_some() => "AI".into(),
                    AssetKind::Image | AssetKind::Lut => String::new(),
                    AssetKind::Video | AssetKind::Audio => media_length(asset.duration),
                };
                let name = filename(&asset.path);
                let mut detail = asset_details(asset);
                if let Some(prompt) = prompt {
                    detail.push_str("\nMade with Higgsfield\n");
                    detail.push_str(prompt);
                }
                let selected = media.selected.as_deref() == Some(asset.id.as_str());
                let mut card = kit::Card::new(&name)
                    .note(&note)
                    .detail(&detail)
                    .selected(selected);
                if missing || asset.kind == AssetKind::Lut {
                    card = card.without_plus();
                }
                let picked = card.show(ui, |ui, area| {
                    let picture = if missing
                        || matches!(asset.kind, AssetKind::Audio | AssetKind::Lut)
                    {
                        None
                    } else {
                        services.file_preview(ui, area, &self.workspace, epoch, doc.dir(), asset)
                    };
                    if let Some(picture) = picture {
                        kit::cover(ui, area, &picture);
                        return;
                    }
                    let (icon, color) = match asset.kind {
                        _ if missing => (Icon::WARNING, theme::WARN),
                        AssetKind::Audio => (Icon::MUSIC_NOTES, theme::TEXT_MUTED),
                        AssetKind::Image => (Icon::IMAGE, theme::TEXT_FAINT),
                        AssetKind::Video => (Icon::FILM_STRIP, theme::TEXT_FAINT),
                        AssetKind::Lut => (Icon::PALETTE, theme::TEXT_MUTED),
                    };
                    icon.size(24.0).paint(ui.painter(), area.center(), color);
                });
                if reveal == Some(index) && picked.card.rect.intersects(ui.clip_rect()) {
                    media.reveal = None;
                }
                if picked.card.clicked() {
                    media.selected = Some(asset.id.clone());
                }
                if picked.add && !missing && asset.kind != AssetKind::Lut {
                    add = Some(asset.id.clone());
                }
                picked.card.dnd_set_drag_payload(asset.id.clone());
            });
        });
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
