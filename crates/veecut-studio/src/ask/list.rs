//! The list over the field: the next steps for this edit, few enough that the picture stays in
//! sight, everything VeeCut can do itself after
//! "/", what a request can point at after "@", and the grey words Tab takes.
use veecut_engine::actions::{self, Action, Group, InputKind, Open, Paid};

use super::super::*;
use super::{Says, cursor, note_field, orders, set_cursor};
use crate::{
    icons::Icon,
    kit,
    notes::{Step, What},
};

/// A row and the gap under it.
pub(super) const ROW: f32 = 33.0;
const HEADING: f32 = 24.0;
/// The frame around the rows.
const FRAME: f32 = 14.0;

#[derive(Default)]
pub(super) struct List {
    /// The row the arrow keys are on.
    picked: Option<usize>,
    /// Every action shows, whatever was typed.
    all: bool,
    /// Escape folded it. It opens again with the next letter.
    folded: bool,
    /// It was drawn, so Escape has something to fold.
    shown: bool,
    /// How far back the earlier requests are that the arrow key brings.
    recalled: Option<usize>,
}

impl List {
    pub fn show_all(&mut self) {
        (self.all, self.folded, self.picked) = (true, false, None);
    }

    /// Folds an open list of actions or things. False when there is none.
    pub fn fold(&mut self) -> bool {
        if !self.shown || self.folded {
            return false;
        }
        (self.folded, self.all, self.picked) = (true, false, None);
        true
    }

    pub fn typed(&mut self) {
        *self = Self::default();
    }
}

#[derive(Clone)]
pub(super) enum Pick {
    /// Does it at once: free, and one step to undo.
    Run(Step),
    /// The same for several.
    Do(Vec<Step>),
    /// What was typed is what this row says.
    Send,
    /// Words to finish or to send.
    Fill(String),
    /// A name that goes where the "@" was.
    Name(String),
    Attach(What),
    Point,
    /// The styles, to see before choosing.
    Styles,
    /// Where the thing is picked by hand.
    Open(Open),
    Export,
    /// Every action VeeCut has.
    Everything,
    /// Skills of others that match this, to look at before adding one.
    Skills(String),
}

pub(super) struct Choice {
    pub icon: Icon,
    pub words: String,
    note: String,
    pub pick: Pick,
    /// The action a right click takes off the suggestions.
    suggested: Option<&'static str>,
}

/// Rows under headings.
#[derive(Default)]
pub(super) struct Choices {
    groups: Vec<(String, Vec<Choice>)>,
    /// A menu a person opened, whose first row Enter takes.
    menu: bool,
    /// As many of the first rows are only close to what was typed.
    near: usize,
}

impl Choices {
    pub fn is_empty(&self) -> bool {
        self.groups.iter().all(|(_, rows)| rows.is_empty())
    }

    fn rows(&self) -> impl Iterator<Item = &Choice> {
        self.groups.iter().flat_map(|(_, rows)| rows)
    }

    fn add(&mut self, heading: impl Into<String>, rows: Vec<Choice>) {
        if !rows.is_empty() {
            self.groups.push((heading.into(), rows));
        }
    }
}

pub(super) fn action_icon(id: &str) -> Icon {
    let icon = actions::find(id).and_then(|action| Icon::named(action.icon));
    icon.unwrap_or(Icon::LIGHTNING)
}

/// What people ask an agent for, by the kind of video. None of it is something VeeCut does alone.
pub(super) fn examples(kind: VideoKind) -> [&'static str; 3] {
    match kind {
        VideoKind::TalkingHeadShort => [
            "Write a stronger first line",
            "Make the middle part funnier",
            "Show a picture of what I talk about",
        ],
        VideoKind::TalkingHeadLong => [
            "Add a chapter title for each topic",
            "Find where it gets boring and fix it",
            "Show a picture of what I talk about",
        ],
        VideoKind::Tutorial => [
            "Zoom in on every click",
            "Add a title for each step",
            "Blur my name wherever it shows",
        ],
        VideoKind::Podcast => [
            "Leave out where we repeat ourselves",
            "Find the three best moments",
            "Put both our names on screen",
        ],
        VideoKind::Clips => [
            "Find an even stronger moment",
            "Write a stronger first line",
            "Say in a title why it matters",
        ],
        VideoKind::Vlog => [
            "Leave out the boring shots",
            "Add the name of each place",
            "Put the best shot first",
        ],
        VideoKind::Explainer => [
            "Add a heading to each part",
            "Put the numbers I say on screen",
            "Hold each picture a bit longer",
        ],
        VideoKind::Promo => [
            "Write a stronger last line",
            "Put the best shot first",
            "Show what it does in the first second",
        ],
        VideoKind::MusicVideo => [
            "Match the shots to the words",
            "Show the lyrics",
            "Flash when the drop hits",
        ],
        VideoKind::Documentary => [
            "Add the dates I mention",
            "Find pictures for the empty parts",
            "Make the opening more dramatic",
        ],
    }
}

