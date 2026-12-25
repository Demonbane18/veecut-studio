//! What the galleries put on the video, by a click at the playhead or by dragging a card onto the
//! timeline or the picture. It is always one step to undo.
use super::*;
use crate::previews::{self, Footage, Subject};
use crate::timeline::{Dragged, nearest_cut};
use std::sync::Arc;
use veecut_engine::{
    graphics,
    stickers::{self, Put, Sticker},
};

/// How long something from a gallery stays on the video at first.
const SECONDS: f64 = 3.0;

#[derive(Clone)]
pub(super) enum Thing {
    /// A text item to copy: its words, its style, how it moves and its effects.
    Text(Box<Item>),
    /// An effect on the whole picture.
    Effect(Fx),
    Sticker(&'static Sticker),
    /// A picture of the person's own as a sticker.
    Picture(PathBuf),
}

impl Thing {
    /// The changes that put it on the video at `at`, and the id it gets. Without a `track` it
    /// takes one with room, and without a `center` a place beside the faces.
    fn put(
        &self,
        project: &Project,
        dir: &Path,
        at: f64,
        track: Option<&str>,
        center: Option<Point>,
    ) -> Result<(Vec<Op>, String)> {
        let mut next = project.clone();
        let at = at.min(project.duration());
        let sticker = Put {
            seconds: SECONDS,
            center,
            track,
            ..Put::at(at)
        };
        let id = match self {
            Self::Text(model) => add_text(&mut next, model, at, track, center)?,
            Self::Effect(fx) => add_effect(&mut next, *fx, at, track)?,
            Self::Sticker(which) => stickers::add(&mut next, dir, which, &sticker)?,
            Self::Picture(file) => stickers::add_file(&mut next, dir, file, &sticker)?,
        };
        Ok((ops::added(project, &next), id))
    }

    fn onto(&self) -> TrackKind {
        match self {
            Self::Text(model) => track_of(model),
            _ => TrackKind::Overlay,
        }
    }

