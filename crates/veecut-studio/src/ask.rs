//! The prompt box under the picture: say what should change, see how far it is, look at what
//! came of it and take it back. At rest it is one line; with the keyboard it opens upward over
//! the picture. `notes.rs` keeps the requests, `note_flow.rs` brings them to the agent and back,
//! `agent_panel.rs` says who works and how.
use super::*;
use crate::{
    icons::{self, Icon},
    kit,
    notes::State,
};

const REST: f32 = 48.0;
/// The row over it, while something runs or has just ended.
const ROW: f32 = 46.0;
const GAP: f32 = 6.0;
const WIDTH: f32 = 630.0;

#[derive(Default)]
pub(super) struct Ask {
    /// Everything it has shows, over the picture.
    open: bool,
    /// The field takes the keyboard in the next frame.
    focus: bool,
    /// What had the keyboard before the field did. Escape gives it back.
    before: Option<egui::Id>,
    /// The request whose circle shows on the picture.
    pub(super) shown: Option<u64>,
    /// The last thing an agent or another program changed, until it is closed, or an edit made
    /// here takes its marks off the timeline.
    pub(super) change: Option<Change>,
    /// The request that failed last, until it is closed or something else is sent.
    pub(super) failed: Option<u64>,
    /// Something was sent before any agent was connected.
    pub(super) needs_agent: bool,
    /// The panels its buttons open.
    who: bool,
    history: bool,
    run: bool,
}

pub(super) struct Change {
    pub title: String,
    pub detail: String,
    /// The finished request Undo would take back.
    pub note: Option<u64>,
}

/// The field the words go in.
pub(super) fn note_field() -> egui::Id {
    egui::Id::unique("ask_words")
}

/// The row over the box: the first of these that is so.
enum Row {
    Working,
    /// VeeCut itself is busy: exporting, fetching, copying.
    Busy(String),
    Changed,
    Failed(u64),
    Waiting(usize),
    NoAgent,
}

enum Act {
    Stop,
    ShowExport,
    Show(f64),
    Note(notes::Action),
    Connect,
    Close,
}

impl Ask {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    /// Opens it without the keyboard, to show what is waiting in it.
    pub(super) fn show(&mut self) {
        self.open = true;
    }

    /// Opens it with the cursor in it.
    pub(super) fn edit(&mut self) {
        self.open = true;
        self.focus = true;
    }

    /// Whether one of its panels is open.
    pub(super) fn panel_open(&self) -> bool {
        self.who || self.history || self.run
    }

    /// Folds the box and gives the keyboard back. What was typed stays. False when there was
    /// nothing to leave.
    pub(super) fn leave(&mut self, ctx: &egui::Context) -> bool {
        let field = note_field();
        // egui may take the focus away before anything here hears the key.
        let here =
            ctx.memory(|memory| memory.has_focus(field) || memory.had_focus_last_frame(field));
        if !self.open && !here {
            return false;
        }
        self.open = false;
        let before = self.before.take();
        ctx.memory_mut(|memory| {
            memory.surrender_focus(field);
            if let Some(id) = before {
                memory.request_focus(id);
            }
        });
        true
    }
}

impl Studio {
    /// Opens the box with the cursor in it. Escape goes back to what had it.
    pub(super) fn open_ask(&mut self, ctx: &egui::Context) {
        self.expanded_preview = false;
        let focused = ctx.memory(|memory| memory.focused());
        if focused != Some(note_field()) {
            self.ask.before = focused;
        }
        self.ask.edit();
        ctx.request_repaint();
    }

    /// What an agent or another program changed shows over the box.
    pub(super) fn post_change(&mut self, title: String, detail: String, note: Option<u64>) {
        self.ask.change = Some(Change {
            title,
            detail,
            note,
        });
    }

    /// The room the box keeps at the bottom of the player.
    pub(super) fn ask_height(&self) -> f32 {
        REST + self.ask_row().map_or(0.0, |_| ROW + GAP)
    }

