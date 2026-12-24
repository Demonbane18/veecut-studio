//! Every part of the kit in one window, for whoever builds a panel from it:
//! `cargo run -p veecut-studio --example kit`. With `VEECUT_STUDIO_SHOTS`,
//! `VEECUT_STUDIO_DIALOG=kit` saves its picture, and `kit-open` and `kit-dialog` what floats.

use std::{path::PathBuf, sync::mpsc};

use eframe::egui::{self, Color32, Rect, RichText, TextStyle, Ui, pos2, vec2};

use crate::{
    app::capture,
    icons::{self, Icon},
    kit::{self, Card, Tone, Unit},
    theme,
};

pub(crate) struct Sheet {
    /// Where to save a picture, and whether it shows what floats.
    shots: Option<PathBuf>,
    floats: bool,
    frames: u32,
    saved: (
        mpsc::Sender<anyhow::Result<()>>,
        mpsc::Receiver<anyhow::Result<()>>,
    ),
    tab: usize,
    panel: usize,
    size: usize,
    font: usize,
    scale: f32,
    turn: f32,
    volume: f64,
    speed: f64,
    clean: bool,
    snap: bool,
    color: Color32,
    query: String,
    card: usize,
    popover: bool,
    dialog: bool,
    /// The middle of the card the pointer rests on in a picture.
    hover: Option<egui::Pos2>,
}

/// Which picture of the sheet this process was asked for, if it is not the editor's.
pub(crate) fn asked() -> Option<String> {
    let name = std::env::var("VEECUT_STUDIO_DIALOG").ok()?;
    ["kit", "kit-open", "kit-dialog"]
        .contains(&name.as_str())
        .then_some(name)
}

impl Sheet {
    pub fn new() -> Self {
        let asked = asked().unwrap_or_default();
        Self {
            shots: std::env::var_os("VEECUT_STUDIO_SHOTS").map(PathBuf::from),
            floats: asked == "kit-open",
            frames: 0,
            saved: mpsc::channel(),
            tab: 2,
            panel: 0,
            size: 1,
            font: 0,
            scale: 1.0,
            turn: -12.0,
            volume: 0.0,
            speed: 1.0,
            clean: true,
            snap: true,
            color: Color32::WHITE,
            query: "title".into(),
            card: 0,
            popover: false,
            dialog: asked == "kit-dialog",
            hover: None,
        }
    }

    /// Waits for the layout to settle, saves the picture and closes.
    fn capture(&mut self, ctx: &egui::Context) {
        let Some(folder) = &self.shots else { return };
        self.frames += 1;
        if self.frames == 20 {
            let path = folder.join("00-paused.png");
            capture::shoot(ctx, path, 0.0, self.saved.0.clone());
        }
        if self.saved.1.try_recv().is_ok() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint();
    }

    fn buttons(&mut self, ui: &mut Ui) {
        ui.heading("Buttons");
        for enabled in [true, false] {
            ui.add_enabled_ui(enabled, |ui| {
                ui.horizontal(|ui| {
                    ui.add(kit::primary((Icon::EXPORT, "Export")).min_size(vec2(100.0, 32.0)));
                    ui.add(kit::filled("Apply"));
                    let _ = ui.button((Icon::PLUS, "Add"));
                    ui.add(kit::quiet("Cancel"));
                    ui.add(kit::primary_icon(Icon::ARROW_UP, "Send"));
                });
            });
        }
        ui.horizontal(|ui| {
            let accent = |icon: Icon| icon.size(15.0).tint(theme::ACCENT);
            ui.add(kit::chip((accent(Icon::SCISSORS), "Cut pauses")));
            ui.add(kit::chip("All").selected(true));
            ui.add(kit::chip((Icon::FILM_SLATE, "Clip 2", Icon::X.size(12.0))));
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let first = ui.add(kit::tool(Icon::SCISSORS, "Split").keys("S"));
            if self.frames == 1 {
                first.request_focus();
            }
            ui.add(kit::tool(Icon::TRASH, "Delete").keys("⌫"));
            // As the engine's actions name their icons.
            if let Some(icon) = Icon::named("snowflake") {
                ui.add_enabled(false, kit::tool(icon, "Freeze"));
            }
            let snap = kit::tool(Icon::MAGNET, "Magnet").keys("N").on(self.snap);
            self.snap ^= ui.add(snap).clicked();
            ui.separator();
            ui.add(kit::icon_button(Icon::DIAMOND, "Keyframe"));
            ui.add(kit::icon_button(Icon::ARROW_COUNTER_CLOCKWISE, "Reset"));
            kit::badge(ui, "3");
            theme::busy(ui);
        });
    }