    /// Whether another card chosen right after this one takes its place. People try one style
    /// after the other, but they want several stickers.
    fn gives_way_to(&self, next: &Self) -> bool {
        matches!(
            (self, next),
            (Self::Text(_), Self::Text(_)) | (Self::Effect(_), Self::Effect(_))
        )
    }
}

/// Text with an effect is drawn as a layer, which only an overlay track holds.
fn track_of(text: &Item) -> TrackKind {
    if text.effects.is_empty() {
        TrackKind::Text
    } else {
        TrackKind::Overlay
    }
}

/// The text of a card as it looks for its place in `span`. Most cards want the middle, which is
/// the chin of somebody who talks, so then it begins where a hook stands, over the head.
fn looking(project: &Project, model: &Text, span: (f64, f64)) -> Text {
    use TextPreset::{BlackCard, Callout, Mega, Meter};
    let mut text = Text {
        position: None,
        ..model.clone()
    };
    let canvas = &project.canvas;
    let middle = !matches!(text.preset, BlackCard | Callout | Mega | Meter)
        && graphics::text_frame(&text, canvas)
            .is_some_and(|frame| (0.35..0.65).contains(&(frame.y + frame.h / 2.0)));
    if middle && a_face_shows(project, span) {
        let safe = graphics::safe_area(canvas);
        text.position = Some(Point::new(safe.x + safe.w / 2.0, safe.y + safe.h * 0.25));
    }
    text
}

fn a_face_shows(project: &Project, (start, end): (f64, f64)) -> bool {
    let main = project.main().items.iter();
    let mut shown = main.filter(|item| item.start < end && item.end() > start);
    shown.any(|item| {
        let Some(clip) = item.clip() else {
            return false;
        };
        let part = clip.src_in..clip.src_out(item.duration);
        let mut faces = project.faces.get(&clip.asset).into_iter().flatten();
        faces.any(|face| part.contains(&face.t))
    })
}

fn track_for(
    project: &mut Project,
    kind: TrackKind,
    name: &str,
    wanted: Option<&str>,
    (start, duration): (f64, f64),
) -> Result<String> {
    match wanted {
        Some(track) => Ok(track.to_owned()),
        None => ops::free_track(project, kind, name, start, start + duration),
    }
}

fn add_text(
    project: &mut Project,
    model: &Item,
    at: f64,
    track: Option<&str>,
    center: Option<Point>,
) -> Result<String> {
    let ItemBody::Text(text) = &model.body else {
        anyhow::bail!("a text card holds text");
    };
    let (start, duration) = ops::time_for(project, at, SECONDS);
    let span = (start, start + duration);
    let mut text = looking(project, text, span);
    if center.is_some() {
        text.position = center;
    } else {
        // The size of a card is a suggestion, so it may be smaller where there is little room.
        graphics::clear_text(project, &mut text, span, true);
    }
    let track = track_for(project, track_of(model), "Text", track, (start, duration))?;
    let done = ops::apply(
        project,
        &Op::AddText {
            text: text.text,
            start,
            duration,
            preset: text.preset,
            position: text.position,
            style: Some(text.style),
            anim_in: Some(text.anim_in),
            anim_out: Some(text.anim_out),
            track: Some(track),
        },
    )?;
    let id = done.items[0].clone();
    let item = project.item_mut(&id).context("the text is not there")?;
    item.effects.clone_from(&model.effects);
    if let ItemBody::Text(added) = &mut item.body {
        (added.anim_loop, added.anim_secs) = (text.anim_loop, text.anim_secs);
    }
    Ok(id)
}

fn add_effect(project: &mut Project, fx: Fx, at: f64, track: Option<&str>) -> Result<String> {
    let (start, duration) = ops::time_for(project, at, SECONDS);
    let time = (start, duration);
    let track = track_for(project, TrackKind::Overlay, "Effects", track, time)?;
    let id = project.new_id("effect");
    let mut item = Item::new(&id, start, duration, ItemBody::Adjust(Adjust::default()));
    item.effects.push(inspector::usual_effect(fx));
    ops::apply(project, &Op::AddItem { track, item })?;
    Ok(id)
}

/// What a click on a card added last.
pub(super) struct Fresh {
    thing: Thing,
    item: Item,
    /// Its card, by name.
    pub card: String,
    /// Where the playhead was, and where it went so that the new thing shows.
    at: f64,
    shown: f64,
}

impl Studio {
    /// Puts `thing` on the video at the playhead, and selects it. `card` is the name of its card.
    pub(super) fn put(&mut self, thing: &Thing, card: &str, again: bool) {
        self.put_at(thing, card, again, None);
    }

    fn put_at(&mut self, thing: &Thing, card: &str, again: bool, center: Option<Point>) {
        let Some(doc) = &self.document else { return };
        let fresh = self.browse.fresh.take();
        // The playhead moved into the last one to show it. The next still goes where it was.
        let at = match &fresh {
            Some(fresh) if (self.playhead - fresh.shown).abs() < 1e-6 => fresh.at,
            _ => self.playhead,
        };
        let old = fresh.filter(|fresh| {
            !again
                && center.is_none()
                && fresh.thing.gives_way_to(thing)
                && self.selection.len() == 1
                && self.selection.contains(&fresh.item.id)
                && doc.project.item(&fresh.item.id) == Some(&fresh.item)
        });
        let mut changes = Vec::new();
        let mut base = doc.project.clone();
        if let Some(old) = old {
            let away = Op::Delete { item: old.item.id };
            if ops::apply(&mut base, &away).is_ok() {
                changes.push(away);
            }
        }
        let (more, id) = match thing.put(&base, doc.dir(), at, None, center) {
            Ok(put) => put,
            Err(error) => {
                self.notice(format!("Could not add {card}: {error:#}"));
                return;
            }
        };
        changes.extend(more);
        if !self.apply(changes) {
            return;
        }
        let item = self.document.as_ref().and_then(|doc| doc.project.item(&id));
        let Some(item) = item.cloned() else { return };
        self.selection = HashSet::from([id.clone()]);
        // Most things pop in, so at their first moment there is nothing to see.
        if !matches!(thing, Thing::Effect(_)) {
            self.seek(item.start + (item.duration * 0.5).min(0.7));
        }
        if center.is_none() {
            self.found_place(thing, &id);
        }
        if let (Thing::Text(_), Some(doc)) = (thing, &self.document) {
            self.picture.type_in(&doc.project, &id);
        }
        self.browse.fresh = Some(Fresh {
            thing: thing.clone(),
            item,
            card: card.to_owned(),
            at,
            shown: self.playhead,
        });
    }

