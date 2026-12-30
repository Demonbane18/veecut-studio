//! The prompt box under the picture: say what should change, see how far it is, look at what came
//! of it and take it back. At rest it is one line with the best next steps; with the keyboard it
//! opens upward over the picture. What VeeCut can do itself it does at once, free and without an
//! agent; everything else goes to the connected one.
//!
//! In `ask/`: `mind.rs` finds the next steps and what words mean, `orders.rs` does what a button of
//! the window does, `list.rs` is the list over the field, `row.rs` says what is going on, `history.rs` has the earlier requests and `voice.rs` the
//! microphone. `notes.rs` keeps the requests, `note_flow.rs` runs them and takes them back, and
//! `agent_panel.rs` says which agent works and how.
use veecut_engine::actions::{self, Group};

use super::*;
use crate::{
    icons::{self, Icon},
    kit,
    notes::{Thing, What},
};

#[path = "ask/history.rs"]
mod history;
#[path = "ask/list.rs"]
mod list;
#[path = "ask/mind.rs"]
pub(super) mod mind;
#[path = "ask/orders.rs"]
pub(super) mod orders;
#[path = "ask/row.rs"]
mod row;
#[cfg(all(test, unix))]
#[path = "ask/tests.rs"]
mod tests;
#[path = "ask/voice.rs"]
mod voice;

pub(super) use row::{Change, Says};

const REST: f32 = 48.0;
const GAP: f32 = 6.0;
const WIDTH: f32 = 630.0;

/// Something a request left to check.
pub(super) struct Finding {
    pub words: String,
    /// The request.
    pub note: u64,
}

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
    /// What the row over the box says, until it is closed or something else is asked.
    pub(super) says: Option<Says>,
    pub(super) mind: mind::Mind,
    /// The request VeeCut is doing itself.
    pub(super) run: Option<note_flow::Run>,
    /// Send was pressed. It goes out as soon as the words are understood.
    pub(super) sending: bool,
    /// The items the words are about: the selection as it was when the first letter was typed.
    /// Until then the request follows the selection.
    pub(super) scope: Option<Vec<String>>,
    /// The person took the selection off: the request is about the whole video.
    pub(super) whole: bool,
    /// Where in the words the name of the next thing goes that is pointed at.
    pub(super) gap: Option<usize>,
    /// While Point is on, what was selected and where the playhead was.
    pub(super) pointing: Option<note_flow::Pointing>,
    /// What kind of edit was done last: the next steps go on with it.
    pub(super) last: Option<Group>,
    /// What VeeCut found to check in this session, besides the notes of the first cut. Read them
    /// with `open_findings`: some are settled since, or their request was taken back.
    pub(super) findings: Vec<Finding>,
    /// Somebody chose to go on waiting for an agent that says nothing.
    pub(super) patient: Option<Instant>,
    /// The person said yes to the speech model this request needs.
    pub(super) may_download: Option<u64>,
    /// What to do once this request is done: "cut the pauses and export it".
    pub(super) then: Option<(u64, orders::Order)>,
    list: list::List,
    voice: voice::Voice,
    /// Where the microphone records to.
    folder: Option<tempfile::TempDir>,
    /// It was too narrow for words on the buttons of the row.
    narrow: bool,
    /// How many next steps the list shows.
    rows: usize,
    /// What its buttons open.
    who: bool,
    circle: bool,
    pub(super) history: bool,
    steps: bool,
}

/// The field the words go in.
pub(super) fn note_field() -> egui::Id {
    egui::Id::unique("ask_words")
}