    fn ask_row(&self) -> Option<Row> {
        let waiting = || {
            let queued = self.notes.rows.iter();
            queued.filter(|note| note.state == State::Queued).count()
        };
        if self.services.agent_busy {
            Some(Row::Working)
        } else if let Some(line) = self.work_line() {
            Some(Row::Busy(line))
        } else if self.ask.needs_agent && self.services.agent.is_none() {
            Some(Row::NoAgent)
        } else if self.ask.change.is_some() {
            Some(Row::Changed)
        } else if let Some(id) = self.ask.failed.filter(|id| self.notes.get(*id).is_some()) {
            Some(Row::Failed(id))
        } else if self.notes.paused && waiting() > 0 {
            Some(Row::Waiting(waiting()))
        } else {
            None
        }
    }

    /// What VeeCut itself is doing, in a few words.
    pub(super) fn work_line(&self) -> Option<String> {
        if let Some(work) = &self.doc_work {
            Some(work.progress.clone())
        } else if self.start.working() && self.document.is_some() {
            Some("Making the other video's first cut".into())
        } else if self.export.running {
            Some(self.export.status())
        } else {
            None
        }
    }

    /// Draws the box in `slot`, the room it asked for with [`Self::ask_height`].
    pub(super) fn ask_box(&mut self, ui: &mut egui::Ui, slot: egui::Rect) {
        let ctx = ui.ctx().clone();
        let width = slot.width().min(WIDTH);
        let slot = egui::Rect::from_center_size(slot.center(), egui::vec2(width, slot.height()));
        if let Some(row) = self.ask_row() {
            let rect = slot.with_max_y(slot.top() + ROW);
            let mut ui = ui.new_child(egui::UiBuilder::new().id_salt("ask_row").max_rect(rect));
            if let Some(act) = self.ask_row_ui(&mut ui, row) {
                self.ask_act(act, &ctx);
            }
        }
        if self.ask.focus {
            self.ask.focus = false;
            ctx.memory_mut(|memory| memory.request_focus(note_field()));
        }
        let mut send = false;
        let height = egui::Id::unique("ask_height");
        let area = egui::Area::new(egui::Id::unique("ask"))
            .kind(egui::UiKind::Popup)
            .order(egui::Order::Middle)
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(slot.left_bottom())
            .show(&ctx, |ui| {
                let typing = ui.memory(|memory| memory.has_focus(note_field()));
                if typing && !self.ask.open {
                    self.ask.open = true;
                }
                let edge = if typing {
                    theme::RING
                } else {
                    egui::Stroke::new(1.0, theme::LINE_STRONG)
                };
                let mut frame = egui::Frame::new()
                    .fill(theme::BG_FLOAT)
                    .corner_radius(14)
                    .stroke(edge)
                    .inner_margin(egui::Margin::same(9) - egui::Margin::same(edge.width as i8));
                if self.ask.open {
                    frame = frame.shadow(ui.visuals().popup_shadow);
                }
                frame.show(ui, |ui| {
                    ui.set_width(ui.available_width().min(width - 18.0));
                    ui.set_min_width(width - 18.0);
                    send = if self.ask.open {
                        self.ask_open(ui)
                    } else {
                        self.ask_rest(ui)
                    };
                });
            });
        // It is placed by its lower edge from the height it had, so a new height is drawn again.
        let now = area.response.rect.height();
        if ctx.data(|data| data.get_temp::<f32>(height)) != Some(now) {
            ctx.data_mut(|data| data.insert_temp(height, now));
            ctx.request_discard("the prompt box changed height");
        }
        if send {
            self.run_agent(&ctx);
        }
        let elsewhere = ctx.input(|input| {
            let at = input.pointer.interact_pos();
            input.pointer.any_pressed() && at.is_some_and(|at| !area.response.rect.contains(at))
        });
        if elsewhere && !self.ask.panel_open() && !egui::Popup::is_any_open(&ctx) {
            self.ask.open = false;
            self.ask.before = None;
        }
    }

