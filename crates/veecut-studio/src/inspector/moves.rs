//! How something comes in, goes, and moves while it is there: small cards that show the move.
use super::*;
use pictures::Footage;
use veecut_engine::render::Sample;

/// How long text takes to come in or go when it does not say.
pub(super) const TEXT_SECONDS: f64 = 0.3;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum Phase {
    #[default]
    In,
    Out,
    Loop,
}

/// What a title, a clip and a shape have, each in fields of its own.
#[derive(Clone, Copy, PartialEq)]
struct Moves {
    enter: Anim,
    exit: Anim,
    repeat: LoopAnim,
    seconds: f64,
    /// Seconds a round of the loop takes. Text has no choice there.
    round: Option<f64>,
}

impl From<Option<Animate>> for Moves {
    fn from(anim: Option<Animate>) -> Self {
        let anim = anim.unwrap_or_default();
        Self {
            enter: anim.enter,
            exit: anim.exit,
            repeat: anim.repeat,
            seconds: anim.seconds,
            round: Some(anim.loop_seconds),
        }
    }
}

impl From<Moves> for Option<Animate> {
    fn from(moves: Moves) -> Self {
        let still = [moves.enter, moves.exit] == [Anim::None; 2] && moves.repeat == LoopAnim::None;
        (!still).then(|| Animate {
            enter: moves.enter,
            exit: moves.exit,
            repeat: moves.repeat,
            seconds: moves.seconds,
            loop_seconds: moves.round.unwrap_or(1.2),
        })
    }
}

impl Moves {
    fn of(body: &ItemBody) -> Option<Self> {
        match body {
            ItemBody::Clip(clip) => Some(clip.anim.into()),
            ItemBody::Shape(shape) => Some(shape.anim.into()),
            ItemBody::Text(text) => Some(Self {
                enter: text.anim_in,
                exit: text.anim_out,
                repeat: text.anim_loop,
                seconds: text.anim_secs.unwrap_or(TEXT_SECONDS),
                round: None,
            }),
            ItemBody::Caption(_) | ItemBody::Adjust(_) => None,
        }
    }

    fn write(self, item: &mut Item) {
        let posed = item.motion.is_some();
        match &mut item.body {
            ItemBody::Clip(clip) => clip.anim = self.into(),
            ItemBody::Shape(shape) => shape.anim = self.into(),
            ItemBody::Text(text) => {
                (text.anim_in, text.anim_out) = (self.enter, self.exit);
                text.anim_loop = self.repeat;
                let moves = [self.enter, self.exit] != [Anim::None; 2];
                // Plain text, meters and text with a pose move only when they say how long.
                let quiet = matches!(text.preset, TextPreset::Plain | TextPreset::Meter) || posed;
                let usual = self.seconds == TEXT_SECONDS;
                text.anim_secs = (moves && (quiet || !usual)).then_some(self.seconds);
            }
            ItemBody::Caption(_) | ItemBody::Adjust(_) => {}
        }
    }
}

/// Makes something keep doing `repeat` for as long as it is there.
pub(super) fn keep_doing(item: &mut Item, repeat: LoopAnim) {
    if let Some(moves) = Moves::of(&item.body) {
        Moves { repeat, ..moves }.write(item);
    }
}

/// The moves that show on this kind of thing. A meter is drawn bar by bar and only fades or wipes;
/// a picture has no letters to type.
fn enters(body: &ItemBody) -> Vec<Anim> {
    let all = Anim::ALL.iter().copied();
    match body {
        ItemBody::Text(text) if text.preset == TextPreset::Meter => {
            vec![Anim::None, Anim::Fade, Anim::Wipe]
        }
        ItemBody::Text(_) => all.collect(),
        _ => all.filter(|anim| *anim != Anim::Typewriter).collect(),
    }
}

fn loops(body: &ItemBody) -> Vec<LoopAnim> {
    match body {
        ItemBody::Text(text) if text.preset == TextPreset::Meter => {
            vec![LoopAnim::None, LoopAnim::Blink]
        }
        _ => LoopAnim::ALL.to_vec(),
    }
}

