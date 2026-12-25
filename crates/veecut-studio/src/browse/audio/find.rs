//! Free music and sounds from the web, each with its licence. Enter starts a search, away from
//! the window; the results play from where they were found.
use super::*;
use crate::app::footage_panel::{is_http, license_word};
use veecut_engine::footage::{self, Candidate, MediaKind, Provider, SearchOptions, SearchResult};

/// Results asked of each source.
const EACH: usize = 12;

pub(super) struct Finder {
    kind: MediaKind,
    pub query: String,
    search: Option<Job<SearchResult>>,
    /// The words the results are for.
    searched: String,
    found: Vec<Candidate>,
    /// The sources that did not answer.
    missed: Vec<String>,
    error: Option<String>,
}

impl Finder {
    pub fn new(kind: MediaKind) -> Self {
        Self {
            kind,
            query: String::new(),
            search: None,
            searched: String::new(),
            found: Vec::new(),
            missed: Vec::new(),
            error: None,
        }
    }

    /// Whether results, or the way to them, take the place of the lists.
    pub fn open(&self) -> bool {
        self.search.is_some() || !self.searched.is_empty()
    }

    pub fn ready(&self) -> bool {
        self.search.is_none()
    }

    /// A search is over and there is nothing to choose from.
    pub fn empty_handed(&self) -> bool {
        self.search.is_none() && self.open() && self.found.is_empty()
    }

    #[cfg(test)]
    pub fn found_nothing(&mut self, query: &str) {
        self.query = query.into();
        self.searched = query.into();
        self.missed = vec!["openverse did not answer".into()];
    }

    /// The search field. Enter asks the web; emptied, the lists are back.
    pub fn field(&mut self, ui: &mut egui::Ui, id: &'static str, hint: &str) {
        let field = kit::search(ui, egui::Id::unique(id), &mut self.query, hint);
        if self.query.trim().is_empty() {
            self.clear();
        } else if field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) {
            self.start();
        }
    }

    /// Back to the lists.
    pub fn clear(&mut self) {
        self.query.clear();
        self.search = None;
        self.searched.clear();
    }

    pub fn start(&mut self) {
        let words = self.query.trim().to_owned();
        if words.is_empty() {
            return;
        }
        self.found.clear();
        self.missed.clear();
        self.error = None;
        self.searched.clone_from(&words);
        let asked = SearchOptions {
            kind: Some(self.kind),
            providers: Provider::available()
                .into_iter()
                .filter(|provider| provider.has_audio())
                .collect(),
            per_provider: EACH,
        };
        self.search = Some(Job::spawn(move |_| match std::env::var_os(SAVED) {
            Some(file) => Ok(serde_json::from_slice(&std::fs::read(file)?)?),
            None => footage::search(&words, &asked),
        }));
    }

    pub fn poll(&mut self) {
        let Some(result) = self.search.as_mut().and_then(Job::finished) else {
            return;
        };
        self.search = None;
        match result {
            Ok(SearchResult {
                candidates,
                warnings,
            }) => {
                self.found = candidates;
                self.missed = warnings;
            }
            Err(error) => self.error = Some(error),
        }
    }
}

/// The capture switch that names a saved answer, so that a screenshot needs no network.
const SAVED: &str = "VEECUT_STUDIO_FOUND";

pub(super) fn saved() -> bool {
    std::env::var_os(SAVED).is_some()
}

impl Studio {
    /// What a search found, and what was pressed: a result to add.
    pub(super) fn found_ui(&mut self, ui: &mut egui::Ui, part: Part) -> Option<Candidate> {
        let audio = &self.browse.audio;
        let finder = match part {
            Part::Sounds => &audio.sounds.finder,
            _ => &audio.music.finder,
        };
        if finder.search.is_some() {
            ui.horizontal(|ui| {
                theme::busy(ui);
                ui.label("Searching");
            });
            return None;
        }
        let mut again = false;
        if let Some(error) = &finder.error {
            ui.colored_label(theme::BAD, error);
        } else if finder.found.is_empty() {
            if finder.missed.is_empty() {
                kit::empty(
                    ui,
                    Icon::MAGNIFYING_GLASS,
                    "Nothing found. Try other words.",
                    None,
                );
            } else {
                let words = "No source answered. Check your internet.";
                again = kit::empty(ui, Icon::WIFI_SLASH, words, Some("Search again"));
            }
        } else if !finder.missed.is_empty() {
            ui.colored_label(theme::WARN, "One source did not answer")
                .on_hover_text(finder.missed.join("\n"));
        }
        let (mut hear, mut add) = (None, None);
        list(ui, |ui| {
            for found in &finder.found {
                let source = found.source();
                let word = license_word(&found.license, found.flag);
                let by = found.author.as_deref().unwrap_or(found.provider.label());
                let under = format!("{word} · {by}");
                let more = format!(
                    "{}\n{}",
                    found.license,
                    source.credit.as_deref().unwrap_or_default()
                );
                let name = match found.title.trim() {
                    "" => "Untitled",
                    title => title,
                };
                let row = kit::SoundRow::new(name)
                    .under(&under)
                    .note(&length(found.duration))
                    .detail(&more)
                    .heard(heard(&audio.player, &found.id, found.duration))
                    .busy(self.adding(&found.id))
                    .show(ui);
                if row.add {
                    add = Some(found.clone());
                } else if row.card.clicked() {
                    hear = Some((found.id.clone(), found.thumb_url.clone()));
                }
                row.card.context_menu(|ui| {
                    if kit::menu_row(ui, Icon::ARROW_SQUARE_OUT, "Open its page", "").clicked()
                        && is_http(&found.page_url)
                        && let Err(error) = open::that(&found.page_url)
                    {
                        eprintln!("opening {}: {error}", found.page_url);
                    }
                });
            }
        });
        if again {
            let audio = &mut self.browse.audio;
            match part {
                Part::Sounds => audio.sounds.finder.start(),
                _ => audio.music.finder.start(),
            }
        }
        if let Some((id, url)) = hear {
            self.hear(&id, Heard::Web(url), ui.ctx());
        }
        add
    }
}
