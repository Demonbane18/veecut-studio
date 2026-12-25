//! The ratios a video can have, called the same wherever somebody chooses one.
use eframe::egui;
use veecut_engine::project::Canvas;

use crate::{icons::Icon, kit, theme};

/// Its picture, by its numbers.
fn icon(shape: &str) -> Icon {
    match shape {
        "9:16" => Icon::DEVICE_MOBILE,
        "16:9" => Icon::MONITOR,
        "4:5" => Icon::RECTANGLE,
        _ => Icon::SQUARE,
    }
}

/// What people call the shape with these numbers. One of nobody's keeps its numbers.
pub(crate) fn name(shape: &str) -> &str {
    let known = Canvas::SHAPES.iter().find(|(known, _)| *known == shape);
    known.map_or(shape, |(_, name)| name)
}

/// Asking for it, as the suggestions do.
pub(crate) fn request(shape: &str) -> String {
    let into = match shape {
        "9:16" => "vertical",
        "16:9" => "wide",
        "1:1" => "square",
        _ => shape,
    };
    format!("Make it {into}")
}

/// The shapes as rows of a menu, the numbers quiet at the right. The one that was pressed.
pub(crate) fn rows(ui: &mut egui::Ui, now: &str) -> Option<&'static str> {
    let mut chosen = None;
    for (shape, name) in Canvas::SHAPES {
        let on = shape == now;
        let icon = if on {
            icon(shape).tint(theme::ACCENT)
        } else {
            icon(shape)
        };
        if kit::menu_row(ui, icon.filled(on), name, shape).clicked() && !on {
            chosen = Some(shape);
        }
    }
    chosen
}

/// A row that shows the shape `now` and opens the others, for a place where nobody has to choose
/// one with "Auto" before them, which is none. What was pressed.
pub(crate) fn row(
    ui: &mut egui::Ui,
    now: Option<&str>,
    auto: bool,
) -> Option<Option<&'static str>> {
    kit::row(ui, "Ratio", |ui| {
        let caret = Icon::CARET_DOWN.size(12.0);
        let button = match now {
            Some(now) => ui.button((icon(now), name(now), caret)),
            None => ui.button(("Auto", caret)),
        };
        button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Ratio"));
        kit::menu(&button, |ui| {
            let any = auto && {
                let mark = if now.is_none() { "✓" } else { "" };
                let any = kit::menu_row(ui, Icon::MAGIC_WAND, "Auto", mark).clicked();
                ui.separator();
                any
            };
            let one = rows(ui, now.unwrap_or_default()).map(Some);
            one.or(any.then_some(None))
        })
        .flatten()
    })
}