enum Act {
    Run(row::Act),
    Forget(u32),
    WholeVideo,
    Send,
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
        self.show();
        self.focus = true;
    }

    /// Whether one of its panels is open.
    pub(super) fn panel_open(&self) -> bool {
        self.who || self.circle || self.steps
    }

    /// Folds the box and gives the keyboard back. What was typed stays. An open list goes first.
    /// False when there was nothing to leave.
    pub(super) fn leave(&mut self, ctx: &egui::Context) -> bool {
        let field = note_field();
        // egui may take the focus away before anything here hears the key.
        let here =
            ctx.memory(|memory| memory.has_focus(field) || memory.had_focus_last_frame(field));
        if self.history {
            self.history = false;
            return true;
        }
        if !self.open && !here {
            return false;
        }
        if here && self.list.fold() {
            ctx.memory_mut(|memory| memory.request_focus(field));
            return true;
        }
        self.close(ctx);
        true
    }

    /// Folds the box, list and all, and gives the keyboard back.
    pub(super) fn close(&mut self, ctx: &egui::Context) {
        self.fold();
        let before = self.before.take();
        ctx.memory_mut(|memory| {
            memory.surrender_focus(note_field());
            if let Some(id) = before {
                memory.request_focus(id);
            }
        });
    }

    /// Folds the box and its list. What it says of words nobody sent goes with them.
    fn fold(&mut self) {
        self.open = false;
        self.list = list::List::default();
        if self.about_words() {
            self.says = None;
        }
    }

    /// What it says is an answer to words that wait in the box.
    fn about_words(&self) -> bool {
        matches!(
            self.says,
            Some(Says::NeedsAgent | Says::Ideas | Says::Which(_))
        )
    }

    /// An edit was made here. What a request did stays on show, with the way back; what another
    /// program did is old news.
    pub(super) fn edited(&mut self) {
        if matches!(&self.says, Some(Says::Did(change)) if change.note.is_none())
            || matches!(self.says, Some(Says::GoBack(..)))
        {
            self.says = None;
        }
    }

    /// Everything a picture of it shows is there.
    pub(super) fn ready(&self) -> bool {
        self.mind.ready() && !self.sending && self.run.is_none()
    }

    /// The words and what they point at went out, or were taken away.
    pub(super) fn emptied(&mut self) {
        (self.scope, self.whole, self.gap, self.sending) = (None, false, None, false);
        self.list = list::List::default();
    }
}

/// Where the cursor is in the words, in letters.
fn cursor(ctx: &egui::Context) -> Option<usize> {
    let state = egui::TextEdit::load_state(ctx, note_field())?;
    Some(state.cursor.char_range()?.primary.index.0)
}

