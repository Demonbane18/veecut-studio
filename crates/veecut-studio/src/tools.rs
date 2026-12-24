//! The tools over the tracks, one row of icons, and the menus of a right click, which use the same
//! words. Each is a `Command`, so its key, its tooltip and what it does are those of
//! `shortcuts.rs`. One that does not fit what is selected is dimmed.
use veecut_engine::derive::{Curve, Strength, Tool, made_from};

use super::clip_tools::ClipTool;
use super::shortcuts::{Command, keys};
use super::*;
use crate::{
    icons::Icon,
    kit,
    timeline::{Copied, On, cuts, edit},
};

pub(super) const HEIGHT: f32 = 40.0;

/// Every tool: its icon and what it is called wherever it shows.
const FACES: &[(Command, Icon, &str)] = &[
    (Command::Undo, Icon::ARROW_U_UP_LEFT, "Undo"),
    (Command::Redo, Icon::ARROW_U_UP_RIGHT, "Redo"),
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
    (Command::Freeze, Icon::SNOWFLAKE, "Freeze"),
    (Command::Reverse, Icon::REWIND, "Reverse"),
    (Command::Speed, Icon::GAUGE, "Speed"),
    (Command::Crop, Icon::CROP, "Crop"),
    (Command::Mirror, Icon::FLIP_HORIZONTAL, "Mirror"),
    (Command::Turn, Icon::ARROW_CLOCKWISE, "Rotate"),
    (Command::Steady, Icon::VIBRATE, "Steady"),
    (Command::Marker, Icon::BOOKMARK_SIMPLE, "Marker"),
    (Command::Duplicate, Icon::COPY_SIMPLE, "Duplicate"),
    (Command::CutOut, Icon::SCISSORS, "Cut"),
    (Command::Copy, Icon::COPY, "Copy"),
    (Command::Paste, Icon::CLIPBOARD, "Paste"),
    (Command::PasteLook, Icon::PAINT_BRUSH, "Paste look"),
    (Command::Group, Icon::LINK, "Group"),
    (Command::Ungroup, Icon::LINK_BREAK, "Ungroup"),
    (Command::Sound, Icon::WAVEFORM, "Separate sound"),
    (Command::Follow, Icon::USER_FOCUS, "Follow the subject"),
    (Command::SelectAll, Icon::SELECTION_ALL, "Select all"),
    (Command::AddNote, Icon::CHAT_CIRCLE_DOTS, "Ask about this"),
    (Command::Fit, Icon::ARROWS_HORIZONTAL, "Fit"),
    (Command::ZoomIn, Icon::PLUS, "Zoom in"),
    (Command::ZoomOut, Icon::MINUS, "Zoom out"),
    (Command::Snap, Icon::MAGNET_STRAIGHT, "Magnet"),
];

/// The left end of the row in groups. What a narrow window has no room for goes in More.
const TOOLS: &[&[Command]] = &[
    &[Command::Undo, Command::Redo],
    &[
        Command::Split,
        Command::DeleteBefore,
        Command::DeleteAfter,
        Command::Delete,
    ],
    &[
        Command::Freeze,
        Command::Reverse,
        Command::Speed,
        Command::Crop,
        Command::Mirror,
        Command::Turn,
        Command::Steady,
    ],
    &[Command::Marker],
];

/// What is behind the three dots.
const MORE: &[&[Command]] = &[
    &[
        Command::Duplicate,
        Command::Copy,
        Command::Paste,
        Command::PasteLook,
    ],
    &[Command::Group, Command::Ungroup, Command::SelectAll],
    &[Command::Sound, Command::Follow],
    &[Command::AddNote],
];

/// The menu of an item, and what only clips have in it.
const ITEM: &[&[Command]] = &[
    &[Command::Split, Command::Duplicate],
    &[Command::Copy, Command::Paste, Command::PasteLook],
    &[Command::Group, Command::Ungroup],
];
const CLIP: &[Command] = &[
    Command::Freeze,
    Command::Reverse,
    Command::Sound,
    Command::Follow,
];

const SPEEDS: [(f64, &str); 6] = [
    (0.25, "¼x"),
    (0.5, "½x"),
    (1.0, "1x"),
    (1.5, "1.5x"),
    (2.0, "2x"),
    (4.0, "4x"),
];

/// What the toolbar remembers.
#[derive(Default)]
pub(super) struct Tools {
    speed_open: bool,
    /// The speed while its slider is dragged.
    speed: Option<f64>,
    strength: Strength,
}