    /// The card that was let go on the timeline became `fresh`.
    pub(in crate::app) fn card_landed(&mut self, fresh: &HashSet<String>) {
        if let Some((_, thing)) = self.browse.carried.take() {
            for id in fresh {
                self.found_place(&thing, id);
            }
        }
    }

    /// The text `id` came from this card and VeeCut found its place.
    fn found_place(&mut self, thing: &Thing, id: &str) {
        if let Thing::Text(model) = thing
            && let ItemBody::Text(text) = &model.body
            && let Some(doc) = &self.document
            && let Some(item) = doc.project.item(id)
        {
            let text = looking(&doc.project, text, (item.start, item.end()));
            self.picture.found_place(id, &text);
        }
    }

    /// Whether the card called `card` added what is selected now.
    pub(super) fn just_added(&self, card: &str) -> bool {
        self.browse.fresh.as_ref().is_some_and(|fresh| {
            fresh.card == card
                && self.selection.len() == 1
                && self.selection.contains(&fresh.item.id)
        })
    }

    /// One card that puts `thing` on the video.
    pub(super) fn thing_card(
        &mut self,
        ui: &mut egui::Ui,
        name: &str,
        thing: &Thing,
        subject: &Subject,
        own: Option<&Footage>,
    ) -> egui::Response {
        let added = self.just_added(name);
        let previews = &mut self.browse.previews;
        let picked = kit::Card::new(name)
            .selected(added)
            .note(if added { "Added" } else { "" })
            .show(ui, |ui, rect| previews.paint(ui, rect, subject, own));
        if picked.once() {
            self.put(thing, name, picked.add);
        }
        self.carry(&picked.card, name, thing);
        self.show_carried(ui, &picked.card, subject);
        picked.card
    }

    /// The card under the pointer while it is dragged: in the middle of it over the picture, where
    /// it lands like that, and else above it, clear of what the timeline says below.
    pub(super) fn show_carried(
        &mut self,
        ui: &mut egui::Ui,
        card: &egui::Response,
        subject: &Subject,
    ) {
        let Some(pointer) = ui.ctx().pointer_interact_pos().filter(|_| card.dragged()) else {
            return;
        };
        let size = egui::vec2(64.0 * previews::SHAPE, 64.0);
        let over = (self.browse.picture).is_some_and(|rect| rect.contains(pointer));
        let rect = if over {
            egui::Rect::from_center_size(pointer, size)
        } else {
            let corner = pointer + egui::vec2(8.0, -8.0);
            egui::Align2::LEFT_BOTTOM.anchor_size(corner, size)
        };
        self.browse.previews.carried(ui, rect, subject);
    }

    /// Lets a card be dragged to the timeline and onto the picture.
    pub(super) fn carry(&mut self, card: &egui::Response, name: &str, thing: &Thing) {
        let Some(doc) = self.document.as_ref().filter(|_| card.drag_started()) else {
            return;
        };
        let (project, dir) = (Arc::new(doc.project.clone()), doc.dir().to_owned());
        let dropped = thing.clone();
        egui::DragAndDrop::set_payload(
            &card.ctx,
            Dragged {
                name: name.to_owned(),
                onto: thing.onto(),
                seconds: SECONDS,
                // What cannot be read has no picture on its card either.
                ops: Box::new(move |at, track| {
                    let put = dropped.put(&project, &dir, at, track, None);
                    put.map_or_else(|_| Vec::new(), |(changes, _)| changes)
                }),
            },
        );
        self.browse.carried = Some((name.to_owned(), thing.clone()));
    }

