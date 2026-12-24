//! VeeCut's own stickers. They are shapes and texts, not pictures, so a label takes any words and
//! an arrow any colour.

use super::{Art, Group, POP, Sticker};
use crate::graphics;
use crate::project::{
    Anim, Animate, Canvas, Color, Fill, ItemBody, Key, Motion, Shape, ShapeKind, Stroke, Text,
    TextPreset, TextStyle,
};

/// Its size in fractions of the canvas, its body, and its turn if it has one. The body still
/// needs its place.
type Drawn = ((f32, f32), ItemBody, Option<Motion>);
pub(super) type Draw = fn(&Canvas) -> Drawn;

const RED: Color = Color::rgb(255, 59, 72);
const PINK: Color = Color::rgb(255, 45, 104);
const YELLOW: Color = Color::rgb(255, 214, 10);
const GREEN: Color = Color::rgb(40, 200, 100);
const BLUE: Color = Color::rgb(30, 110, 255);
const INK: Color = Color::rgb(18, 18, 22);

const fn own(
    id: &'static str,
    name: &'static str,
    group: Group,
    words: &'static str,
    draw: Draw,
) -> Sticker {
    Sticker {
        file: id,
        name,
        group,
        words,
        art: Art::Drawn(draw),
    }
}

#[rustfmt::skip]
pub(super) static DRAWN: &[Sticker] = &[
    own("new", "New", Group::Labels, "bago latest release",
        |c| tilted(pill(c, "NEW", 0.085, Color::WHITE, RED))),
    own("wait_for_it", "Wait for it", Group::Labels, "hintay teka abangan antay watch",
        |c| tilted(loud(c, "WAIT\nFOR IT", 0.12, YELLOW))),
    own("follow", "Follow", Group::Labels, "sundan button profile",
        |c| pill(c, "+ Follow", 0.075, Color::WHITE, PINK)),
    own("subscribe", "Subscribe", Group::Labels, "youtube channel button",
        |c| pill(c, "Subscribe", 0.07, Color::WHITE, RED)),
    own("link_in_bio", "Link in bio", Group::Labels, "url website shop",
        |c| card(c, "Link in bio", 0.065, INK, Color::WHITE)),
    own("part_2", "Part 2", Group::Labels, "next series ikalawa kasunod",
        |c| card(c, "Part 2", 0.075, INK, YELLOW)),
    own("sale", "Sale", Group::Labels, "discount promo mura bagsak presyo",
        |c| tilted(loud(c, "SALE", 0.15, RED))),
    own("free", "Free", Group::Labels, "libre giveaway",
        |c| pill(c, "FREE", 0.085, Color::WHITE, GREEN)),
    own("tip", "Tip", Group::Labels, "advice payo trick",
        |c| pill(c, "TIP", 0.08, Color::WHITE, BLUE)),
    own("before", "Before", Group::Labels, "dati noon",
        |c| card(c, "Before", 0.07, Color::WHITE, INK)),
    own("after", "After", Group::Labels, "ngayon resulta result",
        |c| card(c, "After", 0.07, Color::WHITE, GREEN)),
    own("pov", "POV", Group::Labels, "point view",
        |c| card(c, "POV:", 0.08, INK, Color::WHITE)),
    own("paid_partnership", "Paid partnership", Group::Labels, "ad sponsored sponsor bayad",
        |c| card(c, "Paid partnership", 0.045, Color::WHITE, INK.with_alpha(170))),
    own("arrow_right", "Arrow right", Group::Marks, "arrow kanan pana here dito",
        |c| arrow(c, 0.0)),
    own("arrow_left", "Arrow left", Group::Marks, "arrow kaliwa pana here dito",
        |c| arrow(c, 180.0)),
    own("arrow_up", "Arrow up", Group::Marks, "arrow taas itaas pana here dito",
        |c| arrow(c, -90.0)),
    own("arrow_down", "Arrow down", Group::Marks, "arrow baba ibaba pana here dito",
        |c| arrow(c, 90.0)),
    own("circle", "Circle", Group::Marks, "bilog ring around look",
        |c| outline(c, ShapeKind::Ellipse, (0.36, 0.30), RED)),
    own("box", "Box", Group::Marks, "kahon square frame around",
        |c| outline(c, ShapeKind::Rect, (0.38, 0.26), YELLOW)),
    own("underline", "Underline", Group::Marks, "guhit line salungguhit",
        |c| outline(c, ShapeKind::Line, (0.42, 0.05), YELLOW)),
    own("tick", "Tick", Group::Marks, "check tama yes done correct",
        |c| filled(c, ShapeKind::Tick, (0.24, 0.20), GREEN)),
];

