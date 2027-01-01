//! Keyboard shortcuts. Key handling, tooltips and the sheet that lists them all read `SHORTCUTS`.
use eframe::egui::{Key, Modifiers};

use super::*;
use crate::{icons::Icon, kit};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Play,
    ExpandPreview,
    SafeArea,
    BackSecond,
    ForwardSecond,
    BackFrame,
    ForwardFrame,
    BackFrames,
    ForwardFrames,
    BackFive,
    ForwardFive,
    Start,
    End,
    Split,
    DeleteBefore,
    DeleteAfter,
    Delete,
    Duplicate,
    Snap,
    NudgeLeft,
    NudgeRight,
    NudgeUp,
    NudgeDown,
    Copy,
    Paste,
    SelectAll,
    Undo,
    Redo,
    Save,
    Export,
    FocusAgent,
    FindFiles,
    FindSpeech,
    ZoomIn,
    ZoomOut,
    Fit,
    SelectClip,
    PreviousCut,
    NextCut,
    AddNote,
    SendNote,
    Point,
    Actions,
    StopRequest,
    LeftTab(Tab),
    Shortcuts,
    Escape,
    CutOut,
    PasteLook,
    Group,
    Ungroup,
    Freeze,
    Reverse,
    Speed,
    Crop,
    Mirror,
    Turn,
    Steady,
    Sound,
    Follow,
    Marker,
    Record,
}

const PLAIN: Modifiers = Modifiers::NONE;
const CMD: Modifiers = Modifiers::COMMAND;
const SHIFT: Modifiers = Modifiers::SHIFT;
const ALT: Modifiers = Modifiers::ALT;
const SHIFT_ALT: Modifiers = Modifiers { shift: true, ..ALT };
const SHIFT_CMD: Modifiers = Modifiers { shift: true, ..CMD };
type Binding = (Modifiers, Key);

