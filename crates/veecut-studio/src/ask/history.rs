//! The earlier requests, in a drawer over the inspector: the words, who did them, what changed,
//! and the way back to before each.
use super::super::*;
use crate::{
    icons::Icon,
    kit,
    notes::{Action, State},
};

const WIDTH: f32 = 320.0;

impl Studio {
    pub(super) fn history_drawer(&mut self, ctx: &egui::Context) {
        if !self.ask.history {
            return;
        }
        let window = ctx.content_rect();
        let bottom = self
            .timeline
            .panel()
            .map_or(window.bottom(), |panel| panel.top() - 40.0);
        let gap = f32::from(theme::GAP);
        let area = egui::Rect::from_min_max(
            egui::pos2(window.right() - WIDTH - gap, window.top() + 46.0),
            egui::pos2(window.right() - gap, bottom - gap),
        );
        let mut act = None;
        let mut close = false;
        egui::Area::new(egui::Id::unique("ask_history"))
            .kind(egui::UiKind::Popup)
            .order(egui::Order::Middle)
            .fixed_pos(area.min)
            .show(ctx, |ui| {
                let frame = egui::Frame::popup(ui.style())
                    .corner_radius(theme::CARD_RADIUS)
                    .inner_margin(theme::PANEL_MARGIN);
                frame.show(ui, |ui| {
                    let inside = area.shrink(f32::from(theme::PANEL_MARGIN) + 1.0);
                    ui.set_min_size(inside.size());
                    ui.set_max_width(inside.width());
                    ui.horizontal(|ui| {
                        ui.heading("Requests");
                        let right = egui::Layout::right_to_left(egui::Align::Center);
                        ui.with_layout(right, |ui| {
                            close = ui.add(kit::icon_button(Icon::X, "Close history")).clicked();
                        });
                    });
                    let most = ui.available_height().max(80.0);
                    egui::ScrollArea::vertical()
                        .id_salt("ask_history_rows")
                        .max_height(most)
                        .auto_shrink([false, false])
                        .show(ui, |ui| act = self.history_rows(ui));
                });
            });
        self.ask.history = !close;
        if let Some(act) = act {
            if matches!(act, Action::Reuse(_) | Action::Seek(_)) {
                self.ask.history = false;
            }
            self.note_action(act);
        }
    }

    fn history_rows(&self, ui: &mut egui::Ui) -> Option<Action> {
        let mut act = None;
        if self.notes.rows.is_empty() {
            kit::empty(ui, Icon::CLOCK_COUNTER_CLOCKWISE, "Nothing asked yet", None);
        }
        let busy = self.services.agent_busy || self.ask.run.is_some();
        for note in self.notes.rows.iter().rev() {
            ui.push_id(note.id, |ui| {
                ui.add_space(6.0);
                let words =
                    egui::RichText::new(&note.marker.note).text_style(egui::TextStyle::Button);
                ui.add(egui::Label::new(words).wrap());
                let (state, color) = match note.state {
                    State::Queued => ("Waiting".into(), theme::TEXT_MUTED),
                    State::Working => ("Working".into(), theme::ACCENT),
                    State::Done => (
                        note.sentence().unwrap_or_else(|| "Nothing changed".into()),
                        theme::OK,
                    ),
                    State::Failed if note.stopped => ("Stopped".into(), theme::TEXT_MUTED),
                    State::Failed => ("Did not work".into(), theme::BAD),
                    State::Undone => ("Taken back".into(), theme::TEXT_MUTED),
                    State::Unknown => ("Interrupted".into(), theme::WARN),
                };
                ui.add(egui::Label::new(egui::RichText::new(state).color(color)).wrap());
                if note.state == State::Failed
                    && let Some(changes) = note.sentence()
                {
                    ui.add(egui::Label::new(format!("Already done: {changes}")).wrap());
                }
                if let Some(message) = note.message.as_deref().map(toasts::plain) {
                    ui.add(egui::Label::new(egui::RichText::new(message).small()).wrap());
                }
                let who = match note.agent {
                    Some(_) => format!("{} · {}", note.who(), note.price()),
                    None => note.price(),
                };
                let who = egui::RichText::new(who).small().color(theme::TEXT_MUTED);
                ui.add(egui::Label::new(who).truncate());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if note.can_undo() {
                        let back = egui::Button::new((Icon::ARROW_U_UP_LEFT, "Go back"));
                        if ui
                            .add_enabled(!busy, back)
                            .on_hover_text("To before this request")
                            .on_disabled_hover_text("Stop what is running first.")
                            .clicked()
                        {
                            act = Some(Action::Undo(note.id));
                        }
                        ui.add_space(4.0);
                    }
                    let mut tool = |ui: &mut egui::Ui, icon, name: &str, action| {
                        if ui.add(kit::icon_button(icon, name)).clicked() {
                            act = Some(action);
                        }
                    };
                    if note.can_compare() && !note.changes.is_empty() {
                        tool(ui, Icon::EYE, "Compare", Action::Compare(note.id));
                    }
                    if note.anchored || !note.times.is_empty() {
                        tool(ui, Icon::MAP_PIN, "Show where", Action::Seek(note.id));
                    }
                    tool(
                        ui,
                        Icon::ARROW_CLOCKWISE,
                        "Use again",
                        Action::Reuse(note.id),
                    );
                    if note.local_frame().is_some() {
                        tool(
                            ui,
                            Icon::IMAGE,
                            "Circled picture",
                            Action::OpenFrame(note.id),
                        );
                    }
                    if note.state != State::Working {
                        let name = if note.state == State::Queued {
                            "Don't do it"
                        } else {
                            "Remove from the list"
                        };
                        tool(ui, Icon::TRASH, name, Action::Remove(note.id));
                    }
                });
                ui.add_space(6.0);
                ui.separator();
            });
        }
        act
    }
}
