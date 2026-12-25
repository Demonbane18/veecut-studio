//! What can be set about the thing that is selected, or about the project when nothing is. One
//! file has the form of one kind of thing, `fields.rs` the rows they are made of, `place.rs` where
//! things stand on the picture, and `pictures.rs` the small pictures on the cards.
//!
//! A form gets the item it edits and returns true when the person changed it. [`show`] turns the
//! difference into one op. What a form cannot do itself, such as choosing a file or showing the
//! footage to crop it, it leaves in [`Inspector::wish`].

use std::{
    cell::RefCell,
    collections::HashSet,
    ops::RangeInclusive,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use eframe::egui::{self, DragValue, Id, Response, TextEdit, Ui, emath::Numeric};
use serde_json::{Map, Value, json};
use veecut_engine::{
    derive::{Curve, Strength},
    graphics::{CaptionPlacement, FaceFit, Graphics},
    ops::Op,
    project::*,
    render::math::pose_at,
    stickers,
    style::{Placement, Spot},
};

use crate::{
    app::{AUTO_REVIEW_AT, AUTO_SUMMARY_PREFIX},
    icons::Icon,
    kit::{self, Unit},
    theme::{self, WARN, content_color},
};

mod backdrop;
mod camera;
mod caption;
mod clip;
mod color;
pub(crate) mod crop;
mod cut;
mod effects;
mod fields;
mod keys;
mod moves;
mod pictures;
mod place;
mod project;
mod review;
mod shape;
mod size;
mod sound;
mod speed;
mod text;

pub(crate) use backdrop::show_background;
pub(crate) use caption::{caption_height, captions, marked_word};
pub(crate) use crop::subject;
pub(crate) use effects::usual_effect;
use fields::*;
pub(crate) use fields::{draft, finish_frame, patch_op, take_draft};
use moves::Phase;
use pictures::Pictures;
pub(crate) use place::{Change, Place, Scene};
pub(crate) use project::{adjust, strength};
#[cfg(test)]
pub(crate) use review::summary;
pub(crate) use review::{
    Checked, check_row, finding_row, moment, needs_review, pending_reviews, receipt, time_in,
};
pub(crate) use text::text_position;

#[derive(Clone, Copy, Debug, Default, PartialEq, Hash)]
enum Tab {
    #[default]
    Video,
    Text,
    Words,
    Shape,
    Style,
    Speed,
    Audio,
    Motion,
    Color,
}

/// What the inspector remembers between frames.
#[derive(Default)]
pub(crate) struct Inspector {
    tab: Tab,
    phase: Phase,
    /// The items that get a keyframe from every change, because their diamond was pressed.
    pub keyed: HashSet<String>,
    /// What a form asked for that needs the rest of the editor.
    pub wish: Option<Wish>,
    /// A clip tool is at work; how strongly it blurs what is behind the person when it does that,
    /// 0 for taking it away.
    pub dressing: Option<Option<f32>>,
    /// The browser shows the caption looks, so the captions of the edit do not show them again.
    pub looks_open: bool,
    /// Several things are selected, so nothing about one of them alone.
    many: bool,
    pictures: Pictures,
    /// The word of a caption that is open, by its caption.
    word: Option<(String, usize)>,
    /// How strong the next speed curve is, and that of the curve there is.
    strength: Strength,
    ramped: Option<Strength>,
    fonts_open: Option<Id>,
    font_query: String,
    /// Whether the model that finds people is on this computer, once somebody asked.
    person: Option<Arc<OnceLock<bool>>>,
}

/// What a form cannot do itself.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Wish {
    Crop,
    /// Click the colour of the green screen on the footage.
    Dropper,
    /// Blur what is behind the person, or take it away with a blur of 0, in this clip or the whole
    /// video.
    Person {
        blur: f32,
        whole: bool,
    },
    /// Put words between the person and what is behind them.
    Behind,
    Ramp(Option<Curve>, Strength),
    Reverse,
    /// Choose a picture to stand behind the video.
    Backdrop,
    /// Choose a `.cube` file for the filter.
    Lut,
    /// Move the cuts onto the beat of the music.
    Beat,
    /// Give the captions this look, in pages of as many words as it shows.
    Captions(Box<CaptionStyle>),
    /// Play from one moment to another.
    Play(f64, f64),
}

impl Inspector {
    /// Takes in the small pictures that were drawn since the last frame.
    pub fn poll(&mut self, ctx: &egui::Context) {
        self.pictures.poll(ctx);
    }

    /// The Speed tool: goes to that tab.
    pub fn show_speed(&mut self) {
        self.tab = Tab::Speed;
    }

    /// Where a clip gets its fades.
    pub fn show_motion(&mut self) {
        self.tab = Tab::Motion;
    }

    /// Where a title, or the captions, get their font.
    pub fn show_font(&mut self, captions: bool) {
        self.tab = if captions { Tab::Style } else { Tab::Text };
    }

    /// All cards have their pictures.
    pub fn idle(&self) -> bool {
        self.pictures.idle()
    }

    /// Whether cutting out a person needs no download. Finding out reads the whole model, so
    /// nothing is said about it until that is done.
    fn person_ready(&mut self, ctx: &egui::Context) -> bool {
        let known = self.person.get_or_insert_with(|| {
            let known = Arc::new(OnceLock::new());
            let (found, ctx) = (known.clone(), ctx.clone());
            std::thread::spawn(move || {
                let _ = found.set(veecut_engine::matte::ready());
                ctx.request_repaint();
            });
            known
        });
        known.get().copied().unwrap_or(true)
    }

    /// Looks for the model again, now that it may have been downloaded.
    pub fn forget_model(&mut self) {
        self.person = None;
    }
}

