use std::{borrow::Cow, time::Duration};

use veecut_engine::{agent::ModelCost, project::ItemBody};

use super::{
    AgentKind, AgentStatus, HashSet, Instant, ModelChoice, Project, Services, agent,
    custom_model_id, egui, usage_line,
};
use crate::{
    app::{AGENT_PROMPT_ID, NOTE_PROMPT_ID},
    theme::{BAD, BG_RAISED, CARD_RADIUS, LINE, TEXT_MUTED, WARN, primary},
};

pub(super) struct StepRow {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) detail: String,
    pub(super) start: Option<Instant>,
    pub(super) end: Option<Instant>,
    pub(super) ok: Option<bool>,
}

pub(super) fn record_step(steps: &mut std::collections::VecDeque<StepRow>, step: StepRow) {
    if let Some(current) = steps.iter_mut().rev().find(|row| row.id == step.id) {
        *current = step;
    } else {
        if steps.len() == 140 {
            steps.pop_front();
        }
        steps.push_back(step);
    }
}

pub(super) fn quiet_for(
    started: Instant,
    last_output: Option<Instant>,
    now: Instant,
    rendering: bool,
) -> Option<u64> {
    let seconds = now
        .saturating_duration_since(last_output.unwrap_or(started))
        .as_secs();
    (seconds >= if rendering { 300 } else { 180 }).then_some(seconds)
}

fn clock(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

pub(super) fn selected_items<'a>(
    project: &'a Project,
    selected: &HashSet<String>,
) -> Vec<agent::SelectedItem<'a>> {
    let mut targets = Vec::with_capacity(selected.len());
    if selected.is_empty() {
        return targets;
    }
    for track in &project.tracks {
        for item in &track.items {
            if !selected.contains(&item.id) {
                continue;
            }
            let label = if let Some(clip) = item.clip() {
                project
                    .asset(&clip.asset)
                    .and_then(|asset| asset.path.file_name())
                    .and_then(|name| name.to_str())
                    .unwrap_or(&clip.asset)
            } else {
                match &item.body {
                    ItemBody::Text(text) => &text.text,
                    ItemBody::Caption(caption) => caption
                        .words
                        .first()
                        .map_or("Caption", |word| word.text.as_str()),
                    _ => "Item",
                }
            };
            let label = label.lines().next().unwrap_or_default().trim();
            let label = label
                .char_indices()
                .nth(60)
                .map_or(label, |(end, _)| &label[..end]);
            targets.push(agent::SelectedItem {
                id: &item.id,
                track_id: &track.id,
                track: &track.name,
                label: if label.is_empty() { &item.id } else { label },
            });
        }
    }
    targets
}

fn model_label(choice: &ModelChoice) -> String {
    let badge: Cow<'_, str> = match choice.cost {
        ModelCost::Free => "FREE".into(),
        ModelCost::Local => "LOCAL".into(),
        ModelCost::Paid { input, output } => format!("PAID ${input}/${output}").into(),
        ModelCost::GoogleAiPro => "Google AI Pro".into(),
        ModelCost::Unknown => "COST UNKNOWN".into(),
    };
    format!("{} · {badge}", choice.name)
}

fn model_tooltip(choice: &ModelChoice) -> String {
    let mut tip = choice.id.clone();
    if choice.sees_pictures {
        tip.push_str("\nSees pictures");
    }
    if let ModelCost::Paid { input, output } = choice.cost {
        use std::fmt::Write as _;
        let _ = write!(
            tip,
            "\n${input} input / ${output} output per million tokens. Advertised rates, not your bill."
        );
    }
    if !choice.note.is_empty() {
        tip.push('\n');
        tip.push_str(&choice.note);
    }
    tip
}

impl Services {
    fn readiness(&self, kind: AgentKind) -> Option<&AgentStatus> {
        self.agents.iter().find(|status| status.kind == kind)
    }

    pub(crate) fn note_disabled_reason(&self, kind: AgentKind) -> Option<&str> {
        if self.agents_busy {
            return Some("Checking which agents are ready.");
        }
        match self.readiness(kind) {
            Some(status) if !status.can_run() => {
                Some(status.fix.as_deref().unwrap_or(&status.detail))
            }
            None => Some("No agent is ready. Open Agent to check again."),
            Some(_) => None,
        }
    }

    pub(super) fn send_disabled_reason(&self) -> Option<&str> {
        self.note_disabled_reason(self.agent).or_else(|| {
            self.prompt
                .trim()
                .is_empty()
                .then_some("Tell the agent what to change first.")
        })
    }

