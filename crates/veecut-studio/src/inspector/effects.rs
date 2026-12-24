//! The effects on an item over the video, and how it mixes with what is under it.
use super::*;

/// As many as one item can have.
const MOST: usize = 8;

pub(super) fn form(ui: &mut Ui, effects: &mut Vec<Effect>) -> bool {
    section(ui, "Effects", false, |ui| {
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
                        edit |= field(ui, effect, param);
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
                        effects.push(with_defaults(fx));
                        changed = true;
                        ui.close();
                    }
                }
            });
        });
        changed
    })
}

fn with_defaults(fx: Fx) -> Effect {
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

fn field(ui: &mut Ui, effect: &mut Effect, param: &Param) -> bool {
    let label = param.label;
    let start = match param.default {
        ParamValue::Color(start) => {
            let start = start.unwrap_or(Color::WHITE);
            return optional(ui, label, &mut effect.color, start, color_button);
        }
        ParamValue::Number(start) => start,
    };
    let (min, max) = param.range.expect("numeric effect parameter has a range");
    let value = match param.field {
        ParamField::Amount => &mut effect.amount,
        ParamField::Size => &mut effect.size,
        ParamField::Speed => &mut effect.speed,
        ParamField::Seed => {
            let range = min as u32..=max as u32;
            let unit = Unit::new(1.0, 0, "");
            return slider(ui, label, &mut effect.seed, range, unit, start as u32);
        }
        ParamField::Color => unreachable!("color effect parameter has a color default"),
    };
    let unit = Unit::new(1.0, if max > 20.0 { 0 } else { 2 }, "");
    slider(
        ui,
        label,
        value,
        min as f32..=max as f32,
        unit,
        start as f32,
    )
}

pub(super) fn blend(ui: &mut Ui, blend: &mut Blend) -> bool {
    let modes = [
        Blend::Normal,
        Blend::Multiply,
        Blend::Screen,
        Blend::Add,
        Blend::Overlay,
    ];
    pick(ui, "Blend", blend, modes, |blend| match blend {
        Blend::Normal => "Normal",
        Blend::Multiply => "Multiply",
        Blend::Screen => "Screen",
        Blend::Add => "Add",
        Blend::Overlay => "Overlay",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_effect_on_the_menu_uses_its_declared_defaults() {
        for &fx in Fx::ALL {
            let effect = with_defaults(fx);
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
}