const SHORTCUTS: &[(&str, Command, &[Binding])] = &[
    (
        "Play or pause",
        Command::Play,
        &[(PLAIN, Key::Space), (PLAIN, Key::K)],
    ),
    ("Full screen", Command::ExpandPreview, &[(PLAIN, Key::F)]),
    ("Safe area", Command::SafeArea, &[(PLAIN, Key::G)]),
    ("Back one second", Command::BackSecond, &[(PLAIN, Key::J)]),
    (
        "Forward one second",
        Command::ForwardSecond,
        &[(PLAIN, Key::L)],
    ),
    (
        "Back one frame",
        Command::BackFrame,
        &[(PLAIN, Key::ArrowLeft)],
    ),
    (
        "Forward one frame",
        Command::ForwardFrame,
        &[(PLAIN, Key::ArrowRight)],
    ),
    (
        "Back five frames",
        Command::BackFrames,
        &[(SHIFT, Key::ArrowLeft)],
    ),
    (
        "Forward five frames",
        Command::ForwardFrames,
        &[(SHIFT, Key::ArrowRight)],
    ),
    ("Back five seconds", Command::BackFive, &[(SHIFT, Key::J)]),
    (
        "Forward five seconds",
        Command::ForwardFive,
        &[(SHIFT, Key::L)],
    ),
    (
        "Start",
        Command::Start,
        &[(PLAIN, Key::Home), (PLAIN, Key::Enter)],
    ),
    ("End", Command::End, &[(PLAIN, Key::End)]),
    ("Split", Command::Split, &[(PLAIN, Key::S), (CMD, Key::B)]),
    ("Delete left", Command::DeleteBefore, &[(PLAIN, Key::Q)]),
    ("Delete right", Command::DeleteAfter, &[(PLAIN, Key::W)]),
    (
        "Delete",
        Command::Delete,
        &[(PLAIN, Key::Backspace), (PLAIN, Key::Delete)],
    ),
    ("Duplicate", Command::Duplicate, &[(CMD, Key::D)]),
    ("Magnet", Command::Snap, &[(PLAIN, Key::N)]),
    ("Copy", Command::Copy, &[(CMD, Key::C)]),
    ("Paste", Command::Paste, &[(CMD, Key::V)]),
    ("Select all", Command::SelectAll, &[(CMD, Key::A)]),
    (
        "Nudge left",
        Command::NudgeLeft,
        &[(ALT, Key::ArrowLeft), (SHIFT_ALT, Key::ArrowLeft)],
    ),
    (
        "Nudge right",
        Command::NudgeRight,
        &[(ALT, Key::ArrowRight), (SHIFT_ALT, Key::ArrowRight)],
    ),
    (
        "Nudge up",
        Command::NudgeUp,
        &[(ALT, Key::ArrowUp), (SHIFT_ALT, Key::ArrowUp)],
    ),
    (
        "Nudge down",
        Command::NudgeDown,
        &[(ALT, Key::ArrowDown), (SHIFT_ALT, Key::ArrowDown)],
    ),
    ("Undo", Command::Undo, &[(CMD, Key::Z)]),
    ("Redo", Command::Redo, &[(SHIFT_CMD, Key::Z), (CMD, Key::Y)]),
    ("Save now", Command::Save, &[(CMD, Key::S)]),
    ("Export", Command::Export, &[(CMD, Key::E)]),
    ("Ask for a change", Command::FocusAgent, &[(CMD, Key::K)]),
    ("Find files or styles", Command::FindFiles, &[(CMD, Key::F)]),
    (
        "Find spoken words",
        Command::FindSpeech,
        &[(SHIFT_CMD, Key::F)],
    ),
    ("Zoom in", Command::ZoomIn, &[(CMD, Key::Equals)]),
    ("Zoom out", Command::ZoomOut, &[(CMD, Key::Minus)]),
    ("Fit the timeline", Command::Fit, &[(SHIFT, Key::Z)]),
    ("Select this clip", Command::SelectClip, &[(PLAIN, Key::D)]),
    (
        "Previous cut",
        Command::PreviousCut,
        &[(PLAIN, Key::ArrowUp)],
    ),
    ("Next cut", Command::NextCut, &[(PLAIN, Key::ArrowDown)]),
    (
        "Ask about this moment",
        Command::AddNote,
        &[(PLAIN, Key::M)],
    ),
    (
        "Send what you typed",
        Command::SendNote,
        &[(CMD, Key::Enter)],
    ),
    (
        "Point at what to change",
        Command::Point,
        &[(PLAIN, Key::P)],
    ),
    (
        "Everything VeeCut can do",
        Command::Actions,
        &[(PLAIN, Key::Slash)],
    ),
    (
        "Stop what is running",
        Command::StopRequest,
        &[(CMD, Key::Period)],
    ),
    // The browser's tabs, in the order they stand.
    (
        "Open Media",
        Command::LeftTab(Tab::Media),
        &[(CMD, Key::Num1)],
    ),
    (
        "Open Audio",
        Command::LeftTab(Tab::Audio),
        &[(CMD, Key::Num2)],
    ),
    (
        "Open Text",
        Command::LeftTab(Tab::Text),
        &[(CMD, Key::Num3)],
    ),
    (
        "Open Captions",
        Command::LeftTab(Tab::Captions),
        &[(CMD, Key::Num4)],
    ),
    (
        "Open Effects",
        Command::LeftTab(Tab::Effects),
        &[(CMD, Key::Num5)],
    ),
    (
        "Open Transitions",
        Command::LeftTab(Tab::Transitions),
        &[(CMD, Key::Num6)],
    ),
    (
        "Open Looks",
        Command::LeftTab(Tab::Looks),
        &[(CMD, Key::Num7)],
    ),
    (
        "Open Stickers",
        Command::LeftTab(Tab::Stickers),
        &[(CMD, Key::Num8)],
    ),
    (
        "Shortcuts",
        Command::Shortcuts,
        &[(PLAIN, Key::Questionmark), (CMD, Key::Slash)],
    ),
    ("Close or cancel", Command::Escape, &[(PLAIN, Key::Escape)]),
    ("Cut", Command::CutOut, &[(CMD, Key::X)]),
    ("Paste look", Command::PasteLook, &[(SHIFT_CMD, Key::V)]),
    ("Group", Command::Group, &[(CMD, Key::G)]),
    ("Ungroup", Command::Ungroup, &[(SHIFT_CMD, Key::G)]),
    ("Speed", Command::Speed, &[(CMD, Key::R)]),
    ("Crop", Command::Crop, &[(SHIFT_CMD, Key::C)]),
    ("Marker", Command::Marker, &[(SHIFT, Key::M)]),
];