/// Fractions of the canvas for sides given as shares of its shorter side.
fn sides(canvas: &Canvas, (w, h): (f32, f32)) -> (f32, f32) {
    let short = canvas.width.min(canvas.height) as f32;
    (
        w * short / canvas.width as f32,
        h * short / canvas.height as f32,
    )
}

/// A length for what is measured by the canvas height: type sizes, strokes, corners.
fn thick(canvas: &Canvas, share: f32) -> f32 {
    sides(canvas, (0.0, share)).1
}

fn words(canvas: &Canvas, text: Text) -> Drawn {
    let size = graphics::text_frame(&text, canvas).map_or((0.3, 0.1), |frame| (frame.w, frame.h));
    (size, ItemBody::Text(text), None)
}

/// Words on a rounded box.
fn card(canvas: &Canvas, text: &str, size: f32, color: Color, background: Color) -> Drawn {
    words(
        canvas,
        Text {
            text: text.into(),
            preset: TextPreset::Card,
            style: TextStyle {
                size: Some(thick(canvas, size)),
                color: Some(color),
                background: Some(background),
                stroke: Some(0.0),
                shadow: Some(false),
                ..TextStyle::default()
            },
            anim_in: Anim::Pop,
            ..Text::default()
        },
    )
}

/// Words on a button with round ends.
fn pill(canvas: &Canvas, text: &str, size: f32, color: Color, background: Color) -> Drawn {
    let mut drawn = card(canvas, text, size, color, background);
    if let ItemBody::Text(text) = &mut drawn.1 {
        text.preset = TextPreset::Label;
        text.style.font = Some("Poppins".into());
        text.style.uppercase = Some(false);
    }
    drawn
}

/// A little crooked, as if somebody stuck it on.
fn tilted((size, body, _): Drawn) -> Drawn {
    (size, body, Some(turned(-7.0)))
}

/// Big letters with an outline, on any picture.
fn loud(canvas: &Canvas, text: &str, size: f32, color: Color) -> Drawn {
    words(
        canvas,
        Text {
            text: text.into(),
            preset: TextPreset::Hook,
            style: TextStyle {
                size: Some(thick(canvas, size)),
                color: Some(color),
                ..TextStyle::default()
            },
            anim_in: Anim::Pop,
            ..Text::default()
        },
    )
}

fn shape(canvas: &Canvas, size: (f32, f32), shape: Shape) -> Drawn {
    (sides(canvas, size), ItemBody::Shape(shape), None)
}

/// Comes in by drawing itself.
fn outline(canvas: &Canvas, kind: ShapeKind, size: (f32, f32), color: Color) -> Drawn {
    let drawn = Shape {
        kind,
        frame: None,
        fill: None,
        stroke: Some(Stroke {
            color,
            width: thick(canvas, 0.018),
        }),
        radius: thick(canvas, 0.03),
        anim: Some(Animate {
            enter: Anim::Wipe,
            seconds: 0.5,
            ..Animate::default()
        }),
    };
    shape(canvas, size, drawn)
}

fn filled(canvas: &Canvas, kind: ShapeKind, size: (f32, f32), color: Color) -> Drawn {
    let drawn = Shape {
        kind,
        frame: None,
        fill: Some(Fill::Color(color)),
        stroke: Some(Stroke {
            color: Color::WHITE,
            width: thick(canvas, 0.009),
        }),
        radius: thick(canvas, 0.012),
        anim: Some(Animate {
            enter: Anim::Pop,
            seconds: POP,
            ..Animate::default()
        }),
    };
    shape(canvas, size, drawn)
}

fn arrow(canvas: &Canvas, turn: f32) -> Drawn {
    let (size, body, _) = filled(canvas, ShapeKind::Arrow, (0.30, 0.20), RED);
    (size, body, (turn != 0.0).then(|| turned(turn)))
}

fn turned(degrees: f32) -> Motion {
    let pose = Key {
        rotate: degrees,
        ..Key::default()
    };
    Motion {
        keys: vec![pose],
        ..Motion::default()
    }
}
