//! The ten kinds of video as a person sees them: two words, what each one needs, and a small
//! picture drawn here.

use eframe::egui::{
    self, Align2, Color32, ColorImage, Painter, Pos2, Rect, Shape, Stroke, TextureHandle, Vec2,
    pos2, vec2,
};
use veecut_engine::project::VideoKind;

use crate::{icons::Icon, theme};

pub(crate) struct About {
    pub name: &'static str,
    /// What it is made from.
    pub needs: &'static str,
    pub icon: Icon,
    /// The two ends of its picture's background.
    wash: [Color32; 2],
}

/// In the order people look for them.
pub(crate) const ORDER: [VideoKind; 10] = [
    VideoKind::TalkingHeadShort,
    VideoKind::TalkingHeadLong,
    VideoKind::Explainer,
    VideoKind::Clips,
    VideoKind::Vlog,
    VideoKind::Tutorial,
    VideoKind::Podcast,
    VideoKind::Promo,
    VideoKind::MusicVideo,
    VideoKind::Documentary,
];

pub(crate) fn about(kind: VideoKind) -> About {
    let about = |name, needs, icon, [a, b]: [u32; 2]| About {
        name,
        needs,
        icon,
        wash: [hex(a), hex(b)],
    };
    match kind {
        VideoKind::TalkingHeadShort => about(
            "Short video",
            "you talking",
            Icon::DEVICE_MOBILE,
            [0x5B4BD6, 0xC05A9C],
        ),
        VideoKind::TalkingHeadLong => about(
            "Long video",
            "you talking",
            Icon::MONITOR_PLAY,
            [0x1B4A8C, 0x2F8FC0],
        ),
        VideoKind::Explainer => about(
            "Faceless video",
            "a script",
            Icon::ARTICLE,
            [0x33377A, 0x7565E6],
        ),
        VideoKind::Clips => about(
            "Best moments",
            "a long video",
            Icon::SCISSORS,
            [0x8A5A14, 0xD9962F],
        ),
        VideoKind::Vlog => about("Vlog", "your clips", Icon::CAMERA, [0x0D6A8A, 0x55B79E]),
        VideoKind::Tutorial => about(
            "Tutorial",
            "a screen recording",
            Icon::CURSOR_CLICK,
            [0x17594E, 0x34A78F],
        ),
        VideoKind::Podcast => about(
            "Podcast",
            "a conversation",
            Icon::MICROPHONE_STAGE,
            [0x6D3873, 0xC0623C],
        ),
        VideoKind::Promo => about(
            "Promo",
            "a few words",
            Icon::MEGAPHONE,
            [0xB93F1C, 0xF2797F],
        ),
        VideoKind::MusicVideo => about(
            "Music video",
            "a song and clips",
            Icon::MUSIC_NOTES,
            [0x3B1D70, 0xD34F9B],
        ),
        VideoKind::Documentary => about(
            "Documentary",
            "a talk and pictures",
            Icon::FILM_REEL,
            [0x2B2621, 0x7A6549],
        ),
    }
}

fn hex(rgb: u32) -> Color32 {
    let [_, r, g, b] = rgb.to_be_bytes();
    Color32::from_rgb(r, g, b)
}

const PAPER: Color32 = Color32::from_rgb(0xF4, 0xF2, 0xFA);
const INK: Color32 = Color32::from_rgb(0x24, 0x22, 0x30);
const YELLOW: Color32 = Color32::from_rgb(0xFF, 0xD2, 0x3F);
const SKIN: Color32 = Color32::from_rgb(0xE9, 0xB0, 0x8A);
const TAN: Color32 = Color32::from_rgb(0xB9, 0x7B, 0x55);

/// A drawing measured in heights of its picture, from the middle, so that it keeps its shape in a
/// narrow card and in a wide one.
struct Pen<'a> {
    painter: &'a Painter,
    middle: Pos2,
    h: f32,
}