/// The selected items, or the project when nothing is selected.
pub(crate) fn show(
    ui: &mut Ui,
    state: &mut Inspector,
    scene: &Scene,
    selection: &HashSet<String>,
) -> Vec<Op> {
    let mut ops = Vec::new();
    ui.push_id("inspector", |ui| {
        let mut chosen = chosen(scene.project, selection);
        let Some((kind, item)) = chosen.next() else {
            scroll(ui, "project", |ui| {
                project::form(ui, state, scene, &mut ops)
            });
            return;
        };
        let others: Vec<(TrackKind, &Item)> = chosen.collect();
        if !others
            .iter()
            .all(|(other, another)| alike(kind, item, *other, another))
        {
            // A title and a clip have no settings in common.
            return;
        }
        state.many = !others.is_empty();
        ui.push_id(item.id.as_str(), |ui| {
            item_form(ui, state, scene, kind, item, &mut ops);
        });
        for index in 0..ops.len() {
            let same: Vec<Op> = others
                .iter()
                .filter_map(|(_, other)| for_another(&ops[index], item, other))
                .collect();
            ops.extend(same);
        }
    });
    finish_form(ui, ops)
}

/// What is selected, in the order it stands on the timeline.
fn chosen<'a>(
    project: &'a Project,
    selection: &'a HashSet<String>,
) -> impl Iterator<Item = (TrackKind, &'a Item)> {
    let all = project
        .tracks
        .iter()
        .flat_map(|track| track.items.iter().map(|item| (track.kind, item)));
    all.filter(|(_, item)| selection.contains(&item.id))
}

/// Things that have the same settings, so that one change fits both.
fn alike(kind: TrackKind, item: &Item, other: TrackKind, another: &Item) -> bool {
    kind == other && std::mem::discriminant(&item.body) == std::mem::discriminant(&another.body)
}

/// The same change for another selected item, without what is its own: its words, its times, where
/// it stands and its other effects.
fn for_another(op: &Op, item: &Item, other: &Item) -> Option<Op> {
    const OWN: [&str; 12] = [
        "text", "words", "start", "duration", "src_in", "motion", "frame", "position", "crop",
        "focus", "zooms", "mask",
    ];
    match op {
        Op::SetSpeed { item: id, speed } if *id == item.id => Some(Op::SetSpeed {
            item: other.id.clone(),
            speed: *speed,
        }),
        Op::Patch { item: id, patch } if *id == item.id => {
            let mut patch = patch.clone();
            let fields = patch.as_object_mut()?;
            fields.retain(|name, _| !OWN.contains(&name.as_str()));
            if let Some(list) = fields.get_mut("effects") {
                let next: Vec<Effect> = serde_json::from_value(list.take()).unwrap_or_default();
                *list = json!(effects::same_change(&item.effects, &next, &other.effects));
            }
            (!fields.is_empty()).then(|| Op::Patch {
                item: other.id.clone(),
                patch,
            })
        }
        _ => None,
    }
}

fn tabs(scene: &Scene, kind: TrackKind, item: &Item) -> &'static [(Tab, &'static str)] {
    const SOUND: &[(Tab, &str)] = &[(Tab::Audio, "Audio"), (Tab::Speed, "Speed")];
    const PICTURE: &[(Tab, &str)] = &[
        (Tab::Video, "Picture"),
        (Tab::Motion, "Motion"),
        (Tab::Color, "Color"),
    ];
    const SILENT: &[(Tab, &str)] = &[
        (Tab::Video, "Video"),
        (Tab::Speed, "Speed"),
        (Tab::Motion, "Motion"),
        (Tab::Color, "Color"),
    ];
    const VIDEO: &[(Tab, &str)] = &[
        (Tab::Video, "Video"),
        (Tab::Speed, "Speed"),
        (Tab::Audio, "Audio"),
        (Tab::Motion, "Motion"),
        (Tab::Color, "Color"),
    ];
    match &item.body {
        ItemBody::Clip(_) if kind == TrackKind::Audio => SOUND,
        ItemBody::Clip(_) if stickers::is_sticker(scene.project, item) => {
            &[(Tab::Video, "Sticker"), (Tab::Motion, "Motion")]
        }
        ItemBody::Clip(clip) => {
            let asset = scene.project.asset(&clip.asset);
            match asset.map(|asset| (asset.kind, asset.has_audio)) {
                Some((AssetKind::Audio, _)) => SOUND,
                Some((AssetKind::Image, _)) => PICTURE,
                Some((_, false)) => SILENT,
                _ => VIDEO,
            }
        }
        ItemBody::Text(_) => &[
            (Tab::Text, "Text"),
            (Tab::Style, "Style"),
            (Tab::Motion, "Motion"),
        ],
        ItemBody::Caption(_) => &[(Tab::Words, "Words"), (Tab::Style, "Style")],
        ItemBody::Shape(_) => &[(Tab::Shape, "Shape"), (Tab::Motion, "Motion")],
        ItemBody::Adjust(_) => &[(Tab::Shape, "Effect"), (Tab::Motion, "Motion")],
    }
}