/// The groups of the sheet, in order.
const GROUPS: [&str; 6] = ["Play", "Edit", "Timeline", "Ask", "Open", "Project"];

/// Where a command stands in the sheet.
fn group(command: Command) -> &'static str {
    match command {
        Command::Play
        | Command::ExpandPreview
        | Command::SafeArea
        | Command::BackSecond
        | Command::ForwardSecond
        | Command::BackFrame
        | Command::ForwardFrame
        | Command::BackFrames
        | Command::ForwardFrames
        | Command::BackFive
        | Command::ForwardFive
        | Command::Start
        | Command::End
        | Command::PreviousCut
        | Command::NextCut => "Play",
        Command::Snap
        | Command::SelectClip
        | Command::SelectAll
        | Command::ZoomIn
        | Command::ZoomOut
        | Command::Fit => "Timeline",
        Command::FocusAgent | Command::AddNote | Command::Point | Command::SendNote => "Ask",
        Command::LeftTab(_) | Command::FindFiles | Command::FindSpeech => "Open",
        Command::Save | Command::Export | Command::Shortcuts | Command::Escape => "Project",
        // A tool that changes the edit.
        _ => "Edit",
    }
}

/// Whether what was typed asks for this one: every word of it is in the name, the group or the keys.
fn wanted(query: &str, name: &str, group: &str, keys: &str) -> bool {
    let all = format!("{name} {group} {keys}").to_lowercase();
    // Nobody types the signs of a Mac keyboard.
    let spoken = [("⌘", "cmd command "), ("⇧", "shift "), ("⌫", "backspace ")];
    let spoken = spoken.iter().filter(|(sign, _)| keys.contains(sign));
    let all = spoken.fold(all, |all, (_, word)| all + " " + word);
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| all.contains(word))
}

fn command_for_key(mut key: Key, mut modifiers: Modifiers) -> Option<Command> {
    // Layouts report '?' as a character, or Shift plus the physical slash key.
    if (key == Key::Slash || key == Key::Questionmark) && modifiers.matches_exact(SHIFT) {
        key = Key::Questionmark;
        modifiers = PLAIN;
    }
    SHORTCUTS.iter().find_map(|&(_, command, keys)| {
        keys.iter()
            .any(|&(chord, candidate)| candidate == key && modifiers.matches_exact(chord))
            .then_some(command)
    })
}

fn shortcut_key(ctx: &egui::Context, (modifiers, key): Binding) -> String {
    crate::timeline::shortcut_name(modifiers, key, ctx.os().is_mac())
}

fn shortcut_keys(ctx: &egui::Context, keys: &[Binding]) -> String {
    let mut text = String::new();
    for &key in keys {
        if !text.is_empty() {
            text.push_str(" / ");
        }
        text.push_str(&shortcut_key(ctx, key));
    }
    text
}

/// The first shortcut of `command`, for a tooltip.
pub(super) fn keys(ctx: &egui::Context, command: Command) -> String {
    let entry = SHORTCUTS.iter().find(|entry| entry.1 == command);
    entry.map_or_else(String::new, |entry| shortcut_key(ctx, entry.2[0]))
}

/// Whether a dialog of any kind was on screen in the last frame. It closes itself on Escape.
fn asks(ctx: &egui::Context) -> bool {
    ctx.memory(|memory| memory.top_modal_layer().is_some())
}