/// What an action's words look like in the box when it needs something typed, and where the cursor
/// goes. None when it runs as it is.
pub(super) fn template(action: &Action) -> Option<(String, usize)> {
    let needed: Vec<_> = action.inputs.iter().filter(|i| i.required).collect();
    let first = needed.first()?;
    let words = action.words[0];
    if matches!(first.kind, InputKind::File { .. }) {
        let words = format!("{words} @");
        let end = words.chars().count();
        return Some((words, end));
    }
    let gaps = vec!["“”"; needed.len()].join(" to ");
    let at = words.chars().count() + 2;
    // A name tag without a role is the common one.
    Some((format!("{words} {gaps}"), at))
}

fn group_name(group: Group) -> &'static str {
    match group {
        Group::Cut => "Cut",
        Group::Captions => "Captions",
        Group::Text => "Text",
        Group::Sound => "Sound",
        Group::Picture => "Picture",
        Group::Motion => "Motion",
        Group::Shape => "Ratio",
        Group::Make => "Edit",
        Group::Check => "Check",
    }
}

/// Whether every word of `query` begins a word of `text`.
fn found(query: &str, text: &str) -> bool {
    let text = text.to_lowercase();
    let mut words = query.split_whitespace();
    words.all(|part| {
        let part = part.to_lowercase();
        text.split(|c: char| !c.is_alphanumeric() && c != ':')
            .any(|word| word.starts_with(&part))
    })
}

/// The rest of the first of `phrases` that goes on where `typed` stops.
fn completion<'a>(typed: &str, phrases: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let wanted = typed.to_lowercase();
    let wanted = wanted.trim_start();
    if wanted.chars().count() < 2 {
        return None;
    }
    phrases.into_iter().find_map(|phrase| {
        let lower = phrase.to_lowercase();
        // Letters whose lower case is longer would shift the place to cut at.
        let rest = (lower.len() == phrase.len())
            .then(|| lower.strip_prefix(wanted))
            .flatten()
            .filter(|rest| !rest.trim().is_empty())?;
        Some(phrase[phrase.len() - rest.len()..].to_owned())
    })
}

/// What was typed after the last "and": the part that is still being written.
fn last_part(typed: &str) -> &str {
    let lower = typed.to_lowercase();
    if lower.len() != typed.len() {
        return typed;
    }
    let joins = [" and ", " then ", " at ", " tapos ", ", "];
    let ends = joins
        .iter()
        .filter_map(|join| lower.rfind(join).map(|at| at + join.len()));
    typed.get(ends.max().unwrap_or(0)..).unwrap_or(typed)
}

/// Whether an action's words are Tagalog or Taglish.
fn taglish(words: &str) -> bool {
    let marks = ["ang", "ng", "mo", "yung", "sa", "gawing"];
    words.split(' ').any(|word| marks.contains(&word))
}

impl Studio {
    /// The "@…" the cursor is in: where it begins, in letters, and what follows it.
    fn at_word(&self, ctx: &egui::Context) -> Option<(usize, String)> {
        let letters: Vec<char> = self.services.prompt.chars().collect();
        let end = cursor(ctx).unwrap_or(letters.len()).min(letters.len());
        let start = letters[..end].iter().rposition(|c| *c == '@')?;
        let begins = start == 0 || letters[start - 1].is_whitespace();
        let query: String = letters[start + 1..end].iter().collect();
        (begins && !query.contains(char::is_whitespace)).then_some((start, query))
    }

    pub(super) fn choices(&self, ctx: &egui::Context) -> Choices {
        let words = self.services.prompt.as_str();
        let elsewhere = self.picture.point || self.ask.voice.busy();
        if self.ask.list.folded || self.document.is_none() || elsewhere {
            return Choices::default();
        }
        if let Some((_, query)) = self.at_word(ctx) {
            self.things(&query)
        } else if self.ask.list.all {
            self.actions("")
        } else if let Some(query) = words.strip_prefix('/') {
            self.actions(query)
        } else {
            self.next_steps(words.trim())
        }
    }