fn face(command: Command) -> (Icon, &'static str) {
    let known = FACES.iter().find(|face| face.0 == command);
    known.map_or((Icon::DOTS_THREE, ""), |&(_, icon, name)| (icon, name))
}

/// The clip tool that made this clip's file, by what it named it.
fn made_with(clip: &Clip, tool: &str) -> bool {
    let name = clip.asset.rsplit_once('-').map(|(name, _)| name);
    name == Some(tool)
}

impl Studio {
    pub(super) fn toolbar(&mut self, ui: &mut egui::Ui) {
        let size = egui::vec2(ui.available_width(), HEIGHT);
        let (row, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let line = egui::Stroke::new(1.0, theme::LINE);
        ui.painter().hline(row.x_range(), row.bottom() - 1.0, line);
        let mut run = None;
        let end = |ui: &mut egui::Ui, layout| {
            let mut end = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(layout));
            end.spacing_mut().item_spacing.x = 2.0;
            end
        };

        let mut right = end(ui, egui::Layout::right_to_left(egui::Align::Center));
        for command in [Command::Fit, Command::ZoomIn] {
            self.tool(&mut right, command, &mut run);
        }
        if row.width() >= 640.0 {
            let mut level = self.timeline.zoom_level();
            let slider = kit::slider(&mut right, &mut level, 0.0..=1.0, kit::Unit::PERCENT, 104.0);
            if slider.accessible_name("Zoom").changed() {
                self.timeline.set_zoom_level(level);
            }
        }
        self.tool(&mut right, Command::ZoomOut, &mut run);
        kit::divider(&mut right);
        self.tool(&mut right, Command::Snap, &mut run);

        // A tool is 30 points wide, a divider 9, with 2 between; the dots need a place too.
        let mut room = right.min_rect().left() - row.left() - 32.0 - 10.0;
        let mut left = end(ui, egui::Layout::left_to_right(egui::Align::Center));
        let mut hidden = Vec::new();
        let mut speed = None;
        for (index, group) in TOOLS.iter().enumerate() {
            if index > 0 {
                room -= 11.0;
                if room >= 32.0 && hidden.is_empty() {
                    kit::divider(&mut left);
                }
            }
            for &command in *group {
                room -= 32.0;
                if room < 0.0 || !hidden.is_empty() {
                    hidden.push(command);
                    continue;
                }
                let tool = self.tool(&mut left, command, &mut run);
                if command == Command::Speed {
                    speed = Some(tool);
                }
            }
        }
        let more = left.add(kit::tool(Icon::DOTS_THREE, "More"));
        kit::menu(&more, |ui| {
            for (index, group) in std::iter::once(&hidden[..])
                .filter(|group| !group.is_empty())
                .chain(MORE.iter().copied())
                .enumerate()
            {
                if index > 0 {
                    ui.separator();
                }
                for &command in group {
                    self.menu_tool(ui, command, &mut run);
                }
            }
        });
        if let Some(command) = run {
            self.run_command(command, ui.ctx());
        }
        self.speed_popover(&speed.unwrap_or(more));
    }

    fn tool(
        &self,
        ui: &mut egui::Ui,
        command: Command,
        run: &mut Option<Command>,
    ) -> egui::Response {
        let (icon, name) = face(command);
        let fits = self.fits(command);
        // Dimmed, it says what it is waiting for in place of its key.
        let note = match self.waits_for(command).filter(|_| !fits) {
            Some(words) => words.to_owned(),
            None => keys(ui.ctx(), command),
        };
        let mut tool = kit::tool(icon, name).keys(note);
        if let Some(on) = self.is_on(command) {
            tool = tool.on(on);
        }
        let tool = ui.add_enabled(fits, tool);
        if tool.clicked() {
            *run = Some(command);
        }
        tool
    }

    /// The same tool as a row of a menu.
    fn menu_tool(&self, ui: &mut egui::Ui, command: Command, run: &mut Option<Command>) {
        let (icon, name) = face(command);
        let keys = keys(ui.ctx(), command);
        let row = ui
            .add_enabled_ui(self.fits(command), |ui| {
                kit::menu_row(ui, icon, name, &keys)
            })
            .inner;
        if row.clicked() {
            *run = Some(command);
        }
    }

    /// The one selected clip, and where it is.
    fn selected_clip(&self) -> Option<(&Item, &Clip)> {
        let doc = self.document.as_ref()?;
        let mut clips = edit::chosen(&doc.project, &self.selection);
        let (Some((_, item)), None) = (clips.next(), clips.next()) else {
            return None;
        };
        Some((item, item.clip()?))
    }