impl Studio {
    pub(super) fn shortcuts(&mut self, ctx: &egui::Context) {
        // The active subview owns Escape and the arrow keys, and so does every question: one that
        // this does not know about would let Delete and Space through to the edit behind it.
        if self.caption_review.is_some()
            || self.comparison.is_some()
            || self.services.window_open()
            || (self.export.open && self.export.history.is_some())
            || (asks(ctx) && !self.own_window())
        {
            return;
        }
        loop {
            let focused = ctx.memory(|memory| memory.focused());
            let composer = focused == Some(note_field());
            let typing =
                focused.is_some_and(|id| egui::text_edit::TextEditState::load(ctx, id).is_some());
            // An open menu takes Escape itself.
            let checking = self.menus.review && self.export.resume;
            let menu = egui::Popup::is_any_open(ctx) || self.menus.open() && !checking;
            let in_dialog = self.in_dialog(ctx);
            let open = self.document.is_some();
            // Enter ends what is said.
            let listens = self.ask.listens();
            let command = ctx.input_mut(|input| {
                let (index, command) =
                    input.events.iter().enumerate().find_map(|(index, event)| {
                        let command = match event {
                            egui::Event::Copy if !typing => Command::Copy,
                            egui::Event::Paste(_) if !typing => Command::Paste,
                            egui::Event::Cut if !typing => Command::CutOut,
                            egui::Event::Key {
                                key,
                                modifiers,
                                pressed: true,
                                repeat,
                                ..
                            } => {
                                let command = command_for_key(*key, *modifiers)?;
                                if *repeat
                                    && matches!(command, Command::SafeArea | Command::ExpandPreview)
                                {
                                    return None;
                                }
                                if (focused.is_some() || listens)
                                    && matches!(key, Key::Enter | Key::Space)
                                    && command != Command::SendNote
                                {
                                    // Let the focused widget handle keyboard activation.
                                    return None;
                                }
                                command
                            }
                            _ => return None,
                        };
                        if menu && command == Command::Escape {
                            return None;
                        }
                        if in_dialog
                            && command != Command::Escape
                            && !(self.export.open
                                && !self.export.running
                                && command == Command::SafeArea)
                        {
                            return None;
                        }
                        if !open && !matches!(command, Command::Shortcuts | Command::Escape) {
                            return None;
                        }
                        if command == Command::SendNote && !composer {
                            return None;
                        }
                        if typing
                            && !matches!(
                                command,
                                Command::Save
                                    | Command::Export
                                    | Command::FocusAgent
                                    | Command::FindFiles
                                    | Command::FindSpeech
                                    | Command::SendNote
                                    | Command::StopRequest
                                    | Command::LeftTab(_)
                                    | Command::Escape
                            )
                        {
                            return None;
                        }
                        Some((index, command))
                    })?;
                input.events.remove(index);
                if matches!(command, Command::Copy | Command::Paste | Command::CutOut) {
                    // Some platforms emit a clipboard event and the keystroke together.
                    input.events.retain(|event| match event {
                        egui::Event::Copy => command != Command::Copy,
                        egui::Event::Paste(_) => command != Command::Paste,
                        egui::Event::Cut => command != Command::CutOut,
                        egui::Event::Key {
                            key,
                            modifiers,
                            pressed: true,
                            ..
                        } => command_for_key(*key, *modifiers) != Some(command),
                        _ => true,
                    });
                }
                Some(command)
            });
            match command {
                None => break,
                Some(Command::Escape) => self.escape(ctx, focused, typing),
                Some(command) => self.run_command(command, ctx),
            }
        }
    }

    /// A window lies over the editor.
    pub(super) fn in_dialog(&self, ctx: &egui::Context) -> bool {
        self.own_window() || self.services.window_open() || asks(ctx)
    }

    /// One of the windows that `escape` closes.
    fn own_window(&self) -> bool {
        self.shortcuts_open
            || self.export.open
            || self.closing.is_some()
            || self.versions.is_some()
            || self.services.style_dialog_open()
    }

