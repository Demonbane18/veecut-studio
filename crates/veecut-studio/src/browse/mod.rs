//! The browser card at the left: everything that can go into the edit. A tab is one kind of
//! thing; its parts stand in a column beside what they hold, or above it in a small card.
//!
//! A new tab is a file here with its own state, a line in `Tab`, `TABS`, `Browse` and
//! `Studio::browser`, and a shortcut in `shortcuts.rs`.
use super::*;
use crate::{icons::Icon, kit, kit::Unit, previews::Previews};

pub(super) mod audio;
pub(super) mod captions;
pub(super) mod effects;
pub(super) mod looks;
pub(super) mod media;
pub(super) mod stickers;
#[cfg(test)]
mod tests;
pub(super) mod text;
mod thing;
pub(super) mod transitions;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    Media,
    Audio,
    Text,
    Captions,
    Effects,
    Transitions,
    Looks,
    Stickers,
}

const TABS: &[(Tab, Icon, &str)] = &[
    (Tab::Media, Icon::FILM_STRIP, "Media"),
    (Tab::Audio, Icon::MUSIC_NOTES, "Audio"),
    (Tab::Text, Icon::TEXT_T, "Text"),
    (Tab::Captions, Icon::CLOSED_CAPTIONING, "Captions"),
    (Tab::Effects, Icon::MAGIC_WAND, "Effects"),
    (Tab::Transitions, Icon::INTERSECT, "Transitions"),
    (Tab::Looks, Icon::PALETTE, "Looks"),
    (Tab::Stickers, Icon::STICKER, "Stickers"),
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
    pub texts: text::Texts,
    pub effects: effects::Effects,
    pub transitions: transitions::Transitions,
    pub stickers: stickers::Stickers,
    /// The moving pictures on the cards of the last four.
    pub previews: Previews,
    /// What a gallery put on the video last.
    fresh: Option<thing::Fresh>,
    /// Where the picture of the edit is in the viewer.
    pub picture: Option<egui::Rect>,
    /// The card being dragged.
    carried: Option<(String, thing::Thing)>,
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
            && self.previews.idle()
            && match self.tab {
                Tab::Looks => self.looks.ready(),
                Tab::Audio => self.audio.ready(),
                Tab::Captions => self.captions.ready(),
                Tab::Media => self.audio.levels_ready(),
                Tab::Text | Tab::Effects | Tab::Transitions | Tab::Stickers => true,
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
        self.browse.previews.poll(ui.ctx());
        self.drop_on_picture(ui.ctx());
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
                    Tab::Effects => self.effects(ui),
                    Tab::Transitions => self.transitions(ui),
                    Tab::Looks => self.looks(ui),
                    Tab::Stickers => self.stickers(ui),
                }
            });
    }
}

/// The parts of a tab, and the room for what the chosen one holds.
fn parts<T: Copy + PartialEq>(ui: &mut egui::Ui, current: &mut T, all: &[(T, &str)]) -> egui::Ui {
    const COLUMN: f32 = 86.0;
    const LINE: f32 = 30.0;
    const GAP: f32 = 8.0;
    let mut room = ui.available_rect_before_wrap();
    if room.width() < 364.0 || room.height() < LINE * all.len() as f32 {
        // One row that scrolls sideways leaves the height to what the part holds.
        let row = ui.scope(|ui| {
            ui.style_mut().always_scroll_the_only_direction = true;
            egui::ScrollArea::horizontal()
                .id_salt(("parts", all[0].1, all.len()))
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    if let Some(step) = ui.data_mut(|data| data.remove_temp(step_id())) {
                        ui.scroll_with_delta(egui::vec2(step, 0.0));
                    }
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        for (value, word) in all {
                            let chip = ui.add(kit::chip(*word).selected(*value == *current));
                            if chip.clicked() {
                                *current = *value;
                            }
                            if chip.clicked() || chip.gained_focus() {
                                chip.scroll_to_me(Some(egui::Align::Center));
                            }
                        }
                    });
                })
        });
        arrows(ui, &row.inner);
        ui.add_space(4.0);
        room.min.y = ui.cursor().top();
    } else {
        let column = room.with_max_x(room.left() + COLUMN);
        let mut side = ui.new_child(egui::UiBuilder::new().max_rect(column));
        side.spacing_mut().item_spacing.y = 0.0;
        for (value, word) in all {
            let on = *value == *current;
            let (rect, row) =
                side.allocate_exact_size(egui::vec2(COLUMN, LINE), egui::Sense::click());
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

/// Where an arrow leaves how far the row of parts goes.
fn step_id() -> egui::Id {
    egui::Id::unique("parts step")
}

/// An arrow at each end of the row behind which there is more of it.
fn arrows(ui: &mut egui::Ui, row: &egui::scroll_area::ScrollAreaOutput<()>) {
    let (seen, at) = (row.inner_rect, row.state.clamped_offset().x);
    let left = egui::Rect::from_min_size(seen.min, egui::vec2(28.0, row.content_size.y));
    let right = left.translate(egui::vec2(seen.width() - left.width(), 0.0));
    let step = seen.width() * 0.7;
    let end = row.content_size.x - seen.width();
    for (more, place, icon, name, step) in [
        (at > 1.0, left, Icon::CARET_LEFT, "Back", step),
        (
            at < end - 1.0,
            right,
            Icon::CARET_RIGHT,
            "More kinds",
            -step,
        ),
    ] {
        if !more {
            continue;
        }
        ui.painter().rect_filled(place, 0, theme::BG_PANEL);
        if ui.place(place, kit::icon_button(icon, name)).clicked() {
            ui.data_mut(|data| data.insert_temp(step_id(), step));
        }
    }
}

/// Scrolls what a part holds. `id` keeps the place of each.
fn scroll<R>(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    body: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    // The bar keeps its room also while everything fits. Cards that grow when it goes would bring
    // it back in the next frame.
    let width = ui.available_width() - ui.spacing().scroll.allocated_width();
    egui::ScrollArea::vertical()
        .id_salt(egui::Id::unique(id))
        .auto_shrink([false, false])
        .min_scrolled_height(0.0)
        .show(ui, |ui| {
            ui.set_max_width(width);
            let shown = body(ui);
            // The last row clears the round corner of the card.
            ui.add_space(10.0);
            shown
        })
        .inner
}