    /// A card over the picture: letting go puts it right there, at the playhead.
    pub(super) fn drop_on_picture(&mut self, ctx: &egui::Context) {
        let kind = egui::DragAndDrop::payload::<TransitionKind>(ctx);
        if kind.is_none() && !egui::DragAndDrop::has_payload_of_type::<Dragged>(ctx) {
            return;
        }
        let picture = self.browse.picture.filter(|rect| rect.is_positive());
        let (Some(picture), Some(pointer)) = (picture, ctx.pointer_interact_pos()) else {
            return;
        };
        if !picture.contains(pointer) {
            return;
        }
        let order = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("card on picture"));
        let edge = egui::Stroke::new(2.0, theme::ACCENT);
        ctx.layer_painter(order)
            .rect_stroke(picture, 4, edge, egui::StrokeKind::Outside);
        if !ctx.input(|input| input.pointer.any_released()) {
            return;
        }
        if let Some(kind) = kind {
            egui::DragAndDrop::clear_payload(ctx);
            self.put_transition(ctx, Some(*kind));
        } else if let Some((name, thing)) = self.browse.carried.take() {
            egui::DragAndDrop::clear_payload(ctx);
            let at = (pointer - picture.min) / picture.size();
            self.put_at(&thing, &name, true, Some(Point::new(at.x, at.y)));
        }
    }

    /// Where a capture holds the card it drags.
    pub(in crate::app) fn carry_aim(&self) -> Option<egui::Pos2> {
        let place = self.capture.as_ref()?.carry_to()?;
        if place == "picture" {
            let picture = self.browse.picture?;
            return Some(picture.lerp_inside(egui::vec2(0.3, 0.7)));
        }
        let project = &self.document.as_ref()?.project;
        let x = self.timeline.x_at(place.parse().ok()?)?;
        let main = |track: &Track| track.kind == TrackKind::Main;
        let index = project.tracks.iter().position(main)?;
        Some(egui::pos2(x, self.timeline.row_span(index)?.center()))
    }

    /// The clip under the playhead, for cards that show an effect or a transition on it.
    pub(super) fn own_footage(&self) -> Option<Footage> {
        let doc = self.document.as_ref()?;
        Footage::at(&doc.project, doc.dir(), self.playhead)
    }

    /// The cut the Transitions tab is about, by the clip after it: the one selected on the
    /// timeline, or else the nearest to the playhead.
    pub(super) fn current_cut(&mut self) -> Option<String> {
        let project = &self.document.as_ref()?.project;
        let near = nearest_cut(project, self.playhead).map(|item| item.id.clone());
        let chosen = self.timeline.cut.clone().filter(|cut| {
            let main = project.main().items.iter().skip(1);
            main.clone().any(|item| item.id == *cut)
        });
        let Some(chosen) = chosen else {
            self.browse.transitions.chosen = None;
            return near;
        };
        let since = match &self.browse.transitions.chosen {
            Some((cut, at)) if *cut == chosen => *at,
            _ => self.playhead,
        };
        // Going somewhere else leaves the chosen cut.
        if (since - self.playhead).abs() > 1e-6 && near.as_ref() != Some(&chosen) {
            self.timeline.cut = None;
            self.browse.transitions.chosen = None;
            return near;
        }
        self.browse.transitions.chosen = Some((chosen.clone(), since));
        Some(chosen)
    }

    /// Plays the edit from `from` to `until`, and stops there.
    pub(super) fn audition(&mut self, ctx: &egui::Context, from: f64, until: f64) {
        let Some(doc) = &self.document else { return };
        self.playhead = from.max(0.0);
        self.timeline.reveal(self.playhead);
        self.preview_due = None;
        self.playback.request(
            &doc.project,
            doc.dir(),
            self.playhead,
            self.preview_size,
            playback::Mode::Audition { until },
            ctx,
        );
    }
}