impl Pen<'_> {
    fn at(&self, x: f32, y: f32) -> Pos2 {
        self.middle + vec2(x, y) * self.h
    }

    /// A box around `x`, `y`.
    fn rect(&self, x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect::from_center_size(self.at(x, y), vec2(w, h) * self.h)
    }

    fn fill(&self, [x, y, w, h]: [f32; 4], round: f32, color: Color32) {
        let round = (round * self.h).round() as u8;
        self.painter
            .rect_filled(self.rect(x, y, w, h), round, color);
    }

    fn dot(&self, x: f32, y: f32, r: f32, color: Color32) {
        self.painter.circle_filled(self.at(x, y), r * self.h, color);
    }

    fn line(&self, from: [f32; 2], to: [f32; 2], width: f32, color: Color32) {
        let ends = [self.at(from[0], from[1]), self.at(to[0], to[1])];
        self.painter
            .line_segment(ends, Stroke::new(width * self.h, color));
    }

    fn shape(&self, points: &[[f32; 2]], color: Color32) {
        let points = points.iter().map(|[x, y]| self.at(*x, *y)).collect();
        self.painter
            .add(Shape::convex_polygon(points, color, Stroke::NONE));
    }

    fn words(&self, x: f32, y: f32, size: f32, words: &str, color: Color32) {
        let font = theme::semibold(size * self.h);
        self.painter
            .text(self.at(x, y), Align2::CENTER_CENTER, words, font, color);
    }

    /// Head and shoulders, cut off at `base`.
    fn person(&self, x: f32, base: f32, size: f32, skin: Color32, shirt: Color32) {
        let shoulders: Vec<_> = (0..=16)
            .map(|n| {
                let turn = std::f32::consts::PI * (1.0 + n as f32 / 16.0);
                [x + 0.3 * size * turn.cos(), base + 0.34 * size * turn.sin()]
            })
            .collect();
        self.shape(&shoulders, shirt);
        let neck = [x, base - 0.34 * size, 0.12 * size, 0.16 * size];
        self.fill(neck, 0.05 * size, skin);
        self.dot(x, base - 0.53 * size, 0.165 * size, INK);
        self.dot(x, base - 0.5 * size, 0.145 * size, skin);
    }

    /// Hills under a sun, in a box.
    fn view(&self, [x, y, w, h]: [f32; 4], sky: Color32, hill: Color32) {
        self.fill([x, y, w, h], 0.03, sky);
        self.dot(x + w * 0.24, y - h * 0.2, h * 0.12, YELLOW);
        let floor = y + h * 0.5;
        let left = x - w * 0.5;
        let hills = [
            [left, floor],
            [left, floor - h * 0.22],
            [left + w * 0.34, floor - h * 0.58],
            [left + w * 0.72, floor],
        ];
        self.shape(&hills, hill);
        let near = [
            [left + w * 0.3, floor],
            [left + w * 0.68, floor - h * 0.42],
            [left + w, floor - h * 0.16],
            [left + w, floor],
        ];
        self.shape(&near, hill.gamma_multiply(0.75));
    }
}

/// The picture of `kind`, filling `rect` with the corners of a card.
pub(super) fn paint(ui: &egui::Ui, rect: Rect, kind: VideoKind) {
    paint_at(ui, rect, rect.center(), kind);
}