    fn choices(&mut self, ui: &mut Ui) {
        ui.heading("Choosing");
        let all = [
            (0, Icon::FILM_STRIP, "Media"),
            (1, Icon::MUSIC_NOTES, "Audio"),
            (2, Icon::TEXT_T, "Text"),
            (3, Icon::CLOSED_CAPTIONING, "Captions"),
            (4, Icon::MAGIC_WAND, "Effects"),
            (5, Icon::INTERSECT, "Transitions"),
            (6, Icon::PALETTE, "Looks"),
            (7, Icon::STICKER, "Stickers"),
        ];
        kit::icon_tabs(ui, &mut self.tab, &all);
        ui.scope(|ui| {
            ui.set_max_width(270.0);
            kit::icon_tabs(ui, &mut self.tab, &all);
        });
        let panels = [
            (0, "Video"),
            (1, "Speed"),
            (2, "Audio"),
            (3, "Motion"),
            (4, "Color"),
        ];
        kit::tabs(ui, &mut self.panel, &panels);
        ui.horizontal(|ui| {
            let sizes = [(0, "Small"), (1, "Medium"), (2, "Large")];
            kit::segments(ui, &mut self.size, &sizes);
        });
        ui.add_space(4.0);
        kit::progress(ui, Some(0.4));
        ui.add_space(4.0);
        kit::progress(ui, None);
    }

    fn rows(&mut self, ui: &mut Ui) {
        let reset = |ui: &mut Ui| {
            ui.add(kit::icon_button(Icon::ARROW_COUNTER_CLOCKWISE, "Reset"));
            ui.add(kit::icon_button(Icon::DIAMOND, "Keyframe").on(true));
        };
        kit::section(ui, "Size and place", true, reset, |ui| {
            let percent = Unit::PERCENT;
            kit::slider_row(ui, "Scale", &mut self.scale, 0.1..=3.0, percent, 1.0);
            kit::slider_row(
                ui,
                "Rotate",
                &mut self.turn,
                -180.0..=180.0,
                Unit::DEGREES,
                0.0,
            );
            ui.add_enabled_ui(false, |ui| {
                kit::slider_row(ui, "Opacity", &mut 1.0, 0.0..=1.0, percent, 1.0);
            });
            kit::choice_row(ui, "Font", &mut self.font, &[(0, "Inter"), (1, "Anton")]);
            kit::color_row(ui, "Color", &mut self.color);
        });
        ui.separator();
        kit::section(
            ui,
            "Sound",
            true,
            |_| {},
            |ui| {
                kit::toggle_row(ui, "Clean voice", &mut self.clean);
                kit::toggle_row(ui, "Mute", &mut false);
                kit::slider_row(
                    ui,
                    "Volume",
                    &mut self.volume,
                    -30.0..=12.0,
                    Unit::DECIBELS,
                    0.0,
                );
                kit::slider_row(ui, "Speed", &mut self.speed, 0.25..=4.0, Unit::TIMES, 1.0);
                kit::slider_row(ui, "Fade in", &mut 0.4, 0.0..=5.0, Unit::SECONDS, 0.0);
                let record = Icon::RECORD.tint(theme::HOT);
                kit::row(ui, "Voice", |ui| ui.button((record, "Record")));
            },
        );
        ui.separator();
        kit::section(ui, "Edges", false, |_| {}, |_| {});
    }

