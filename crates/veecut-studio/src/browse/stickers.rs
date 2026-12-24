//! Stickers: built-in ones by kind, a search in English and Tagalog, and pictures of one's own.
use super::thing::Thing;
use super::*;
use crate::app::welcome::Job;
use crate::previews::{self, Subject};
use veecut_engine::stickers::{self, Group, Sticker};

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Kind(Group),
    Mine,
}

pub(in crate::app) struct Stickers {
    part: Part,
    pub query: String,
    /// The person's own pictures, once somebody looked.
    mine: Option<Vec<PathBuf>>,
    keeping: Option<Job<PathBuf>>,
}

impl Default for Stickers {
    fn default() -> Self {
        Self {
            part: Part::Kind(Group::ALL[0]),
            query: String::new(),
            mine: None,
            keeping: None,
        }
    }
}

/// What a sticker can keep doing.
const LOOPS: &[(LoopAnim, &str)] = &[
    (LoopAnim::None, "Still"),
    (LoopAnim::Pulse, "Pulse"),
    (LoopAnim::Float, "Float"),
    (LoopAnim::Wiggle, "Wiggle"),
];

impl Studio {
    pub(super) fn stickers(&mut self, ui: &mut egui::Ui) {
        self.poll_keeping();
        let mut all: Vec<(Part, &str)> = Vec::new();
        all.extend(
            Group::ALL
                .iter()
                .map(|&kind| (Part::Kind(kind), kind.label())),
        );
        all.push((Part::Mine, "Mine"));
        let before = self.browse.stickers.part;
        let mut room = parts(ui, &mut self.browse.stickers.part, &all);
        let ui = &mut room;
        let tab = &mut self.browse.stickers;
        if tab.part != before {
            tab.query.clear();
        }
        kit::search(
            ui,
            egui::Id::unique("sticker_search"),
            &mut tab.query,
            "Search stickers",
        );
        ui.add_space(4.0);
        self.sticker_loop(ui);
        let query = self.browse.stickers.query.trim().to_owned();
        if query.is_empty() && self.browse.stickers.part == Part::Mine {
            self.own_stickers(ui);
            return;
        }
        let shown: Vec<&'static Sticker> = match self.browse.stickers.part {
            _ if !query.is_empty() => stickers::search(&query),
            Part::Kind(kind) => stickers::all().filter(|s| s.group == kind).collect(),
            Part::Mine => Vec::new(),
        };
        if shown.is_empty() {
            kit::empty(ui, Icon::STICKER, "Nothing found", None);
            return;
        }
        let place = ("stickers", shown[0].id());
        scroll(ui, place, |ui| {
            previews::grid(ui, shown.len(), |ui, index| {
                let sticker = shown[index];
                let subject = Subject::Sticker(sticker);
                self.thing_card(ui, sticker.name, &Thing::Sticker(sticker), &subject, None);
            });
        });
    }

    /// With a sticker selected: what it keeps doing.
    fn sticker_loop(&mut self, ui: &mut egui::Ui) {
        let Some(project) = self.document.as_ref().map(|doc| &doc.project) else {
            return;
        };
        let [id] = self.selection.iter().collect::<Vec<_>>()[..] else {
            return;
        };
        let item = project.item(id);
        let Some(item) = item.filter(|item| stickers::is_sticker(project, item)) else {
            return;
        };
        let mut repeat = stickers::repeat(item);
        let row = ui.horizontal(|ui| kit::segments(ui, &mut repeat, LOOPS));
        if row.inner {
            let (from, until) = (item.start, item.end().min(item.start + 2.4));
            let change = stickers::set_repeat(item, repeat);
            self.apply(vec![change]);
            if repeat != LoopAnim::None {
                self.audition(&ui.ctx().clone(), from, until);
            }
        }
        ui.add_space(4.0);
    }

    fn own_stickers(&mut self, ui: &mut egui::Ui) {
        let tab = &mut self.browse.stickers;
        let mine = tab.mine.get_or_insert_with(stickers::mine).clone();
        let busy = tab.keeping.is_some();
        let import = if mine.is_empty() && !busy {
            let words = "Your logo or any picture";
            kit::empty(ui, Icon::IMAGE, words, Some("Add a picture"))
        } else {
            ui.horizontal(|ui| {
                let add = ui.add_enabled(!busy, egui::Button::new((Icon::PLUS, "Add a picture")));
                if busy {
                    theme::busy(ui);
                }
                add.clicked()
            })
            .inner
        };
        if import
            && let Some(file) = rfd::FileDialog::new()
                .add_filter("Pictures", &["png", "webp", "jpg", "jpeg"])
                .pick_file()
        {
            self.browse.stickers.keeping = Some(Job::spawn(move |_| stickers::keep(&file)));
        }
        ui.add_space(4.0);
        scroll(ui, "own stickers", |ui| {
            previews::grid(ui, mine.len(), |ui, index| {
                let path = &mine[index];
                let name = path.file_stem().unwrap_or_default().to_string_lossy();
                let subject = Subject::Picture(path.clone());
                let thing = Thing::Picture(path.clone());
                let card = self.thing_card(ui, &name, &thing, &subject, None);
                card.context_menu(|ui| {
                    ui.set_width(150.0);
                    if kit::menu_row(ui, Icon::TRASH, "Remove", "").clicked() {
                        self.forget_sticker(path);
                    }
                });
            });
        });
    }

    /// Videos that use it have a copy of their own.
    fn forget_sticker(&mut self, path: &Path) {
        if let Err(error) = std::fs::remove_file(path) {
            self.notice(format!("Could not remove the sticker: {error}"));
        }
        self.browse.stickers.mine = None;
    }

    fn poll_keeping(&mut self) {
        let Some(job) = &mut self.browse.stickers.keeping else {
            return;
        };
        job.poll();
        let Some(kept) = job.result.take() else {
            return;
        };
        self.browse.stickers.keeping = None;
        self.browse.stickers.mine = None;
        if let Err(error) = kept {
            self.notice(format!("Could not add the picture: {error}"));
        }
    }
}