    /// Does what a key, a tool or a menu asks for.
    pub(super) fn run_command(&mut self, command: Command, ctx: &egui::Context) {
        let fps = self
            .document
            .as_ref()
            .map_or(30.0, |doc| doc.project.canvas.fps);
        // A hidden timeline must not let a stray edit key cut or delete its selection.
        if self.expanded_preview
            && matches!(
                command,
                Command::Split
                    | Command::DeleteBefore
                    | Command::DeleteAfter
                    | Command::Delete
                    | Command::Duplicate
                    | Command::Copy
                    | Command::Paste
                    | Command::SelectAll
                    | Command::SelectClip
                    | Command::Undo
                    | Command::Redo
                    | Command::Snap
                    | Command::NudgeLeft
                    | Command::NudgeRight
                    | Command::NudgeUp
                    | Command::NudgeDown
                    | Command::ZoomIn
                    | Command::ZoomOut
                    | Command::Fit
                    | Command::CutOut
                    | Command::PasteLook
                    | Command::Group
                    | Command::Ungroup
                    | Command::Freeze
                    | Command::Reverse
                    | Command::Speed
                    | Command::Crop
                    | Command::Mirror
                    | Command::Turn
                    | Command::Steady
                    | Command::Sound
                    | Command::Follow
                    | Command::Marker
                    | Command::Record
            )
        {
            return;
        }
        match command {
            Command::Play => self.toggle_play(ctx),
            Command::ExpandPreview => self.expanded_preview = !self.expanded_preview,
            Command::SafeArea => self.safe_guide = !self.safe_guide,
            Command::BackSecond => self.seek(self.playhead - 1.0),
            Command::ForwardSecond => self.seek(self.playhead + 1.0),
            Command::BackFrame => self.seek(self.playhead - 1.0 / fps),
            Command::ForwardFrame => self.seek(self.playhead + 1.0 / fps),
            Command::BackFrames => self.seek(self.playhead - 5.0 / fps),
            Command::ForwardFrames => self.seek(self.playhead + 5.0 / fps),
            Command::BackFive => self.seek(self.playhead - 5.0),
            Command::ForwardFive => self.seek(self.playhead + 5.0),
            Command::Start => self.seek(0.0),
            Command::End => {
                if let Some(doc) = &self.document {
                    self.seek(doc.project.duration());
                }
            }
            Command::PreviousCut | Command::NextCut => {
                if let Some(doc) = &self.document
                    && let Some(at) =
                        adjacent_cut(&doc.project, self.playhead, command == Command::NextCut)
                {
                    self.seek(at);
                }
            }
            Command::LeftTab(tab) => {
                self.expanded_preview = false;
                self.browse.tab = tab;
            }
            Command::AddNote => self.begin_note(None, ctx),
            Command::SendNote => self.send(ctx),
            Command::Point if self.picture.point => self.picture.point = false,
            Command::Point => self.start_pointing(ctx),
            Command::StopRequest => self.stop_request(),
            Command::Actions => self.open_actions(ctx),
            Command::Split => self.cut(Cut::Split),
            Command::DeleteBefore => self.cut(Cut::Before),
            Command::DeleteAfter => self.cut(Cut::After),
            Command::Snap => self.timeline.snapping = !self.timeline.snapping,
            Command::NudgeLeft | Command::NudgeRight | Command::NudgeUp | Command::NudgeDown => {
                let step = if ctx.input(|input| input.modifiers.shift) {
                    10.0
                } else {
                    1.0
                };
                match command {
                    Command::NudgeLeft => self.nudge(-step, 0.0),
                    Command::NudgeRight => self.nudge(step, 0.0),
                    Command::NudgeUp => self.nudge(0.0, -step),
                    _ => self.nudge(0.0, step),
                }
            }
            Command::Undo | Command::Redo => {
                self.finish_typing();
                self.undo(command == Command::Redo);
            }
            Command::SelectClip => {
                let id = self.document.as_ref().and_then(|doc| {
                    doc.project
                        .main_at(self.playhead)
                        .map(|(_, item)| item.id.clone())
                });
                if let Some(id) = id {
                    self.selection.clear();
                    self.selection.insert(id);
                } else if self.document.is_some() {
                    self.post_status(StatusKind::Warning, "No clip under the playhead.");
                }
            }
            Command::Save => {
                self.finish_typing();
                let shown = |studio: &Self| studio.document.as_ref().map(|doc| doc.revision);
                let edit = shown(self);
                match self.save() {
                    // Another program's version can take its place, and that says so itself.
                    Ok(()) if shown(self) != edit => {}
                    Ok(()) => self.post_status(StatusKind::Success, "Saved"),
                    Err(error) => {
                        self.autosave_failed = true;
                        self.not_saved(&error);
                    }
                }
            }
            Command::Export => self.open_export(),
            Command::ZoomIn => self.timeline.zoom_in(),
            Command::ZoomOut => self.timeline.zoom_out(),
            Command::Fit => self.timeline.fit_zoom(),
            Command::Shortcuts => self.shortcuts_open = true,
            Command::FindSpeech => self.find_speech(ctx),
            Command::FindFiles => {
                self.expanded_preview = false;
                let field = if self.browse.tab == Tab::Looks {
                    self.browse.looks.part = looks::Part::Styles;
                    crate::services::STYLE_SEARCH
                } else {
                    self.browse.tab = Tab::Media;
                    self.browse.media.part = media::Part::Files;
                    media::SEARCH
                };
                ctx.memory_mut(|memory| memory.request_focus(egui::Id::unique(field)));
            }
            Command::FocusAgent => self.open_ask(ctx),
            // The first press shows where a voice is recorded; the microphone waits for the next.
            Command::Record if self.browse.audio.record.running() => self.toggle_recording(ctx),
            Command::Record => {
                self.browse.tab = Tab::Audio;
                self.browse.audio.part = browse::audio::Part::Record;
            }
            Command::Escape => {}
            Command::Delete
            | Command::Duplicate
            | Command::Copy
            | Command::Paste
            | Command::SelectAll
            | Command::CutOut
            | Command::PasteLook
            | Command::Group
            | Command::Ungroup
            | Command::Freeze
            | Command::Reverse
            | Command::Speed
            | Command::Crop
            | Command::Mirror
            | Command::Turn
            | Command::Steady
            | Command::Sound
            | Command::Follow
            | Command::Marker => self.run_tool(command, ctx),
        }
    }

