//! The browser card at the left: everything that can go into the edit. A tab is one kind of
//! thing; its parts stand in a column beside what they hold, or above it in a narrow card.
//!
//! A new tab is a file here with its own state, a line in `Tab`, `TABS`, `Browse` and
//! `Studio::browser`, and a shortcut in `shortcuts.rs`.
use super::*;
use crate::{icons::Icon, kit};

pub(super) mod audio;
pub(super) mod captions;
pub(super) mod looks;
pub(super) mod media;
pub(super) mod text;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    Media,
    Audio,
    Text,
    Captions,
    Looks,
}

const TABS: &[(Tab, Icon, &str)] = &[
    (Tab::Media, Icon::FILM_STRIP, "Media"),
    (Tab::Audio, Icon::MUSIC_NOTES, "Audio"),
    (Tab::Text, Icon::TEXT_T, "Text"),
    (Tab::Captions, Icon::CLOSED_CAPTIONING, "Captions"),
    // Effects (MAGIC_WAND) and Transitions (INTERSECT) go here once they have something to show.
    (Tab::Looks, Icon::PALETTE, "Looks"),
    // Stickers (STICKER) goes here.
];

impl Tab {
    /// The tab with this word under its icon.
    pub fn named(word: &str) -> Option<Self> {
        let mut tabs = TABS.iter();
        let (tab, ..) = tabs.find(|(_, _, name)| name.eq_ignore_ascii_case(word))?;
        Some(*tab)
    }
}

/// What the browser shows. Each tab keeps its own state.
#[derive(Default)]
pub(super) struct Browse {
    pub tab: Tab,
    pub media: media::Media,
    pub audio: audio::Audio,
    pub captions: captions::Captions,
    pub looks: looks::Looks,
    /// Work on a file, off the UI thread.
    pub job: Option<media::Job>,
}

impl Browse {
    /// A question about a file is open, so plain keys belong to it.
    pub fn asking(&self) -> bool {
        self.media.ask.is_some()
    }

    /// Every picture and file task the tabs asked for has arrived, for a screenshot.
    pub fn ready(&self) -> bool {
        self.job.is_none()
            && match self.tab {
                Tab::Looks => self.looks.ready(),
                Tab::Audio => self.audio.ready(),
                Tab::Captions => self.captions.ready(),
                Tab::Media | Tab::Text => true,
            }
    }
}

impl Studio {
    /// Takes what the tabs' workers finished, also while another tab shows.
    pub(super) fn poll_browser(&mut self, ctx: &egui::Context) {
        self.poll_file_job(ctx);
        self.poll_audio(ctx);
        self.poll_captions(ctx);
    }

    pub(super) fn browser(&mut self, ui: &mut egui::Ui, size: PanelSize) {
        let margin = egui::Margin {
            left: 8,
            right: 8,
            top: 8,
            bottom: 0,
        };
        egui::Panel::left("browser")
            .default_size(size.default)
            .size_range(size.range)
            .resizable(true)
            .show_separator_line(false)
            .frame(theme::card(margin).outer_margin(egui::Margin {
                left: theme::GAP,
                right: theme::GAP,
                top: 0,
                bottom: theme::GAP,
            }))
            .show(ui, |ui| {
                self.drops.files = Some(ui.max_rect());
                kit::icon_tabs(ui, &mut self.browse.tab, TABS);
                ui.add_space(2.0);
                match self.browse.tab {
                    Tab::Media => self.media(ui),
                    Tab::Audio => self.audio(ui),
                    Tab::Text => self.text(ui),
                    Tab::Captions => self.captions(ui),
                    Tab::Looks => self.looks(ui),
                }
            });
    }
}

/// The parts of a tab, and the room for what the chosen one holds.
fn parts<T: Copy + PartialEq>(ui: &mut egui::Ui, current: &mut T, all: &[(T, &str)]) -> egui::Ui {
    const COLUMN: f32 = 78.0;
    const GAP: f32 = 8.0;
    let mut room = ui.available_rect_before_wrap();
    if ui.available_width() < 364.0 {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            for (value, word) in all {
                let chip = kit::chip(*word).selected(*value == *current);
                if ui.add(chip).clicked() {
                    *current = *value;
                }
            }
        });
        ui.add_space(4.0);
        room.min.y = ui.cursor().top();
    } else {
        let column = room.with_max_x(room.left() + COLUMN);
        let mut side = ui.new_child(egui::UiBuilder::new().max_rect(column));
        side.spacing_mut().item_spacing.y = 0.0;
        for (value, word) in all {
            let on = *value == *current;
            let (rect, row) =
                side.allocate_exact_size(egui::vec2(COLUMN, 30.0), egui::Sense::click());
            row.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, *word));
            if on {
                side.painter()
                    .rect_filled(rect, theme::RADIUS, theme::BG_HOVER);
            }
            let ink = if on || row.hovered() {
                theme::TEXT
            } else {
                theme::TEXT_MUTED
            };
            kit::line(
                &side,
                rect.shrink2(egui::vec2(10.0, 0.0)),
                *word,
                ink,
                egui::Align::Min,
            );
            kit::ring(&side, &row, rect, theme::RADIUS);
            if row.clicked() {
                *current = *value;
            }
        }
        room.min.x += COLUMN + GAP;
    }
    ui.new_child(egui::UiBuilder::new().id_salt("part").max_rect(room))
}

/// Scrolls what a part holds. `id` keeps the place of each.
fn scroll<R>(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    body: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    egui::ScrollArea::vertical()
        .id_salt(egui::Id::unique(id))
        .auto_shrink([false, false])
        .min_scrolled_height(0.0)
        .show(ui, |ui| {
            let shown = body(ui);
            // The last row clears the round corner of the card.
            ui.add_space(10.0);
            shown
        })
        .inner
}