    fn gallery(&mut self, ui: &mut Ui) {
        let id = egui::Id::unique;
        kit::search(ui, id("full"), &mut self.query, "Search text");
        kit::search(ui, id("empty"), &mut String::new(), "Search text");
        ui.add_space(2.0);
        let names = [
            "At rest",
            "Under the pointer",
            "Busy",
            "To download",
            "Chosen, not added",
            "More",
        ];
        kit::card_grid(ui, names.len(), 1.05, None, |ui, index| {
            let mut card = Card::new(names[index])
                .selected(self.card == index)
                .busy(index == 2);
            if index == 3 {
                card = card.note("12 MB");
            }
            if index == 4 {
                card = card.without_plus();
            }
            let picked = card.show(ui, |ui, rect| {
                let words = RichText::new("Title").font(theme::semibold(19.0));
                kit::line(ui, rect, words, Color32::WHITE, egui::Align::Center);
            });
            if index == 1 {
                self.hover = Some(picked.card.rect.center());
            }
            if picked.card.clicked() || picked.add {
                self.card = index;
            }
        });
        let gap = vec2(8.0, 8.0);
        kit::cells(ui, 2, 2, 60.0 + kit::LABELS, gap, None, |ui, index| {
            let card = Card::new(["Space weather", "Vlog"][index]);
            let card = card.under(["Today", "clips and a song"][index]);
            card.note(["1:09", ""][index])
                .without_plus()
                .show(ui, |_, _| {});
        });
        let small = [Icon::PROHIBIT, Icon::STAR, Icon::HEART, Icon::CIRCLE];
        kit::tiles(ui, small.len(), |ui, index| {
            let name = ["None", "Star", "Heart", "Circle"][index];
            let card = Card::new(name).selected(index == 1).without_plus();
            let _ = card.show(ui, |ui, rect| {
                let ink = theme::TEXT_MUTED;
                small[index]
                    .size(20.0)
                    .paint(ui.painter(), rect.center(), ink);
            });
        });
        let wave: Vec<f32> = (0..96).map(|at| (at as f32 * 0.37).sin().abs()).collect();
        let rows = [
            kit::SoundRow::new("At rest").note("0:32").wave(&wave),
            kit::SoundRow::new("Playing, chosen")
                .note("0:32")
                .wave(&wave)
                .heard(Some(0.4))
                .selected(true),
            kit::SoundRow::new("On its way").under("CC0").busy(true),
            kit::SoundRow::new("A voice to choose")
                .under("Woman, soft and relaxed")
                .color(theme::TRACK_VOICE)
                .without_plus(),
        ];
        for row in rows {
            row.show(ui);
        }
        let line = "A list of things without pictures";
        kit::Entry::new("To press", line)
            .icon(Icon::ROBOT)
            .chosen(true)
            .show(ui, |_| {});
        kit::Entry::new("With a button", line).show(ui, |ui| ui.button("Add"));
        kit::cells(ui, 2, 2, 40.0, gap, None, |ui, index| {
            let (icon, word) = [(Icon::TEXT_T, "Text"), (Icon::MUSIC_NOTES, "Music")][index];
            kit::tick(ui, icon, word, &mut (index == 0));
        });
        kit::empty(
            ui,
            Icon::STICKER,
            "No stickers of your own yet",
            Some("Import"),
        );
    }