fn item_form(
    ui: &mut Ui,
    state: &mut Inspector,
    scene: &Scene,
    kind: TrackKind,
    item: &Item,
    ops: &mut Vec<Op>,
) {
    let mut all = tabs(scene, kind, item);
    if state.many && matches!(item.body, ItemBody::Caption(_)) {
        // Every caption has words of its own; the look is one for all.
        all = &all[1..];
    }
    let mut tab = state.tab;
    if !all.iter().any(|(known, _)| *known == tab) {
        tab = all[0].0;
    }
    if kit::tabs(ui, &mut tab, all) {
        state.tab = tab;
    }
    ui.separator();
    let canvas = &scene.project.canvas;
    let mut edited = item.clone();
    let next = &mut edited;
    scroll(ui, tab, |ui| {
        let changed = match tab {
            Tab::Video => clip::form(ui, state, scene, kind, next, ops),
            Tab::Speed => speed::form(ui, state, scene, next, ops),
            Tab::Audio => sound::form(ui, state, scene, kind, next),
            Tab::Color => color::form(ui, state, scene, next),
            Tab::Motion => motion(ui, state, scene, kind, next, ops),
            Tab::Text => text::words_form(ui, state, scene, kind, next),
            Tab::Words => caption::form(ui, state, scene, next),
            Tab::Style => style(ui, state, scene, kind, next, ops),
            Tab::Shape => {
                let mut changed = false;
                let mut placed = true;
                match &mut next.body {
                    ItemBody::Shape(shape) => {
                        changed |= shape::form(ui, shape, canvas.height as f32);
                    }
                    ItemBody::Adjust(all) => {
                        placed = all.frame.is_some();
                        changed |= effects::list(ui, &mut next.effects, canvas);
                    }
                    _ => {}
                }
                if placed && !state.many {
                    changed |= size::form(ui, state, scene, kind, next);
                }
                if matches!(next.body, ItemBody::Shape(_)) {
                    changed |= effects::blend(ui, &mut next.blend);
                    changed |= effects::form(ui, &mut next.effects, canvas);
                }
                changed
            }
        };
        if changed {
            ops.extend(patch_op(item, next));
        }
        apply_to_all(ui, scene, item, tab, ops);
        ui.add_space(8.0);
        if !state.many {
            footer(ui, scene, item);
        }
    });
}

/// A form longer than the panel. The tabs above it stay.
fn scroll(ui: &mut Ui, id: impl egui::AsIdSalt, form: impl FnOnce(&mut Ui)) {
    // Always as wide as beside the bar: cards get lower in a narrower form, so one that just fits
    // would show and hide the bar in turns.
    let width = ui.available_width() - ui.spacing().scroll.allocated_width();
    egui::ScrollArea::vertical()
        .id_salt(id)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(width);
            form(ui);
        });
}

/// How words are dressed.
fn style(
    ui: &mut Ui,
    state: &mut Inspector,
    scene: &Scene,
    kind: TrackKind,
    item: &mut Item,
    ops: &mut Vec<Op>,
) -> bool {
    match &mut item.body {
        ItemBody::Text(text) => {
            let mut changed = text::style_form(ui, state, scene, text);
            // Words behind a person are part of the picture under them.
            if kind == TrackKind::Overlay && text.preset != TextPreset::Mega {
                changed |= effects::blend(ui, &mut item.blend);
                changed |= effects::form(ui, &mut item.effects, &scene.project.canvas);
            }
            changed
        }
        ItemBody::Caption(page) => {
            caption::style(ui, state, scene, Some(page), ops);
            false
        }
        _ => false,
    }
}

/// How an item comes, goes and moves, and for a clip the camera over it.
fn motion(
    ui: &mut Ui,
    state: &mut Inspector,
    scene: &Scene,
    kind: TrackKind,
    item: &mut Item,
    ops: &mut Vec<Op>,
) -> bool {
    let mut changed = moves::form(ui, state, scene, item);
    ui.add_space(4.0);
    if matches!(&item.body, ItemBody::Adjust(all) if all.frame.is_none()) && !state.many {
        // An effect over the whole video has no size or place, only this.
        changed |= size::opacity(ui, scene, kind, item);
    }
    if item.clip().is_some() && !stickers::is_sticker(scene.project, item) {
        changed |= camera::movement(ui, state, scene, kind, item);
        if !state.many {
            changed |= camera::zooms(ui, state, scene, item);
        }
        changed |= camera::transition(ui, state, scene, item, ops);
    }
    if !state.many {
        ui.separator();
        changed |= keys::form(ui, state, scene, item);
    }
    changed
}

/// Gives what this tab sets to every other clip on the track.
fn apply_to_all(ui: &mut Ui, scene: &Scene, item: &Item, tab: Tab, ops: &mut Vec<Op>) {
    let fields: &[&str] = match tab {
        Tab::Color => &["filter", "tune", "grade"],
        Tab::Audio => &["volume", "muted", "clean", "voice", "heard"],
        Tab::Motion => &["anim"],
        _ => return,
    };
    if item.clip().is_none() {
        return;
    }
    let Some((t, _)) = scene.project.find(&item.id) else {
        return;
    };
    let others: Vec<&Item> = scene.project.tracks[t]
        .items
        .iter()
        .filter(|other| other.id != item.id && other.clip().is_some())
        .collect();
    if others.is_empty() {
        return;
    }
    ui.add_space(6.0);
    if ui.button((Icon::STACK, "Apply to all clips")).clicked() {
        ops.extend(
            others
                .into_iter()
                .filter_map(|other| same_fields(item, other, fields)),
        );
    }
}

/// Makes these fields of `other` what they are on `item`.
fn same_fields(item: &Item, other: &Item, fields: &[&str]) -> Option<Op> {
    let (own, now) = (
        serde_json::to_value(item).ok()?,
        serde_json::to_value(other).ok()?,
    );
    let patch: Map<String, Value> = fields
        .iter()
        .filter(|field| own.get(**field) != now.get(**field))
        .map(|field| {
            let value = own.get(*field).cloned().unwrap_or(Value::Null);
            ((*field).to_owned(), value)
        })
        .collect();
    (!patch.is_empty()).then(|| Op::Patch {
        item: other.id.clone(),
        patch: Value::Object(patch),
    })
}

