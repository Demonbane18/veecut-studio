//! What is behind somebody or something: blurred, gone, or a green screen. And cutting a clip to a
//! shape.
use super::*;
use pictures::Footage;

/// How strong a new blur is.
const BLUR: f32 = 0.5;

pub(super) fn form(
    ui: &mut Ui,
    state: &mut Inspector,
    scene: &Scene,
    kind: TrackKind,
    own: Option<Footage>,
    clip: &mut Clip,
) -> bool {
    section(
        ui,
        "Background",
        clip.mask.is_some() || clip.key.is_some(),
        |ui| {
            let mut changed = person(ui, state, scene, own, clip);
            let video = |asset: &Asset| asset.kind == AssetKind::Video;
            if kind == TrackKind::Main && scene.project.asset(&clip.asset).is_some_and(video) {
                let clips = scene.project.main().items.iter();
                let several = clips.filter(|item| item.clip().is_some()).count() > 1;
                if let Some(mask) = clip.mask.as_ref().filter(|_| several) {
                    let all = egui::Button::new((Icon::STACK, "Apply to all clips"));
                    if ui.add_enabled(state.dressing.is_none(), all).clicked() {
                        state.wish = Some(Wish::Person {
                            blur: mask.blur,
                            whole: true,
                        });
                    }
                }
                let behind = egui::Button::new((Icon::TEXT_T, "Text behind the person"));
                if ui.add_enabled(state.dressing.is_none(), behind).clicked() {
                    state.wish = Some(Wish::Behind);
                }
                ui.add_space(4.0);
            }
            let mut on = clip.key.is_some();
            if toggle(ui, "Green screen", &mut on) {
                clip.key = on.then(ColorKey::default);
                if on {
                    // The green of one studio is not that of another.
                    state.wish = Some(Wish::Dropper);
                }
                changed = true;
            }
            if let Some(key) = &mut clip.key {
                changed |= ui.push_id("key", |ui| screen(ui, state, key)).inner;
            }
            changed
        },
    )
}

/// What is behind the person of a clip.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Behind {
    Filmed,
    Blurred,
    Gone,
}

fn person(
    ui: &mut Ui,
    state: &mut Inspector,
    scene: &Scene,
    own: Option<Footage>,
    clip: &mut Clip,
) -> bool {
    let of = |blur: f32| {
        if blur > 0.0 {
            Behind::Blurred
        } else {
            Behind::Gone
        }
    };
    let now = (clip.mask.as_ref()).map_or(Behind::Filmed, |mask| of(mask.blur));
    let coming = state.dressing.flatten().map(of);
    let note = if state.person_ready(ui.ctx()) {
        ""
    } else {
        "26 MB"
    };
    let mut chosen = None;
    let all = [
        (Behind::Filmed, "As filmed"),
        (Behind::Blurred, "Blur"),
        (Behind::Gone, "Remove"),
    ];
    kit::tiles(ui, all.len(), |ui, index| {
        let (behind, name) = all[index];
        let new = behind != Behind::Filmed && now == Behind::Filmed;
        let card = kit::Card::new(name)
            .selected(behind == now)
            .busy(coming == Some(behind))
            .note(if new { note } else { "" })
            .detail(if new && !note.is_empty() {
                "Downloads once, then works offline"
            } else {
                ""
            })
            .without_plus();
        let card = card.show(ui, |ui, rect| {
            let strip = own.clone().and_then(|own| match behind {
                Behind::Filmed => state.pictures.footage(own),
                Behind::Blurred => state.pictures.blurred(own),
                Behind::Gone => None,
            });
            match (behind, strip) {
                (Behind::Gone, _) => chequers(ui, rect),
                (_, Some(strip)) => strip.paint(ui, rect, false),
                _ => {}
            }
            if behind != Behind::Filmed {
                somebody(ui, rect);
            }
        });
        if card.card.clicked() && behind != now {
            chosen = Some(behind);
        }
    });
    let mut changed = false;
    if let Some(behind) = chosen {
        let blur = if behind == Behind::Blurred { BLUR } else { 0.0 };
        match (&mut clip.mask, behind) {
            (mask, Behind::Filmed) => {
                *mask = None;
                changed = true;
            }
            // Where the person is, is known already.
            (Some(mask), _) => {
                mask.blur = blur;
                changed = true;
            }
            (None, _) if state.dressing.is_none() => {
                state.wish = Some(Wish::Person { blur, whole: false });
            }
            (None, _) => {}
        }
    }
    if let Some(mask) = &mut clip.mask {
        if mask.blur > 0.0 {
            let sizes = 0.05..=1.0;
            changed |= slider(ui, "Amount", &mut mask.blur, sizes, Unit::PERCENT, BLUR);
        } else {
            let height = scene.project.canvas.height as f32;
            changed |= size_slider(ui, "Outline", &mut mask.outline, 0.0..=0.05, height);
        }
    }
    changed
}

/// Head and shoulders, for the cards about what is behind them.
fn somebody(ui: &Ui, rect: egui::Rect) {
    let painter = ui.painter().with_clip_rect(rect.shrink(1.0));
    let (h, x) = (rect.height(), rect.center().x);
    painter.circle_filled(egui::pos2(x, rect.top() + h * 0.40), h * 0.15, theme::TEXT);
    let shoulders = egui::Rect::from_center_size(
        egui::pos2(x, rect.bottom() + h * 0.08),
        egui::vec2(h * 0.62, h * 0.72),
    );
    painter.rect_filled(shoulders, (h * 0.26) as u8, theme::TEXT);
}

