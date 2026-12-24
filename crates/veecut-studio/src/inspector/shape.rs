//! A drawn shape: its fill, edge and corners.
use super::*;

pub(super) fn form(ui: &mut Ui, shape: &mut Shape, height: f32) -> bool {
    let mut changed = false;
    let now = shape.kind;
    kit::tiles(ui, ShapeKind::ALL.len(), |ui, index| {
        let kind = ShapeKind::ALL[index];
        let card = kit::Card::new(kind.label())
            .selected(kind == now)
            .without_plus();
        let card = card.show(ui, |ui, rect| backdrop::icon(ui, rect, picture(kind)));
        if card.card.clicked() && kind != now {
            shape.kind = kind;
            changed = true;
        }
    });
    changed |= fill(ui, &mut shape.fill);
    let edge = Stroke {
        color: Color::WHITE,
        width: 0.003,
    };
    changed |= optional_rows(ui, "Outline", &mut shape.stroke, edge, |ui, edge| {
        let width = drag(
            ui,
            "Width",
            &mut edge.width,
            0.0..=0.5,
            0.0005,
            pixels(height),
        );
        color(ui, "Color", &mut edge.color) | width
    });
    if shape.kind == ShapeKind::Rect {
        changed |= size_slider(ui, "Corners", &mut shape.radius, 0.0..=1.0, height);
    }
    changed
}

fn picture(kind: ShapeKind) -> Icon {
    match kind {
        ShapeKind::Rect => Icon::RECTANGLE,
        ShapeKind::Ellipse => Icon::CIRCLE,
        ShapeKind::Line => Icon::LINE_SEGMENT,
        ShapeKind::Arrow => Icon::ARROW_FAT_RIGHT,
        ShapeKind::Star => Icon::STAR,
        ShapeKind::Triangle => Icon::TRIANGLE,
        ShapeKind::Heart => Icon::HEART,
        ShapeKind::Bubble => Icon::CHAT_CIRCLE,
        ShapeKind::Tick => Icon::CHECK,
    }
}

fn fill(ui: &mut Ui, fill: &mut Option<Fill>) -> bool {
    let mut mode = match fill {
        None => "None",
        Some(Fill::Color(_)) => "Color",
        Some(Fill::Gradient { radial: false, .. }) => "Gradient",
        Some(Fill::Gradient { radial: true, .. }) => "Round gradient",
    };
    let modes = ["None", "Color", "Gradient", "Round gradient"];
    let mut changed = pick(ui, "Fill", &mut mode, modes, |mode| mode);
    if changed {
        let (from, to, angle) = match *fill {
            None => (Color::WHITE, Color::BLACK, 0.0),
            Some(Fill::Color(from)) => (from, Color::BLACK, 0.0),
            Some(Fill::Gradient {
                from, to, angle, ..
            }) => (from, to, angle),
        };
        *fill = match mode {
            "None" => None,
            "Color" => Some(Fill::Color(from)),
            _ => Some(Fill::Gradient {
                from,
                to,
                angle,
                radial: mode == "Round gradient",
            }),
        };
    }
    match fill {
        Some(Fill::Color(fill)) => changed |= color(ui, "Color", fill),
        Some(Fill::Gradient {
            from,
            to,
            angle,
            radial,
        }) => {
            changed |= color(ui, "From", from);
            changed |= color(ui, "To", to);
            if !*radial {
                changed |= slider(ui, "Angle", angle, -360.0..=360.0, Unit::DEGREES, 0.0);
            }
        }
        None => {}
    }
    changed
}