pub(super) fn set_cursor(ctx: &egui::Context, at: usize) {
    let mut state = egui::TextEdit::load_state(ctx, note_field()).unwrap_or_default();
    let at = egui::text::CCursor::new(at);
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::one(at)));
    egui::TextEdit::store_state(ctx, note_field(), state);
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

    /// Opens the box with the list of everything VeeCut can do itself.
    pub(super) fn open_actions(&mut self, ctx: &egui::Context) {
        self.open_ask(ctx);
        self.ask.list.show_all();
    }

    /// Puts words in the box, ready to send or to finish.
    pub(super) fn fill_ask(&mut self, words: String, ctx: &egui::Context) {
        let end = words.chars().count();
        self.services.prompt = words;
        self.open_ask(ctx);
        set_cursor(ctx, end);
    }

    /// The items the request is about, in the order of the timeline: what is selected, unless the
    /// person took that off or already named it.
    pub(super) fn scope_items(&self) -> Vec<String> {
        let Some(doc) = &self.document else {
            return Vec::new();
        };
        if self.ask.whole || self.note_draft.section.is_some() {
            return Vec::new();
        }
        let named = self.note_draft.items();
        let mut items: Vec<String> = match &self.ask.scope {
            Some(items) => items.clone(),
            None if self.selection.is_empty() => return Vec::new(),
            None => {
                let shown = doc.project.tracks.iter().filter(|track| !track.hidden);
                let ids = shown.flat_map(|track| &track.items).map(|item| &item.id);
                ids.filter(|id| self.selection.contains(*id))
                    .cloned()
                    .collect()
            }
        };
        items.retain(|id| !named.contains(id) && doc.project.find(id).is_some());
        items
    }

    /// The room the box keeps at the bottom of the player. What it says while somebody types lies
    /// over the picture, like its list: the picture must not jump then.
    pub(super) fn ask_height(&self) -> f32 {
        let typing = self.ask.open && self.ask.about_words();
        let row = self.row_height().filter(|_| !typing);
        REST + row.map_or(0.0, |row| row + GAP)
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
        self.ask.narrow = width < 480.0;
        // Most of the picture stays in sight above the list, which begins over the open box.
        let room = slot.bottom() - 80.0 - (ctx.content_rect().top() + 46.0);
        self.ask.rows = ((room * 0.45 / list::ROW) as usize).clamp(2, 4);
        let slot = egui::Rect::from_center_size(slot.center(), egui::vec2(width, slot.height()));
        let mut act = None;
        if self.ask.focus {
            self.ask.focus = false;
            ctx.memory_mut(|memory| memory.request_focus(note_field()));
        }
        let choices = self.ask.open.then(|| self.choices(&ctx));
        let picked = choices
            .as_ref()
            .and_then(|choices| self.list_keys(&ctx, choices));
        let box_rect = above(&ctx, "ask", slot.left_bottom(), egui::UiKind::Popup, |ui| {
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
                let done = if self.picture.point {
                    self.pointing_ui(ui);
                    None
                } else if self.ask.voice.busy() {
                    self.dictation_ui(ui);
                    None
                } else if self.ask.open {
                    self.open_ui(ui)
                } else {
                    self.rest_ui(ui)
                };
                act = act.take().or(done);
            });
        });
        let mut whole = box_rect;
        // Over the box, however tall that is now.
        let mut top = box_rect.left_top() - egui::vec2(0.0, GAP);
        if self.row_height().is_some() {
            let rect = above(&ctx, "ask_row", top, egui::UiKind::Popup, |ui| {
                ui.set_width(width);
                act = self.row_ui(ui).map(Act::Run).or(act.take());
            });
            top.y = rect.top() - GAP;
            whole = whole.union(rect);
        }
        let mut clicked = None;
        if let Some(choices) = choices.filter(|choices| self.ask.open && !choices.is_empty()) {
            // From the top bar down to the box, so that no row is out of the window.
            let most = top.y - ctx.content_rect().top() - 54.0;
            let rect = above(&ctx, "ask_list", top, egui::UiKind::Menu, |ui| {
                clicked = self.list_ui(ui, &choices, width, most);
            });
            whole = whole.union(rect);
        }
        if let Some(pick) = picked.or(clicked) {
            self.take_pick(pick, &ctx);
        }
        self.history_drawer(&ctx);
        self.draw_pins(&ctx);
        match act {
            None => {}
            Some(Act::Send) => self.send(&ctx),
            Some(Act::Run(act)) => self.row_act(act, &ctx),
            Some(Act::Forget(n)) => self.forget_thing(n),
            Some(Act::WholeVideo) => {
                self.ask.whole = true;
                self.ask.scope = None;
            }
        }
        let elsewhere = ctx.input(|input| {
            let at = input.pointer.interact_pos();
            input.pointer.any_pressed() && at.is_some_and(|at| !whole.contains(at))
        });
        if elsewhere
            && !self.ask.panel_open()
            && !self.ask.voice.busy()
            && !egui::Popup::is_any_open(&ctx)
        {
            self.ask.fold();
            self.ask.before = None;
        }
    }

    /// One line: what it is about, the hint or what was typed, the best next steps, and Send.
    fn rest_ui(&mut self, ui: &mut egui::Ui) -> Option<Act> {
        let mut act = None;
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), REST - 18.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                bubble(ui);
                let things = self.note_draft.things.len() + usize::from(self.has_section());
                if things > 0 {
                    let pin = Icon::MAP_PIN.tint(theme::ACCENT);
                    let words = crate::changes::count(things, "thing");
                    if ui.add(kit::chip((pin, words))).clicked() {
                        self.open_ask(ui.ctx());
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.send_button(ui) {
                        act = Some(Act::Send);
                    }
                    if self.services.prompt.is_empty() && things == 0 {
                        self.rest_chips(ui);
                    }
                    let hint = self.hint();
                    ui.add(
                        egui::TextEdit::singleline(&mut self.services.prompt)
                            .id(note_field())
                            .frame(egui::Frame::new())
                            .align(egui::Align2::LEFT_CENTER)
                            .desired_width(f32::INFINITY)
                            .hint_text(hint),
                    )
                    .accessible_name("What should change");
                });
            },
        );
        act
    }

    /// As many of the best next steps as fit whole beside the hint, the best one at the left.
    fn rest_chips(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.x = 6.0;
        let long = |words: String, style: egui::TextStyle| {
            let font = style.resolve(ui.style());
            let words = ui.painter().layout_no_wrap(words, font, theme::TEXT);
            words.size().x
        };
        let hint = long(self.hint(), egui::TextStyle::Body);
        let mut room = ui.available_width() - hint - 8.0;
        let mut fits = Vec::new();
        for suggestion in self.ask.mind.suggestions(self.ask.last) {
            if fits.len() == 3 {
                break;
            }
            // Where a long one does not fit, the next may.
            let wide = long(suggestion.text.clone(), egui::TextStyle::Button) + 50.0;
            if wide <= room {
                room -= wide;
                fits.push(suggestion.clone());
            }
        }
        for suggestion in fits.iter().rev() {
            let icon = list::action_icon(suggestion.action).tint(theme::ACCENT);
            let chip = ui.add(kit::chip((icon, suggestion.text.as_str())));
            let chip = if suggestion.detail.is_empty() {
                chip
            } else {
                chip.on_hover_text(&suggestion.detail)
            };
            if chip.clicked() {
                self.run_suggestion(suggestion);
            }
            self.dismiss_menu(&chip, suggestion.action);
        }
    }

    /// What is typed about, the words, how to point, who does it, and Send.
    fn open_ui(&mut self, ui: &mut egui::Ui) -> Option<Act> {
        let mut act = self.things_ui(ui);
        let ctx = ui.ctx().clone();
        // Enter sends; Shift+Enter is a new line.
        if ui.memory(|memory| memory.has_focus(note_field()))
            && ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
        {
            act = Some(Act::Send);
        }
        let ghost = self.ghost(&ctx);
        if ghost.is_some() && self.takes_ghost(&ctx) {
            let words = ghost.clone().unwrap_or_default();
            self.services.prompt.push_str(&words);
            set_cursor(&ctx, self.services.prompt.chars().count());
        }
        let hint = if self.services.prompt.is_empty() && ghost.is_some() {
            String::new()
        } else {
            self.hint()
        };
        ui.horizontal_top(|ui| {
            bubble(ui);
            egui::ScrollArea::vertical()
                .id_salt("ask_field")
                .max_height(104.0)
                .show(ui, |ui| {
                    let line =
                        egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, egui::Key::Enter);
                    let before = self.services.prompt.is_empty();
                    let field = egui::TextEdit::multiline(&mut self.services.prompt)
                        .id(note_field())
                        .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 6)))
                        .desired_rows(1)
                        .desired_width(f32::INFINITY)
                        .return_key(line)
                        // Tab takes the grey words, and Escape first folds the list.
                        .event_filter(egui::EventFilter {
                            tab: true,
                            escape: true,
                            horizontal_arrows: true,
                            vertical_arrows: true,
                        })
                        .hint_text(hint)
                        .show(ui);
                    let field_rect = field.response.rect;
                    if let Some(ghost) = ghost.filter(|_| !field.response.changed()) {
                        paint_ghost(ui, &field, field_rect, &ghost);
                    }
                    let field = field.response.response;
                    if field.changed() {
                        self.typed(before);
                    }
                    field.accessible_name("What should change");
                });
        });
        if let Some(kind) = self.services.agent
            && self.reader() == Some(Reader::Agent(kind))
            // The row over the box says it already.
            && !matches!(self.ask.says, Some(Says::CannotRun(_)))
            && let Some(warning) = self.services.agent_warning(kind)
        {
            let warning = egui::RichText::new(warning).small().color(theme::WARN);
            ui.add(egui::Label::new(warning).wrap());
        }
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 30.0),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if self.send_button(ui) {
                    act = Some(Act::Send);
                }
                ui.add_space(2.0);
                self.history_button(ui);
                self.who_button(ui);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if ui.add(kit::tool(Icon::AT, "Add clips or files")).clicked() {
                        self.type_in("@", &ctx);
                    }
                    if ui.add(kit::tool(Icon::LIST, "Actions")).clicked() {
                        self.open_actions(&ctx);
                    }
                    self.point_tool(ui);
                    self.voice_button(ui);
                });
            },
        );
        act
    }

    /// The letters changed. With the first one the request stops following the selection.
    fn typed(&mut self, was_empty: bool) {
        self.ask.sending = false;
        self.ask.list.typed();
        // VeeCut's own no was about the words as they were.
        let refused = |id| self.notes.get(id).is_some_and(|note| note.agent.is_none());
        if self.ask.about_words()
            || matches!(self.ask.says, Some(Says::CannotRun(_) | Says::GoBack(..)))
            || matches!(self.ask.says, Some(Says::Failed(id)) if refused(id))
        {
            self.ask.says = None;
        }
        if self.services.prompt.is_empty() {
            (self.ask.scope, self.ask.gap) = (None, None);
        } else if was_empty && self.ask.scope.is_none() {
            self.ask.scope = Some(self.scope_items());
        }
    }

    /// Types `words` where the cursor is.
    fn type_in(&mut self, words: &str, ctx: &egui::Context) {
        let end = self.services.prompt.chars().count();
        let at = cursor(ctx).unwrap_or(end).min(end);
        let at = self.put_in(at, words);
        self.open_ask(ctx);
        set_cursor(ctx, at);
    }

    /// Puts `words` into the text after `at` letters, with a space to each side when they need one.
    /// Returns where they end.
    pub(super) fn put_in(&mut self, at: usize, words: &str) -> usize {
        let was_empty = self.services.prompt.is_empty();
        let text: Vec<char> = self.services.prompt.chars().collect();
        let (left, right) = text.split_at(at.min(text.len()));
        let mut new: String = left.iter().collect();
        if left.last().is_some_and(|c| !c.is_whitespace()) {
            new.push(' ');
        }
        new.push_str(words);
        let end = new.chars().count();
        if right.first().is_some_and(|c| c.is_alphanumeric()) {
            new.push(' ');
        }
        new.extend(right);
        self.services.prompt = new;
        self.typed(was_empty);
        end
    }

    fn has_section(&self) -> bool {
        self.note_draft.section.is_some()
    }

    /// What to say when nothing is typed, by what it would be about.
    fn hint(&self) -> String {
        let Some(doc) = &self.document else {
            return String::new();
        };
        if self.services.agent_busy || self.ask.run.is_some() {
            return "Add another request. It runs next.".into();
        }
        if doc.project.duration() <= 0.0 {
            return "Add a recording first".into();
        }
        if self.has_section() {
            return "What should change in this part?".into();
        }
        if self.ask.narrow && !self.ask.open {
            // What is selected can be seen; the next steps need the room.
            return "What should change?".into();
        }
        let scope = self.scope_items();
        match (self.note_draft.things.as_slice(), scope.as_slice()) {
            ([], []) => "What should change?".into(),
            ([], [one]) => match doc.project.find(one) {
                Some((track, item)) => {
                    let track = &doc.project.tracks[track];
                    let item = &track.items[item];
                    let sticker = veecut_engine::stickers::is_sticker(&doc.project, item);
                    let kind = if sticker {
                        "sticker"
                    } else {
                        notes::kind(track, item)
                    };
                    format!("What should change in this {kind}?")
                }
                None => "What should change?".into(),
            },
            ([], items) => format!("What should change in these {} items?", items.len()),
            ([one], []) if matches!(one.what, What::Part { .. }) => {
                "What should change in this part?".into()
            }
            _ => "What should change here?".into(),
        }
    }

    /// What the request is about, each with a cross to take it off.
    fn things_ui(&mut self, ui: &mut egui::Ui) -> Option<Act> {
        let doc = self.document.as_ref()?;
        let scope = self.scope_items();
        if scope.is_empty() && self.note_draft.things.is_empty() && !self.has_section() {
            return None;
        }
        let mut act = None;
        let cross = || Icon::X.size(12.0).tint(theme::TEXT_MUTED);
        let mut circled = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
            if let Some(section) = self.note_draft.section_name() {
                let chip = ui.add(kit::chip((Icon::TIMER, section, cross())));
                if chip.on_hover_text("Take it off").clicked() {
                    act = Some(Act::Forget(0));
                }
            }
            let whole = self.here().is_some_and(|steps| !mind::local(&steps));
            if whole && !scope.is_empty() {
                let words = egui::RichText::new("Whole video").color(theme::TEXT_MUTED);
                ui.add(kit::chip((Icon::FILM_STRIP, words)).sense(egui::Sense::hover()));
            } else if !scope.is_empty() {
                let words = match scope.as_slice() {
                    [one] => doc
                        .project
                        .find(one)
                        .map_or_else(String::new, |(track, item)| {
                            let track = &doc.project.tracks[track];
                            let item = &track.items[item];
                            let words =
                                crate::timeline::item_label(item, &doc.project, track.kind);
                            format!(
                                "{} {}",
                                crate::changes::quote(&words),
                                crate::timeline::format_clock(item.start)
                            )
                        }),
                    items => format!("{} selected", items.len()),
                };
                let chip = ui.add(kit::chip((Icon::CURSOR_CLICK, words, cross())));
                if chip.on_hover_text("Ask about the whole video").clicked() {
                    act = Some(Act::WholeVideo);
                }
            }
            for thing in &self.note_draft.things {
                let words = format!(
                    "{}  {}",
                    thing.word(&doc.project),
                    thing.label(&doc.project)
                );
                let chip = ui.add(kit::chip((thing_icon(thing), words, cross())));
                if chip.on_hover_text("Take it off").clicked() {
                    act = Some(Act::Forget(thing.n));
                }
                if matches!(thing.what, What::Area { region, .. } if self.note_draft.region == Some(region))
                {
                    let more = kit::icon_button(Icon::DOTS_THREE, "Circled spot");
                    circled = Some(ui.add(more.on(self.ask.circle)));
                }
            }
        });
        if let Some(button) = circled {
            self.ask.circle ^= button.clicked();
            let draft = &mut self.note_draft;
            kit::popover_up(&button, &mut self.ask.circle, 220.0, |ui| {
                draft.circle_ui(ui);
            });
        } else {
            self.ask.circle = false;
        }
        ui.add_space(2.0);
        act
    }

    /// While Point is on: what can be marked, and the way out.
    fn pointing_ui(&mut self, ui: &mut egui::Ui) {
        let mut stop = false;
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), REST - 18.0),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                stop = ui.add(kit::quiet("Cancel")).clicked();
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(24.0, 28.0), egui::Sense::hover());
                    let icon = Icon::HAND_POINTING.size(icons::TAB);
                    icon.paint(ui.painter(), rect.center(), theme::HOT);
                    let words = if self.ask.narrow {
                        "Circle a spot, or click a clip"
                    } else {
                        "Circle a spot, click a clip, or drag along the times"
                    };
                    ui.add(egui::Label::new(words).truncate());
                });
            },
        );
        if stop {
            self.picture.point = false;
            self.ask.pointing = None;
            self.open_ask(ui.ctx());
        }
    }

    fn send_button(&mut self, ui: &mut egui::Ui) -> bool {
        let name = if self.services.agent_busy || self.ask.run.is_some() {
            "Send next"
        } else {
            "Send"
        };
        let ready = !self.services.prompt.trim().is_empty();
        let keys = if ready { "↩" } else { "" };
        let send = ui.add_enabled(ready, kit::primary_icon(Icon::ARROW_UP, name));
        kit::tip(send, name, keys).clicked()
    }

    /// Who would take the words as they are now. None while nobody can tell yet.
    fn reader(&self) -> Option<Reader> {
        if self.services.prompt.trim().is_empty() {
            return Some(self.services.agent.map_or(Reader::VeeCut, Reader::Agent));
        }
        if !self.ask.mind.settled() {
            return None;
        }
        if self.here().is_some() || self.order().is_some() {
            Some(Reader::VeeCut)
        } else {
            self.services.agent.map(Reader::Agent)
        }
    }

    /// Who takes the request: VeeCut itself, or the agent with its model and effort.
    fn who_button(&mut self, ui: &mut egui::Ui) {
        let Some(kind) = self.services.agent else {
            let steps = self.here().unwrap_or_default();
            let online = steps.iter().any(|step| actions::goes_online(&step.action));
            if online && self.ask.mind.settled() && !self.ask.narrow {
                ui.add_space(7.0);
                let words = egui::RichText::new("Asks free picture sites");
                ui.small(words.color(theme::TEXT_MUTED));
            }
            return;
        };
        let name = match self.reader() {
            Some(Reader::VeeCut) => "This computer",
            _ => self.services.taker().unwrap_or(kind).label(),
        };
        let caret = Icon::CARET_DOWN.size(12.0);
        let who = ui.add(kit::quiet((name, caret)));
        if who.clicked() {
            self.ask.who = !self.ask.who;
        }
        kit::popover_up(&who, &mut self.ask.who, 280.0, |ui| {
            self.services.who_ui(ui, kind);
        });
    }

    fn history_button(&mut self, ui: &mut egui::Ui) {
        if self.notes.rows.is_empty() {
            return;
        }
        let icon = Icon::CLOCK_COUNTER_CLOCKWISE;
        let button = ui.add(kit::tool(icon, "Earlier requests").on(self.ask.history));
        if button.clicked() {
            // The drawer takes the place of the box, which would lie half under it.
            self.ask.close(ui.ctx());
            self.ask.history = true;
        }
    }

    /// A right click on a suggestion: not to be offered it again.
    fn dismiss_menu(&mut self, response: &egui::Response, action: &str) {
        response.context_menu(|ui| {
            if kit::menu_row(ui, Icon::EYE_SLASH, "Don't suggest this", "").clicked() {
                self.ask.mind.hide(action);
                let action = action.to_owned();
                self.save_setting(|config| config.studio.not_suggested.push(action));
            }
        });
    }

    /// Takes a thing off the request, and its name out of the words.
    fn forget_thing(&mut self, n: u32) {
        if n == 0 {
            self.note_draft = Draft::default();
            return;
        }
        let Some(doc) = &self.document else { return };
        let things = &self.note_draft.things;
        if let Some(thing) = things.iter().find(|thing| thing.n == n) {
            let word = thing.word(&doc.project);
            let words = self.services.prompt.replacen(&word, "", 1);
            self.services.prompt = words.replace("  ", " ").trim_start().to_owned();
        }
        self.note_draft.forget(n);
    }

    /// The numbers of the things the words name, on the timeline, where they are.
    fn draw_pins(&self, ctx: &egui::Context) {
        let (Some(doc), true) = (&self.document, self.ask.open) else {
            return;
        };
        let Some(tracks) = self.timeline.tracks() else {
            return;
        };
        let layer = egui::LayerId::new(egui::Order::Middle, egui::Id::unique("ask_pins"));
        let painter = ctx.layer_painter(layer);
        for thing in &self.note_draft.things {
            let Some(x) = thing
                .at(&doc.project)
                .and_then(|at| self.timeline.x_at(at))
                .filter(|x| tracks.x_range().contains(*x))
            else {
                continue;
            };
            let row = match &thing.what {
                What::Item(id) => doc
                    .project
                    .find(id)
                    .and_then(|(track, _)| self.timeline.row_span(track)),
                _ => None,
            };
            let y = row.map_or(tracks.top() - 9.0, |row| row.min + 6.0);
            notes::pin(&painter, egui::pos2(x + 4.0, y), thing.n);
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Reader {
    VeeCut,
    Agent(veecut_engine::agent::AgentKind),
}

fn thing_icon(thing: &Thing) -> Icon {
    match thing.what {
        What::Item(_) => Icon::FILM_STRIP,
        What::Moment(_) => Icon::MAP_PIN,
        What::Area { .. } => Icon::SELECTION,
        What::Part { .. } => Icon::ARROWS_HORIZONTAL,
    }
}

/// Something that stands on `corner`, its lower left, and grows upward. Returns where it is.
fn above(
    ctx: &egui::Context,
    id: &str,
    corner: egui::Pos2,
    kind: egui::UiKind,
    add: impl FnOnce(&mut egui::Ui),
) -> egui::Rect {
    let area = egui::Area::new(egui::Id::unique(id))
        .kind(kind)
        .order(egui::Order::Middle)
        .pivot(egui::Align2::LEFT_BOTTOM)
        .fixed_pos(corner)
        .show(ctx, add);
    // It is placed by its lower edge from the height it had, so a new height is drawn again.
    let height = egui::Id::unique((id, "height"));
    let now = area.response.rect.height();
    if ctx.data(|data| data.get_temp::<f32>(height)) != Some(now) {
        ctx.data_mut(|data| data.insert_temp(height, now));
        ctx.request_discard("the prompt box changed height");
    }
    area.response.rect
}

/// The grey words after the cursor, which Tab takes.
fn paint_ghost(
    ui: &egui::Ui,
    field: &egui::text_edit::TextEditOutput,
    rect: egui::Rect,
    ghost: &str,
) {
    let at = field.galley_pos
        + field
            .galley
            .pos_from_cursor(field.galley.end())
            .left_top()
            .to_vec2();
    let font = egui::TextStyle::Body.resolve(ui.style());
    let key = ui.painter().layout_no_wrap(
        "Tab".into(),
        egui::TextStyle::Small.resolve(ui.style()),
        theme::TEXT_MUTED,
    );
    let mut room = rect;
    room.min.x = at.x;
    room.max.x -= key.size().x + 14.0;
    if room.width() < 24.0 {
        return;
    }
    let words = egui::RichText::new(ghost).font(font);
    let line = egui::Rect::from_min_size(at, egui::vec2(room.width(), 17.0));
    kit::line(ui, line, words, theme::TEXT_FAINT, egui::Align::Min);
    let place = egui::pos2(rect.right() - key.size().x - 4.0, at.y + 1.0);
    ui.painter().galley(place, key, theme::TEXT_MUTED);
}

fn bubble(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(24.0, 28.0), egui::Sense::hover());
    let icon = Icon::CHAT_CIRCLE_DOTS.size(icons::TAB);
    icon.paint(ui.painter(), rect.center(), theme::ACCENT);
}