pub(super) fn form(ui: &mut Ui, state: &mut Inspector, scene: &Scene, item: &mut Item) -> bool {
    let Some(mut now) = Moves::of(&item.body) else {
        return false;
    };
    let before = now;
    ui.horizontal(|ui| {
        let phases = [
            (Phase::In, "In"),
            (Phase::Out, "Out"),
            (Phase::Loop, "Loop"),
        ];
        kit::segments(ui, &mut state.phase, &phases);
    });
    ui.add_space(4.0);
    let clip = !matches!(item.body, ItemBody::Text(_));
    // Letters move over a drawn picture, a clip as itself.
    let own = item.clip().and_then(|clip| Footage::of(scene, item, clip));
    match state.phase {
        Phase::Loop => {
            let all = loops(&item.body);
            kit::tiles(ui, all.len(), |ui, index| {
                let kind = all[index];
                let sample = if clip {
                    Sample::ClipLoop(kind)
                } else {
                    Sample::TextLoop(kind)
                };
                let sample = (kind != LoopAnim::None).then_some(sample);
                if tile(ui, state, kind.label(), kind == now.repeat, sample, &own) {
                    now.repeat = kind;
                }
            });
        }
        phase => {
            let all = enters(&item.body);
            let chosen = match phase {
                Phase::In => &mut now.enter,
                _ => &mut now.exit,
            };
            kit::tiles(ui, all.len(), |ui, index| {
                let anim = all[index];
                let sample = if clip {
                    Sample::Clip(anim)
                } else {
                    Sample::Text(anim)
                };
                let sample = (anim != Anim::None).then_some(sample);
                if tile(ui, state, anim.label(), anim == *chosen, sample, &own) {
                    *chosen = anim;
                }
            });
        }
    }
    let picked = now != before;
    ui.add_space(4.0);
    if state.phase == Phase::Loop {
        if now.repeat != LoopAnim::None
            && let Some(round) = &mut now.round
        {
            slider(ui, "Length", round, 0.2..=5.0, Unit::SECONDS, 1.2);
        }
    } else {
        let anim = if state.phase == Phase::In {
            now.enter
        } else {
            now.exit
        };
        if anim != Anim::None {
            let usual = if clip { 0.5 } else { TEXT_SECONDS };
            slider(
                ui,
                "Length",
                &mut now.seconds,
                0.1..=3.0,
                Unit::SECONDS,
                usual,
            );
        }
    }
    if now == before {
        return false;
    }
    now.write(item);
    if picked {
        // The picture plays what was chosen.
        let side = now.seconds.min(item.duration / 2.0);
        let (from, to) = match state.phase {
            Phase::In => (item.start, item.start + side + 0.3),
            Phase::Out => (item.end() - side - 0.3, item.end()),
            Phase::Loop => {
                let round = now.round.unwrap_or(1.2);
                (item.start, item.start + round * 2.0)
            }
        };
        let still = match state.phase {
            Phase::In => now.enter == Anim::None,
            Phase::Out => now.exit == Anim::None,
            Phase::Loop => now.repeat == LoopAnim::None,
        };
        if !still {
            state.wish = Some(Wish::Play(from.max(item.start), to.min(item.end())));
        }
    }
    true
}

/// One of the cards. True when it was chosen.
pub(super) fn tile(
    ui: &mut Ui,
    state: &mut Inspector,
    name: &str,
    selected: bool,
    sample: Option<Sample>,
    own: &Option<Footage>,
) -> bool {
    let strip = sample
        .as_ref()
        .and_then(|sample| state.pictures.sample(sample.clone(), own.clone()));
    let picked = kit::Card::new(name)
        .selected(selected)
        .without_plus()
        .show(ui, |ui, rect| match strip {
            Some(strip) => strip.paint(ui, rect, ui.rect_contains_pointer(rect)),
            None if sample.is_none() => nothing(ui, rect),
            None => {}
        });
    picked.card.clicked()
}

/// The card that takes something away.
pub(super) fn nothing(ui: &Ui, rect: egui::Rect) {
    Icon::PROHIBIT
        .size(20.0)
        .paint(ui.painter(), rect.center(), theme::TEXT_MUTED);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chosen_move_plays_on_every_kind_of_text() {
        for preset in [TextPreset::Title, TextPreset::Plain, TextPreset::Meter] {
            for posed in [false, true] {
                let text = Text {
                    text: "Hello".into(),
                    preset,
                    anim_in: Anim::None,
                    anim_out: Anim::None,
                    ..Default::default()
                };
                let mut item = Item::new("t", 0.0, 3.0, ItemBody::Text(text));
                if posed {
                    let turned = Key {
                        rotate: 10.0,
                        ..Key::default()
                    };
                    item.motion = Some(Motion {
                        keys: vec![turned],
                        ..Motion::default()
                    });
                }
                let ink = |item: &Item| {
                    let mut picture = image::RgbaImage::new(320, 180);
                    let project = Project::new("t", VideoKind::default(), Canvas::landscape());
                    let ItemBody::Text(text) = &item.body else {
                        unreachable!()
                    };
                    let mut graphics = Graphics::new();
                    graphics.draw_text_item(&mut picture, &project, item, text, 0.02, None);
                    picture.pixels().map(|p| u64::from(p[3])).sum::<u64>()
                };
                let still = ink(&item);
                let mut moves = Moves::of(&item.body).unwrap();
                moves.enter = Anim::Fade;
                moves.write(&mut item);
                let what = format!("{preset:?} posed {posed}");
                assert!(ink(&item) < still / 2, "{what} does not fade in");
                assert!(Moves::of(&item.body) == Some(moves), "{what}");
                moves.enter = Anim::None;
                moves.write(&mut item);
                let ItemBody::Text(text) = &item.body else {
                    unreachable!()
                };
                assert_eq!(text.anim_secs, None, "{what} is as it was");
            }
        }
    }
}