    /// Leaves one thing at a time, the most recent first.
    fn escape(&mut self, ctx: &egui::Context, focused: Option<egui::Id>, typing: bool) {
        // A drag in progress is the first thing to leave.
        if self.timeline.cancel_drag()
            || self.cancel_move()
            || self.menus.rename.take().is_some()
            || self.start.stop_renaming()
        {
            return;
        }
        // egui may clear focus in begin_pass before we see the Escape event.
        let left = |id| {
            focused == Some(id) || (focused.is_none() && ctx.memory(|m| m.had_focus_last_frame(id)))
        };
        if self.services.style_dialog_open() {
            self.services.close_style_dialog();
        } else if self.shortcuts_open {
            self.close_shortcuts(ctx);
        } else if self.export.open {
            if !self.export.close_section() {
                self.export.open = false;
            }
        } else if self.menus.review && self.export.resume {
            self.open_export();
        } else if self.closing.is_some() {
            self.closing = None;
        } else if self.versions.take().is_some() {
            // Closed; the project is as it was.
        } else if self.ask.stop_voice() {
            // What was typed before stays in the box.
        } else if std::mem::take(&mut self.picture.point) {
            // Also in the middle of a circle, without discarding the previous note.
            self.note_draft.drag = None;
        } else if left(egui::Id::unique(captions::SEARCH)) {
            self.browse.captions.words.find(String::new());
            ctx.memory_mut(|m| m.surrender_focus(egui::Id::unique(captions::SEARCH)));
        } else if left(egui::Id::unique(crate::services::STYLE_SEARCH)) {
            self.services.clear_style_search();
            ctx.memory_mut(|m| m.surrender_focus(egui::Id::unique(crate::services::STYLE_SEARCH)));
        } else if left(egui::Id::unique(media::SEARCH)) {
            self.browse.media.filter = media::FileFilter::default();
            ctx.memory_mut(|memory| memory.surrender_focus(egui::Id::unique(media::SEARCH)));
        } else if self.expanded_preview && !typing {
            self.expanded_preview = false;
        } else if self.ask.leave(ctx) {
            // What was typed stays in the box.
        } else if self.note_draft.at.is_some() {
            self.note_draft = Draft::default();
        } else if !typing {
            self.selection.clear();
            self.timeline.cut = None;
        }
    }