/// Which file and when, for whoever wants to know.
fn footer(ui: &mut Ui, scene: &Scene, item: &Item) {
    let clock = crate::timeline::fine_clock;
    let mut words = format!("{} to {}", clock(item.start), clock(item.end()));
    let asset = item
        .clip()
        .and_then(|clip| scene.project.asset(&clip.asset));
    if let Some(asset) = asset {
        let name = match asset.kind {
            AssetKind::Audio => crate::app::sound_name(scene.project, asset),
            _ => crate::app::asset_name(asset),
        };
        words = format!("{name}, {words}");
    }
    let words = egui::RichText::new(words).small().color(theme::TEXT_MUTED);
    ui.add(egui::Label::new(words).truncate())
        .on_hover_text(&item.id);
}

/// The words of a title or a caption, to type over them on the picture.
pub(crate) fn words(item: &Item) -> Option<String> {
    match &item.body {
        ItemBody::Text(text) => Some(text.text.clone()),
        ItemBody::Caption(page) => Some(caption::line(&page.words)),
        _ => None,
    }
}

/// The item with other words. None when there are none, which would leave nothing to see.
pub(crate) fn with_words(item: &Item, words: &str) -> Option<Item> {
    if words.trim().is_empty() {
        return None;
    }
    let mut next = item.clone();
    match &mut next.body {
        ItemBody::Text(text) => text.text = words.to_owned(),
        ItemBody::Caption(page) => caption::apply_line(&mut page.words, words, item.duration),
        _ => return None,
    }
    Some(next)
}

/// Asks the player to play from `at`.
pub(crate) fn request_play(ctx: &egui::Context, at: f64) {
    ctx.data_mut(|data| data.insert_temp(Id::unique("play-this-part"), at));
}

pub(crate) fn take_play(ctx: &egui::Context) -> Option<f64> {
    ctx.data_mut(|data| data.remove_temp(Id::unique("play-this-part")))
}

/// Asks for the playhead at `at`.
fn request_seek(ctx: &egui::Context, at: f64) {
    ctx.data_mut(|data| data.insert_temp(Id::unique("go-to-this-moment"), at));
}