    fn floats(&mut self, ui: &mut Ui) {
        ui.heading("What floats");
        kit::toast(ui, Tone::Good, "Cut 6 pauses", 300.0, |ui| {
            ui.add(kit::quiet((Icon::EYE, "Show")));
            ui.add(kit::quiet((Icon::ARROW_U_UP_LEFT, "Undo")));
        });
        kit::toast(ui, Tone::Warn, "2 files are missing", 300.0, |ui| {
            ui.add(kit::quiet((Icon::FOLDER_OPEN, "Find")));
        });
        let words = "The file is open in another app. Close it there and save again.";
        kit::toast(ui, Tone::Bad, words, 300.0, |_| {});
        kit::finding(ui, Tone::Good, "Picture and sound are fine", |_| {});
        kit::finding(ui, Tone::Warn, "2 notes to check", |ui| {
            let _ = ui.small_button("Look");
        });
        ui.horizontal(|ui| {
            let menu = ui.button((Icon::DOTS_THREE, "Menu"));
            if self.floats && self.frames == 2 {
                egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&menu));
            }
            kit::menu(&menu, |ui| {
                kit::menu_row(ui, Icon::PENCIL_SIMPLE, "Rename", "");
                let note = "⌘Z";
                kit::menu_row(ui, Icon::CLOCK_COUNTER_CLOCKWISE, "Earlier versions", note);
                kit::pick_row(
                    ui,
                    Icon::SCISSORS,
                    "Under the arrow keys",
                    "saves 9 s",
                    true,
                );
                ui.add_enabled_ui(false, |ui| {
                    kit::menu_row(ui, Icon::FOLDER_OPEN, "Open folder", "");
                });
            });
            let popover = ui.button("Popover");
            self.popover ^= popover.clicked() || self.floats && self.frames == 2;
            kit::popover(&popover, &mut self.popover, 220.0, |ui| {
                ui.heading("First steps");
                kit::toggle_row(ui, "Reduce motion", &mut self.clean);
            });
            self.dialog |= ui.button("Dialog").clicked();
        });
        if self.dialog {
            let dialog = kit::dialog(ui.ctx(), "Delete this project?", 380.0, |ui| {
                ui.label("The project and its 3 versions go to the Trash. Your videos stay.");
                kit::buttons(ui, |ui| {
                    ui.add(kit::filled("Delete")).clicked() | ui.button("Keep").clicked()
                })
            });
            self.dialog = !dialog.close && !dialog.inner;
        }
        ui.add_space(6.0);
        ui.label(RichText::new("Title 26").text_style(theme::display()));
        ui.label(RichText::new("Title 18").text_style(theme::title()));
        ui.heading("Heading 13.5");
        ui.label("Body 13, with a [link] and 0123456789");
        ui.hyperlink_to("A link", "https://example.com");
        ui.label(RichText::new("Small 11.5").small());
        ui.label(RichText::new("0:04.0 / 1:09.1").text_style(TextStyle::Monospace));
    }

    fn colors(&self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            for (name, color) in [
                ("BG_APP", theme::BG_APP),
                ("BG_PANEL", theme::BG_PANEL),
                ("BG_RAISED", theme::BG_RAISED),
                ("BG_HOVER", theme::BG_HOVER),
                ("BG_FLOAT", theme::BG_FLOAT),
                ("FIELD_LINE", theme::FIELD_LINE),
                ("RAIL", theme::RAIL),
                ("TEXT", theme::TEXT),
                ("TEXT_MUTED", theme::TEXT_MUTED),
                ("TEXT_FAINT", theme::TEXT_FAINT),
                ("ACCENT", theme::ACCENT),
                ("FILL", theme::FILL),
                ("HOT", theme::HOT),
                ("OK", theme::OK),
                ("WARN", theme::WARN),
                ("BAD", theme::BAD),
                ("TRACK_TEXT", theme::TRACK_TEXT),
                ("TRACK_CAPTION", theme::TRACK_CAPTION),
                ("TRACK_CLIP", theme::TRACK_CLIP),
                ("TRACK_SOUND", theme::TRACK_SOUND),
                ("TRACK_VOICE", theme::TRACK_VOICE),
                ("TRACK_SHAPE", theme::TRACK_SHAPE),
                ("TRACK_EFFECT", theme::TRACK_EFFECT),
                ("TRACK_STICKER", theme::TRACK_STICKER),
            ] {
                let (rect, _) = ui.allocate_exact_size(vec2(14.0, 14.0), egui::Sense::hover());
                ui.painter().rect_filled(rect, 4, color);
                ui.label(RichText::new(name).size(10.0).color(theme::TEXT_MUTED));
            }
        });
        ui.add_space(4.0);
        // Every icon there is, regular and filled; a tooltip has its name.
        let step = 25.0;
        let columns = (ui.available_width() / step) as usize;
        let rows = icons::ALL.len().div_ceil(columns);
        let size = vec2(ui.available_width(), rows as f32 * step * 2.0);
        let (all, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        for (index, (name, icon)) in icons::ALL.iter().enumerate() {
            let at = vec2((index % columns) as f32, (index / columns * 2) as f32) * step;
            let cell = Rect::from_min_size(all.min + at, vec2(step, step * 2.0));
            let icon = icon.size(icons::TOOLBAR);
            let center = cell.min + vec2(12.0, 12.0);
            icon.paint(ui.painter(), center, theme::TEXT);
            let below = pos2(center.x, center.y + step);
            icon.filled(true).paint(ui.painter(), below, theme::ACCENT);
            ui.interact(cell, ui.make_persistent_id(name), egui::Sense::hover())
                .on_hover_text(*name);
        }
    }
}

impl eframe::App for Sheet {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        if self.shots.is_some() {
            capture::isolate_input(raw);
            if !self.floats && self.frames < 19 {
                raw.events.extend(self.hover.map(egui::Event::PointerMoved));
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.capture(&ui.ctx().clone());
        self.show(ui);
    }
}

impl Sheet {
    pub fn show(&mut self, ui: &mut Ui) {
        ui.painter().rect_filled(ui.max_rect(), 0.0, theme::BG_APP);
        let card = egui::Frame::new()
            .fill(theme::BG_PANEL)
            .corner_radius(theme::CARD_RADIUS)
            .inner_margin(theme::PANEL_MARGIN);
        egui::Panel::bottom("colors")
            .frame(card.outer_margin(theme::GAP))
            .show_separator_line(false)
            .show(ui, |ui| self.colors(ui));
        let body = ui.available_rect_before_wrap().shrink(6.0);
        let widths = [390.0, 300.0, 330.0, 390.0];
        let mut left = body.left();
        for (index, width) in widths.into_iter().enumerate() {
            let rect = Rect::from_min_size(pos2(left, body.top()), vec2(width, body.height()));
            left += width + 6.0;
            let place = egui::UiBuilder::new().max_rect(rect).id_salt(index);
            card.show(&mut ui.new_child(place), |ui| {
                ui.set_min_size(rect.size() - vec2(24.0, 24.0));
                match index {
                    0 => {
                        self.buttons(ui);
                        ui.separator();
                        self.choices(ui);
                    }
                    1 => self.rows(ui),
                    2 => self.gallery(ui),
                    _ => self.floats(ui),
                }
            });
        }
    }
}
