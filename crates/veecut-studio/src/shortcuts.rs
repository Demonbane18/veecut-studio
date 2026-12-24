//! Keyboard shortcuts. Key handling, tooltips and the shortcut sheet all read `SHORTCUTS`.
use eframe::egui::{Key, Modifiers};

use super::*;
use crate::kit;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Play,
    ExpandPreview,
    SafeArea,
    BackSecond,
    ForwardSecond,
    BackFrame,
    ForwardFrame,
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
    LeftTab(Tab),
    Shortcuts,
    Escape,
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
    (
        "Show or hide the safe area",
        Command::SafeArea,
        &[(PLAIN, Key::G)],
    ),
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
        "Back five seconds",
        Command::BackFive,
        &[(SHIFT, Key::ArrowLeft)],
    ),
    (
        "Forward five seconds",
        Command::ForwardFive,
        &[(SHIFT, Key::ArrowRight)],
    ),
    (
        "Start",
        Command::Start,
        &[(PLAIN, Key::Home), (PLAIN, Key::Enter)],
    ),
    ("End", Command::End, &[(PLAIN, Key::End)]),
    ("Split at the playhead", Command::Split, &[(PLAIN, Key::S)]),
    (
        "Delete before the playhead",
        Command::DeleteBefore,
        &[(PLAIN, Key::Q)],
    ),
    (
        "Delete after the playhead",
        Command::DeleteAfter,
        &[(PLAIN, Key::W)],
    ),
    (
        "Delete selection",
        Command::Delete,
        &[(PLAIN, Key::Backspace), (PLAIN, Key::Delete)],
    ),
    ("Duplicate selection", Command::Duplicate, &[(CMD, Key::D)]),
    ("Magnet", Command::Snap, &[(PLAIN, Key::N)]),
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
    ("Copy selection", Command::Copy, &[(CMD, Key::C)]),
    ("Paste at the playhead", Command::Paste, &[(CMD, Key::V)]),
    ("Select all items", Command::SelectAll, &[(CMD, Key::A)]),
    ("Undo", Command::Undo, &[(CMD, Key::Z)]),
    ("Redo", Command::Redo, &[(SHIFT_CMD, Key::Z), (CMD, Key::Y)]),
    ("Save now", Command::Save, &[(CMD, Key::S)]),
    ("Export", Command::Export, &[(CMD, Key::E)]),
    ("Ask for a change", Command::FocusAgent, &[(CMD, Key::K)]),
    (
        "Find styles in Looks, otherwise files",
        Command::FindFiles,
        &[(CMD, Key::F)],
    ),
    (
        "Find spoken words",
        Command::FindSpeech,
        &[(SHIFT_CMD, Key::F)],
    ),
    ("Zoom in", Command::ZoomIn, &[(CMD, Key::Equals)]),
    ("Zoom out", Command::ZoomOut, &[(CMD, Key::Minus)]),
    ("Fit the timeline", Command::Fit, &[(SHIFT, Key::Z)]),
    (
        "Select the clip under the playhead",
        Command::SelectClip,
        &[(PLAIN, Key::D)],
    ),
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
    // The browser's tabs, in the order they stand. 5, 6 and 8 wait for theirs.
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
        "Open Looks",
        Command::LeftTab(Tab::Looks),
        &[(CMD, Key::Num7)],
    ),
    (
        "Keyboard shortcuts",
        Command::Shortcuts,
        &[(PLAIN, Key::Questionmark), (CMD, Key::Slash)],
    ),
    (
        "Cancel, close or leave; otherwise clear the selection",
        Command::Escape,
        &[(PLAIN, Key::Escape)],
    ),
];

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

