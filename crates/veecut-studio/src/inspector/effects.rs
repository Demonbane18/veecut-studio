//! The effects on an item over the video, and how it blends with what is under it.
use super::*;

/// As many as one item can have.
const MOST: usize = 8;

/// Those on a clip, a title or a shape. Smooth skin has a slider of its own there.
pub(super) fn form(ui: &mut Ui, effects: &mut Vec<Effect>, canvas: &Canvas) -> bool {
    let is_skin = |effect: &Effect| effect.fx == Fx::SmoothSkin;
    let skin = effects
        .iter()
        .position(is_skin)
        .map(|at| effects.remove(at));
    let changed = section(ui, "Effects", !effects.is_empty(), |ui| {
        list(ui, effects, canvas)
    });
    if let Some(skin) = skin.filter(|_| !effects.iter().any(is_skin)) {
        effects.insert(0, skin);
    }
    changed
}

/// Each effect under its own name, and a way to add one.
pub(super) fn list(ui: &mut Ui, effects: &mut Vec<Effect>, canvas: &Canvas) -> bool {
    let mut changed = false;
    let mut remove = None;
    for (index, effect) in effects.iter_mut().enumerate() {
        ui.push_id(index, |ui| {
            let away = |ui: &mut Ui| {
                if ui.add(kit::icon_button(Icon::TRASH, "Remove")).clicked() {
                    remove = Some(index);
                }
            };
            changed |= kit::section(ui, effect.fx.label(), true, away, |ui| {
                let mut edit = false;
                for param in effect.fx.params() {
                    edit |= field(ui, effect, param, canvas);
                }
                edit
            })
            .unwrap_or(false);
        });
    }
    if let Some(index) = remove {
        effects.remove(index);
        changed = true;
    }
    ui.add_enabled_ui(effects.len() < MOST, |ui| {
        ui.menu_button((Icon::PLUS, "Add effect"), |ui| {
            for &fx in Fx::ALL {
                if ui.button(fx.label()).clicked() {
                    effects.push(usual_effect(fx));
                    changed = true;
                    ui.close();
                }
            }
        });
    });
    changed
}

/// What `theirs` becomes when it gets the change that made `next` of `old`: an effect that came or
/// went, or a value that moved. Their other effects and values stay.
pub(super) fn same_change(old: &[Effect], next: &[Effect], theirs: &[Effect]) -> Vec<Effect> {
    let has = |all: &[Effect], fx: Fx| all.iter().any(|effect| effect.fx == fx);
    let gone = |fx: Fx| has(old, fx) && !has(next, fx);
    let stays = theirs.iter().filter(|effect| !gone(effect.fx));
    let mut theirs: Vec<Effect> = stays.cloned().collect();
    for (at, now) in next.iter().enumerate() {
        let Some(was) = old.iter().find(|was| was.fx == now.fx) else {
            if !has(&theirs, now.fx) && theirs.len() < MOST {
                // Smooth skin comes first, everything else last.
                let at = if at == 0 { 0 } else { theirs.len() };
                theirs.insert(at, now.clone());
            }
            continue;
        };
        for own in theirs.iter_mut().filter(|own| own.fx == now.fx) {
            if was.amount != now.amount {
                own.amount = now.amount;
            }
            if was.size != now.size {
                own.size = now.size;
            }
            if was.speed != now.speed {
                own.speed = now.speed;
            }
            if was.color != now.color {
                own.color = now.color;
            }
            if was.seed != now.seed {
                own.seed = now.seed;
            }
        }
    }
    theirs
}

/// An effect as it starts out.
pub(crate) fn usual_effect(fx: Fx) -> Effect {
    let mut effect = Effect {
        fx,
        amount: 1.0,
        size: 0.0,
        speed: 0.0,
        color: None,
        seed: 0,
    };
    for param in fx.params() {
        match (param.field, param.default) {
            (ParamField::Amount, ParamValue::Number(value)) => effect.amount = value as f32,
            (ParamField::Size, ParamValue::Number(value)) => effect.size = value as f32,
            (ParamField::Speed, ParamValue::Number(value)) => effect.speed = value as f32,
            (ParamField::Seed, ParamValue::Number(value)) => effect.seed = value as u32,
            (ParamField::Color, ParamValue::Color(value)) => effect.color = value,
            _ => unreachable!("effect parameter type must match its field"),
        }
    }
    effect
}