    /// The clip tool behind a command, as it would be used on the selected clip.
    fn clip_tool(&self, command: Command) -> Option<ClipTool> {
        let steady = || {
            let on = self
                .selected_clip()
                .is_some_and(|(_, clip)| made_with(clip, "steady"));
            (!on).then_some(Strength::Medium)
        };
        Some(match command {
            Command::Freeze => ClipTool::Freeze,
            Command::Reverse => ClipTool::Reverse,
            Command::Steady => ClipTool::Steady(steady()),
            Command::Sound => ClipTool::Sound,
            Command::Follow => ClipTool::Follow,
            _ => return None,
        })
    }

    /// Whether a tool has something to work on.
    fn fits(&self, command: Command) -> bool {
        let Some(doc) = &self.document else {
            return false;
        };
        let project = &doc.project;
        if let Some(tool) = self.clip_tool(command) {
            return self.making().is_none()
                && self.selected_clip().is_some_and(|(item, _)| {
                    tool.fits(project, &item.id)
                        && (tool != ClipTool::Freeze
                            || (item.start..=item.end()).contains(&self.playhead))
                });
        }
        match command {
            Command::Undo => !doc.undo.is_empty(),
            Command::Redo => !doc.redo.is_empty(),
            Command::Delete => !self.selection.is_empty() || self.timeline.cut.is_some(),
            Command::Duplicate | Command::Copy | Command::CutOut => !self.selection.is_empty(),
            Command::Split | Command::DeleteBefore | Command::DeleteAfter => {
                crate::timeline::cut_targets(project, &self.selection, self.playhead)
                    .next()
                    .is_some()
            }
            Command::Speed => edit::playing(project, &self.selection).next().is_some(),
            Command::Crop => self.selected_picture().is_some(),
            Command::Mirror | Command::Turn => {
                edit::pictures(project, &self.selection).next().is_some()
            }
            Command::Paste => !self.clipboard.is_empty(),
            Command::PasteLook => self.clipboard.suits(project, &self.selection),
            Command::Group => edit::can_group(project, &self.selection),
            Command::Ungroup => {
                let mut items = edit::chosen(project, &self.selection);
                items.any(|(_, item)| item.group.is_some())
            }
            _ => true,
        }
    }