    pub(super) fn shortcut_sheet(&mut self, ctx: &egui::Context) {
        if !self.shortcuts_open {
            return;
        }
        let height = (ctx.content_rect().height() - 150.0).clamp(160.0, 560.0);
        let sheet = kit::dialog(ctx, "Shortcuts", 620.0, |ui| {
            let id = egui::Id::unique("shortcut_search");
            let mut query: String = ui.data(|data| data.get_temp(id)).unwrap_or_default();
            // Typing goes to the search at once.
            let first = ui.data(|data| data.get_temp::<bool>(id).is_none());
            let field = kit::search(ui, id, &mut query, "Search shortcuts");
            if first {
                field.request_focus();
            }
            ui.data_mut(|data| {
                data.insert_temp(id, true);
                data.insert_temp(id, query.clone());
            });
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .max_height(height)
                .min_scrolled_height(height)
                .auto_shrink([false, false])
                .show(ui, |ui| sheet(ui, &query));
        });
        if sheet.close || !self.shortcuts_open {
            self.close_shortcuts(ctx);
        }
    }

    fn close_shortcuts(&mut self, ctx: &egui::Context) {
        self.shortcuts_open = false;
        let id = egui::Id::unique("shortcut_search");
        ctx.data_mut(|data| {
            data.remove_temp::<bool>(id);
            data.remove_temp::<String>(id);
        });
    }
}

/// The shortcuts `query` asks for, group by group, in two columns where there is room.
fn sheet(ui: &mut egui::Ui, query: &str) {
    let ctx = ui.ctx().clone();
    let mut groups: Vec<_> = GROUPS.into_iter().map(|name| (name, Vec::new())).collect();
    for &(name, command, bindings) in SHORTCUTS {
        let keys = shortcut_keys(&ctx, bindings);
        let home = group(command);
        if wanted(query, name, home, &keys)
            && let Some((_, rows)) = groups.iter_mut().find(|(group, _)| *group == home)
        {
            rows.push((name, bindings));
        }
    }
    groups.retain(|(_, rows)| !rows.is_empty());
    if groups.is_empty() {
        kit::empty(ui, Icon::KEYBOARD, "No shortcut for that", None);
        return;
    }
    let columns = if ui.available_width() >= 480.0 && groups.len() > 1 {
        2
    } else {
        1
    };
    // Each group goes under the column that is shorter so far.
    let mut long = [0; 2];
    ui.spacing_mut().item_spacing.x = 24.0;
    ui.columns(columns, |columns| {
        for (name, rows) in groups {
            let column = usize::from(columns.len() > 1 && long[1] < long[0]);
            long[column] += rows.len() + 2;
            let ui = &mut columns[column];
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 2.0);
            ui.add_space(6.0);
            ui.heading(name);
            for (name, bindings) in rows {
                let size = egui::vec2(ui.available_width() - 8.0, 26.0);
                let layout = egui::Layout::right_to_left(egui::Align::Center);
                ui.allocate_ui_with_layout(size, layout, |ui| {
                    for &binding in bindings.iter().rev() {
                        key_cap(ui, &shortcut_key(&ctx, binding));
                    }
                    let (rect, words) =
                        ui.allocate_exact_size(ui.available_size(), egui::Sense::hover());
                    words.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, name));
                    kit::line(ui, rect, name, theme::TEXT_MUTED, egui::Align::Min);
                });
            }
            ui.add_space(8.0);
        }
    });
}