    /// What comes closest to words VeeCut did not understand, best first.
    pub(super) fn closest(&self) -> Vec<Choice> {
        const MOST: usize = 3;
        let near = &self.ask.mind.answer.near;
        let said = near.say.iter().map(|steps| Choice {
            icon: steps
                .first()
                .map_or(Icon::LIGHTNING, |step| action_icon(&step.action)),
            words: note_flow::in_words(steps),
            note: String::new(),
            pick: Pick::Do(steps.clone()),
            suggested: None,
        });
        let place = near.open.map(place_row);
        let like = near.like.as_ref().map(|like| Choice {
            icon: Icon::PENCIL_SIMPLE,
            words: like.clone(),
            note: String::new(),
            pick: Pick::Fill(like.clone()),
            suggested: None,
        });
        let new = |action: &&&'static Action| {
            let mut said = near.say.iter().flatten();
            let there = near.open.is_some() && orders::picked_in(action.id) == near.open;
            !there && said.all(|step| step.action != action.id)
        };
        let others = near
            .actions
            .iter()
            .filter(new)
            .map(|action| self.action_row(action));
        place
            .into_iter()
            .chain(said)
            .chain(like)
            .chain(others)
            .take(MOST)
            .collect()
    }

    /// The few best next steps for this edit and the way to all of them; with something typed,
    /// those that go with it.
    fn next_steps(&self, words: &str) -> Choices {
        let mut choices = Choices::default();
        let Some(doc) = &self.document else {
            return choices;
        };
        if self.has_section() || !self.note_draft.things.is_empty() && words.is_empty() {
            return choices;
        }
        // A question about what was typed comes first.
        if !matches!(self.ask.says, None | Some(Says::Did(_) | Says::Failed(_))) {
            return choices;
        }
        let mind = &self.ask.mind;
        let most = self.ask.rows.max(2);
        let mut here = Vec::new();
        let mut said = None;
        if !words.is_empty()
            && let Some(steps) = self.here()
        {
            said = steps.first().map(|step| step.action.clone());
            let mut words = note_flow::in_words(&steps);
            if let Some(then) = mind.answer.then {
                words = format!("{words}, then {}", crate::changes::go_on(&then.words()));
            }
            here.push(Choice {
                icon: action_icon(&steps[0].action),
                words,
                note: "↩".into(),
                pick: Pick::Send,
                suggested: None,
            });
        } else if let Some(order) = self.order() {
            here.push(Choice {
                icon: order.icon(),
                words: order.words(),
                note: "↩".into(),
                pick: Pick::Send,
                suggested: None,
            });
        }
        if !words.is_empty()
            && let Some(paid) = self.paid()
        {
            let (icon, does) = match paid {
                Paid::Song(_) => (Icon::MUSIC_NOTES, "Make a song…".into()),
                Paid::Sound(_) => (Icon::WAVEFORM, "Make a sound…".into()),
                Paid::Voice { voice, .. } => {
                    let named = voice.as_deref().and_then(veecut_engine::speak::find_voice);
                    let does = match named {
                        Some(voice) => format!("Read it in {}'s voice…", voice.name),
                        None => "Choose a voice of Higgsfield…".into(),
                    };
                    (Icon::MICROPHONE, does)
                }
            };
            here.push(Choice {
                icon,
                words: does,
                note: "you see the price first".into(),
                pick: Pick::Send,
                suggested: None,
            });
        }
        if here.is_empty() {
            here.extend(orders::to_pick(words).map(|open| Choice {
                note: "↩".into(),
                ..place_row(open)
            }));
        }
        // Nobody who asks for a better video knows yet of what.
        let vague = said.is_none() && orders::vague(words);
        for suggestion in mind.suggestions(self.ask.last) {
            let action = actions::find(suggestion.action);
            let fits = words.is_empty()
                || vague
                || found(words, &suggestion.text)
                || action.is_some_and(|a| a.words.iter().any(|way| found(words, way)));
            if !fits || said.as_deref() == Some(suggestion.action) {
                continue;
            }
            here.push(suggested(suggestion));
        }
        // Words that go on as something it does are not finished yet.
        if !words.is_empty() && here.is_empty() && mind.settled() {
            let mut near = self.closest();
            near.truncate(most);
            choices.near = near.len();
            choices.add("Closest", near);
        }
        if !words.is_empty() || doc.project.duration() <= 0.0 {
            here.truncate(most);
        } else if let Some(kind) = self.services.taker() {
            here.truncate(most.div_ceil(2));
            let left = most - here.len();
            let rows = examples(doc.project.kind).into_iter().take(left);
            here.extend(rows.map(|words| Choice {
                icon: Icon::CHAT_CIRCLE_TEXT,
                words: words.into(),
                note: format!("with {}", kind.label()),
                pick: Pick::Fill(words.into()),
                suggested: None,
            }));
        } else {
            here.truncate(most - 1);
            here.push(Choice {
                icon: Icon::LIST,
                words: "Everything VeeCut can do".into(),
                note: String::new(),
                pick: Pick::Everything,
                suggested: None,
            });
        }
        choices.add("", here);
        if self.services.agent.is_some()
            && let Some((title, found)) = self.services.goes_with(words)
        {
            let rows = found.into_iter().map(|found| Choice {
                icon: Icon::PUZZLE_PIECE,
                words: found.name.clone(),
                note: found.description,
                pick: match found.add {
                    Some(_) => Pick::Skills(found.name),
                    None => Pick::Fill(format!("{words} Also use the {} skill.", found.name)),
                },
                suggested: None,
            });
            choices.add(format!("Goes with {title}"), rows.collect());
        }
        choices
    }

    fn action_row(&self, action: &'static Action) -> Choice {
        let ready = self.ask.mind.suggestions(None);
        let ready = ready.into_iter().find(|s| s.action == action.id);
        let pick = match template(action) {
            _ if action.id == "apply_style" => Pick::Styles,
            _ if let Some(place) = orders::picked_in(action.id) => Pick::Open(place),
            Some((words, _)) => Pick::Fill(words),
            None => Pick::Run(ready.map_or_else(
                || Step {
                    action: action.id.into(),
                    inputs: actions::Inputs::new(),
                    text: action.name.into(),
                },
                step,
            )),
        };
        let more = if matches!(pick, Pick::Fill(_) | Pick::Styles | Pick::Open(_)) {
            "…"
        } else {
            ""
        };
        Choice {
            icon: action_icon(action.id),
            words: format!("{}{more}", action.name),
            note: action.about.into(),
            pick,
            suggested: None,
        }
    }

    /// Everything VeeCut does itself, then the person's skills for their agent.
    fn actions(&self, query: &str) -> Choices {
        let mut choices = Choices {
            menu: true,
            ..Default::default()
        };
        let Some(doc) = &self.document else {
            return choices;
        };
        let kind = doc.project.kind;
        let fits = |action: &&Action| action.kinds.is_empty() || action.kinds.contains(&kind);
        let mut groups: Vec<(Group, Vec<Choice>)> = Vec::new();
        for action in actions::all().iter().filter(fits) {
            let words = action.words.iter().any(|way| found(query, way));
            if !(words || found(query, action.name) || found(query, action.about)) {
                continue;
            }
            let row = self.action_row(action);
            match groups.iter_mut().find(|(group, _)| *group == action.group) {
                Some((_, rows)) => rows.push(row),
                None => groups.push((action.group, vec![row])),
            }
        }
        for (group, rows) in groups {
            choices.add(group_name(group), rows);
        }
        if found(query, "Export the video") {
            let export = Choice {
                icon: Icon::EXPORT,
                words: "Export…".into(),
                note: "Makes the finished video".into(),
                pick: Pick::Export,
                suggested: None,
            };
            choices.add("Finish", vec![export]);
        }
        if let Some(kind) = self.services.taker() {
            let skills = self.services.agent_skills();
            let rows = skills.filter(|(name, about)| found(query, name) || found(query, about));
            let rows = rows.map(|(name, about)| Choice {
                icon: Icon::PUZZLE_PIECE,
                words: name.into(),
                note: about.into(),
                pick: Pick::Fill(format!("Use the {name} skill: ")),
                suggested: None,
            });
            choices.add(format!("Skills for {}", kind.label()), rows.collect());
        }
        choices
    }

    /// What a request can point at: this moment, a spot or a stretch to mark, and the items and
    /// files by their words, names and times.
    fn things(&self, query: &str) -> Choices {
        /// More than anybody scrolls through; typing finds the rest.
        const MOST: usize = 40;
        let mut choices = Choices {
            menu: true,
            ..Default::default()
        };
        let Some(doc) = &self.document else {
            return choices;
        };
        let clock = crate::timeline::format_clock;
        let row = |icon, words: &str, note: String, pick| Choice {
            icon,
            words: words.into(),
            note,
            pick,
            suggested: None,
        };
        let here = playback::paused_frame_time(&doc.project, self.playhead);
        let marks = [
            (
                Icon::MAP_PIN,
                "This moment",
                clock(here),
                Pick::Attach(What::Moment(here)),
            ),
            (
                Icon::SELECTION,
                "Spot on the picture…",
                "circle it".into(),
                Pick::Point,
            ),
            (
                Icon::ARROWS_HORIZONTAL,
                "Part of the video…",
                "drag along the times".into(),
                Pick::Point,
            ),
        ];
        let marks = marks
            .into_iter()
            .filter(|(_, words, ..)| found(query, words));
        choices.add(
            "Point at",
            marks.map(|(i, w, n, p)| row(i, w, n, p)).collect(),
        );

        let mut items = Vec::new();
        for kind in [
            TrackKind::Main,
            TrackKind::Text,
            TrackKind::Overlay,
            TrackKind::Audio,
            TrackKind::Captions,
        ] {
            for track in doc
                .project
                .tracks
                .iter()
                .filter(|t| t.kind == kind && !t.hidden)
            {
                for item in &track.items {
                    let name = notes::kind(track, item);
                    let time = clock(item.start);
                    let label = crate::timeline::item_label(item, &doc.project, track.kind);
                    if items.len() < MOST && found(query, &format!("{label} {name} {time}")) {
                        let icon = match kind {
                            TrackKind::Main => Icon::FILM_STRIP,
                            TrackKind::Text => Icon::TEXT_T,
                            TrackKind::Audio => Icon::MUSIC_NOTES,
                            TrackKind::Captions => Icon::CLOSED_CAPTIONING,
                            TrackKind::Overlay => Icon::STACK,
                        };
                        let pick = Pick::Attach(What::Item(item.id.clone()));
                        items.push(row(icon, &label, format!("{name}  {time}"), pick));
                    }
                }
            }
        }
        choices.add("In the video", items);
        let files = doc.project.assets.iter().filter_map(|asset| {
            let name = asset_name(asset);
            let icon = match asset.kind {
                AssetKind::Video => Icon::FILE_VIDEO,
                AssetKind::Audio => Icon::FILE_AUDIO,
                AssetKind::Image => Icon::IMAGE,
                AssetKind::Lut => return None,
            };
            let fits = !own_business(asset) && found(query, &name);
            fits.then(|| row(icon, &name, "file".into(), Pick::Name(name.clone())))
        });
        choices.add("Files", files.take(MOST).collect());
        choices
    }

    /// The keys that walk through the list, before the field gets them. What Enter took, if any.
    pub(super) fn list_keys(&mut self, ctx: &egui::Context, choices: &Choices) -> Option<Pick> {
        use egui::{Key, Modifiers};
        if !ctx.memory(|memory| memory.has_focus(note_field())) {
            return None;
        }
        let count = choices.rows().count();
        let picked = self.ask.list.picked.filter(|at| *at < count);
        let picked = picked.or((choices.menu && count > 0).then_some(0));
        let key = |key| ctx.input_mut(|input| input.consume_key(Modifiers::NONE, key));
        let several = self.services.prompt.contains('\n');
        if count > 0 && !(several && picked.is_none()) && key(Key::ArrowDown) {
            self.ask.list.picked = Some(picked.map_or(0, |at| (at + 1) % count));
            return None;
        }
        if let Some(at) = picked
            && count > 0
            && key(Key::ArrowUp)
        {
            self.ask.list.picked = match at {
                0 if choices.menu => Some(count - 1),
                0 => None,
                at => Some(at - 1),
            };
            return None;
        }
        let recalls = self.services.prompt.is_empty() || self.ask.list.recalled.is_some();
        if picked.is_none() && recalls && key(Key::ArrowUp) {
            self.recall(ctx);
            return None;
        }
        if let Some(at) = picked
            && (key(Key::Enter) || choices.menu && key(Key::Tab))
        {
            return choices.rows().nth(at).map(|row| row.pick.clone());
        }
        None
    }

    /// Brings back what was typed before, one request further each time.
    fn recall(&mut self, ctx: &egui::Context) {
        let typed: Vec<&str> = {
            let rows = self.notes.rows.iter().rev().filter(|note| note.typed);
            rows.map(|note| note.marker.note.as_str()).collect()
        };
        let next = self.ask.list.recalled.map_or(0, |at| at + 1);
        let Some(words) = typed.get(next).map(|words| (*words).to_owned()) else {
            return;
        };
        self.fill_ask(words, ctx);
        self.typed(false);
        self.ask.list.recalled = Some(next);
    }

    pub(super) fn list_ui(
        &mut self,
        ui: &mut egui::Ui,
        choices: &Choices,
        width: f32,
        most: f32,
    ) -> Option<Pick> {
        let mut pick = None;
        let picked = self.ask.list.picked.or(choices.menu.then_some(0));
        let moved = ui.input(|input| {
            input.key_pressed(egui::Key::ArrowDown) || input.key_pressed(egui::Key::ArrowUp)
        });
        self.ask.list.shown = true;
        let frame = egui::Frame::new()
            .fill(theme::BG_FLOAT)
            .stroke(egui::Stroke::new(1.0, theme::LINE_STRONG))
            .corner_radius(12)
            .shadow(ui.visuals().popup_shadow)
            .inner_margin(6);
        frame.show(ui, |ui| {
            ui.set_width(width - FRAME);
            // A menu somebody opened shows one more, and scrolls.
            let rows = (self.ask.rows + usize::from(choices.menu)) as f32 * ROW;
            let headed = choices.menu || choices.near > 0;
            let heading = if headed { HEADING } else { 0.0 };
            let most = (most - FRAME).min(rows + heading).max(2.0 * ROW);
            egui::ScrollArea::vertical()
                .id_salt("ask_list")
                .max_height(most)
                .min_scrolled_height(most)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    let mut index = 0;
                    for (heading, rows) in &choices.groups {
                        if !heading.is_empty() {
                            let size = egui::vec2(ui.available_width(), HEADING);
                            let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                            let words = egui::RichText::new(heading).small();
                            let rect = rect.shrink2(egui::vec2(10.0, 0.0));
                            kit::line(ui, rect, words, theme::TEXT_MUTED, egui::Align::Min);
                        }
                        for row in rows {
                            let on = picked == Some(index);
                            let icon = row.icon.tint(theme::ACCENT);
                            let shown = kit::pick_row(ui, icon, &row.words, &row.note, on);
                            if on && moved {
                                shown.scroll_to_me(None);
                            }
                            if shown.clicked() {
                                pick = Some(row.pick.clone());
                            }
                            if let Some(action) = row.suggested {
                                self.dismiss_menu(&shown, action);
                            }
                            index += 1;
                        }
                    }
                });
        });
        pick
    }

    pub(super) fn take_pick(&mut self, pick: Pick, ctx: &egui::Context) {
        let asked = self.at_word(ctx);
        // The "/" and what followed it were for the list.
        let slash = self.services.prompt.starts_with('/');
        let clear = |studio: &mut Self| {
            if slash {
                studio.services.prompt.clear();
            }
        };
        match pick {
            Pick::Send => {
                self.send(ctx);
                return;
            }
            Pick::Run(_) | Pick::Do(_) => {
                clear(self);
                if self.services.prompt.is_empty() || self.ask.list.all {
                    self.ask.list = List::default();
                } else {
                    // The words led to this row, so they are done with.
                    self.services.prompt.clear();
                }
                match pick {
                    Pick::Run(step) => self.run_step(step),
                    Pick::Do(steps) => self.send_steps(steps),
                    _ => {}
                }
                self.ask.close(ctx);
                return;
            }
            Pick::Fill(words) => {
                let gap = words.find("“”").map(|at| words[..at].chars().count() + 1);
                self.fill_ask(words, ctx);
                self.typed(true);
                if let Some(at) = gap {
                    set_cursor(ctx, at);
                }
                return;
            }
            Pick::Open(place) => {
                self.words_done(ctx);
                self.open_place(place, ctx);
                return;
            }
            Pick::Styles => {
                clear(self);
                self.ask.close(ctx);
                self.browse.tab = Tab::Looks;
                self.browse.looks.part = looks::Part::Styles;
                return;
            }
            Pick::Export => {
                clear(self);
                self.ask.close(ctx);
                self.open_export();
                return;
            }
            Pick::Everything => {
                self.open_actions(ctx);
                return;
            }
            // What was typed stays, for when the skill is added.
            Pick::Skills(query) => {
                self.ask.close(ctx);
                self.services.find_skills(query);
                return;
            }
            Pick::Name(_) | Pick::Attach(_) | Pick::Point => {}
        }
        // The name goes where the "@" stands.
        let mut at = cursor(ctx).unwrap_or(self.services.prompt.chars().count());
        if let Some((start, query)) = asked {
            let taken = start..start + 1 + query.chars().count();
            let letters = self.services.prompt.chars().enumerate();
            self.services.prompt = letters
                .filter(|(n, _)| !taken.contains(n))
                .map(|(_, letter)| letter)
                .collect();
            at = start;
        }
        match pick {
            Pick::Name(name) => {
                let end = self.put_in(at, &name);
                self.open_ask(ctx);
                set_cursor(ctx, end);
            }
            Pick::Attach(what) => {
                self.ask.gap = Some(at);
                self.attach(what, ctx);
            }
            Pick::Point => {
                self.ask.gap = Some(at);
                self.start_pointing(ctx);
            }
            _ => {}
        }
    }

    /// The grey words that would go on from what is typed: one of this edit's next steps, an
    /// earlier request, or anything VeeCut can do. With nothing typed, an example that would
    /// really change this edit.
    pub(super) fn ghost(&self, ctx: &egui::Context) -> Option<String> {
        let words = self.services.prompt.as_str();
        let doc = self.document.as_ref()?;
        if self.ask.list.all || words.contains('\n') || self.has_section() {
            return None;
        }
        let end = words.chars().count();
        if !words.is_empty() && cursor(ctx).is_some_and(|at| at != end) {
            return None;
        }
        let next = self.ask.mind.suggestions(self.ask.last);
        let next = next.iter().filter_map(|s| actions::find(s.action));
        if words.is_empty() {
            if !self.note_draft.things.is_empty() || !self.scope_items().is_empty() {
                return None;
            }
            return example(next, self.speaks_taglish());
        }
        let part = last_part(words);
        let earlier = self.notes.rows.iter().rev().filter(|note| note.typed);
        let earlier = earlier.map(|note| note.marker.note.as_str());
        let kind = doc.project.kind;
        let fits = |a: &&Action| a.kinds.is_empty() || a.kinds.contains(&kind);
        let all = actions::all().iter().filter(fits);
        let agent = self.services.agent.map(|_| examples(kind));
        completion(words, earlier)
            .or_else(|| {
                let ways = next.chain(all).flat_map(|action| action.words.iter());
                completion(part, ways.copied())
            })
            .or_else(|| completion(words, agent.into_iter().flatten()))
    }

    /// Tab, or the right arrow, takes the grey words.
    pub(super) fn takes_ghost(&self, ctx: &egui::Context) -> bool {
        use egui::{Key, Modifiers};
        ctx.memory(|memory| memory.has_focus(note_field()))
            && ctx.input_mut(|input| {
                input.consume_key(Modifiers::NONE, Key::Tab)
                    || input.consume_key(Modifiers::NONE, Key::ArrowRight)
            })
    }

    /// The workspace is set to Tagalog, which Taglish counts as.
    fn speaks_taglish(&self) -> bool {
        let language = &self.browse.captions.language;
        language.as_ref().is_some_and(|(_, code)| code == "tl")
    }
}