fn field(ui: &mut Ui, effect: &mut Effect, param: &Param, canvas: &Canvas) -> bool {
    let usual = match param.default {
        ParamValue::Color(start) => {
            let start = start.unwrap_or(Color::WHITE);
            return optional(ui, "Color", &mut effect.color, start, color_button);
        }
        ParamValue::Number(usual) => usual as f32,
    };
    let most = param.range.map_or(1.0, |(_, most)| most as f32);
    match param.field {
        ParamField::Amount => {
            let amount = &mut effect.amount;
            slider(ui, "Strength", amount, 0.0..=most, Unit::PERCENT, usual)
        }
        ParamField::Size => {
            let unit = pixels(canvas.height as f32);
            or_usual(ui, "Size", &mut effect.size, usual, most, unit)
        }
        ParamField::Speed => {
            // Without a speed of its own the pattern changes with every frame, which is the most.
            let frames = canvas.fps as f32;
            let (usual, most) = if usual > 0.0 {
                (usual, most)
            } else {
                (frames, frames)
            };
            let times = Unit::new(1.0 / f64::from(usual), 2, "x");
            or_usual(ui, "Speed", &mut effect.speed, usual, most, times)
        }
        ParamField::Seed => kit::row(ui, "Pattern", |ui| {
            let another = ui.button("Another").clicked();
            effect.seed = effect.seed.wrapping_add(u32::from(another));
            another
        }),
        ParamField::Color => unreachable!("color effect parameter has a color default"),
    }
}

/// A slider for a value that is 0 where the effect has its usual one, and shows that.
fn or_usual(ui: &mut Ui, label: &str, value: &mut f32, usual: f32, most: f32, unit: Unit) -> bool {
    let mut shown = if *value > 0.0 { *value } else { usual };
    let changed = slider(ui, label, &mut shown, usual * 0.1..=most, unit, usual);
    if changed {
        *value = shown;
    }
    changed
}

pub(super) fn blend(ui: &mut Ui, blend: &mut Blend) -> bool {
    pick(ui, "Blend", blend, Blend::ALL.iter().copied(), Blend::label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Stage;

    #[test]
    fn every_effect_on_the_menu_uses_its_declared_defaults() {
        for &fx in Fx::ALL {
            let effect = usual_effect(fx);
            assert_eq!(effect.fx, fx);
            for param in fx.params() {
                let actual = match param.field {
                    ParamField::Amount => ParamValue::Number(f64::from(effect.amount)),
                    ParamField::Size => ParamValue::Number(f64::from(effect.size)),
                    ParamField::Speed => ParamValue::Number(f64::from(effect.speed)),
                    ParamField::Seed => ParamValue::Number(f64::from(effect.seed)),
                    ParamField::Color => ParamValue::Color(effect.color),
                };
                match (actual, param.default) {
                    (ParamValue::Number(a), ParamValue::Number(b)) => {
                        let expected = if param.field == ParamField::Seed {
                            b
                        } else {
                            f64::from(b as f32)
                        };
                        assert_eq!(a, expected, "{}", param.label);
                    }
                    (a, b) => assert_eq!(a, b, "{}", param.label),
                }
            }
        }
    }

    /// The numbers beside the sliders, as they are shown.
    fn numbers(stage: &Stage) -> Vec<String> {
        let boxes = stage.parts.iter();
        let boxes = boxes.filter(|part| part.role == egui::Role::SpinButton);
        boxes.map(|part| part.value.clone()).collect()
    }

    #[test]
    fn an_effect_shows_the_size_and_speed_it_really_has() {
        let canvas = Canvas::vertical();
        for &fx in Fx::ALL {
            // As it is when nobody said how large or how fast.
            let mut plain = usual_effect(fx);
            (plain.size, plain.speed) = (0.0, 0.0);
            let [plain, usual] = [plain, usual_effect(fx)].map(|effect| {
                let mut effects = vec![effect];
                let mut stage = Stage::new([300.0, 400.0]);
                stage.settle(|ui| {
                    list(ui, &mut effects, &canvas);
                });
                assert_eq!(effects, [effect], "looking changes nothing");
                numbers(&stage)
            });
            for number in &plain {
                assert!(
                    !number.starts_with("0.00") && number != "0 px",
                    "{fx:?} {number}"
                );
            }
            assert_eq!(plain, usual, "{fx:?}");
        }
    }
}