/// The same with the drawing around `middle`.
pub(crate) fn paint_at(ui: &egui::Ui, rect: Rect, middle: Pos2, kind: VideoKind) {
    let [from, to] = about(kind).wash;
    let whole = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
    let back = egui::epaint::RectShape::filled(rect, theme::RADIUS + 1, Color32::WHITE);
    let back = back.with_texture(wash(ui.ctx(), from, to).id(), whole);
    ui.painter().add(back);
    // Rays and hills go on past its edge.
    let painter = ui.painter_at(rect);
    let pen = Pen {
        painter: &painter,
        middle,
        h: rect.height(),
    };
    let glass = Color32::from_white_alpha(46);
    let shade = Color32::from_black_alpha(70);
    match kind {
        VideoKind::TalkingHeadShort => {
            pen.fill([0.0, 0.0, 0.52, 0.86], 0.07, INK);
            pen.fill([0.0, 0.0, 0.47, 0.8], 0.05, hex(0xD9D3FF));
            pen.person(0.0, 0.4, 0.74, SKIN, hex(0x6C5AE8));
            pen.fill([-0.07, 0.2, 0.2, 0.075], 0.02, YELLOW);
            pen.fill([0.105, 0.2, 0.11, 0.075], 0.02, PAPER);
        }
        VideoKind::TalkingHeadLong => {
            pen.fill([0.0, -0.04, 1.02, 0.66], 0.05, hex(0xCFE7F6));
            pen.person(-0.2, 0.29, 0.72, TAN, hex(0x1B4A8C));
            pen.fill([0.24, -0.16, 0.36, 0.07], 0.03, hex(0x1B4A8C));
            pen.fill([0.18, -0.03, 0.24, 0.05], 0.02, hex(0x7FB2D6));
            pen.fill([0.21, 0.07, 0.3, 0.05], 0.02, hex(0x7FB2D6));
            pen.fill([0.0, 0.39, 1.02, 0.035], 0.017, glass);
            pen.fill([-0.3, 0.39, 0.42, 0.035], 0.017, PAPER);
            pen.dot(-0.09, 0.39, 0.036, PAPER);
        }
        VideoKind::Explainer => {
            pen.fill([-0.24, 0.0, 0.48, 0.68], 0.04, PAPER);
            for (n, long) in [0.34, 0.28, 0.32, 0.2].into_iter().enumerate() {
                let y = -0.2 + 0.125 * n as f32;
                let left = -0.41 + long / 2.0;
                let color = if n == 1 { hex(0x7565E6) } else { hex(0xB9B6CC) };
                pen.fill([left, y, long, 0.05], 0.02, color);
            }
            for (n, tall) in [0.12, 0.3, 0.5, 0.24, 0.4, 0.16].into_iter().enumerate() {
                let x = 0.16 + 0.085 * n as f32;
                pen.fill([x, 0.0, 0.042, tall], 0.02, PAPER);
            }
        }
        VideoKind::Clips => {
            pen.fill([0.0, -0.26, 1.16, 0.2], 0.03, shade);
            for (x, on) in [(-0.38, 0.17), (0.02, 0.17), (0.36, 0.17)] {
                pen.fill([x, -0.26, on, 0.2], 0.02, YELLOW);
                pen.line([x, -0.15], [x, -0.02], 0.012, PAPER);
                pen.fill([x, 0.2, 0.26, 0.4], 0.03, PAPER);
                pen.person(x, 0.4, 0.36, SKIN, hex(0x8A5A14));
            }
        }
        VideoKind::Vlog => {
            pen.view([-0.3, 0.02, 0.42, 0.52], hex(0xBFE8F4), hex(0x2C7A5B));
            pen.view([0.31, -0.05, 0.42, 0.52], hex(0xFFD9B8), hex(0xB4552F));
            pen.fill([0.01, 0.03, 0.5, 0.64], 0.04, PAPER);
            pen.view([0.01, 0.0, 0.44, 0.5], hex(0x9FDDF0), hex(0x0D6A8A));
        }
        VideoKind::Tutorial => {
            pen.fill([0.0, 0.0, 1.04, 0.72], 0.05, PAPER);
            pen.fill([0.0, -0.3, 1.04, 0.12], 0.05, hex(0xC9D6D3));
            for n in 0..3 {
                pen.dot(-0.45 + 0.06 * n as f32, -0.3, 0.018, hex(0x7B918C));
            }
            pen.fill([-0.36, 0.06, 0.2, 0.48], 0.02, hex(0xDDE8E5));
            pen.fill([0.12, -0.12, 0.62, 0.06], 0.02, hex(0xC9D6D3));
            pen.fill([0.0, 0.1, 0.36, 0.17], 0.04, hex(0x34A78F));
            let ring = Stroke::new(0.018 * pen.h, YELLOW);
            pen.painter
                .circle_stroke(pen.at(0.1, 0.12), 0.15 * pen.h, ring);
            let edge = Stroke::new(0.02 * pen.h, PAPER);
            let tip = |x: f32, y: f32| pen.at(0.1 + x, 0.12 + y);
            let arrow = vec![
                tip(0.0, 0.0),
                tip(0.0, 0.27),
                tip(0.07, 0.2),
                tip(0.19, 0.19),
            ];
            pen.painter.add(Shape::convex_polygon(arrow, INK, edge));
        }
        VideoKind::Podcast => {
            for (x, skin, shirt, wall) in [
                (-0.27, SKIN, 0x6D3873, 0xF3D3E4),
                (0.27, TAN, 0xC0623C, 0xFBE0CC),
            ] {
                pen.fill([x, 0.0, 0.5, 0.76], 0.05, hex(wall));
                pen.person(x, 0.38, 0.72, skin, hex(shirt));
                let side = if x < 0.0 { 0.13 } else { -0.13 };
                pen.line([x + side, 0.38], [x + side, 0.2], 0.02, INK);
                pen.fill([x + side, 0.14, 0.08, 0.15], 0.04, INK);
            }
        }
        VideoKind::Promo => {
            for n in 0..14 {
                let turn = std::f32::consts::TAU * n as f32 / 14.0;
                let ray = |angle: f32| [1.4 * angle.cos(), 1.4 * angle.sin()];
                pen.shape(
                    &[[0.0, 0.0], ray(turn), ray(turn + 0.2)],
                    Color32::from_white_alpha(22),
                );
            }
            pen.dot(0.0, 0.02, 0.33, Color32::from_white_alpha(60));
            pen.fill([-0.03, 0.09, 0.27, 0.46], 0.05, PAPER);
            pen.fill([-0.03, -0.2, 0.13, 0.12], 0.02, INK);
            pen.fill([-0.03, 0.12, 0.27, 0.17], 0.0, hex(0xB93F1C));
            pen.dot(0.24, -0.16, 0.17, YELLOW);
            pen.words(0.24, -0.16, 0.115, "₱99", INK);
        }
        VideoKind::MusicVideo => {
            let bars = [0.2, 0.36, 0.56, 0.3, 0.68, 0.44, 0.6, 0.26, 0.4, 0.18];
            for (n, tall) in bars.into_iter().enumerate() {
                let x = -0.495 + 0.11 * n as f32;
                let y = 0.36 - tall / 2.0;
                pen.fill([x, y, 0.07, tall], 0.02, Color32::from_white_alpha(120));
            }
            Icon::MUSIC_NOTES.filled(true).size(0.46 * pen.h).paint(
                pen.painter,
                pen.at(0.0, -0.06),
                PAPER,
            );
        }
        VideoKind::Documentary => {
            pen.fill([-0.2, -0.03, 0.5, 0.5], 0.01, hex(0xE9DFCB));
            pen.view([-0.2, -0.05, 0.43, 0.39], hex(0xCDBB9A), hex(0x6D5A3F));
            pen.words(0.32, -0.1, 0.17, "1986", hex(0xF1E6D2));
            pen.fill([0.3, 0.05, 0.38, 0.022], 0.01, YELLOW);
            pen.fill([0.24, 0.13, 0.26, 0.04], 0.015, glass);
        }
    }
}

fn wash(ctx: &egui::Context, from: Color32, to: Color32) -> TextureHandle {
    let id = egui::Id::unique(("kind wash", from, to));
    if let Some(texture) = ctx.data(|data| data.get_temp::<TextureHandle>(id)) {
        return texture;
    }
    const SIDE: usize = 16;
    let pixels = (0..SIDE * SIDE).map(|n| {
        let across = Vec2::new((n % SIDE) as f32, (n / SIDE) as f32);
        from.lerp_to_gamma(to, (across.x + across.y) / (2 * SIDE - 2) as f32)
    });
    let image = ColorImage::new([SIDE, SIDE], pixels.collect());
    let texture = ctx.load_texture("kind wash", image, egui::TextureOptions::LINEAR);
    ctx.data_mut(|data| data.insert_temp(id, texture.clone()));
    texture
}