    /// What a dimmed tool needs before it works.
    fn waits_for(&self, command: Command) -> Option<&'static str> {
        match command {
            Command::Freeze if self.selected_clip().is_some() => {
                Some("put the playhead on the clip")
            }
            _ if self.clip_tool(command).is_some() && self.making().is_some() => {
                Some("one at a time")
            }
            Command::Freeze
            | Command::Reverse
            | Command::Speed
            | Command::Crop
            | Command::Mirror
            | Command::Turn
            | Command::Steady => Some("select a clip"),
            _ => None,
        }
    }

    /// Whether a switch is on. None for a tool that is no switch.
    fn is_on(&self, command: Command) -> Option<bool> {
        let clip = || self.selected_clip().map(|(_, clip)| clip);
        match command {
            Command::Snap => Some(self.timeline.snapping),
            Command::Speed => Some(self.tools.speed_open),
            Command::Mirror => Some(clip().is_some_and(|clip| clip.flip_x)),
            Command::Reverse => Some(clip().is_some_and(|clip| made_with(clip, "reverse"))),
            Command::Steady => Some(clip().is_some_and(|clip| made_with(clip, "steady"))),
            _ => None,
        }
    }

    /// Does what the timeline's own tools say. `run_command` has the ones other parts share.
    pub(super) fn run_tool(&mut self, command: Command, ctx: &egui::Context) {
        if let Some(tool) = self.clip_tool(command) {
            let id = self.selected_clip().map(|(item, _)| item.id.clone());
            if let Some(id) = id.filter(|_| self.fits(command)) {
                self.use_tool(tool, id);
            }
            return;
        }
        if command == Command::Speed {
            self.tools.speed_open = !self.tools.speed_open && self.fits(command);
            return;
        }
        if command == Command::Crop {
            self.start_crop(ctx);
            return;
        }
        self.apply(inspector::take_draft(ctx));
        let Some(doc) = &self.document else { return };
        let (project, selection) = (&doc.project, &self.selection);
        match command {
            Command::Delete => {
                let changes = match &self.timeline.cut {
                    Some(cut) if selection.is_empty() => cuts::remove(project, cut),
                    _ => edit::delete_ops(project, selection),
                };
                self.timeline.cut = None;
                self.apply(changes);
            }
            Command::Duplicate => {
                if !selection.is_empty() {
                    self.take(edit::duplicate(project, selection));
                }
            }
            Command::Copy | Command::CutOut => {
                let copied = Copied::of(project, selection);
                if copied.is_empty() {
                    return;
                }
                // Paste comes as an event only while the system's clipboard holds something.
                ctx.copy_text(copied.words());
                let changes = edit::delete_ops(project, selection);
                self.clipboard = copied;
                if command == Command::CutOut {
                    self.apply(changes);
                }
            }
            Command::Paste => {
                if !self.clipboard.is_empty() {
                    self.take(edit::paste(project, &self.clipboard, self.playhead));
                }
            }
            Command::PasteLook => {
                let changes = edit::paste_look(project, &self.clipboard, selection);
                self.apply(changes);
            }
            Command::Group => {
                let changes = edit::group_ops(project, selection);
                self.apply(changes);
            }
            Command::Ungroup => {
                let changes = edit::ungroup_ops(project, selection);
                self.apply(changes);
            }
            Command::Mirror => {
                let changes = edit::mirror_ops(project, selection);
                self.apply(changes);
            }
            Command::Turn => {
                let changes = edit::turn_ops(project, selection);
                self.apply(changes);
            }
            Command::Marker => {
                let change = edit::marker_op(project, project.canvas.snap(self.playhead));
                self.apply(vec![change]);
            }
            Command::SelectAll => {
                self.selection = (project.tracks.iter())
                    .filter(|track| !track.locked)
                    .flat_map(|track| track.items.iter().map(|item| item.id.clone()))
                    .collect();
            }
            _ => {}
        }
    }

    /// Makes an edit that was worked out beforehand, and selects what it says.
    fn take(&mut self, edit: Result<edit::Edit>) {
        match edit {
            Ok(edit) => {
                if self.apply(edit.ops)
                    && let Some(doc) = &self.document
                {
                    self.selection = edit.selection;
                    self.selection.retain(|id| doc.project.find(id).is_some());
                }
            }
            Err(error) => self.notice(format!("{error:#}")),
        }
    }

    /// One speed or a curve for what is selected.
    fn speed_popover(&mut self, under: &egui::Response) {
        if !self.fits(Command::Speed) {
            self.tools.speed_open = false;
        }
        if !self.tools.speed_open {
            self.tools.speed = None;
            return;
        }
        let Some(doc) = &self.document else { return };
        let project = &doc.project;
        let clips: Vec<_> = edit::playing(project, &self.selection).take(2).collect();
        let Some((_, item, clip)) = clips.first() else {
            return;
        };
        let several = clips.len() > 1;
        let made = made_from(project, doc.dir(), &clip.asset);
        let (id, was, long) = (item.id.clone(), clip.speed, item.duration);
        let now = match made.map(|made| made.tool) {
            Some(Tool::Ramp {
                curve, strength, ..
            }) => Some((curve, strength)),
            _ => None,
        };
        let held = self.tools.speed;
        let mut speed = held.unwrap_or(was);
        let (mut change, mut ramp) = (None, None);
        let mut strength = now.map_or(self.tools.strength, |(_, strength)| strength);
        let mut open = self.tools.speed_open;
        kit::popover(under, &mut open, 300.0, |ui| {
            let chosen = ui.horizontal(|ui| kit::segments(ui, &mut speed, &SPEEDS));
            if chosen.inner {
                change = Some((speed, true));
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                // Half and double speed are as far from normal.
                let mut level = speed.log2();
                let room = ui.available_width() - 58.0;
                let unit = kit::Unit::new(100.0, 0, "");
                let slider = kit::slider(ui, &mut level, -2.0..=2.0, unit, room)
                    .accessible_name("Speed of the clip");
                if slider.changed() {
                    let to = (level.exp2() * 100.0).round() / 100.0;
                    change = Some((to, !slider.dragged()));
                } else if slider.drag_stopped() {
                    change = Some((speed, true));
                }
                ui.label(kit::Unit::TIMES.show(speed));
            });
            let clock = crate::timeline::fine_clock;
            let after = clock(long * was / speed);
            ui.weak(if several {
                "Every selected clip".to_owned()
            } else if speed == was {
                clock(long)
            } else {
                format!("{} to {after}", clock(long))
            });
            if several {
                return;
            }
            ui.separator();
            kit::card_grid(ui, 1 + Curve::ALL.len(), 1.6, None, |ui, index| {
                let curve = index.checked_sub(1).map(|index| Curve::ALL[index]);
                let on = now.map(|(curve, _)| curve) == curve;
                let card = kit::Card::new(curve.map_or("No curve", Curve::label))
                    .selected(on)
                    .without_plus();
                let card = card.show(ui, |ui, rect| curve_picture(ui, rect, curve, strength));
                if card.card.clicked() && !on {
                    ramp = Some(curve);
                }
            });
            let before = strength;
            ui.add_space(4.0);
            kit::row(ui, "Strength", |ui| {
                let all = Strength::ALL.map(|strength| (strength, strength.label()));
                kit::segments(ui, &mut strength, &all);
            });
            if strength != before
                && let Some((curve, _)) = now
            {
                ramp = Some(Some(curve));
            }
        });
        self.tools.speed_open = open;
        self.tools.strength = strength;
        if let Some((speed, done)) = change {
            self.tools.speed = (!done).then_some(speed);
            if done {
                let edit = edit::speed(project, &self.selection, speed);
                self.take(edit);
            }
        }
        if let Some(curve) = ramp {
            self.use_tool(ClipTool::Ramp(curve, strength), id);
        }
    }

    /// The menu of what was right-clicked on the timeline.
    pub(super) fn timeline_menu(&mut self, ui: &mut egui::Ui) {
        ui.set_width(210.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        let mut run = None;
        let Some(doc) = &self.document else { return };
        let project = &doc.project;
        match self.timeline.menu_on.clone() {
            On::Item(id) => {
                let Some(item) = project.item(&id) else {
                    ui.close();
                    return;
                };
                let clip = item.clip().is_some().then_some(CLIP);
                for group in ITEM.iter().copied().chain(clip) {
                    // Only what works here, or it would be a long list.
                    let fits = |command: &&Command| self.fits(**command);
                    if group.iter().any(|command| fits(&command)) {
                        for &command in group.iter().filter(fits) {
                            self.menu_tool(ui, command, &mut run);
                        }
                        ui.separator();
                    }
                }
                let ask = kit::menu_row(ui, Icon::CHAT_CIRCLE_DOTS, "Ask about this", "");
                self.menu_tool(ui, Command::Delete, &mut run);
                if ask.clicked() {
                    let ctx = ui.ctx().clone();
                    self.ask_selection(&ctx);
                    return;
                }
            }
            On::Cut(id) => {
                let own = project.item(&id).and_then(Item::clip);
                let Some(own) = own.and_then(|clip| clip.transition.clone()) else {
                    ui.close();
                    return;
                };
                let mut changes = Vec::new();
                if kit::menu_row(ui, Icon::INTERSECT, "On every cut", "").clicked() {
                    self.timeline.on_every_cut(project, &own, &mut changes);
                }
                if kit::menu_row(ui, Icon::TRASH, "Remove", "").clicked() {
                    changes = cuts::remove(project, &id);
                }
                if kit::menu_row(ui, Icon::TRASH, "Remove all", "").clicked() {
                    changes = ops::every_cut(project, None).ops;
                }
                self.apply(changes);
            }
            On::Locked(index) => {
                if kit::menu_row(ui, Icon::LOCK_SIMPLE_OPEN, "Unlock", "").clicked() {
                    self.apply(vec![Op::Set {
                        path: format!("/tracks/{index}/locked"),
                        value: json!(false),
                    }]);
                }
            }
            On::Ruler(at) => {
                let there = edit::marker_at(project, at);
                let words = if there.is_some() {
                    "Remove marker"
                } else {
                    "Marker"
                };
                if kit::menu_row(ui, Icon::BOOKMARK_SIMPLE, words, "").clicked() {
                    let change = edit::marker_op(project, at);
                    self.apply(vec![change]);
                }
                if kit::menu_row(ui, Icon::CHAT_CIRCLE_DOTS, "Ask about this", "").clicked() {
                    self.seek(at);
                    run = Some(Command::AddNote);
                }
            }
            On::Nothing(_) => {
                for command in [Command::Paste, Command::SelectAll, Command::Fit] {
                    self.menu_tool(ui, command, &mut run);
                }
            }
        }
        if let Some(command) = run {
            let ctx = ui.ctx().clone();
            self.run_command(command, &ctx);
        }
    }

    /// What the last frame of the timeline asks of the rest of the editor.
    pub(super) fn after_timeline(&mut self, before: &HashSet<String>, ctx: &egui::Context) {
        if std::mem::take(&mut self.timeline.added)
            && let Some(doc) = &self.document
        {
            let items = doc.project.tracks.iter().flat_map(|track| &track.items);
            let fresh: HashSet<String> = items
                .filter(|item| !before.contains(&item.id))
                .map(|item| item.id.clone())
                .collect();
            if !fresh.is_empty() {
                self.selection = fresh;
            }
        }
        if let Some(index) = self.timeline.refused
            && let Some(doc) = &self.document
        {
            let name = doc.project.tracks[index].name.clone();
            self.post_status(StatusKind::Warning, format!("{name} is locked."));
        }
        if let Some(words) = self.timeline.trouble.take() {
            self.post_status(StatusKind::Warning, words);
        }
        if let Some(words) = self.timeline.said.take() {
            self.post_status(StatusKind::Success, words);
        }
        for shown in std::mem::take(&mut self.timeline.menus) {
            shown.context_menu(|ui| self.timeline_menu(ui));
        }
        if std::mem::take(&mut self.timeline.wants_media)
            && let Some(file) = rfd::FileDialog::new()
                .add_filter("Video, picture or sound", MEDIA_EXTENSIONS)
                .pick_file()
        {
            self.add_first(ctx, file);
        }
    }
}