    fn quiet(&self, now: Instant, rendering: bool) -> Option<u64> {
        quiet_for(
            self.agent_started?,
            self.last_agent_output,
            now,
            rendering || self.transcript.rendering,
        )
    }

    fn activity_label(&self, now: Instant) -> String {
        let kind = self.transcript.kind.unwrap_or(self.agent).label();
        if let Some(start) = self.agent_started {
            let elapsed = clock(now.saturating_duration_since(start).as_secs());
            if self.last_agent_output.is_none() {
                format!("Starting {kind}… {elapsed}")
            } else if self.transcript.rendering {
                format!("{kind} is rendering {elapsed}")
            } else {
                format!("{kind} is working {elapsed}")
            }
        } else if self.transcript.failed || self.transcript.stopped {
            format!("{kind} stopped")
        } else if self.transcript.result.is_some() {
            "Waiting for you".into()
        } else {
            "Nothing running".into()
        }
    }

    pub fn agent_pill(&self, ui: &mut egui::Ui, rendering: bool) {
        let now = Instant::now();
        let quiet = self.quiet(now, rendering);
        let fill = if quiet.is_some() {
            WARN
        } else if self.transcript.failed {
            BAD
        } else {
            LINE
        };
        egui::Frame::new()
            .fill(BG_RAISED)
            .stroke(egui::Stroke::new(1.0, fill))
            .corner_radius(6)
            .inner_margin(egui::Margin::symmetric(8, 3))
            .show(ui, |ui| {
                let label = self.activity_label(now);
                let response = ui.label(egui::RichText::new(label).small().color(
                    if quiet.is_some() || self.transcript.failed {
                        fill
                    } else {
                        TEXT_MUTED
                    },
                ));
                if let Some(seconds) = quiet {
                    response.on_hover_text(format!(
                        "No news for {}. It may be stuck. Open Agent to stop it.",
                        clock(seconds)
                    ));
                } else if let Some(error) = self
                    .transcript
                    .result
                    .as_deref()
                    .filter(|_| self.transcript.failed)
                {
                    response.on_hover_text(error);
                }
            });
        if self.agent_busy {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
    }

    fn now_card(&self, ui: &mut egui::Ui, rendering: bool) {
        let now = Instant::now();
        let quiet = self.quiet(now, rendering);
        let border = if quiet.is_some() {
            WARN
        } else if self.transcript.failed {
            BAD
        } else {
            LINE
        };
        egui::Frame::new()
            .fill(BG_RAISED)
            .stroke(egui::Stroke::new(1.0, border))
            .corner_radius(CARD_RADIUS)
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if self.agent_busy {
                        ui.spinner();
                    }
                    ui.strong(self.activity_label(now));
                    if self.agent_busy
                        && ui
                            .button(if quiet.is_some() { "Stop it" } else { "Stop" })
                            .clicked()
                    {
                        self.stop_agent();
                    }
                });
                if let Some(seconds) = quiet {
                    ui.colored_label(
                        WARN,
                        format!("No news for {}. It may be stuck.", clock(seconds)),
                    );
                }
                if let Some(error) = self
                    .transcript
                    .result
                    .as_deref()
                    .filter(|_| self.transcript.failed)
                {
                    ui.colored_label(BAD, error);
                }
                if let Some(start) = self.agent_started {
                    ui.small(usage_line(
                        self.transcript.usage.as_ref(),
                        start.elapsed().as_secs_f64(),
                        self.transcript.kind,
                    ));
                } else if let Some(summary) = &self.transcript.summary {
                    ui.small(summary);
                }
            });
    }

    fn activity_ui(&self, ui: &mut egui::Ui) {
        if let Some(plan) = &self.transcript.plan {
            use agent::PlanState;
            let done = plan
                .iter()
                .filter(|item| item.state == PlanState::Done)
                .count();
            ui.horizontal_wrapped(|ui| {
                ui.strong("Plan");
                ui.small(format!("{done} of {} done", plan.len()));
            });
            for item in plan {
                ui.horizontal(|ui| {
                    let mut done = item.state == PlanState::Done;
                    ui.add_enabled(false, egui::Checkbox::without_text(&mut done));
                    ui.vertical(|ui| {
                        ui.label(&item.text);
                        match item.state {
                            PlanState::InProgress => {
                                ui.small("In progress");
                            }
                            PlanState::Cancelled => {
                                ui.small("Cancelled");
                            }
                            _ => {}
                        }
                    });
                });
            }
        }
        if self.agent_busy || !self.transcript.steps.is_empty() {
            ui.strong("Steps");
            egui::ScrollArea::vertical()
                .id_salt("agent_steps")
                .auto_shrink([false, true])
                .max_height(220.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    if self.transcript.steps.is_empty() {
                        ui.small("No steps reported yet.");
                    }
                    for step in &self.transcript.steps {
                        step.ui(ui, self.agent_busy);
                    }
                });
        }
    }

    fn scope_preview(
        &mut self,
        ui: &mut egui::Ui,
        width: f32,
        project: &Project,
        playhead: f64,
        selected: &HashSet<String>,
        toggle: bool,
    ) {
        let (summary, tip) = if self.anchor_agent {
            let time = agent::format_timecode(playhead, project.canvas.fps);
            let targets = selected_items(project, selected);
            let detail = if targets.is_empty() {
                format!("At {time}, no selected items.")
            } else {
                use std::fmt::Write as _;
                let mut text = format!("At {time}");
                for item in &targets {
                    let _ = write!(text, "\n{}: {} ({})", item.track, item.label, item.id);
                }
                text
            };
            let summary = match targets.as_slice() {
                [] => format!("At {time}"),
                [item] => format!("At {time} · {}", item.label),
                [item, ..] => format!("At {time} · {} +{}", item.label, targets.len() - 1),
            };
            (summary, detail)
        } else {
            (
                "Whole project".into(),
                "No specific moment or item will be sent.".into(),
            )
        };
        let summary = egui::RichText::new(summary).small().color(TEXT_MUTED);
        if toggle {
            let action = if self.anchor_agent {
                "Click to send notes about the whole project."
            } else {
                "Click to include the playhead and selected items."
            };
            if ui
                .add_sized(
                    [width, 18.0],
                    egui::Button::selectable(self.anchor_agent, summary).truncate(),
                )
                .on_hover_text(format!("{action}\n{tip}"))
                .clicked()
            {
                self.anchor_agent = !self.anchor_agent;
            }
        } else {
            ui.add_sized([width, 18.0], egui::Label::new(summary).truncate())
                .on_hover_text(tip);
        }
    }

    pub fn agent_composer(
        &mut self,
        ui: &mut egui::Ui,
        width: f32,
        project: &Project,
        playhead: f64,
        selected: &HashSet<String>,
    ) -> bool {
        ui.vertical(|ui| {
            let send = ui
                .horizontal(|ui| {
                    let field_width = (width - 57.0 - ui.spacing().item_spacing.x).max(24.0);
                    let edit = ui
                        .add_sized(
                            [field_width, ui.spacing().interact_size.y],
                            egui::TextEdit::singleline(&mut self.prompt)
                                .id(egui::Id::new(AGENT_PROMPT_ID))
                                .hint_text("Tell the agent what to change..."),
                        )
                        .on_hover_ui(|ui| {
                            let shortcut =
                                egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::K);
                            ui.label(format!(
                                "Focus the agent prompt ({})",
                                ui.ctx().format_shortcut(&shortcut)
                            ));
                        });
                    let enter =
                        edit.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    self.send_button(ui, false) || (enter && self.send_disabled_reason().is_none())
                })
                .inner;
            self.scope_preview(ui, width, project, playhead, selected, true);
            send
        })
        .inner
    }

    fn send_button(&self, ui: &mut egui::Ui, filled: bool) -> bool {
        let reason = self.send_disabled_reason();
        let label = if self.agent_busy { "Queue" } else { "Send" };
        let button = if filled {
            primary(label)
        } else {
            egui::Button::new(label)
        };
        let response = ui.add_enabled(reason.is_none(), button);
        match reason {
            Some(reason) => response.on_disabled_hover_text(reason).clicked(),
            None => response.clicked(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn agent_panel(
        &mut self,
        ui: &mut egui::Ui,
        project: &Project,
        playhead: f64,
        selected: &HashSet<String>,
        rendering: bool,
        notes: &crate::notes::Notes,
        draft: &mut crate::notes::Draft,
    ) -> (bool, Option<crate::notes::Action>) {
        self.now_card(ui, rendering);
        self.activity_ui(ui);
        let action = crate::notes::ui(ui, notes, project);
        if !self.transcript.note.is_empty() {
            egui::ScrollArea::vertical()
                .id_salt("agent_conversation")
                .auto_shrink([false, true])
                .max_height(140.0)
                .show(ui, |ui| {
                    if !self.transcript.answer.is_empty() {
                        ui.strong("Latest reply");
                        ui.label(&self.transcript.answer);
                    }
                    egui::CollapsingHeader::new("Details")
                        .id_salt("agent_raw_log")
                        .show(ui, |ui| {
                            for line in &self.transcript.log {
                                ui.monospace(line);
                            }
                        });
                });
        }
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled_ui(!self.agent_busy, |ui| {
                egui::ComboBox::from_id_salt("agent_kind")
                    .selected_text(self.agent.label())
                    .show_ui(ui, |ui| {
                        for status in &self.agents {
                            ui.selectable_value(&mut self.agent, status.kind, status.kind.label());
                        }
                    });
                if ui
                    .add_enabled(!self.agents_busy, egui::Button::new("Check again"))
                    .on_disabled_hover_text("Checking which agents are ready.")
                    .clicked()
                {
                    self.refresh_agents();
                }
            });
            if self.agents_busy {
                ui.spinner();
            }
        });
        let status = self.readiness(self.agent);
        let custom_command = status.is_some_and(|status| status.command_override);
        if let Some(status) = status.filter(|status| status.fix.is_some() || !status.can_run()) {
            ui.label(status.fix.as_deref().unwrap_or(&status.detail));
        }
        self.pick_ui(ui, custom_command);
        if draft.at.is_none() {
            ui.checkbox(&mut self.anchor_agent, "At playhead")
                .on_hover_text("Include this time and the selected items with your note.");
            self.scope_preview(ui, ui.available_width(), project, playhead, selected, false);
        }
        draft.ui(ui);
        let response = ui.add(
            egui::TextEdit::multiline(&mut self.prompt)
                .id(egui::Id::new(NOTE_PROMPT_ID))
                .desired_rows(3)
                .desired_width(f32::INFINITY)
                .hint_text("Tell the agent what to change..."),
        );
        if response.gained_focus() {
            response.scroll_to_me(Some(egui::Align::BOTTOM));
        }
        (self.send_button(ui, true), action)
    }

    fn pick_ui(&mut self, ui: &mut egui::Ui, custom_command: bool) {
        let kind = self.agent;
        let before = self.picks.get(kind);
        let default_model = kind.default_model();
        let mut selection = before.clone();
        let models = self.models.get(&kind).map_or(&[][..], Vec::as_slice);
        let selected_id = selection.model.as_deref().or(default_model);
        let selected = selected_id.and_then(|id| models.iter().find(|choice| choice.id == id));
        let selected_label = selected.map_or_else(
            || {
                if selected_id.is_some() {
                    "Custom model · COST UNKNOWN".into()
                } else {
                    "Agent default · COST UNKNOWN".into()
                }
            },
            model_label,
        );
        let tip = selected.map_or_else(
            || selected_id.unwrap_or("Set by the agent").into(),
            model_tooltip,
        );
        if custom_command {
            ui.small("The custom command chooses its own model and effort.");
            return;
        }
        ui.add_enabled_ui(!self.agent_busy, |ui| {
            let width = ui.available_width();
            ui.label("Model");
            egui::ComboBox::from_id_salt("agent_model")
                .width(width)
                .truncate()
                .selected_text(selected_label)
                .show_ui(ui, |ui| {
                    if default_model.is_none() {
                        ui.selectable_value(
                            &mut selection.model,
                            None,
                            "Agent default · COST UNKNOWN",
                        );
                    }
                    for choice in models {
                        let mut label = model_label(choice);
                        if choice.sees_pictures {
                            label.push_str(" · Sees pictures");
                        }
                        let current = selection.model.as_deref().or(default_model);
                        if ui
                            .selectable_label(current == Some(choice.id.as_str()), label)
                            .on_hover_text(model_tooltip(choice))
                            .clicked()
                        {
                            selection.model = Some(choice.id.clone());
                        }
                    }
                })
                .response
                .on_hover_text(tip);
            egui::CollapsingHeader::new("Advanced").show(ui, |ui| {
                ui.label("Custom model id");
                ui.horizontal(|ui| {
                    let edit = ui.add(
                        egui::TextEdit::singleline(&mut self.custom_model)
                            .desired_width((width - 64.0).max(20.0)),
                    );
                    let enter =
                        edit.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                    if ui.button("Use").clicked() || enter {
                        match custom_model_id(&self.custom_model) {
                            Ok(id) => {
                                selection.model = Some(id);
                                self.custom_model.clear();
                                self.custom_error = None;
                            }
                            Err(error) => self.custom_error = Some(error),
                        }
                    }
                });
                if let Some(error) = self.custom_error {
                    ui.colored_label(BAD, error);
                }
                if let Some(error) = self.model_errors.get(&kind) {
                    ui.small(format!("Showing built-in models only: {error}"));
                }
            });
            let efforts = agent::efforts(kind, selection.model.as_deref());
            if !efforts.is_empty() {
                ui.horizontal(|ui| {
                    ui.label("Effort");
                    egui::ComboBox::from_id_salt("agent_effort")
                        .width(110.0)
                        .selected_text(selection.effort.as_deref().unwrap_or("Agent default"))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut selection.effort, None, "Agent default");
                            for choice in &efforts {
                                let label =
                                    egui::RichText::new(format!("{} · {}", choice.id, choice.note));
                                let label = if choice.id == agent::ULTRACODE {
                                    label.color(WARN)
                                } else {
                                    label
                                };
                                ui.selectable_value(
                                    &mut selection.effort,
                                    Some(choice.id.into()),
                                    label,
                                );
                            }
                        });
                });
                if let Some(choice) = efforts.iter().find(|choice| {
                    choice.id == agent::ULTRACODE && selection.effort.as_deref() == Some(choice.id)
                }) {
                    ui.colored_label(WARN, choice.note);
                }
            }
        });
        if selection != before {
            self.picks.set(kind, selection);
            if let Err(error) = self.picks.save(kind) {
                self.notice = Some((
                    format!("Could not save {} choice: {error:#}", kind.label()),
                    true,
                ));
            }
        }
    }
}