/// The pattern that stands for nothing being there.
fn chequers(ui: &Ui, rect: egui::Rect) {
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 8, theme::BG_RAISED);
    let side = rect.height() / 6.0;
    let columns = (rect.width() / side).ceil() as usize;
    for (row, column) in (0..6).flat_map(|row| (0..columns).map(move |column| (row, column))) {
        // The corners are left to the round card under it.
        let corner = (row == 0 || row == 5) && (column == 0 || column + 1 == columns);
        if (row + column) % 2 == 0 && !corner {
            let at = rect.min + egui::vec2(column as f32, row as f32) * side;
            let square = egui::Rect::from_min_size(at, egui::Vec2::splat(side));
            painter.rect_filled(square, 0, theme::LINE_STRONG);
        }
    }
}

fn screen(ui: &mut Ui, state: &mut Inspector, key: &mut ColorKey) -> bool {
    let mut changed = kit::row(ui, "Color", |ui| {
        let changed = color_button(ui, &mut key.color);
        let dropper = kit::icon_button(Icon::EYEDROPPER, "Pick from the picture");
        if ui.add(dropper).clicked() {
            state.wish = Some(Wish::Dropper);
        }
        changed
    });
    let usual = ColorKey::default();
    for (name, value, usual) in [
        ("Strength", &mut key.similarity, usual.similarity),
        ("Softness", &mut key.smooth, usual.smooth),
        ("Remove glow", &mut key.spill, usual.spill),
    ] {
        changed |= slider(ui, name, value, 0.0..=1.0, Unit::PERCENT, usual);
    }
    changed
}

/// Cuts the clip to a circle, a heart and so on.
pub(super) fn shape(ui: &mut Ui, project: &Project, kind: TrackKind, clip: &mut Clip) -> bool {
    let frame = crop::frame(project, kind, clip);
    section(ui, "Shape", clip.shape.is_some(), |ui| {
        let now = clip.shape.map(|shape| shape.kind);
        let all: Vec<Option<MaskShape>> = std::iter::once(None)
            .chain(MaskShape::ALL.iter().copied().map(Some))
            .collect();
        let mut chosen = None;
        kit::tiles(ui, all.len(), |ui, index| {
            let kind = all[index];
            let card = kit::Card::new(kind.map_or("None", MaskShape::label))
                .selected(kind == now)
                .without_plus();
            let card = card.show(ui, |ui, rect| match kind {
                None => moves::nothing(ui, rect),
                Some(kind) => outline(ui, rect, kind),
            });
            if card.card.clicked() {
                chosen = Some(kind);
            }
        });
        let mut changed = false;
        if let Some(kind) = chosen.filter(|kind| *kind != now) {
            clip.shape = kind.map(|kind| {
                let (width, height) = even(kind, frame);
                ShapeMask {
                    kind,
                    width,
                    height,
                    ..clip.shape.unwrap_or_default()
                }
            });
            changed = true;
        }
        let Some(shape) = &mut clip.shape else {
            return changed;
        };
        let percent = Unit::PERCENT;
        let sizes = 0.05..=2.0;
        if !matches!(shape.kind, MaskShape::Band | MaskShape::Half) {
            changed |= slider(ui, "Width", &mut shape.width, sizes.clone(), percent, 0.8);
        }
        if shape.kind != MaskShape::Half {
            changed |= slider(ui, "Height", &mut shape.height, sizes, percent, 0.8);
        }
        changed |= point(ui, &mut shape.center);
        let turn = -180.0..=180.0;
        changed |= slider(ui, "Rotate", &mut shape.rotate, turn, Unit::DEGREES, 0.0);
        changed |= slider(ui, "Soft edge", &mut shape.feather, 0.0..=1.0, percent, 0.0);
        changed |= toggle(ui, "Inside out", &mut shape.invert);
        changed
    })
}

/// The size a shape starts with in a box of these sides: a circle is round and a heart a heart on
/// a tall video too.
fn even(kind: MaskShape, (w, h): (f32, f32)) -> (f32, f32) {
    let usual = ShapeMask::default();
    match kind {
        MaskShape::Circle | MaskShape::Heart | MaskShape::Star => {
            let side = usual.width * w.min(h);
            (side / w, side / h)
        }
        MaskShape::Rect | MaskShape::Band | MaskShape::Half => (usual.width, usual.height),
    }
}

/// The shape itself, drawn on its card.
fn outline(ui: &Ui, rect: egui::Rect, kind: MaskShape) {
    let painter = ui.painter();
    let ink = theme::TEXT;
    let c = rect.center();
    let r = rect.height() * 0.3;
    match kind {
        MaskShape::Circle => {
            painter.circle_filled(c, r, ink);
        }
        MaskShape::Rect => {
            let size = egui::vec2(r * 2.6, r * 1.7);
            painter.rect_filled(egui::Rect::from_center_size(c, size), 2, ink);
        }
        MaskShape::Band => {
            let size = egui::vec2(rect.width(), r * 0.9);
            painter.rect_filled(egui::Rect::from_center_size(c, size), 0, ink);
        }
        MaskShape::Half => {
            let top = egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), c.y));
            painter.rect_filled(top.shrink(2.0), 6, ink);
        }
        MaskShape::Heart | MaskShape::Star => {
            let icon = if kind == MaskShape::Heart {
                Icon::HEART
            } else {
                Icon::STAR
            };
            icon.filled(true).size(r * 2.4).paint(painter, c, ink);
        }
    }
}