impl Studio {
    pub(super) fn shortcuts(&mut self, ctx: &egui::Context) {
        // The active subview owns Escape and the arrow keys.
        if self.caption_review.is_some()
            || self.comparison.is_some()
            || self.services.window_open()
            || (self.export.open && self.export.history.is_some())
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
            let in_dialog = self.shortcuts_open
                || self.export.open
                || self.closing.is_some()
                || self.versions.is_some()
                || self.services.style_dialog_open();
            let open = self.document.is_some();
            let command = ctx.input_mut(|input| {
                let (index, command) =
                    input.events.iter().enumerate().find_map(|(index, event)| {
                        let command = match event {
                            egui::Event::Copy if !typing => Command::Copy,
                            egui::Event::Paste(_) if !typing => Command::Paste,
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
                                if focused.is_some()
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
                                    | Command::LeftTab(_)
                                    | Command::Escape
                            )
                        {
                            return None;
                        }
                        Some((index, command))
                    })?;
                input.events.remove(index);
                if matches!(command, Command::Copy | Command::Paste) {
                    // Some platforms emit a clipboard event and the keystroke together.
                    input.events.retain(|event| match event {
                        egui::Event::Copy => command != Command::Copy,
                        egui::Event::Paste(_) => command != Command::Paste,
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
            Command::SendNote => self.run_agent(ctx),
            Command::Split => self.cut(Cut::Split),
            Command::DeleteBefore => self.cut(Cut::Before),
            Command::DeleteAfter => self.cut(Cut::After),
            Command::Delete | Command::Duplicate => {
                if let Some(doc) = &self.document {
                    let changes = if command == Command::Delete {
                        crate::timeline::delete_ops(&doc.project, &self.selection)
                    } else {
                        crate::timeline::duplicate_ops(&doc.project, &self.selection)
                    };
                    self.apply(changes);
                }
            }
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
                self.apply(inspector::take_draft(ctx));
                self.undo(command == Command::Redo);
            }
            Command::Copy => self.copy(),
            Command::Paste => self.paste(),
            Command::SelectAll => {
                if let Some(doc) = &self.document {
                    self.selection = doc
                        .project
                        .tracks
                        .iter()
                        .flat_map(|track| track.items.iter().map(|item| item.id.clone()))
                        .collect();
                }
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
                self.apply(inspector::take_draft(ctx));
                match self.save() {
                    Ok(()) => self.post_status(StatusKind::Success, "Saved"),
                    Err(error) => {
                        self.autosave_failed = true;
                        self.notice(format!("Could not save the project: {error:#}"));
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
                    if self.browse.looks.part == looks::Part::Look {
                        self.browse.looks.part = looks::Part::Styles;
                    }
                    crate::services::STYLE_SEARCH
                } else {
                    self.browse.tab = Tab::Media;
                    self.browse.media.part = media::Part::Files;
                    media::SEARCH
                };
                ctx.memory_mut(|memory| memory.request_focus(egui::Id::unique(field)));
            }
            Command::FocusAgent => self.open_ask(ctx),
            Command::Escape => {}
        }
    }

    /// Leaves one thing at a time, the most recent first.
    fn escape(&mut self, ctx: &egui::Context, focused: Option<egui::Id>, typing: bool) {
        // A drag in progress is the first thing to leave.
        if self.timeline.cancel_drag() || self.cancel_move() || self.menus.rename.take().is_some() {
            return;
        }
        // egui may clear focus in begin_pass before we see the Escape event.
        let left = |id| {
            focused == Some(id) || (focused.is_none() && ctx.memory(|m| m.had_focus_last_frame(id)))
        };
        if self.services.style_dialog_open() {
            self.services.close_style_dialog();
        } else if self.shortcuts_open {
            self.shortcuts_open = false;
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
        } else if std::mem::take(&mut self.picture.point) {
            // Also in the middle of a circle, without discarding the previous note.
            self.note_draft.drag = None;
        } else if self.browse.captions.speech.confirming {
            self.browse.captions.speech.confirming = false;
        } else if left(egui::Id::unique(speech::SEARCH)) {
            self.browse.captions.speech.clear_query();
            ctx.memory_mut(|m| m.surrender_focus(egui::Id::unique(speech::SEARCH)));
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
        }
    }

    pub(super) fn shortcut_sheet(&mut self, ctx: &egui::Context) {
        if !self.shortcuts_open {
            return;
        }
        let sheet = kit::dialog(ctx, "Shortcuts", 440.0, |ui| {
            kit::scroll(ui, "shortcuts", 560.0, |ui| {
                for &(label, _, keys) in SHORTCUTS {
                    let size = egui::vec2(ui.available_width() - 12.0, 24.0);
                    let layout = egui::Layout::left_to_right(egui::Align::Center);
                    ui.allocate_ui_with_layout(size, layout, |ui| {
                        ui.label(label);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.weak(shortcut_keys(ctx, keys));
                        });
                    });
                }
            });
        });
        self.shortcuts_open = !sheet.close;
    }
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