    /// One line: the hint or what was typed, and Send.
    fn ask_rest(&mut self, ui: &mut egui::Ui) -> bool {
        let mut send = false;
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), REST - 18.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                bubble(ui);
                if let Some(at) = self.note_draft.at {
                    let pin = Icon::MAP_PIN.tint(theme::ACCENT);
                    let at = crate::timeline::fine_clock(at);
                    if ui.add(kit::chip((pin, at))).clicked() {
                        self.open_ask(ui.ctx());
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    send = self.send_button(ui);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.services.prompt)
                            .id(note_field())
                            .frame(egui::Frame::new())
                            .align(egui::Align2::LEFT_CENTER)
                            .desired_width(f32::INFINITY)
                            .hint_text("What should change?"),
                    );
                });
            },
        );
        send
    }

    /// What it is about, the words, who does it, and Send.
    fn ask_open(&mut self, ui: &mut egui::Ui) -> bool {
        self.ask_examples(ui);
        if self.note_draft.at.is_some() {
            self.note_draft.section_header(ui, false);
            if self.note_draft.section.is_none() {
                self.note_draft.ui(ui);
            }
            ui.add_space(2.0);
        }
        // Enter sends; Shift+Enter is a new line.
        let mut send = ui.memory(|memory| memory.has_focus(note_field()))
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        ui.horizontal_top(|ui| {
            bubble(ui);
            egui::ScrollArea::vertical()
                .id_salt("ask_field")
                .max_height(104.0)
                .show(ui, |ui| {
                    let line =
                        egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, egui::Key::Enter);
                    let field = ui.add(
                        egui::TextEdit::multiline(&mut self.services.prompt)
                            .id(note_field())
                            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 6)))
                            .desired_rows(1)
                            .desired_width(f32::INFINITY)
                            .return_key(line)
                            .hint_text("What should change?"),
                    );
                    if field.changed() {
                        self.ask.needs_agent = false;
                    }
                });
        });
        if let Some(kind) = self.services.agent
            && let Some(warning) = self.services.agent_warning(kind)
        {
            let warning = egui::RichText::new(warning).small().color(theme::WARN);
            ui.add(egui::Label::new(warning).wrap());
        }
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 30.0),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                send |= self.send_button(ui);
                self.ask_history(ui);
                self.ask_who(ui);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    self.point_tool(ui);
                    if self.note_draft.at.is_none()
                        && let Some(doc) = &self.document
                    {
                        self.services
                            .scope_ui(ui, &doc.project, self.playhead, &self.selection);
                    }
                });
            },
        );
        send
    }

    /// A few things to ask, until the first one was sent.
    fn ask_examples(&mut self, ui: &mut egui::Ui) {
        let Some(kind) = self.services.agent else {
            return;
        };
        let new = self.notes.rows.is_empty() && self.note_draft.at.is_none();
        if !new || !self.services.prompt.trim().is_empty() {
            return;
        }
        ui.small(egui::RichText::new(format!("With {}", kind.label())).color(theme::TEXT_MUTED));
        ui.spacing_mut().item_spacing.y = 2.0;
        for words in notes::EXAMPLE_PROMPTS {
            let icon = Icon::LIGHTNING.tint(theme::ACCENT);
            if kit::menu_row(ui, icon, words, "").clicked() {
                self.services.prompt = words.to_owned();
                self.ask.focus = true;
            }
        }
        ui.add_space(4.0);
    }

    fn send_button(&mut self, ui: &mut egui::Ui) -> bool {
        let name = if self.services.agent_busy {
            "Send next"
        } else {
            "Send"
        };
        let ready = !self.services.prompt.trim().is_empty();
        let keys = if ready { "↩" } else { "" };
        let send = ui.add_enabled(ready, kit::primary_icon(Icon::ARROW_UP, name));
        kit::tip(send, name, keys).clicked()
    }

    /// Who takes the request, with their model and effort.
    fn ask_who(&mut self, ui: &mut egui::Ui) {
        let Some(kind) = self.services.agent else {
            return;
        };
        let caret = Icon::CARET_DOWN.size(12.0);
        let who = ui.add(kit::quiet((kind.label(), caret)));
        if who.clicked() {
            self.ask.who = !self.ask.who;
        }
        kit::popover(&who, &mut self.ask.who, 280.0, |ui| {
            self.services.who_ui(ui, kind);
        });
    }

    fn ask_history(&mut self, ui: &mut egui::Ui) {
        if self.notes.rows.is_empty() {
            return;
        }
        let icon = Icon::CLOCK_COUNTER_CLOCKWISE;
        let button = ui.add(kit::tool(icon, "Earlier requests").on(self.ask.history));
        if button.clicked() {
            self.ask.history = !self.ask.history;
        }
        let Some(doc) = &self.document else { return };
        let (notes, services) = (&mut self.notes, &self.services);
        let act = kit::popover(&button, &mut self.ask.history, 330.0, |ui| {
            services.history_ui(ui, notes, &doc.project, doc.revision)
        });
        if let Some(Some(act)) = act {
            self.note_action(act);
        }
    }

    fn ask_row_ui(&mut self, ui: &mut egui::Ui, row: Row) -> Option<Act> {
        let mut act = None;
        let words = ui.available_width() >= 440.0;
        let press = |ui: &mut egui::Ui, icon: Icon, name: &str| {
            if words {
                ui.add(kit::quiet((icon, name))).clicked()
            } else {
                ui.add(kit::icon_button(icon, name)).clicked()
            }
        };
        let frame = egui::Frame::new()
            .fill(theme::BG_FLOAT)
            .stroke(egui::Stroke::new(1.0, theme::LINE_STRONG))
            .corner_radius(12)
            .inner_margin(egui::Margin::symmetric(11, 0));
        frame.show(ui, |ui| {
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), ROW - 2.0),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let (mut icon, mut title, mut detail) = (None, String::new(), String::new());
                    let mut color = theme::TEXT_MUTED;
                    match &row {
                        Row::Working => {
                            if press(ui, Icon::STOP, "Stop") {
                                act = Some(Act::Stop);
                            }
                            self.run_button(ui);
                            let run = self.services.run_line(self.export.running);
                            title = run.title;
                            detail = run.detail;
                            if run.quiet {
                                color = theme::WARN;
                            }
                        }
                        Row::Busy(line) => {
                            if self.export.running && press(ui, Icon::EYE, "Show") {
                                act = Some(Act::ShowExport);
                            }
                            title = line.clone();
                        }
                        Row::Changed => {
                            let Some(change) = &self.ask.change else {
                                return;
                            };
                            title.clone_from(&change.title);
                            detail.clone_from(&change.detail);
                            icon = Some(Icon::CHECK_CIRCLE.tint(theme::OK));
                            if ui.add(kit::icon_button(Icon::X, "Close")).clicked() {
                                act = Some(Act::Close);
                            }
                            let note = change.note;
                            let doc = self.document.as_ref();
                            if let Some(id) = note
                                && press(ui, Icon::ARROW_U_UP_LEFT, "Undo")
                            {
                                act = Some(Act::Note(notes::Action::Undo(id)));
                            }
                            let compare = note.and_then(|id| self.notes.get(id));
                            if let Some(note) = compare.filter(|note| note.can_compare())
                                && press(ui, Icon::SQUARES_FOUR, "Compare")
                            {
                                act = Some(Act::Note(notes::Action::Compare(note.id)));
                            }
                            let first =
                                doc.and_then(|doc| self.timeline.first_change(&doc.project));
                            if let Some(at) = first
                                && press(ui, Icon::EYE, "Show")
                            {
                                act = Some(Act::Show(at));
                            }
                            if note.is_some() {
                                self.run_button(ui);
                            }
                        }
                        Row::Failed(id) => {
                            if ui.add(kit::icon_button(Icon::X, "Close")).clicked() {
                                act = Some(Act::Close);
                            }
                            if let Some(kind) = self.send_again(ui, words) {
                                act = Some(Act::Note(notes::Action::SendAgain(*id, kind)));
                            }
                            self.run_button(ui);
                            let Some(note) = self.notes.get(*id) else {
                                return;
                            };
                            icon = Some(Icon::WARNING_CIRCLE.tint(theme::BAD));
                            title = format!("{} stopped", note.agent.label());
                            detail = note.message.clone().unwrap_or_default();
                        }
                        Row::Waiting(count) => {
                            if ui.add(kit::filled("Send now")).clicked() {
                                act = Some(Act::Note(notes::Action::Resume));
                            }
                            icon = Some(Icon::PAUSE.tint(theme::WARN));
                            title = match count {
                                1 => "1 request is waiting".into(),
                                count => format!("{count} requests are waiting"),
                            };
                        }
                        Row::NoAgent => {
                            if ui.add(kit::icon_button(Icon::X, "Close")).clicked() {
                                act = Some(Act::Close);
                            }
                            if ui.add(kit::filled("Connect")).clicked() {
                                act = Some(Act::Connect);
                            }
                            icon = Some(Icon::ROBOT.tint(theme::ACCENT));
                            title = "This one needs an AI agent".into();
                        }
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if let Some(icon) = icon {
                            let size = egui::Vec2::splat(20.0);
                            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                            icon.size(icons::TOOLBAR).filled(true).paint(
                                ui.painter(),
                                rect.center(),
                                color,
                            );
                        } else {
                            theme::busy(ui);
                        }
                        kit::two_lines(ui, &title, &detail, color);
                    });
                },
            );
        });
        act
    }

    /// What the last or running request did, step by step.
    fn run_button(&mut self, ui: &mut egui::Ui) {
        if !self.services.has_run() {
            return;
        }
        let button = ui.add(kit::icon_button(Icon::LIST_CHECKS, "Steps").on(self.ask.run));
        if button.clicked() {
            self.ask.run = !self.ask.run;
        }
        kit::popover(&button, &mut self.ask.run, 340.0, |ui| {
            self.services.run_ui(ui);
        });
    }

    /// Send again, to whichever agent can run.
    fn send_again(
        &self,
        ui: &mut egui::Ui,
        words: bool,
    ) -> Option<veecut_engine::agent::AgentKind> {
        let able: Vec<_> = self.services.able_agents().collect();
        if able.is_empty() {
            return None;
        }
        let icon = Icon::ARROWS_CLOCKWISE;
        let button = if words {
            ui.add(kit::quiet((icon, "Send again")))
        } else {
            ui.add(kit::icon_button(icon, "Send again"))
        };
        if let [kind] = able[..] {
            return button.clicked().then_some(kind);
        }
        kit::menu(&button, |ui| {
            able.into_iter()
                .find(|kind| kit::menu_row(ui, Icon::ROBOT, kind.label(), "").clicked())
        })
        .flatten()
    }

    fn ask_act(&mut self, act: Act, ctx: &egui::Context) {
        match act {
            Act::Stop => self.services.stop_agent(),
            Act::ShowExport => self.open_export(),
            Act::Show(at) => self.seek(at),
            Act::Note(action) => {
                if matches!(action, notes::Action::SendAgain(..)) {
                    self.ask.failed = None;
                }
                self.note_action(action);
            }
            Act::Connect => {
                self.ask.needs_agent = false;
                self.services.open_connections(None);
            }
            Act::Close => {
                self.ask.change = None;
                self.ask.failed = None;
                self.ask.needs_agent = false;
                ctx.request_repaint();
            }
        }
    }
}

fn bubble(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(24.0, 28.0), egui::Sense::hover());
    let icon = Icon::CHAT_CIRCLE_DOTS.size(icons::TAB);
    icon.paint(ui.painter(), rect.center(), theme::ACCENT);
}