pub(crate) fn take_seek(ctx: &egui::Context) -> Option<f64> {
    ctx.data_mut(|data| data.remove_temp(Id::unique("go-to-this-moment")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use veecut_engine::ops;

    fn text_item() -> Item {
        Item::new(
            "t1",
            0.0,
            2.0,
            ItemBody::Text(Text {
                text: "Hi".into(),
                preset: TextPreset::Card,
                style: TextStyle {
                    color: Some(Color::YELLOW),
                    size: Some(0.1),
                    ..Default::default()
                },
                position: Some(Point::CENTER),
                anim_in: Anim::Fade,
                anim_out: Anim::None,
                ..Default::default()
            }),
        )
    }

    /// The inspector alone, tall enough to show a whole form.
    struct Desk {
        stage: crate::testing::Stage,
        state: Inspector,
        project: Project,
        selection: HashSet<String>,
        playhead: f64,
        steps: usize,
    }

    impl Desk {
        fn new(selected: &[&str]) -> Self {
            Self {
                stage: crate::testing::Stage::new([320.0, 2600.0]),
                state: Inspector::default(),
                project: place::tests::project(),
                selection: selected.iter().map(|id| (*id).to_owned()).collect(),
                playhead: 1.0,
                steps: 0,
            }
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> Vec<Op> {
            let keyed = self.state.keyed.clone();
            let scene = Scene {
                playhead: self.playhead,
                ..place::tests::scene(&self.project, &keyed, 0.0)
            };
            let mut ops = Vec::new();
            let (state, selection) = (&mut self.state, &self.selection);
            self.stage
                .frame(events, |ui| ops = show(ui, state, &scene, selection));
            if !ops.is_empty() {
                ops::apply_all(&mut self.project, &ops).unwrap();
                self.steps += 1;
            }
            if let Some(Wish::Captions(look)) = &self.state.wish {
                self.project =
                    veecut_engine::actions::restyle_captions(&self.project, look).unwrap();
                self.steps += 1;
                self.state.wish = None;
                // The words stand in new captions.
                let page = veecut_engine::captions::current(&self.project).first();
                self.selection.extend(page.map(|page| page.id.clone()));
            }
            ops
        }

        fn click(&mut self, name: &str) -> &mut Self {
            self.frame(vec![]);
            self.frame(vec![]);
            let at = self.stage.part(name).rect.center();
            for event in crate::testing::click_at(at) {
                self.frame(vec![event]);
            }
            self
        }

        /// Clicks the middle of a slider, not its name or the number beside it.
        fn slide(&mut self, name: &str) {
            self.frame(vec![]);
            self.frame(vec![]);
            let is =
                |part: &&crate::testing::Part| part.name == name && part.role == egui::Role::Slider;
            let rail = self.stage.parts.iter().find(is).unwrap().rect;
            for event in crate::testing::click_at(rail.center()) {
                self.frame(vec![event]);
            }
        }

        fn sees(&self, name: &str) -> bool {
            crate::testing::find(&self.stage.parts, name).is_some()
        }

        fn item(&self, id: &str) -> &Item {
            self.project.item(id).unwrap()
        }
    }

    #[test]
    fn looking_at_every_tab_changes_nothing() {
        let mut project = place::tests::project();
        let words = ["Magandang", "umaga"].map(|text| Word {
            text: text.into(),
            start: 0.0,
            end: 1.0,
            emphasis: false,
        });
        let page = Caption {
            words: words.into(),
        };
        let effect = ItemBody::Adjust(Adjust::default());
        for (kind, id, body) in [
            (TrackKind::Captions, "page", ItemBody::Caption(page)),
            (TrackKind::Overlay, "effect", effect),
        ] {
            let track = project.tracks.iter_mut().find(|track| track.kind == kind);
            track.unwrap().items.push(Item::new(id, 0.0, 6.0, body));
        }
        for id in ["base", "pip", "shape", "title", "page", "effect", ""] {
            let mut desk = Desk::new(&[id]);
            desk.project = project.clone();
            let keyed = HashSet::new();
            let scene = place::tests::scene(&project, &keyed, 0.0);
            let names = scene
                .find(id)
                .map_or(&[][..], |(kind, item)| tabs(&scene, kind, item));
            for _ in 0..3 {
                desk.frame(vec![]);
            }
            for (_, name) in names {
                desk.click(name);
                for _ in 0..3 {
                    desk.frame(vec![]);
                }
            }
            assert_eq!((&desk.project, desk.steps), (&project, 0), "{id}");
        }
    }

    #[test]
    fn a_card_is_one_step_and_plays_what_it_does() {
        let mut desk = Desk::new(&["title"]);
        desk.click("Motion").click("Pop");
        let ItemBody::Text(text) = &desk.item("title").body else {
            unreachable!()
        };
        assert_eq!((text.anim_in, desk.steps), (Anim::Pop, 1));
        let Some(Wish::Play(from, to)) = desk.state.wish.take() else {
            panic!("nothing plays")
        };
        assert!(from == 0.0 && to > TEXT_SHORT && to < 2.0, "{from} {to}");
        // The same card again is no edit.
        desk.click("Pop");
        assert_eq!(desk.steps, 1);

        // A clip that hides the background shows it once one is chosen.
        let mut desk = Desk::new(&["base"]);
        desk.click("Blur");
        assert!(matches!(
            desk.project.canvas.backdrop,
            Some(Backdrop::Blur { .. })
        ));
        assert_eq!(desk.item("base").clip().unwrap().fit, Fit::Contain);
        assert_eq!(desk.steps, 1);
    }

    #[test]
    fn a_background_shows_beside_every_clip_and_goes_again() {
        let mut desk = Desk::new(&[]);
        let mut second = desk.item("base").clone();
        (second.id, second.start) = ("second".into(), 6.0);
        second.clip_mut().unwrap().focus = Some(Point::new(0.7, 0.4));
        desk.project.main_mut().items.push(second);
        let before = desk.project.clone();
        let fits = |desk: &Desk| ["base", "second"].map(|id| desk.item(id).clip().unwrap().fit);
        desk.click("Blur");
        assert_eq!((fits(&desk), desk.steps), ([Fit::Contain; 2], 1));
        // Without one they fill the video again, around what they were framed around.
        desk.click("None");
        assert_eq!((&desk.project.tracks, desk.steps), (&before.tracks, 2));
        assert_eq!(desk.project.canvas, before.canvas);

        // Footage in the shape of the video leaves no room, so nothing is offered.
        let photo = &mut desk.project.assets[0];
        (photo.width, photo.height) = (900, 1600);
        desk.frame(vec![]);
        desk.frame(vec![]);
        assert!(!desk.sees("Blur"));
    }

    #[test]
    fn a_picture_chosen_for_the_background_shows_beside_the_clips() {
        let mut project = place::tests::project();
        let asset = project.assets[0].id.clone();
        project.canvas.backdrop = Some(Backdrop::Image { asset });
        show_background(&mut project, "");
        assert_eq!(
            project.item("base").unwrap().clip().unwrap().fit,
            Fit::Contain
        );
        // A picture over the video is not what hides it.
        assert_eq!(project.item("pip").unwrap().clip().unwrap().fit, Fit::Cover);
    }

    /// The desk with a caption while a face fills the upper half of the picture.
    fn captioned() -> Desk {
        let mut desk = Desk::new(&["page"]);
        let words = ["Magandang", "umaga"].map(|text| Word {
            text: text.into(),
            start: 0.0,
            end: 2.0,
            emphasis: false,
        });
        let page = ItemBody::Caption(Caption {
            words: words.into(),
        });
        let track = desk.project.track_of_kind(TrackKind::Captions).unwrap();
        let track = &mut desk.project.tracks[track];
        track.items.push(Item::new("page", 0.0, 2.0, page));
        desk.project.captions.position = 0.25;
        let photo = &mut desk.project.assets[0];
        (photo.kind, photo.duration) = (AssetKind::Video, 60.0);
        let faces = (0..8).map(|n| FaceSample {
            t: f64::from(n),
            x: 0.4,
            y: 0.05,
            w: 0.2,
            h: 0.45,
        });
        desk.project.faces.insert("photo".into(), faces.collect());
        if let Some(text) = desk.project.track_of_kind(TrackKind::Text) {
            desk.project.tracks[text].items.clear();
        }
        desk
    }

    fn drawn(project: &Project) -> f32 {
        let page = Graphics::new().caption_placement_at(project, 1.0).unwrap();
        page.bounds.y + page.bounds.h / 2.0
    }

    #[test]
    fn captions_stand_where_the_card_says() {
        let mut desk = captioned();
        assert!(drawn(&desk.project) > 0.5, "off the face by themselves");
        desk.click("Style").click("Upper");
        assert!((drawn(&desk.project) - 0.25).abs() < 0.01);
        assert!(!desk.sees("1 page hidden to keep faces and text clear"));
        // What a look changes is not the place somebody chose.
        desk.click("Clean");
        assert!((drawn(&desk.project) - 0.25).abs() < 0.01);
        desk.click("Lower");
        assert!((drawn(&desk.project) - 0.75).abs() < 0.01);
        desk.click("Auto");
        assert!(drawn(&desk.project) > 0.5);
        assert_eq!(desk.steps, 4);
    }

    #[test]
    fn the_caption_looks_stand_once_on_the_screen() {
        let mut desk = Desk::new(&["page"]);
        let page = ItemBody::Caption(Caption {
            words: vec![Word {
                text: "Hello".into(),
                start: 0.0,
                end: 1.0,
                emphasis: false,
            }],
        });
        let track = desk.project.track_of_kind(TrackKind::Captions).unwrap();
        let page = Item::new("page", 0.0, 6.0, page);
        desk.project.tracks[track].items.push(page);
        desk.click("Style");
        desk.frame(vec![]);
        assert!(desk.sees("Big yellow") && desk.sees("Animation"));
        // The browser shows the same ones, larger.
        desk.state.looks_open = true;
        desk.frame(vec![]);
        desk.frame(vec![]);
        assert!(!desk.sees("Big yellow") && desk.sees("Animation"));
    }

    /// Words behind a person are as large as the picture lets them be, and say how large that is
    /// once somebody takes over.
    #[test]
    fn words_that_fit_themselves_keep_their_size_when_somebody_takes_over() {
        let mut desk = Desk::new(&["title"]);
        if let ItemBody::Text(text) = &mut desk.project.item_mut("title").unwrap().body {
            (text.text, text.preset) = ("WONDERFUL".into(), TextPreset::Mega);
        }
        let width = |desk: &Desk| {
            let keyed = HashSet::new();
            let scene = place::tests::scene(&desk.project, &keyed, 1.0);
            let (kind, item) = scene.find("title").unwrap();
            scene.place(kind, item).unwrap().width
        };
        let before = width(&desk);
        desk.frame(vec![]);
        desk.frame(vec![]);
        assert!(!desk.sees("Size"), "VeeCut chooses it");
        desk.click("Auto size");
        let ItemBody::Text(text) = &desk.item("title").body else {
            unreachable!()
        };
        let size = text.style.size.unwrap();
        assert!((0.03..0.2).contains(&size), "{size}");
        assert!(
            (width(&desk) - before).abs() < 0.05,
            "{before} {}",
            width(&desk)
        );
        desk.frame(vec![]);
        desk.frame(vec![]);
        assert!(desk.sees("Size"));
        desk.click("Auto size");
        assert!((width(&desk) - before).abs() < 1e-3);
    }

    #[test]
    fn a_title_turns_red_beside_its_words() {
        let mut desk = Desk::new(&["title"]);
        desk.click("Red");
        let ItemBody::Text(text) = &desk.item("title").body else {
            unreachable!()
        };
        let red = text.style.color.unwrap();
        assert!(red.r > 200 && red.g < 100, "{red:?}");
        assert_eq!(desk.steps, 1);
    }

    #[test]
    fn several_titles_take_a_colour_and_keep_their_words() {
        let mut desk = Desk::new(&["title", "other"]);
        let mut other = desk.item("title").clone();
        (other.id, other.start) = ("other".into(), 6.0);
        if let ItemBody::Text(text) = &mut other.body {
            text.text = "Goodbye".into();
        }
        let track = desk.project.track_of_kind(TrackKind::Text).unwrap();
        desk.project.tracks[track].items.push(other);
        desk.click("Red");
        assert!(!desk.sees("Words") && !desk.sees("Rotate") && !desk.sees("Top left"));
        let dressed = |id| match &desk.item(id).body {
            ItemBody::Text(text) => (text.text.clone(), text.style.color),
            _ => unreachable!(),
        };
        let (first, second) = (dressed("title"), dressed("other"));
        assert!(first.1.is_some() && first.1 == second.1);
        assert_eq!((first.0.as_str(), second.0.as_str()), ("Hello", "Goodbye"));
    }

    #[test]
    fn a_sticker_moves_with_one_click_and_has_no_settings_of_a_video() {
        let mut desk = Desk::new(&["pip"]);
        let mut picture = desk.project.assets[0].clone();
        (picture.id, picture.path) = ("fire".into(), "stickers/fire.png".into());
        desk.project.assets.push(picture);
        let pip = desk.project.item_mut("pip").unwrap();
        pip.clip_mut().unwrap().asset = "fire".into();
        desk.click("Wiggle");
        let repeat = |desk: &Desk| stickers::repeat(desk.item("pip"));
        assert_eq!((repeat(&desk), desk.steps), (LoopAnim::Wiggle, 1));
        assert!(desk.sees("Scale") && desk.sees("Mirror"));
        for name in ["Fit", "Corners", "Background", "Mask", "Color", "Speed"] {
            assert!(!desk.sees(name), "{name}");
        }
        desk.click("Still");
        assert_eq!(repeat(&desk), LoopAnim::None);
        assert_eq!(desk.item("pip").clip().unwrap().anim, None);
    }

    #[test]
    fn smooth_skin_has_one_place_and_leaves_the_other_effects_alone() {
        let mut desk = Desk::new(&["base"]);
        let grain = usual_effect(Fx::Grain);
        desk.project.item_mut("base").unwrap().effects = vec![grain.clone()];
        desk.slide("Smooth skin");
        let [skin, other] = desk.item("base").effects.as_slice() else {
            panic!("{:?}", desk.item("base").effects);
        };
        assert_eq!((skin.fx, other), (Fx::SmoothSkin, &grain));
        assert!((0.3..0.7).contains(&skin.amount), "{}", skin.amount);
        assert_eq!(desk.steps, 1);
        // It is not listed a second time among the effects: one strength, which is the grain's.
        desk.frame(vec![]);
        let is = |part: &&crate::testing::Part| {
            part.name == "Strength" && part.role == egui::Role::Slider
        };
        assert_eq!(desk.stage.parts.iter().filter(is).count(), 1);
    }

    #[test]
    fn several_clips_take_one_change_and_keep_their_other_effects() {
        let mut desk = Desk::new(&["base", "second"]);
        let [grain, glow, vhs] = [Fx::Grain, Fx::Glow, Fx::Vhs].map(usual_effect);
        let mut second = desk.item("base").clone();
        (second.id, second.start) = ("second".into(), 6.0);
        second.effects = vec![glow, grain];
        desk.project.main_mut().items.push(second);
        desk.project.item_mut("base").unwrap().effects = vec![grain, vhs];
        let on = |desk: &Desk, id: &str| -> Vec<Fx> {
            let effects = &desk.item(id).effects;
            effects.iter().map(|effect| effect.fx).collect()
        };
        desk.slide("Smooth skin");
        assert_eq!(on(&desk, "base"), [Fx::SmoothSkin, Fx::Grain, Fx::Vhs]);
        assert_eq!(on(&desk, "second"), [Fx::SmoothSkin, Fx::Glow, Fx::Grain]);
        assert_eq!(desk.item("second").effects[1..], [glow, grain]);

        // The strength of an effect both have moves in both, and nothing else does.
        let (old, theirs) = (vec![grain, vhs], desk.item("second"));
        let mut next = old.clone();
        next[0].amount = 0.2;
        let now = effects::same_change(&old, &next, &theirs.effects);
        assert_eq!(now[2].amount, 0.2);
        assert_eq!((&now[..2], now[2].size), (&theirs.effects[..2], grain.size));
        // One that only the first has says nothing about the other. Gone is gone in both.
        next = old.clone();
        next[1].amount = 0.2;
        let same = effects::same_change(&old, &next, &theirs.effects);
        assert_eq!(same, theirs.effects);
        let less = effects::same_change(&old, &[vhs], &theirs.effects);
        assert_eq!(less, theirs.effects[..2]);
    }

    #[test]
    fn a_sticker_that_is_reset_is_as_large_as_it_came() {
        let mut desk = Desk::new(&["pip"]);
        let mut picture = desk.project.assets[0].clone();
        (picture.id, picture.path) = ("fire".into(), "stickers/fire.png".into());
        (picture.width, picture.height) = (160, 160);
        desk.project.assets.push(picture);
        let pip = desk.project.item_mut("pip").unwrap().clip_mut().unwrap();
        pip.asset = "fire".into();
        let large = Rect {
            x: 0.1,
            y: 0.2,
            w: 0.8,
            h: 0.6,
        };
        pip.frame = Some(large);
        desk.click("Reset");
        let frame = desk.item("pip").clip().unwrap().frame.expect("a frame");
        assert!(frame.w < 0.4 && frame.h < 0.4, "{frame:?}");
        let middle = (frame.x + frame.w / 2.0, frame.y + frame.h / 2.0);
        assert!((middle.0 - 0.5).abs() < 1e-3 && (middle.1 - 0.5).abs() < 1e-3);
    }

    #[test]
    fn a_song_is_cut_to_and_a_voice_is_cleaned() {
        let mut desk = Desk::new(&["tune"]);
        let mut song = desk.project.assets[0].clone();
        (song.id, song.path) = ("song".into(), "song.m4a".into());
        (song.kind, song.duration) = (AssetKind::Audio, 60.0);
        song.role = AssetRole::Music;
        desk.project.assets.push(song);
        let track = desk.project.track_of_kind(TrackKind::Audio).unwrap();
        let clip = ItemBody::Clip(Clip::new("song", 0.0));
        let item = Item::new("tune", 0.0, 6.0, clip);
        desk.project.tracks[track].items.push(item);
        let mut second = desk.item("base").clone();
        (second.id, second.start) = ("second".into(), 6.0);
        desk.project.main_mut().items.push(second);
        desk.click("Cut to the beat");
        assert_eq!(desk.state.wish.take(), Some(Wish::Beat));
        assert!(!desk.sees("Clean voice") && !desk.sees("Robot"));

        desk.project.assets[1].role = AssetRole::Voice;
        desk.click("Robot");
        assert!(desk.item("tune").clip().unwrap().voice.is_some());
        assert!(desk.sees("Clean voice") && !desk.sees("Cut to the beat"));

        // What music does while somebody speaks is said once, for the whole video.
        let clip = desk.project.item_mut("tune").unwrap().clip_mut();
        clip.unwrap().duck = true;
        desk.selection.clear();
        desk.click("Same");
        assert_eq!(desk.project.audio.duck_db, 0.0);
    }

    /// Longer than the usual way in of a title.
    const TEXT_SHORT: f64 = 0.3;

    #[test]
    fn a_font_is_found_by_name_and_chosen_from_the_list() {
        let mut desk = Desk::new(&["title"]);
        desk.click("Choose font");
        desk.frame(vec![]);
        desk.frame(vec![]);
        assert!(desk.sees("Search fonts") && desk.sees("Anton"), "it opens");
        let at = desk.stage.part("Search fonts").rect.center();
        for event in crate::testing::click_at(at) {
            desk.frame(vec![event]);
        }
        desk.frame(vec![egui::Event::Text("playf".into())]);
        desk.frame(vec![]);
        assert!(!desk.sees("Anton"));
        desk.click("Playfair Display");
        let ItemBody::Text(text) = &desk.item("title").body else {
            unreachable!()
        };
        assert_eq!(text.style.font.as_deref(), Some("Playfair Display"));
        assert_eq!(desk.steps, 1);
        desk.frame(vec![]);
        desk.frame(vec![]);
        assert!(!desk.sees("Search fonts"), "and closes again");
    }

    #[test]
    fn a_zoom_starts_where_the_playhead_is() {
        let mut desk = Desk::new(&["base"]);
        desk.playhead = 2.5;
        desk.click("Motion").click("Zoom").click("Zoom in here");
        let zooms = &desk.item("base").clip().unwrap().zooms;
        assert_eq!((zooms.len(), zooms[0].at), (1, 2.5));
    }

    #[test]
    fn sliders_change_what_they_are_called() {
        let mut desk = Desk::new(&["base"]);
        desk.slide("Opacity");
        let clip = desk.item("base").clip().unwrap();
        assert!((clip.opacity - 0.5).abs() < 0.1, "{}", clip.opacity);
        assert_eq!(desk.steps, 1);

        // A circle is round on a tall video.
        desk.click("Mask").click("Circle");
        let shape = desk.item("base").clip().unwrap().shape.unwrap();
        let canvas = &desk.project.canvas;
        let sides = [
            shape.width * canvas.width as f32,
            shape.height * canvas.height as f32,
        ];
        assert!((sides[0] - sides[1]).abs() < 1.0, "{sides:?}");
    }

    #[test]
    fn plain_words_show_the_outline_they_are_given() {
        let mut desk = Desk::new(&["title"]);
        if let ItemBody::Text(text) = &mut desk.project.item_mut("title").unwrap().body {
            text.preset = TextPreset::Plain;
        }
        desk.click("Style").click("Background");
        let ItemBody::Text(text) = &desk.item("title").body else {
            unreachable!()
        };
        assert!(text.style.background.is_some());
        assert_eq!(
            text.style.shadow,
            Some(false),
            "it says so without a shadow"
        );
    }

    #[test]
    fn several_clips_take_what_they_share_and_keep_what_is_their_own() {
        let mut desk = Desk::new(&["pip", "other"]);
        let mut other = desk.item("pip").clone();
        other.id = "other".into();
        other.clip_mut().unwrap().frame = Some(Rect {
            x: 0.0,
            y: 0.7,
            w: 0.3,
            h: 0.2,
        });
        let tracks = &mut desk.project.tracks;
        let overlay = tracks
            .iter_mut()
            .find(|track| track.kind == TrackKind::Overlay);
        overlay.unwrap().items.push(other);
        let frames =
            |desk: &Desk| ["pip", "other"].map(|id| desk.item(id).clip().unwrap().frame.unwrap());
        let before = frames(&desk);
        desk.click("Mirror");
        for id in ["pip", "other"] {
            assert!(desk.item(id).clip().unwrap().flip_x, "{id}");
        }
        assert_eq!((frames(&desk), desk.steps), (before, 1));
        assert!(!desk.sees("Crop") && !desk.sees("Scale"));

        // One clip alone can hand its colour to the others too, and nothing else of it.
        desk.selection = HashSet::from(["pip".into()]);
        desk.click("Color")
            .click("Filter")
            .click("Noir")
            .click("Apply to all clips");
        let filter = |id| desk.item(id).clip().unwrap().filter.clone();
        assert!(filter("pip").is_some() && filter("other") == filter("pip"));
        assert_eq!((frames(&desk), desk.steps), (before, 3));

        // A title and a clip have nothing in common to set.
        desk.selection = HashSet::from(["pip".into(), "title".into()]);
        desk.frame(vec![]);
        desk.frame(vec![]);
        assert!(!desk.sees("Mirror") && !desk.sees("Choose font"));
    }

    #[test]
    fn patch_removes_cleared_optionals_and_overrides() {
        let old = text_item();
        let mut p = Project::new("t", VideoKind::default(), Canvas::vertical());
        p.tracks[2].items.push(old.clone());

        let mut new = old.clone();
        let ItemBody::Text(t) = &mut new.body else {
            unreachable!()
        };
        t.text = "Yo".into();
        t.style.color = None;
        t.position = None;
        ops::apply(&mut p, &patch_op(&old, &new).unwrap()).unwrap();
        assert_eq!(p.tracks[2].items[0], new);

        // Clearing the last override drops the whole style key.
        let before = new.clone();
        let ItemBody::Text(t) = &mut new.body else {
            unreachable!()
        };
        t.style = TextStyle::default();
        ops::apply(&mut p, &patch_op(&before, &new).unwrap()).unwrap();
        assert_eq!(p.tracks[2].items[0], new);
        assert!(patch_op(&new, &new).is_none());
    }

    #[test]
    fn shape_patch_switches_fill_kind_and_clears_optional_fields() {
        let old = Item::new(
            "shape",
            0.0,
            2.0,
            ItemBody::Shape(Shape {
                kind: ShapeKind::Rect,
                frame: None,
                fill: Some(Fill::Color(Color::WHITE)),
                stroke: Some(Stroke {
                    color: Color::BLACK,
                    width: 0.01,
                }),
                radius: 0.0,
                anim: None,
            }),
        );
        let mut project = Project::new("t", VideoKind::default(), Canvas::vertical());
        let track = project
            .tracks
            .iter_mut()
            .find(|track| track.kind == TrackKind::Overlay)
            .unwrap();
        track.items.push(old.clone());
        let mut edited = old.clone();
        let ItemBody::Shape(shape) = &mut edited.body else {
            unreachable!()
        };
        shape.fill = Some(Fill::Gradient {
            from: Color::WHITE,
            to: Color::BLACK,
            angle: 45.0,
            radial: false,
        });
        shape.stroke = None;
        shape.radius = 0.15;
        ops::apply(&mut project, &patch_op(&old, &edited).unwrap()).unwrap();
        let (track, item) = project.find(&edited.id).unwrap();
        assert_eq!(project.tracks[track].items[item], edited);
    }
}
