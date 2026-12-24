//! The tools over the tracks, one row of icons. Each is a `Command`, so its key, its tooltip and
//! what it does are those of `shortcuts.rs`. One that does not fit what is selected is dimmed.
use super::shortcuts::{Command, keys};
use super::*;
use crate::{icons::Icon, kit};

pub(super) const HEIGHT: f32 = 40.0;

/// The left end of the row in groups. A new tool is a line here, and in [`Studio::fits`].
const TOOLS: &[&[(Command, Icon, &str)]] = &[
    &[
        (Command::Undo, Icon::ARROW_U_UP_LEFT, "Undo"),
        (Command::Redo, Icon::ARROW_U_UP_RIGHT, "Redo"),
    ],
    &[
        (Command::Split, Icon::SCISSORS, "Split"),
        (
            Command::DeleteBefore,
            Icon::ALIGN_LEFT_SIMPLE,
            "Delete left",
        ),
        (
            Command::DeleteAfter,
            Icon::ALIGN_RIGHT_SIMPLE,
            "Delete right",
        ),
        (Command::Delete, Icon::TRASH, "Delete"),
    ],
    &[(
        Command::AddNote,
        Icon::BOOKMARK_SIMPLE,
        "Ask about this moment",
    )],
];

impl Studio {
    pub(super) fn toolbar(&mut self, ui: &mut egui::Ui) {
        let size = egui::vec2(ui.available_width(), HEIGHT);
        let (row, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let line = egui::Stroke::new(1.0, theme::LINE);
        ui.painter().hline(row.x_range(), row.bottom() - 1.0, line);
        let mut run = None;
        let mut tool = |ui: &mut egui::Ui, fits: bool, command, icon, name: &str| {
            let tool = kit::tool(icon, name).keys(keys(ui.ctx(), command));
            if ui.add_enabled(fits, tool).clicked() {
                run = Some(command);
            }
        };
        let end = |ui: &mut egui::Ui, layout| {
            let mut end = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(layout));
            end.spacing_mut().item_spacing.x = 2.0;
            end
        };

        let mut left = end(ui, egui::Layout::left_to_right(egui::Align::Center));
        for (index, group) in TOOLS.iter().enumerate() {
            if index > 0 {
                kit::divider(&mut left);
            }
            for &(command, icon, name) in *group {
                tool(&mut left, self.fits(command), command, icon, name);
            }
        }

        let mut right = end(ui, egui::Layout::right_to_left(egui::Align::Center));
        let fit = Icon::ARROWS_HORIZONTAL;
        tool(&mut right, true, Command::Fit, fit, "Fit");
        tool(&mut right, true, Command::ZoomIn, Icon::PLUS, "Zoom in");
        if row.width() >= 560.0 {
            let mut level = self.timeline.zoom_level();
            let slider = kit::slider(&mut right, &mut level, 0.0..=1.0, kit::Unit::PERCENT, 104.0);
            if slider.accessible_name("Zoom").changed() {
                self.timeline.set_zoom_level(level);
            }
        }
        tool(&mut right, true, Command::ZoomOut, Icon::MINUS, "Zoom out");
        kit::divider(&mut right);
        let magnet = kit::tool(Icon::MAGNET_STRAIGHT, "Magnet")
            .keys(keys(ui.ctx(), Command::Snap))
            .on(self.timeline.snapping);
        if right.add(magnet).clicked() {
            run = Some(Command::Snap);
        }
        if let Some(command) = run {
            self.run_command(command, ui.ctx());
        }
    }

    /// Whether a tool has something to work on.
    fn fits(&self, command: Command) -> bool {
        let Some(doc) = &self.document else {
            return false;
        };
        match command {
            Command::Undo => !doc.undo.is_empty(),
            Command::Redo => !doc.redo.is_empty(),
            Command::Delete => !self.selection.is_empty(),
            Command::Split | Command::DeleteBefore | Command::DeleteAfter => {
                crate::timeline::cut_targets(&doc.project, &self.selection, self.playhead)
                    .next()
                    .is_some()
            }
            _ => true,
        }
    }
}