/// Keys as they look on a keyboard.
fn key_cap(ui: &mut egui::Ui, keys: &str) {
    let font = theme::medium(12.0);
    let words = ui.painter().layout_no_wrap(keys.into(), font, theme::TEXT);
    let size = egui::vec2((words.size().x + 12.0).max(22.0), 20.0);
    let (rect, cap) = ui.allocate_exact_size(size, egui::Sense::hover());
    cap.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("Key {keys}")));
    ui.painter().rect_filled(rect, 5, theme::LINE_STRONG);
    let at = egui::Align2::CENTER_CENTER.align_size_within_rect(words.size(), rect);
    ui.painter().galley(at.min, words, theme::TEXT);
}

fn adjacent_cut(project: &Project, at: f64, forward: bool) -> Option<f64> {
    let half_frame = 0.5 / project.canvas.fps;
    let edges = project
        .main()
        .items
        .iter()
        .flat_map(|item| [item.start, item.end()]);
    if forward {
        edges
            .filter(|&edge| edge > at + half_frame)
            .min_by(f64::total_cmp)
    } else {
        edges
            .filter(|&edge| edge < at - half_frame)
            .max_by(f64::total_cmp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_bindings_match_the_sheet() {
        for &(_, command, keys) in SHORTCUTS {
            for &(modifiers, key) in keys {
                assert_eq!(command_for_key(key, modifiers), Some(command));
            }
        }
        assert_eq!(command_for_key(Key::Slash, SHIFT), Some(Command::Shortcuts));
        assert_eq!(command_for_key(Key::S, CMD), Some(Command::Save));
        assert_eq!(command_for_key(Key::S, PLAIN), Some(Command::Split));
        assert_eq!(command_for_key(Key::D, PLAIN), Some(Command::SelectClip));
        // What people know from other editors.
        for (key, modifiers, command) in [
            (Key::B, CMD, Command::Split),
            (Key::D, CMD, Command::Duplicate),
            (Key::ArrowRight, SHIFT, Command::ForwardFrames),
            (Key::P, PLAIN, Command::Point),
        ] {
            assert_eq!(command_for_key(key, modifiers), Some(command));
        }
    }

    #[test]
    fn a_shortcut_is_found_by_its_words_its_group_or_its_keys() {
        for query in ["split", "SPL", "edit split", "cmd b", "⌘B", ""] {
            assert!(wanted(query, "Split", "Edit", "S / ⌘B"), "{query}");
        }
        assert!(wanted("ctrl+b", "Split", "Edit", "S / Ctrl+B"));
        assert!(!wanted("split left", "Split", "Edit", "S / ⌘B"));
    }

    #[test]
    fn the_sheet_lists_every_shortcut_once_and_narrows_as_someone_types() {
        let mut stage = crate::testing::Stage::new([640.0, 2000.0]);
        stage.settle(|ui| sheet(ui, ""));
        for (name, ..) in SHORTCUTS {
            let rows = stage.parts.iter().filter(|part| part.name == *name).count();
            assert_eq!(rows, 1, "{name}");
        }
        stage.settle(|ui| sheet(ui, "delete left"));
        stage.part("Delete left");
        assert!(!stage.parts.iter().any(|part| part.name == "Delete right"));
        stage.settle(|ui| sheet(ui, "teleport"));
        stage.part("No shortcut for that");
    }

    #[test]
    fn previous_and_next_cut_use_only_main_track_edges() {
        let mut project = Project::new("Cuts", VideoKind::default(), Canvas::square());
        let clip = |id, start, duration| {
            Item::new(
                id,
                start,
                duration,
                ItemBody::Clip(Clip::new("source", 0.0)),
            )
        };
        project.main_mut().items.push(clip("clip-1", 0.0, 2.0));
        project.main_mut().items.push(clip("clip-2", 2.0, 2.0));
        project.tracks[1].items.push(clip("overlay-1", 1.0, 2.0));
        assert_eq!(adjacent_cut(&project, 1.5, false), Some(0.0));
        assert_eq!(adjacent_cut(&project, 1.5, true), Some(2.0));
        assert_eq!(adjacent_cut(&project, 2.0, true), Some(4.0));
    }
}
