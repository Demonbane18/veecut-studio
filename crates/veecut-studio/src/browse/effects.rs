//! Effects: on the whole picture from the playhead on, or on the selected clip.
use super::thing::Thing;
use super::*;
use crate::previews::{self, Subject};
use std::sync::LazyLock;
use veecut_engine::{render::Sample, stickers};

#[derive(Clone, Copy, Default, PartialEq)]
pub(in crate::app) enum Part {
    #[default]
    All,
    Retro,
    Light,
    Moving,
    Art,
    Focus,
}

impl Part {
    fn holds(self) -> &'static [Fx] {
        match self {
            Self::All => &EVERY,
            Self::Retro => &[
                Fx::Vhs,
                Fx::Dust,
                Fx::Grain,
                Fx::Scanlines,
                Fx::Flicker,
                Fx::RgbSplit,
            ],
            Self::Light => &[Fx::Glow, Fx::LightLeak, Fx::Neon, Fx::Tone, Fx::Flicker],
            Self::Moving => &[Fx::Shake, Fx::Pulse, Fx::ZoomBlur, Fx::Flicker, Fx::Vhs],
            Self::Art => &[
                Fx::Sketch,
                Fx::Halftone,
                Fx::Posterize,
                Fx::Duotone,
                Fx::Mirror,
                Fx::Fisheye,
                Fx::Mosaic,
            ],
            Self::Focus => &[
                Fx::SmoothSkin,
                Fx::Vignette,
                Fx::Bars,
                Fx::Blur,
                Fx::Mosaic,
                Fx::Sharpen,
            ],
        }
    }
}

/// All of them, the most telling first.
static EVERY: LazyLock<Vec<Fx>> = LazyLock::new(|| {
    let parts = [
        Part::Retro,
        Part::Light,
        Part::Moving,
        Part::Art,
        Part::Focus,
    ];
    let sorted = parts.iter().flat_map(|part| part.holds());
    let mut every = Vec::new();
    for fx in sorted.chain(Fx::ALL) {
        if !every.contains(fx) {
            every.push(*fx);
        }
    }
    every
});

#[derive(Default)]
pub(in crate::app) struct Effects {
    part: Part,
    /// With a clip selected, put effects on the whole picture all the same.
    whole: bool,
}

/// As many as one item can have.
const MOST: usize = 8;

impl Studio {
    pub(super) fn effects(&mut self, ui: &mut egui::Ui) {
        let all = [
            (Part::All, "All"),
            (Part::Retro, "Retro"),
            (Part::Light, "Light"),
            (Part::Moving, "Moving"),
            (Part::Art, "Art"),
            (Part::Focus, "Focus"),
        ];
        let mut room = parts(ui, &mut self.browse.effects.part, &all);
        let ui = &mut room;
        let clip = self.effect_target();
        if let Some(item) = &clip {
            let this = match (&item.body, &self.document) {
                (_, Some(doc)) if stickers::is_sticker(&doc.project, item) => "This sticker",
                (ItemBody::Text(_), _) => "This text",
                (ItemBody::Shape(_), _) => "This shape",
                _ => "This clip",
            };
            let whole = &mut self.browse.effects.whole;
            ui.horizontal(|ui| {
                kit::segments(ui, whole, &[(false, this), (true, "Whole picture")]);
            });
            ui.add_space(4.0);
        }
        let clip = clip.filter(|_| !self.browse.effects.whole);
        let own = self.own_footage();
        let effects = self.browse.effects.part.holds();
        scroll(ui, "effects", |ui| {
            previews::grid(ui, effects.len(), |ui, index| {
                let fx = effects[index];
                let subject = Subject::Sample(Sample::Effect(fx));
                let Some(clip) = &clip else {
                    self.thing_card(ui, fx.label(), &Thing::Effect(fx), &subject, own.as_ref());
                    return;
                };
                let on = clip.effects.iter().any(|effect| effect.fx == fx);
                let previews = &mut self.browse.previews;
                let mut card = kit::Card::new(fx.label()).selected(on);
                if on {
                    card = card.without_plus();
                }
                let picked = card.show(ui, |ui, rect| {
                    previews.paint(ui, rect, &subject, own.as_ref())
                });
                if picked.once() {
                    self.switch_effect(clip, fx);
                }
                self.carry(&picked.card, fx.label(), &Thing::Effect(fx));
                self.show_carried(ui, &picked.card, &subject);
            });
        });
    }

    /// The one selected item that has a picture for an effect of its own.
    fn effect_target(&self) -> Option<Item> {
        let project = &self.document.as_ref()?.project;
        let [id] = self.selection.iter().collect::<Vec<_>>()[..] else {
            return None;
        };
        let (track, item) = project.find(id)?;
        let track = &project.tracks[track];
        let item = &track.items[item];
        let shows = match item.body {
            ItemBody::Clip(_) | ItemBody::Shape(_) | ItemBody::Text(_) => {
                track.kind != TrackKind::Audio
            }
            ItemBody::Caption(_) | ItemBody::Adjust(_) => false,
        };
        shows.then(|| item.clone())
    }

    /// Puts an effect on a clip, or takes it off again.
    fn switch_effect(&mut self, item: &Item, fx: Fx) {
        if matches!(&item.body, ItemBody::Text(text) if text.preset == TextPreset::Mega) {
            let words = "Effects do not work on words behind you.";
            self.post_status(StatusKind::Warning, words);
            return;
        }
        let mut effects = item.effects.clone();
        effects.retain(|effect| effect.fx != fx);
        if effects.len() == item.effects.len() {
            if effects.len() >= MOST {
                self.post_status(
                    StatusKind::Warning,
                    format!("That is {MOST} effects, the most there can be. Take one off first."),
                );
                return;
            }
            effects.push(inspector::usual_effect(fx));
        }
        self.apply(vec![Op::Patch {
            item: item.id.clone(),
            patch: json!({ "effects": effects }),
        }]);
    }
}