impl StepRow {
    fn ui(&self, ui: &mut egui::Ui, running: bool) {
        let elapsed = self.start.map(|start| {
            self.end
                .unwrap_or_else(Instant::now)
                .saturating_duration_since(start)
        });
        let failed = self.ok == Some(false);
        let mut heading = if failed {
            format!("Failed: {}", self.label)
        } else {
            self.label.clone()
        };
        if self.end.is_none() && !running {
            heading.push_str(" (interrupted)");
        } else if let Some(elapsed) = elapsed {
            use std::fmt::Write as _;
            let _ = write!(heading, " · {:.1} s", elapsed.as_secs_f64());
        }
        let heading = if failed {
            egui::RichText::new(heading).color(BAD)
        } else {
            heading.into()
        };
        egui::CollapsingHeader::new(heading)
            .id_salt((&self.id, self.start.or(self.end)))
            .show(ui, |ui| {
                if !self.detail.is_empty() {
                    ui.add(egui::Label::new(&self.detail).wrap().selectable(true));
                }
            });
        if failed {
            let mut lines = self.detail.lines();
            let error = lines
                .clone()
                .find(|line| line.trim_start().starts_with("Error:"))
                .or_else(|| lines.find(|line| !line.trim().is_empty()))
                .unwrap_or("The agent reported that this step failed.");
            ui.colored_label(BAD, error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[test]
    fn step_feed_updates_rows_in_place_and_keeps_only_the_last_140() {
        let row = |index: usize, ok| StepRow {
            id: index.to_string(),
            label: "Read a file".into(),
            detail: String::new(),
            start: None,
            end: None,
            ok,
        };
        let mut steps = VecDeque::new();
        for index in 0..145 {
            record_step(&mut steps, row(index, None));
        }
        record_step(&mut steps, row(50, Some(false)));
        assert_eq!(steps.len(), 140);
        assert_eq!(steps[0].id, "5");
        assert_eq!(steps[45].ok, Some(false));
        assert_eq!(steps[139].id, "144");
    }

    #[test]
    fn antigravity_picker_labels_free_and_subscription_models() {
        let models = agent::known_models(AgentKind::Antigravity);
        assert_eq!(models[0].id, "gemini-4-hydrogen-medium");
        assert!(model_label(&models[0]).ends_with(" · FREE"));
        assert!(model_tooltip(&models[0]).contains("free Google account, weekly limit"));
        let paid = models
            .iter()
            .find(|m| m.id == "gemini-4-neon-medium")
            .unwrap();
        assert!(model_label(paid).ends_with(" · Google AI Pro"));
    }
}