/// A next step to press.
pub(super) fn suggested(suggestion: &actions::Suggestion) -> Choice {
    Choice {
        icon: action_icon(suggestion.action),
        words: suggestion.text.clone(),
        note: suggestion.detail.clone(),
        pick: Pick::Run(step(suggestion)),
        suggested: Some(suggestion.action),
    }
}

fn place_row(open: Open) -> Choice {
    let (icon, words) = orders::place(open);
    Choice {
        icon,
        words: format!("{words}…"),
        note: String::new(),
        pick: Pick::Open(open),
        suggested: None,
    }
}

fn step(suggestion: &actions::Suggestion) -> Step {
    let mut inputs = suggestion.inputs.clone();
    if suggestion.action == "add_title" {
        // Its words are only an example: without them they are typed on the picture.
        inputs.remove("text");
    }
    Step {
        action: suggestion.action.into(),
        inputs,
        text: suggestion.text.clone(),
    }
}

/// "cut the pauses and add captions", from the two best next steps that need nothing typed.
fn example<'a>(next: impl Iterator<Item = &'a Action>, tagalog: bool) -> Option<String> {
    let mut ways = next
        .filter(|action| template(action).is_none())
        .filter_map(|action| {
            let mut ways = action.words.iter();
            ways.find(|way| taglish(way) == tagalog && way.contains(' '))
        });
    let first = ways.next()?;
    let join = if tagalog { "tapos" } else { "and" };
    Some(match ways.next() {
        Some(second) => format!("{first} {join} {second}"),
        None => (*first).to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use veecut_engine::actions::Scene;

    /// An edit of two clips with a few words, beside its workspace.
    fn scene(kind: VideoKind, check: impl Fn(&Scene)) {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: tmp.path().into(),
        };
        let (dir, mut project) = ws
            .create_project("words", kind, Canvas::vertical())
            .unwrap();
        for name in ["talk.mp4", "earth.jpg"] {
            project.assets.push(Asset {
                id: name.into(),
                path: name.into(),
                kind: if name == "talk.mp4" {
                    AssetKind::Video
                } else {
                    AssetKind::Image
                },
                role: AssetRole::Source,
                duration: 20.0,
                width: 1080,
                height: 1920,
                fps: 30.0,
                has_audio: name == "talk.mp4",
            });
        }
        let clip = ItemBody::Clip(Clip::new("talk.mp4", 0.0));
        project
            .main_mut()
            .items
            .push(Item::new("c", 0.0, 20.0, clip));
        check(&Scene {
            ws: &ws,
            project: &project,
            file: &dir.join(PROJECT_FILE),
            at: 1.0,
            selection: &[],
        });
    }

    #[test]
    fn what_an_action_puts_in_the_box_is_understood_once_it_is_filled_in() {
        scene(VideoKind::TalkingHeadShort, |scene| {
            // Styles have a page of their own to choose from.
            for action in actions::all().iter().filter(|a| a.id != "apply_style") {
                let Some((words, at)) = template(action) else {
                    continue;
                };
                let filled = match words.strip_suffix('@') {
                    Some(words) => format!("{words}earth.jpg"),
                    None => {
                        assert_eq!(words.chars().nth(at), Some('”'), "{words}");
                        words.replace("“”", "“Hello”")
                    }
                };
                let understood = actions::understand(&filled, scene);
                assert!(
                    understood.iter().any(|step| step.action == action.id),
                    "{} wrote {filled:?}, which means {understood:?}",
                    action.id
                );
            }
        });
    }

    #[test]
    fn the_grey_example_is_something_veecut_does_itself_in_both_languages() {
        for tagalog in [false, true] {
            for ids in [
                ["cut_pauses", "add_captions"],
                ["add_music", "make_shorter"],
            ] {
                let next = ids.iter().filter_map(|id| actions::find(id));
                let words = example(next, tagalog).unwrap();
                scene(VideoKind::TalkingHeadShort, |scene| {
                    let steps = actions::understand(&words, scene);
                    let found: Vec<_> = steps.iter().map(|step| step.action).collect();
                    assert_eq!(found, ids, "{words}");
                });
            }
        }
    }

    #[test]
    fn what_is_offered_with_an_agent_is_nothing_veecut_would_have_done_for_free() {
        use VideoKind::*;
        for kind in [
            TalkingHeadShort,
            TalkingHeadLong,
            Tutorial,
            Podcast,
            Clips,
            Vlog,
            Explainer,
            Promo,
            MusicVideo,
            Documentary,
        ] {
            scene(kind, |scene| {
                for words in examples(kind) {
                    let steps = actions::understand(words, scene);
                    assert!(steps.is_empty(), "{words}: {steps:?}");
                }
            });
        }
    }

    #[test]
    fn typing_is_completed_from_where_it_stops() {
        let phrases = ["cut the pauses", "Add captions"];
        let rest = |typed| completion(last_part(typed), phrases);
        assert_eq!(rest("cut the").as_deref(), Some(" pauses"));
        assert_eq!(rest("Cut the p").as_deref(), Some("auses"));
        assert_eq!(rest("cut the pauses and add").as_deref(), Some(" captions"));
        assert_eq!(rest("cut the pauses"), None, "nothing is left to add");
        assert_eq!(rest("c"), None, "one letter is a guess");
        assert_eq!(rest("make it funny"), None);
        assert_eq!(rest("ÎÏİ add"), None);
    }
}