/// A speed curve as a line over the clip's length, on the scale its strongest form needs.
fn curve_picture(ui: &egui::Ui, rect: egui::Rect, curve: Option<Curve>, strength: Strength) {
    let room = rect.shrink2(egui::vec2(10.0, 9.0));
    let speed = |u: f64| curve.map_or(1.0, |curve| curve.speed(strength, u));
    // As speed is felt: from half to normal is as far as from normal to double.
    let y = |speed: f64| {
        let part = ((speed.log2() + 2.0) / 4.4).clamp(0.0, 1.0);
        egui::lerp(room.bottom()..=room.top(), part as f32)
    };
    let line = egui::Stroke::new(1.0, theme::LINE_STRONG);
    ui.painter().hline(room.x_range(), y(1.0), line);
    let points = (0..=32).map(|step| {
        let u = f64::from(step) / 32.0;
        egui::pos2(egui::lerp(room.x_range(), u as f32), y(speed(u)))
    });
    let ink = egui::Stroke::new(2.0, theme::ACCENT);
    ui.painter().add(egui::Shape::line(points.collect(), ink));
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::tests::Rig;
    use super::*;
    use crate::testing::{Part, find, key};
    use egui::{Key, Modifiers};

    /// A photo of four seconds, then a video of four whose file is gone, and a title over them.
    fn rig() -> Rig {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let ws = Workspace::init(&home.join("videos")).unwrap();
        let kind = VideoKind::TalkingHeadShort;
        let (dir, _) = ws
            .create_project("Tools", kind, Canvas::vertical())
            .unwrap();
        let path = dir.join(PROJECT_FILE);
        let mut project = Project::load(&path).unwrap();
        let photo = home.join("photo.png");
        image::RgbaImage::from_pixel(64, 64, image::Rgba([40, 90, 70, 255]))
            .save(&photo)
            .unwrap();
        for (id, path, kind, start) in [
            ("photo", photo, AssetKind::Image, 0.0),
            ("video", home.join("gone.mp4"), AssetKind::Video, 4.0),
        ] {
            let video = kind == AssetKind::Video;
            project.assets.push(Asset {
                id: id.into(),
                path,
                kind,
                role: AssetRole::Source,
                duration: if video { 20.0 } else { 0.0 },
                width: 64,
                height: 64,
                fps: if video { 30.0 } else { 0.0 },
                has_audio: false,
            });
            let clip = ItemBody::Clip(Clip::new(id, 0.0));
            let clip = Item::new(format!("a-{id}"), start, 4.0, clip);
            project.main_mut().items.push(clip);
        }
        let title = Text {
            text: "Hello".into(),
            ..Default::default()
        };
        let text = project.track_of_kind(TrackKind::Text).unwrap();
        let title = Item::new("title", 5.0, 2.0, ItemBody::Text(title));
        project.tracks[text].items.push(title);
        project.save(&path).unwrap();
        let mut rig = Rig::on(path);
        theme::set_motion(&rig.ctx, true);
        rig.frame(vec![]);
        rig
    }

    /// The tool called `name`; the settings beside the picture have some of the same names.
    fn tool<'a>(rig: &'a Rig, name: &str) -> &'a Part {
        let called = rig.parts.iter().filter(|part| part.name == name);
        called
            .max_by(|a, b| a.rect.top().total_cmp(&b.rect.top()))
            .unwrap_or_else(|| panic!("no {name} on screen"))
    }

    fn press(rig: &mut Rig, name: &str) {
        rig.frame(vec![]);
        let part = tool(rig, name);
        assert!(part.enabled, "{name} is dimmed");
        let at = part.rect.center();
        rig.pointer(at, Some(true));
        rig.pointer(at, Some(false));
        rig.frame(vec![]);
    }

    fn lit(rig: &mut Rig, name: &str) -> bool {
        rig.frame(vec![]);
        tool(rig, name).enabled
    }

    fn steps(rig: &Rig) -> usize {
        rig.studio.document.as_ref().unwrap().undo.len()
    }

    fn select(rig: &mut Rig, ids: &[&str]) {
        rig.studio.selection = ids.iter().map(|id| (*id).to_owned()).collect();
    }

    /// The middle of an item on the timeline.
    fn on(rig: &Rig, id: &str) -> egui::Pos2 {
        let (project, timeline) = (rig.project(), &rig.studio.timeline);
        let item = project.item(id).unwrap();
        let x = timeline.x_at(item.start + item.duration / 2.0).unwrap();
        let row = timeline.row_span(project.find(id).unwrap().0).unwrap();
        egui::pos2(x, row.center())
    }

    fn right_click(rig: &mut Rig, at: egui::Pos2) {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        rig.frame(vec![egui::Event::PointerMoved(at)]);
        rig.frame(vec![button(true)]);
        rig.frame(vec![button(false)]);
        rig.frame(vec![]);
    }

    #[test]
    fn a_tool_changes_the_selected_clip_and_undo_takes_it_back() {
        if !crate::services::isolated(
            module_path!(),
            "a_tool_changes_the_selected_clip_and_undo_takes_it_back",
        ) {
            return;
        }
        let mut rig = rig();
        let original = rig.project().clone();
        for name in ["Speed", "Crop", "Mirror", "Rotate", "Reverse", "Delete"] {
            assert!(!lit(&mut rig, name), "{name} with nothing selected");
        }
        select(&mut rig, &["a-photo"]);
        assert!(lit(&mut rig, "Mirror") && !lit(&mut rig, "Speed"));
        select(&mut rig, &["a-video"]);
        let clip = |rig: &Rig| rig.project().item("a-video").unwrap().clone();
        for (name, changed) in [
            ("Mirror", json!({"flip_x": true})),
            ("Rotate", json!({"turn": 1})),
        ] {
            press(&mut rig, name);
            let mut wanted = original.clone();
            let patch = Op::Patch {
                item: "a-video".into(),
                patch: changed,
            };
            ops::apply(&mut wanted, &patch).unwrap();
            assert_eq!((rig.project(), steps(&rig)), (&wanted, 1), "{name}");
            press(&mut rig, "Undo");
            assert_eq!(*rig.project(), original);
        }
        // Twice as fast from under the gauge, and as it was again.
        press(&mut rig, "Speed");
        press(&mut rig, "2x");
        assert_eq!((clip(&rig).clip().unwrap().speed, steps(&rig)), (2.0, 1));
        assert_eq!(clip(&rig).duration, 2.0);
        assert_eq!(
            rig.project().item("title").unwrap().start,
            4.5,
            "it went along"
        );
        press(&mut rig, "1x");
        assert_eq!(clip(&rig), *original.item("a-video").unwrap());
        rig.key(Key::Escape);
        rig.frame(vec![]);
        assert!(find(&rig.parts, "Strength").is_none(), "Escape closes it");
        // A marker is set and taken away with the same button.
        press(&mut rig, "Marker");
        assert_eq!(rig.project().markers.len(), 1);
        press(&mut rig, "Marker");
        assert!(rig.project().markers.is_empty());
    }

    #[test]
    fn copies_and_groups_are_made_with_keys_and_never_while_typing() {
        if !crate::services::isolated(
            module_path!(),
            "copies_and_groups_are_made_with_keys_and_never_while_typing",
        ) {
            return;
        }
        let mut rig = rig();
        let original = rig.project().clone();
        let keys = || {
            let (cmd, shift) = (Modifiers::COMMAND, Modifiers::SHIFT);
            vec![
                key(Key::S, Modifiers::NONE),
                key(Key::B, cmd),
                key(Key::G, cmd),
                key(Key::D, cmd),
                key(Key::M, shift),
                key(Key::V, cmd | shift),
                key(Key::Backspace, Modifiers::NONE),
                egui::Event::Copy,
                egui::Event::Paste("words".into()),
                egui::Event::Cut,
            ]
        };
        select(&mut rig, &["a-video", "title"]);
        rig.studio.seek(5.5);
        press(&mut rig, "Search files");
        for event in keys() {
            rig.frame(vec![event]);
        }
        assert_eq!((rig.project(), steps(&rig)), (&original, 0));
        rig.key(Key::Escape);

        // Out of the field the same keys work, each one step.
        select(&mut rig, &["a-video", "title"]);
        rig.frame(vec![key(Key::G, Modifiers::COMMAND)]);
        let group = |rig: &Rig, id: &str| rig.project().item(id).unwrap().group.clone();
        assert!(group(&rig, "title").is_some());
        assert_eq!(group(&rig, "title"), group(&rig, "a-video"));
        rig.frame(vec![egui::Event::Copy]);
        rig.frame(vec![egui::Event::Paste("anything".into())]);
        assert_eq!(steps(&rig), 2);
        assert_eq!(rig.project().main().items.len(), 3);
        assert_eq!(rig.studio.selection.len(), 2, "the copies are selected");
        assert!(!rig.studio.selection.contains("title"));
        rig.frame(vec![egui::Event::Cut]);
        assert_eq!(rig.project().main().items.len(), 2);
        assert_eq!(steps(&rig), 3);
        for _ in 0..3 {
            rig.frame(vec![key(Key::Z, Modifiers::COMMAND)]);
        }
        assert_eq!(*rig.project(), original);
    }

    #[test]
    fn a_right_click_offers_what_works_there() {
        if !crate::services::isolated(module_path!(), "a_right_click_offers_what_works_there") {
            return;
        }
        let mut rig = rig();
        let title = on(&rig, "title");
        right_click(&mut rig, title);
        assert_eq!(rig.studio.selection, HashSet::from(["title".to_owned()]));
        assert!(
            !rig.sees("Follow the subject") && !rig.sees("Group"),
            "a title is one item"
        );
        press(&mut rig, "Duplicate");
        let texts = |rig: &Rig| {
            let items = rig.project().tracks.iter().flat_map(|track| &track.items);
            items
                .filter(|item| matches!(item.body, ItemBody::Text(_)))
                .count()
        };
        assert_eq!((texts(&rig), steps(&rig)), (2, 1));
        rig.studio.undo(false);
        // A locked track offers its key.
        let text = rig.project().find("title").unwrap().0;
        rig.studio.apply(vec![Op::Set {
            path: format!("/tracks/{text}/locked"),
            value: json!(true),
        }]);
        rig.frame(vec![]);
        let title = on(&rig, "title");
        right_click(&mut rig, title);
        assert!(!rig.sees("Duplicate"));
        press(&mut rig, "Unlock");
        assert!(!rig.project().tracks[text].locked);
        // A transition has its own.
        let wanted = Transition {
            kind: TransitionKind::Dip,
            duration: 0.5,
        };
        let on_cut = ops::one_cut(rig.project(), "a-video", Some(&wanted));
        rig.studio.apply(on_cut.ops);
        rig.frame(vec![]);
        rig.frame(vec![]);
        let mark = rig.parts.iter().find(|part| part.name.starts_with("Dip"));
        let mark = mark.expect("a mark on the cut").rect.center();
        right_click(&mut rig, mark);
        assert!(!rig.sees("Duplicate"));
        press(&mut rig, "Remove all");
        let clip = rig.project().item("a-video").unwrap().clip().unwrap();
        assert_eq!(clip.transition, None);
        // On nothing there is no item to work on.
        let empty = egui::pos2(rig.studio.timeline.x_at(1.0).unwrap(), title.y);
        right_click(&mut rig, empty);
        press(&mut rig, "Select all");
        assert_eq!(rig.studio.selection.len(), 3);
    }

    #[test]
    fn a_narrow_window_puts_the_rest_of_the_tools_behind_the_dots() {
        if !crate::services::isolated(
            module_path!(),
            "a_narrow_window_puts_the_rest_of_the_tools_behind_the_dots",
        ) {
            return;
        }
        let mut rig = rig();
        for size in [egui::vec2(738.0, 492.0), egui::vec2(1440.0, 900.0)] {
            rig.size = size;
            rig.frame(vec![]);
            rig.frame(vec![]);
            let seen = |rig: &Rig, command: Command| rig.sees(face(command).1);
            let tools = || TOOLS.iter().copied().flatten().copied();
            let (here, rest): (Vec<_>, Vec<_>) = tools().partition(|tool| seen(&rig, *tool));
            assert_eq!(rest.is_empty(), size.x > 1000.0);
            assert_eq!(here[..], tools().collect::<Vec<_>>()[..here.len()]);
            press(&mut rig, "More");
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
            for command in rest
                .into_iter()
                .chain(MORE.iter().copied().flatten().copied())
            {
                let part = find(&rig.parts, face(command).1);
                let part = part.unwrap_or_else(|| panic!("no {}", face(command).1));
                assert!(screen.contains_rect(part.rect), "{part:?} is cut off");
            }
            rig.key(Key::Escape);
        }
    }
}
