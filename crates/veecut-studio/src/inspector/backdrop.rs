//! What shows beside the picture and through it: the picture blurred, a colour, two colours or a
//! picture of the person's own. One for the whole video.
use super::*;
use pictures::Footage;

#[derive(Clone, Copy, PartialEq)]
enum Behind {
    Nothing,
    Blur,
    Color,
    Gradient,
    Picture,
}

impl Behind {
    const ALL: [(Self, &'static str); 5] = [
        (Self::Nothing, "None"),
        (Self::Blur, "Blur"),
        (Self::Color, "Plain"),
        (Self::Gradient, "Gradient"),
        (Self::Picture, "Picture"),
    ];

    fn of(canvas: &Canvas) -> Self {
        match &canvas.backdrop {
            Some(Backdrop::Blur { .. }) => Self::Blur,
            Some(Backdrop::Gradient { .. }) => Self::Gradient,
            Some(Backdrop::Image { .. }) => Self::Picture,
            None if canvas.background == Color::BLACK => Self::Nothing,
            None => Self::Color,
        }
    }
}

const FROM: Color = Color::rgb(0x6C, 0x5A, 0xE8);
const TO: Color = Color::rgb(0xF0, 0x68, 0x7F);

/// Whether what a clip shows has the shape of its box, so that it fills that also when it is whole.
pub(super) fn same_shape(project: &Project, kind: TrackKind, clip: &Clip) -> bool {
    let part = clip.crop.unwrap_or(Rect::FULL);
    let fills = part.w / part.h / crop::fill_ratio(project, kind, clip);
    (fills - 1.0).abs() < 0.01
}

/// Whether a main clip leaves nothing to see of what is behind it.
fn covers(project: &Project, item: &Item) -> bool {
    let Some(clip) = item.clip() else {
        return false;
    };
    let still = Key::default();
    let mut keys = item.motion.iter().flat_map(|motion| &motion.keys);
    let moved = keys.any(|key| {
        key.scale * key.scale_x.min(1.0) < 0.999
            || (key.x, key.y, key.rotate) != (still.x, still.y, still.rotate)
    });
    let cut_out = clip.mask.is_some() || clip.key.is_some() || clip.shape.is_some();
    !moved && !cut_out && (clip.fit == Fit::Cover || same_shape(project, TrackKind::Main, clip))
}

/// Shows a clip that covers the background whole, with the background beside it.
fn uncover(project: &Project, item: &mut Item) {
    if covers(project, item)
        && let Some(clip) = item.clip_mut()
    {
        clip.fit = Fit::Contain;
    }
}

/// Makes room for the background of a video, beside the clip `only` or beside all of them.
pub(crate) fn show_background(project: &mut Project, only: &str) {
    let before = project.clone();
    let items = project.main_mut().items.iter_mut();
    for item in items.filter(|item| only.is_empty() || item.id == only) {
        uncover(&before, item);
    }
}

/// Shows and changes the background. A clip that covers it is shown whole once one is chosen, and
/// fills the video again without one: `one` if that is what is selected, else every main clip.
pub(super) fn form(
    ui: &mut Ui,
    state: &mut Inspector,
    project: &Project,
    own: Option<Footage>,
    one: Option<&mut Item>,
    ops: &mut Vec<Op>,
) {
    let mut canvas = project.canvas.clone();
    // Titles and pictures over an empty main row stand right on it.
    let bare = project.main().items.is_empty() && project.duration() > 0.0;
    let seen = bare
        || Behind::of(&canvas) != Behind::Nothing
        || project.main().items.iter().any(|item| {
            let clip = item.clip();
            !covers(project, item)
                || clip.is_some_and(|clip| !same_shape(project, TrackKind::Main, clip))
        });
    if !seen {
        // Footage in the shape of the video hides whatever is chosen here.
        return;
    }
    let mut chosen = None;
    let changed = section(ui, "Canvas", true, |ui| {
        let now = Behind::of(&canvas);
        let blurred = own.map(|own| state.pictures.blurred(own));
        kit::tiles(ui, Behind::ALL.len(), |ui, index| {
            let (behind, name) = Behind::ALL[index];
            let card = kit::Card::new(name).selected(behind == now).without_plus();
            let card = card.show(ui, |ui, rect| match behind {
                Behind::Nothing => moves::nothing(ui, rect),
                Behind::Blur => match &blurred {
                    Some(Some(strip)) => strip.paint(ui, rect, false),
                    _ => icon(ui, rect, Icon::DROP),
                },
                Behind::Color => {
                    let color = if now == Behind::Color {
                        canvas.background
                    } else {
                        Color::WHITE
                    };
                    ui.painter().rect_filled(rect, 8, content_color(color));
                }
                Behind::Gradient => {
                    let (from, to, angle) = match canvas.backdrop {
                        Some(Backdrop::Gradient { from, to, angle }) => (from, to, angle),
                        _ => (FROM, TO, 45.0),
                    };
                    gradient(ui, rect, content_color(from), content_color(to), angle);
                }
                Behind::Picture => icon(ui, rect, Icon::IMAGE),
            });
            if card.card.clicked() && (behind != now || behind == Behind::Picture) {
                chosen = Some(behind);
            }
        });
        let mut changed = false;
        match &mut canvas.backdrop {
            Some(Backdrop::Blur { amount }) => {
                changed |= slider(ui, "Amount", amount, 0.0..=1.0, Unit::PERCENT, 0.5);
            }
            Some(Backdrop::Gradient { from, to, angle }) => {
                changed |= color(ui, "From", from);
                changed |= color(ui, "To", to);
                changed |= slider(ui, "Angle", angle, 0.0..=360.0, Unit::DEGREES, 45.0);
            }
            Some(Backdrop::Image { .. }) => {}
            None if now == Behind::Color => {
                changed |= color(ui, "Color", &mut canvas.background);
            }
            None => {}
        }
        changed
    });
    if let Some(behind) = chosen {
        match behind {
            Behind::Nothing => (canvas.backdrop, canvas.background) = (None, Color::BLACK),
            Behind::Blur => canvas.backdrop = Some(Backdrop::Blur { amount: 0.5 }),
            Behind::Color => {
                canvas.backdrop = None;
                if canvas.background == Color::BLACK {
                    canvas.background = Color::WHITE;
                }
            }
            Behind::Gradient => {
                canvas.backdrop = Some(Backdrop::Gradient {
                    from: FROM,
                    to: TO,
                    angle: 45.0,
                });
            }
            Behind::Picture => state.wish = Some(Wish::Backdrop),
        }
    }
    if changed || canvas != project.canvas {
        ops.push(set("/canvas", json!(canvas)));
    }
    let fit = |item: &mut Item| match chosen {
        // The file is chosen first, and `show_background` follows it.
        None | Some(Behind::Picture) => {}
        Some(Behind::Nothing) => {
            if let Some(clip) = item.clip_mut()
                && clip.crop.is_none()
            {
                clip.fit = Fit::Cover;
            }
        }
        Some(_) => uncover(project, item),
    };
    match one {
        Some(item) => fit(item),
        None => ops.extend(project.main().items.iter().filter_map(|item| {
            let mut next = item.clone();
            fit(&mut next);
            patch_op(item, &next)
        })),
    }
}

pub(super) fn icon(ui: &Ui, rect: egui::Rect, icon: Icon) {
    icon.size(22.0)
        .paint(ui.painter(), rect.center(), theme::TEXT_MUTED);
}

fn gradient(ui: &Ui, rect: egui::Rect, from: egui::Color32, to: egui::Color32, angle: f32) {
    let along = egui::Vec2::angled(angle.to_radians());
    let half = rect.size() / 2.0;
    let long = (along.x * half.x).abs() + (along.y * half.y).abs();
    let mut edge = Vec::new();
    let round = egui::epaint::RoundedRect::new(rect, 8.0);
    egui::epaint::tessellator::path::rounded_rectangle(&mut edge, round);
    // The color changes evenly along one line, so a fan of triangles has it right everywhere.
    let mut mesh = egui::Mesh::default();
    for at in &edge {
        let part = (*at - rect.center()).dot(along) / long.max(1.0);
        mesh.colored_vertex(*at, from.lerp_to_gamma(to, (part + 1.0) / 2.0));
    }
    for corner in 2..edge.len() as u32 {
        mesh.add_triangle(0, corner - 1, corner);
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}
