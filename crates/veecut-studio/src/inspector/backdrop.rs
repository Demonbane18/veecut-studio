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

/// Shows and changes the background. `covers` is the clip in front of it when that leaves nothing
/// to see: choosing one then shows the whole picture with the background beside it.
pub(super) fn form(
    ui: &mut Ui,
    state: &mut Inspector,
    project: &Project,
    own: Option<Footage>,
    covers: Option<&mut Clip>,
    ops: &mut Vec<Op>,
) -> bool {
    let mut canvas = project.canvas.clone();
    let mut chosen = None;
    let changed = section(ui, "Background", true, |ui| {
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
            if card.card.clicked() {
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
    let shows = chosen.is_some_and(|behind| behind != Behind::Nothing);
    if let Some(clip) = covers.filter(|_| shows) {
        clip::show_whole(clip);
        return true;
    }
    false
}

pub(super) fn icon(ui: &Ui, rect: egui::Rect, icon: Icon) {
    icon.size(22.0)
        .paint(ui.painter(), rect.center(), theme::TEXT_MUTED);
}

fn gradient(ui: &Ui, rect: egui::Rect, from: egui::Color32, to: egui::Color32, angle: f32) {
    let along = egui::Vec2::angled(angle.to_radians());
    let half = rect.size() / 2.0;
    let long = (along.x * half.x).abs() + (along.y * half.y).abs();
    let mut mesh = egui::Mesh::default();
    // Inside the round corners of the card, which its own fill has already painted.
    for corner in [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
    ] {
        let at = (corner - rect.center()).dot(along) / long.max(1.0);
        mesh.colored_vertex(corner, from.lerp_to_gamma(to, (at + 1.0) / 2.0));
    }
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    ui.painter().add(egui::Shape::mesh(mesh));
}
