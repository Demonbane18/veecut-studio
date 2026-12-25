use super::*;
use crate::project::{
    Asset, AssetKind, AssetRole, Caption, Clip, FaceSample, TextStyle, VideoKind, Zoom,
};
use tiny_skia::Pixmap;

#[test]
fn safe_areas_reserve_phone_controls() {
    let phone = safe_area(&Canvas::vertical());
    let wide = safe_area(&Canvas::landscape());
    assert!((phone.x * 1080.0 - 90.0).abs() < 0.001);
    assert!(((phone.x + phone.w) * 1080.0 - 930.0).abs() < 0.001);
    assert!((phone.y * 1920.0 - 200.0).abs() < 0.001);
    assert!(((phone.y + phone.h) * 1920.0 - 1600.0).abs() < 0.001);
    assert_eq!(
        wide,
        Rect {
            x: 0.05,
            y: 0.05,
            w: 0.9,
            h: 0.9
        }
    );
    assert!(safe_area(&Canvas::square()).h < wide.h);
}

#[test]
fn bundled_faces_are_true_type() {
    // Variable faces are allowed since raster applies the requested weight on the wght axis
    // (covered by the variable-weight regression); every bundled face must still be TrueType.
    for bytes in FONTS {
        assert_eq!(&bytes[..4], &[0, 1, 0, 0]);
    }
}

fn sample(preset: TextPreset, text: &str) -> Item {
    Item::new(
        "sample",
        0.0,
        4.0,
        ItemBody::Text(Text {
            text: text.into(),
            preset,
            style: TextStyle::default(),
            position: None,
            anim_in: Anim::Fade,
            anim_out: Anim::Fade,
            ..Default::default()
        }),
    )
}

fn gradient(width: u32, height: u32) -> Pixmap {
    let mut image = Pixmap::new(width, height).unwrap();
    for y in 0..height {
        for x in 0..width {
            let v =
                (40.0 + 170.0 * x as f32 / width as f32 + 20.0 * y as f32 / height as f32) as u8;
            let i = ((y * width + x) * 4) as usize;
            image.data_mut()[i..i + 4].copy_from_slice(&[v, v, v, 255]);
        }
    }
    image
}

#[test]
fn font_fallback_and_cached_draw_are_deterministic() {
    let mut g = Graphics::new();
    for family in [
        "Montserrat",
        "Abril Fatface",
        "Anton",
        "Bebas Neue",
        "Poppins",
        "Archivo Black",
        "Inter",
        "Press Start 2P",
        "DM Sans",
    ] {
        assert!(
            g.font_families().iter().any(|name| name == family),
            "missing {family}"
        );
    }
    // The list to choose from leaves out what the system hides, and names each font once.
    let listed = g.font_families();
    assert!(listed.iter().all(|name| !name.starts_with('.')));
    assert!(listed.len() <= g.fonts.db().len());
    assert!(g.has_font("montserrat") && !g.has_font("unknown family"));
    assert_eq!(g.family("unknown family"), "Montserrat");
    let mut p = Project::new("test", VideoKind::default(), Canvas::vertical());
    p.tracks[2]
        .items
        .push(sample(TextPreset::Card, "Readable *text*"));
    let mut a = gradient(270, 480);
    g.draw(&p, 1.0, &mut a.as_mut());
    let count = g.layers.len();
    let mut b = gradient(270, 480);
    g.draw(&p, 1.0, &mut b.as_mut());
    assert_eq!(a.data(), b.data());
    assert_eq!(g.layers.len(), count);
    assert_ne!(a.data(), gradient(270, 480).data());
}

#[test]
fn plain_text_has_no_entrance_and_can_sit_off_canvas() {
    let mut project = Project::new("plain", VideoKind::Explainer, Canvas::vertical());
    project.tracks[2]
        .items
        .push(sample(TextPreset::Plain, "Plain"));
    let mut graphics = Graphics::new();
    let mut draw = |project: &Project, t| {
        let mut image = Pixmap::new(270, 480).unwrap();
        graphics.draw(project, t, &mut image.as_mut());
        image
    };
    let start = draw(&project, 0.0);
    assert!(start.data().iter().any(|&v| v != 0));
    assert_eq!(start.data(), draw(&project, 1.0).data());

    let ItemBody::Text(text) = &mut project.tracks[2].items[0].body else {
        unreachable!();
    };
    text.position = Some(Point::new(-0.5, 0.5));
    assert!(draw(&project, 0.0).data().iter().all(|&v| v == 0));
}

fn draw_single_text(
    graphics: &mut Graphics,
    project: &Project,
    item: &Item,
    t: f64,
) -> image::RgbaImage {
    let ItemBody::Text(text) = &item.body else {
        unreachable!()
    };
    let mut frame = image::RgbaImage::new(640, 360);
    graphics.draw_text_item(&mut frame, project, item, text, t, None);
    frame
}

fn ink_size(frame: &image::RgbaImage) -> (u32, u32) {
    let (mut left, mut top, mut right, mut bottom) = (frame.width(), frame.height(), 0, 0);
    for (x, y, _) in frame.enumerate_pixels().filter(|(_, _, p)| p[3] > 16) {
        left = left.min(x);
        top = top.min(y);
        right = right.max(x + 1);
        bottom = bottom.max(y + 1);
    }
    (right.saturating_sub(left), bottom.saturating_sub(top))
}

#[test]
fn plain_text_draws_only_glyphs() {
    let mut graphics = Graphics::new();
    let project = Project::new("plain", VideoKind::Explainer, Canvas::landscape());
    let mut item = sample(TextPreset::Plain, "Plain");
    let ItemBody::Text(text) = &mut item.body else {
        unreachable!()
    };
    text.style.background = Some(Color::rgb(255, 0, 0));
    text.style.stroke = Some(0.12);
    let frame = draw_single_text(&mut graphics, &project, &item, 0.0);
    assert!(ink_size(&frame).0 > 0);
    assert!(
        frame
            .pixels()
            .all(|p| p[0] == p[3] && p[1] == p[3] && p[2] == p[3])
    );
}

#[test]
fn a_box_that_is_taken_away_leaves_nothing_of_itself() {
    let mut graphics = Graphics::new();
    let project = Project::new("box", VideoKind::Explainer, Canvas::landscape());
    // How much of the area around the words is painted: all of it with a box.
    let mut filled = |preset: TextPreset, style: TextStyle| {
        let mut item = sample(preset, "Hi there");
        if let ItemBody::Text(text) = &mut item.body {
            text.style = style;
        }
        let frame = draw_single_text(&mut graphics, &project, &item, 2.0);
        let (w, h) = ink_size(&frame);
        frame.pixels().filter(|p| p[3] > 16).count() as f32 / (w * h) as f32
    };
    for preset in [
        TextPreset::Card,
        TextPreset::Callout,
        TextPreset::Cta,
        TextPreset::LowerThird,
    ] {
        let (with, without) = (
            filled(preset, TextStyle::default()),
            filled(preset, TextStyle::unboxed()),
        );
        assert!(without < with * 0.8, "{preset:?}: {with} {without}");
    }
}

#[test]
fn a_shadow_can_be_taken_off_a_title_and_dresses_plain_text() {
    let mut graphics = Graphics::new();
    let project = Project::new("shadow", VideoKind::Explainer, Canvas::landscape());
    let mut dark = |preset, style: TextStyle| {
        let mut item = sample(preset, "Shade");
        if let ItemBody::Text(text) = &mut item.body {
            text.style = style;
            text.anim_in = Anim::None;
        }
        let frame = draw_single_text(&mut graphics, &project, &item, 1.0);
        let dark = |p: &&image::Rgba<u8>| p[3] > 60 && p[0] < p[3] / 3;
        frame.pixels().filter(dark).count()
    };
    let style = |shadow, stroke| TextStyle {
        shadow,
        stroke: Some(stroke),
        ..TextStyle::default()
    };
    let title = dark(TextPreset::Title, style(None, 0.0));
    assert_eq!(title, dark(TextPreset::Title, style(Some(true), 0.0)));
    assert!(dark(TextPreset::Title, style(Some(false), 0.0)) < title / 4);
    assert_eq!(dark(TextPreset::Plain, style(None, 0.1)), 0);
    assert!(dark(TextPreset::Plain, style(Some(false), 0.1)) > 100);
    assert!(dark(TextPreset::Plain, style(Some(true), 0.0)) > 100);
}

#[test]
fn turned_text_still_comes_in_when_it_says_how_long_that_takes() {
    use crate::project::{Key, Motion};
    let mut graphics = Graphics::new();
    let project = Project::new("turned", VideoKind::Explainer, Canvas::landscape());
    let mut item = sample(TextPreset::Plain, "Wide line of text");
    item.motion = Some(Motion {
        keys: vec![Key {
            rotate: 90.0,
            ..Key::default()
        }],
        ..Motion::default()
    });
    let set = |item: &mut Item, seconds| {
        if let ItemBody::Text(text) = &mut item.body {
            (text.anim_in, text.anim_secs) = (Anim::Fade, seconds);
        }
    };
    let ink = |frame: &image::RgbaImage| frame.pixels().map(|p| u64::from(p[3])).sum::<u64>();
    set(&mut item, None);
    let whole = draw_single_text(&mut graphics, &project, &item, 0.1);
    let (w, h) = ink_size(&whole);
    assert!(h > w);
    set(&mut item, Some(1.0));
    let early = draw_single_text(&mut graphics, &project, &item, 0.1);
    assert!(ink(&early) < ink(&whole) / 2);
    let late = draw_single_text(&mut graphics, &project, &item, 1.2);
    assert_eq!(late.as_raw(), whole.as_raw());
}

#[test]
fn text_tracking_widens_rendered_ink() {
    let mut graphics = Graphics::new();
    let project = Project::new("tracking", VideoKind::Explainer, Canvas::landscape());
    let mut item = sample(TextPreset::Plain, "MMMMMM");
    let base = ink_size(&draw_single_text(&mut graphics, &project, &item, 0.0));
    let ItemBody::Text(text) = &mut item.body else {
        unreachable!()
    };
    text.style.tracking = Some(0.20);
    let tracked = ink_size(&draw_single_text(&mut graphics, &project, &item, 0.0));
    assert!(base.0 > 0 && tracked.0 > base.0);
}

#[test]
fn text_weight_selects_a_different_bundled_face() {
    let mut graphics = Graphics::new();
    let project = Project::new("weight", VideoKind::Explainer, Canvas::landscape());
    let mut item = sample(TextPreset::Plain, "Heavy");
    let ItemBody::Text(text) = &mut item.body else {
        unreachable!()
    };
    text.style.font = Some("Montserrat".into());
    text.style.weight = Some(700);
    let bold = draw_single_text(&mut graphics, &project, &item, 0.0);
    let ItemBody::Text(text) = &mut item.body else {
        unreachable!()
    };
    text.style.weight = Some(900);
    let black = draw_single_text(&mut graphics, &project, &item, 0.0);
    assert!(ink_size(&bold).0 > 0 && ink_size(&black).0 > 0);
    assert_ne!(bold.as_raw(), black.as_raw());
}

#[test]
fn text_weight_uses_the_bundled_variable_font_axis() {
    let mut graphics = Graphics::new();
    let project = Project::new("variable-weight", VideoKind::Explainer, Canvas::landscape());
    let mut item = sample(TextPreset::Plain, "Heavy");
    let mut coverage = |weight| {
        let ItemBody::Text(text) = &mut item.body else {
            unreachable!()
        };
        text.style.font = Some("Plus Jakarta Sans".into());
        text.style.weight = Some(weight);
        draw_single_text(&mut graphics, &project, &item, 0.0)
            .pixels()
            .map(|p| u64::from(p[3]))
            .sum::<u64>()
    };
    let regular = coverage(400);
    let bold = coverage(700);
    let extra_bold = coverage(800);
    assert!(regular > 0 && bold > regular && extra_bold > bold);
}

#[test]
fn text_motion_rotates_rendered_ink() {
    use crate::project::{Key, Motion};

    let mut graphics = Graphics::new();
    let project = Project::new("rotation", VideoKind::Explainer, Canvas::landscape());
    let mut item = sample(TextPreset::Plain, "Wide line of text");
    item.start = 1.0;
    item.motion = Some(Motion {
        keys: vec![
            Key::default(),
            Key {
                t: 0.5,
                rotate: 90.0,
                ..Key::default()
            },
        ],
        ..Motion::default()
    });
    let (w0, h0) = ink_size(&draw_single_text(&mut graphics, &project, &item, 1.0));
    let (w1, h1) = ink_size(&draw_single_text(&mut graphics, &project, &item, 1.5));
    assert!(w0 > h0 && h0 > 0 && h1 > w1 && w1 > 0);
}

#[test]
fn text_motion_zero_opacity_draws_nothing() {
    use crate::project::{Key, Motion};

    let mut graphics = Graphics::new();
    let project = Project::new("opacity", VideoKind::Explainer, Canvas::landscape());
    let mut item = sample(TextPreset::BlackCard, "Fade out");
    item.motion = Some(Motion {
        keys: vec![
            Key::default(),
            Key {
                t: 0.5,
                opacity: 0.0,
                ..Key::default()
            },
        ],
        ..Motion::default()
    });
    assert!(ink_size(&draw_single_text(&mut graphics, &project, &item, 0.0)).0 > 0);
    assert!(
        draw_single_text(&mut graphics, &project, &item, 0.5)
            .pixels()
            .all(|p| p[3] == 0)
    );
}

#[test]
fn marker_band_wipes_from_zero_to_padded_text_width_in_035_seconds() {
    let mut graphics = Graphics::new();
    let mut project = Project::new("marker", VideoKind::default(), Canvas::vertical());
    let mut item = sample(TextPreset::Marker, "Paper story");
    item.start = 2.0;
    if let ItemBody::Text(text) = &mut item.body {
        text.anim_in = text.preset.default_anim();
        text.anim_out = Anim::None;
        assert_eq!(text.anim_in, Anim::None);
    }
    let ItemBody::Text(text) = &item.body else {
        unreachable!()
    };
    let safe = safe_area(&project.canvas);
    let built = graphics
        .text_layer(
            &item,
            text,
            &Preset::for_kind(text.preset, safe),
            safe,
            540,
            960,
            Dress::Own,
        )
        .unwrap();
    let expected = built.width as f32 - graphics.layers[&built.key].size * 0.26;
    project.tracks[2].items.push(item);
    let mut widths = Vec::new();
    for t in [2.0, 2.175, 2.35] {
        let mut frame = Pixmap::new(540, 960).unwrap();
        graphics.draw(&project, t, &mut frame.as_mut());
        // Band pixels are orange; dark type cannot count as painted accent.
        let columns: Vec<_> = (0..540usize)
            .filter(|&x| {
                (0..960usize).any(|y| {
                    let p = &frame.data()[(y * 540 + x) * 4..][..4];
                    p[3] > 20 && u16::from(p[0]) * 2 > u16::from(p[1]) * 3
                })
            })
            .collect();
        widths.push(
            columns
                .first()
                .zip(columns.last())
                .map_or(0, |(a, b)| b - a + 1),
        );
    }
    assert_eq!(widths[0], 0);
    assert!(
        (widths[2] as f32 - expected).abs() <= 2.0,
        "{widths:?}, expected {expected}"
    );
    assert!(
        (widths[1] as f32 - expected * 0.5).abs() <= 2.0,
        "{widths:?}"
    );
}

#[test]
fn meter_paints_floor_of_item_progress_times_twelve_segments() {
    let mut graphics = Graphics::new();
    for label in ["", "HP"] {
        let mut project = Project::new("meter", VideoKind::default(), Canvas::vertical());
        let mut item = sample(TextPreset::Meter, label);
        item.start = 2.0;
        if let ItemBody::Text(text) = &mut item.body {
            text.anim_in = text.preset.default_anim();
            assert_eq!(text.anim_in, Anim::None);
        }
        let ItemBody::Text(text) = &item.body else {
            unreachable!()
        };
        let bounds = meter_box(text, safe_area(&project.canvas));
        let row = ((bounds.y + bounds.h / 2.0) * 1920.0) as usize;
        project.tracks[2].items.push(item);
        for (t, expected) in [(2.0, 0), (3.0, 3), (5.0, 9)] {
            let mut frame = Pixmap::new(1080, 1920).unwrap();
            graphics.draw(&project, t, &mut frame.as_mut());
            let mut runs = 0;
            let mut previous = false;
            for p in frame.data()[row * 1080 * 4..(row + 1) * 1080 * 4].chunks_exact(4) {
                let lit = p[0] >= 230 && (80..=170).contains(&p[1]) && p[2] < 80;
                runs += usize::from(lit && !previous);
                previous = lit;
            }
            assert_eq!(runs, expected, "label={label:?}, item time={t}");
        }
    }
}

#[test]
fn presets_and_entrances_stay_inside_safe_area() {
    let mut graphics = Graphics::new();
    let presets = [
        TextPreset::Hook,
        TextPreset::Title,
        TextPreset::Card,
        TextPreset::LowerThird,
        TextPreset::Callout,
        TextPreset::Counter,
        TextPreset::Label,
        TextPreset::Quote,
        TextPreset::List,
        TextPreset::Kinetic,
        TextPreset::Cta,
    ];
    let safe = safe_area(&Canvas::vertical());
    for preset in presets {
        let mut project = Project::new("bounds", VideoKind::default(), Canvas::vertical());
        project.tracks[2]
            .items
            .push(sample(preset, "Make *it*\ncount"));
        for at in [0.05, 1.0, 3.95] {
            let mut frame = Pixmap::new(270, 480).unwrap();
            graphics.draw(&project, at, &mut frame.as_mut());
            let mut seen = false;
            for (i, rgba) in frame.data().chunks_exact(4).enumerate() {
                if rgba[3] == 0 {
                    continue;
                }
                seen = true;
                let (x, y) = ((i % 270) as f32, (i / 270) as f32);
                assert!(
                    x >= safe.x * 270.0 - 1.0
                        && x <= (safe.x + safe.w) * 270.0 + 1.0
                        && y >= safe.y * 480.0 - 1.0
                        && y <= (safe.y + safe.h) * 480.0 + 1.0,
                    "{preset:?} at {at}: pixel {x},{y} outside safe area"
                );
            }
            assert!(seen, "{preset:?} failed to draw");
        }
    }
}

#[test]
fn writing_down_where_a_title_is_drawn_keeps_it_there_and_moves_it_from_there() {
    let mut graphics = Graphics::new();
    let canvas = Canvas::vertical();
    for &preset in TextPreset::ALL {
        let mut item = sample(preset, "Make *it*\ncount");
        let mut boxed = |item: &Item| {
            let mut project = Project::new("place", VideoKind::default(), canvas.clone());
            project.tracks[2].items.push(item.clone());
            let mut frame = Pixmap::new(270, 480).unwrap();
            graphics.targets = Some(Vec::new());
            graphics.draw_behind(&project, 2.0, &mut frame.as_mut());
            graphics.draw(&project, 2.0, &mut frame.as_mut());
            graphics.targets.take().unwrap().pop().unwrap().1
        };
        let preset_place = boxed(&item);
        let at = |item: &mut Item, place| {
            let ItemBody::Text(text) = &mut item.body else {
                unreachable!()
            };
            text.position = Some(place);
        };
        let place = Graphics::new()
            .text_position(&canvas, &item, (270, 480))
            .unwrap();
        for (dx, dy) in [(0.0, 0.0), (0.0, -0.06), (0.0, 0.04)] {
            at(&mut item, Point::new(place.x + dx, place.y + dy));
            let moved = boxed(&item);
            assert!(
                (moved.x - preset_place.x - dx).abs() < 0.005
                    && (moved.y - preset_place.y - dy).abs() < 0.003,
                "{preset:?} by {dx},{dy}: {preset_place:?} to {moved:?}"
            );
        }
        // A place the picture's edge holds it back from is not where it is drawn.
        if !matches!(preset, TextPreset::Callout | TextPreset::Plain) {
            at(&mut item, Point::new(0.5, 0.0));
            let held = Graphics::new()
                .text_position(&canvas, &item, (270, 480))
                .unwrap();
            assert!(held.y > 0.005, "{preset:?} {held:?}");
        }
    }
}

#[test]
fn wrapped_list_reveals_whole_entries_and_typewriter_reveals_clusters() {
    let mut graphics = Graphics::new();
    let mut project = Project::new("reveal", VideoKind::default(), Canvas::vertical());
    project.tracks[2].items.push(sample(
        TextPreset::List,
        "A long first entry that wraps across multiple lines\nSecond entry\nLast entry",
    ));
    let mut frame = Pixmap::new(270, 480).unwrap();
    graphics.draw(&project, 3.4, &mut frame.as_mut());
    assert_eq!(
        graphics.layers.values().next().unwrap().line_bottoms.len(),
        3
    );
    project.tracks[2].items = vec![sample(TextPreset::Title, "Café *story*")];
    if let ItemBody::Text(text) = &mut project.tracks[2].items[0].body {
        text.anim_in = Anim::Typewriter;
        text.anim_out = Anim::Typewriter;
    }
    let coverage = |g: &mut Graphics, at| {
        let mut f = Pixmap::new(270, 480).unwrap();
        g.draw(&project, at, &mut f.as_mut());
        f.data().chunks_exact(4).filter(|p| p[3] != 0).count()
    };
    assert!(coverage(&mut graphics, 0.025) < coverage(&mut graphics, 1.0));
    assert!(coverage(&mut graphics, 3.975) < coverage(&mut graphics, 1.0));
}

/// Reproducible visual proof, intentionally opt-in (43 PNGs, no committed media).
/// `cargo test -p veecut-engine --release --no-default-features graphics::tests::visual_proof -- --ignored --nocapture`
/// Outputs /tmp/veecut-shots/graphics; reports warm graphics-only ms/frame, excluding clear/decode.
#[test]
#[ignore]
fn visual_proof() {
    let dir = std::path::Path::new("/tmp/veecut-shots/graphics");
    std::fs::create_dir_all(dir).unwrap();
    let samples = [
        (TextPreset::Hook, "Stop scrolling.\n*Start creating.*"),
        (TextPreset::Title, "Small ideas.\n*Big stories.*"),
        (TextPreset::Card, "Make room for\n*your next idea.*"),
        (TextPreset::LowerThird, "Maya Santos\nEditor & filmmaker"),
        (TextPreset::Callout, "*Look here*"),
        (TextPreset::Counter, "STEP *2/5*"),
        (TextPreset::Label, "Behind the scenes"),
        (TextPreset::Quote, "The best story is\nthe one you *tell.*"),
        (
            TextPreset::List,
            "Find your story\nCut the noise\n*Make it count*",
        ),
        (TextPreset::Kinetic, "*MAKE*\nIT"),
        (TextPreset::Cta, "Your story\n*starts now.*"),
    ];
    let mut g = Graphics::new();
    for canvas in [Canvas::vertical(), Canvas::landscape()] {
        for (preset, text) in samples {
            let mut p = Project::new("visual proof", VideoKind::default(), canvas.clone());
            p.tracks[2].items.push(sample(preset, text));
            let mut image = gradient(canvas.width, canvas.height);
            g.draw(&p, 3.0, &mut image.as_mut());
            let name = format!("text-{preset:?}-{}x{}.png", canvas.width, canvas.height);
            image.save_png(dir.join(name)).unwrap();
        }
        for mode in [
            CaptionMode::WordPop,
            CaptionMode::Highlight,
            CaptionMode::Pills,
            CaptionMode::Subtitle,
            CaptionMode::Off,
        ] {
            for boxed in [false, true] {
                let mut p = Project::new("caption proof", VideoKind::default(), canvas.clone());
                p.captions.mode = mode;
                p.captions.boxed = boxed;
                p.captions.size = 0.033;
                p.tracks[3].items.push(Item::new(
                    "caption",
                    0.0,
                    3.0,
                    ItemBody::Caption(Caption {
                        words: ["Make", "every", "word", "count"]
                            .iter()
                            .enumerate()
                            .map(|(i, s)| Word {
                                text: (*s).into(),
                                start: i as f64 * 0.5,
                                end: (i + 1) as f64 * 0.5,
                                emphasis: i == 3,
                            })
                            .collect(),
                    }),
                ));
                let mut image = gradient(canvas.width, canvas.height);
                g.draw(&p, 1.7, &mut image.as_mut());
                image
                    .save_png(dir.join(format!(
                        "caption-{mode:?}-boxed-{boxed}-{}x{}.png",
                        canvas.width, canvas.height
                    )))
                    .unwrap();
            }
        }
    }
    let mut p = Project::new("preview scale", VideoKind::default(), Canvas::vertical());
    p.tracks[2]
        .items
        .push(sample(TextPreset::Hook, samples[0].1));
    let mut preview = gradient(540, 960);
    g.draw(&p, 3.0, &mut preview.as_mut());
    preview.save_png(dir.join("text-Hook-540x960.png")).unwrap();
    let mut image = gradient(1080, 1920);
    g.draw(&p, 3.0, &mut image.as_mut());
    let now = std::time::Instant::now();
    for _ in 0..300 {
        g.draw(&p, 3.0, &mut image.as_mut());
    }
    println!(
        "graphics warm hook: {:.3} ms/frame (300 frames, 1080x1920)",
        now.elapsed().as_secs_f64() * 1000.0 / 300.0
    );
    p.tracks[2].items.clear();
    p.captions.boxed = true;
    p.tracks[3].items.push(Item::new(
        "benchmark",
        0.0,
        5.0,
        ItemBody::Caption(Caption {
            words: vec![Word {
                text: "MAKE EVERY WORD COUNT".into(),
                start: 0.0,
                end: 5.0,
                emphasis: true,
            }],
        }),
    ));
    g.draw(&p, 2.0, &mut image.as_mut());
    let now = std::time::Instant::now();
    for _ in 0..300 {
        g.draw(&p, 2.0, &mut image.as_mut());
    }
    println!(
        "graphics warm boxed caption: {:.3} ms/frame (300 frames, 1080x1920)",
        now.elapsed().as_secs_f64() * 1000.0 / 300.0
    );
    for (suffix, tw, th) in [("1080x1920.png", 360, 640), ("1920x1080.png", 480, 270)] {
        for prefix in ["text-", "caption-"] {
            let mut paths = std::fs::read_dir(dir)
                .unwrap()
                .map(|p| p.unwrap().path())
                .filter(|p| {
                    p.file_name().unwrap().to_string_lossy().starts_with(prefix)
                        && p.file_name().unwrap().to_string_lossy().ends_with(suffix)
                })
                .collect::<Vec<_>>();
            paths.sort();
            for (sheet, chunk) in paths.chunks(6).enumerate() {
                let mut atlas = image::RgbaImage::new(tw * 3, (th + 36) * 2);
                for (index, path) in chunk.iter().enumerate() {
                    let thumb = image::open(path).unwrap().thumbnail(tw, th).to_rgba8();
                    let (x, y) = (index as u32 % 3 * tw, index as u32 / 3 * (th + 36));
                    image::imageops::overlay(&mut atlas, &thumb, i64::from(x), i64::from(y + 36));
                    let mut title =
                        Project::new("sheet label", VideoKind::default(), Canvas::new(tw, 36));
                    let name = path
                        .file_name()
                        .unwrap()
                        .to_string_lossy()
                        .replace(&format!("-{suffix}"), "");
                    let mut item = sample(TextPreset::Label, &name);
                    if let ItemBody::Text(t) = &mut item.body {
                        t.style.size = Some(0.42);
                        t.position = Some(Point::CENTER);
                    }
                    title.tracks[2].items.push(item);
                    let mut label = gradient(tw, 36);
                    g.draw(&title, 1.0, &mut label.as_mut());
                    let label = image::RgbaImage::from_raw(tw, 36, label.data().to_vec()).unwrap();
                    image::imageops::overlay(&mut atlas, &label, i64::from(x), i64::from(y));
                }
                atlas
                    .save(dir.join(format!("sheet-{prefix}{suffix}-{sheet}.png")))
                    .unwrap();
            }
        }
    }
}

/// Contrast proof on white, pale cyan footage and black. Files are temporary.
/// `cargo test -p veecut-engine --no-default-features graphics::tests::contrast_proof -- --ignored --nocapture`
#[test]
#[ignore]
fn contrast_proof() {
    let dir = std::path::Path::new("/tmp/veecut-shots/graphics");
    std::fs::create_dir_all(dir).unwrap();
    let mut graphics = Graphics::new();
    for canvas in [Canvas::vertical(), Canvas::landscape()] {
        let mut kinetic = Project::new("contrast", VideoKind::default(), canvas.clone());
        kinetic.tracks[2]
            .items
            .push(sample(TextPreset::Kinetic, "*MAKE*\nIT"));
        let mut caption = Project::new("contrast", VideoKind::default(), canvas.clone());
        caption.captions.size = 0.033;
        caption.captions.boxed = false;
        caption.tracks[3].items.push(Item::new(
            "contrast-caption",
            0.0,
            4.0,
            ItemBody::Caption(Caption {
                words: vec![
                    Word {
                        text: "Make".into(),
                        start: 0.0,
                        end: 0.5,
                        emphasis: false,
                    },
                    Word {
                        text: "every".into(),
                        start: 0.5,
                        end: 1.0,
                        emphasis: false,
                    },
                    Word {
                        text: "word".into(),
                        start: 1.0,
                        end: 2.0,
                        emphasis: false,
                    },
                    Word {
                        text: "count".into(),
                        start: 2.0,
                        end: 3.0,
                        emphasis: true,
                    },
                ],
            }),
        ));
        for background in ["white", "cyan", "dark"] {
            let mut base = Pixmap::new(canvas.width, canvas.height).unwrap();
            for y in 0..canvas.height {
                for x in 0..canvas.width {
                    let rgba = match background {
                        "white" => [255, 255, 255, 255],
                        "cyan" => [200 + (45 * x / canvas.width) as u8, 245, 255, 255],
                        _ => [15, 20, 27, 255],
                    };
                    let index = ((y * canvas.width + x) * 4) as usize;
                    base.data_mut()[index..index + 4].copy_from_slice(&rgba);
                }
            }
            for (name, project) in [("kinetic", &kinetic), ("caption", &caption)] {
                let mut frame = base.clone();
                graphics.draw(project, 1.6, &mut frame.as_mut());
                frame
                    .save_png(dir.join(format!(
                        "contrast-{name}-{background}-{}x{}.png",
                        canvas.width, canvas.height
                    )))
                    .unwrap();
            }
            if canvas.width == 1080 && background == "white" {
                let mut frame = base.clone();
                let mut elapsed = std::time::Duration::ZERO;
                for _ in 0..300 {
                    frame.data_mut().copy_from_slice(base.data());
                    let now = std::time::Instant::now();
                    graphics.draw(&kinetic, 1.6, &mut frame.as_mut());
                    elapsed += now.elapsed();
                }
                println!(
                    "graphics contrast + scrim: {:.3} ms/frame (300 fresh white frames, 1080x1920, background copy excluded)",
                    elapsed.as_secs_f64() * 1000.0 / 300.0
                );
            }
        }
    }
}

/// A 16:9 clip in a 9:16 canvas, aimed at (0.5, 0.45) and punched in 1.15x from `zoom_at`, with
/// one face box (x, y, w, h as fractions of the source) every half second. By hand: a source row
/// `y` lands on the canvas at `1.15 * y - 0.0175` once punched in, and at `y` before.
fn face_project(face: (f32, f32, f32, f32), zoom_at: f64) -> Project {
    let mut p = Project::new("faces", VideoKind::default(), Canvas::vertical());
    p.assets.push(Asset {
        id: "a".into(),
        path: "a.mp4".into(),
        kind: AssetKind::Video,
        role: AssetRole::Source,
        duration: 10.0,
        width: 1920,
        height: 1080,
        fps: 30.0,
        has_audio: true,
    });
    let mut clip = Clip::new("a", 0.0);
    clip.focus = Some(Point::new(0.5, 0.45));
    clip.zooms.push(Zoom {
        at: zoom_at,
        duration: 10.0 - zoom_at,
        scale: 1.15,
        focus: None,
        ease: 0.0,
    });
    p.main_mut()
        .items
        .push(Item::new("clip-1", 0.0, 10.0, ItemBody::Clip(clip)));
    p.faces.insert(
        "a".into(),
        (0..20)
            .map(|k| FaceSample {
                t: k as f64 * 0.5,
                x: face.0,
                y: face.1,
                w: face.2,
                h: face.3,
            })
            .collect(),
    );
    p.captions.size = 0.045;
    p.captions.position = 0.74;
    p
}

/// A three-word caption page, 1.2 s long.
fn page(id: &str, start: f64) -> Item {
    Item::new(
        id,
        start,
        1.2,
        ItemBody::Caption(Caption {
            words: ["Make", "every", "word"]
                .iter()
                .enumerate()
                .map(|(i, s)| Word {
                    text: (*s).into(),
                    start: i as f64 * 0.4,
                    end: (i + 1) as f64 * 0.4,
                    emphasis: false,
                })
                .collect(),
        }),
    )
}

/// Canvas rows (top, bottom) of the full face box in a punched-in `face_project`.
fn punched_in_zone(face: (f32, f32, f32, f32)) -> (f32, f32) {
    let on_canvas = |y: f32| 1.15 * y - 0.0175;
    (on_canvas(face.1), on_canvas(face.1 + face.3))
}

/// First and last pixel row with any paint.
fn painted_rows(frame: &Pixmap) -> Option<(u32, u32)> {
    let rows: Vec<u32> = frame
        .data()
        .chunks_exact(frame.width() as usize * 4)
        .enumerate()
        .filter(|(_, row)| row.chunks_exact(4).any(|px| px[3] != 0))
        .map(|(y, _)| y as u32)
        .collect();
    Some((*rows.first()?, *rows.last()?))
}

#[test]
fn captions_keep_off_the_eyes_not_only_the_mouth() {
    // The default upper third touches the full face box, not just the mouth.
    let face = (0.40, 0.20, 0.20, 0.30);
    let mut project = face_project(face, 9.0);
    project.captions.size = 0.045;
    project.captions.position = 0.25;
    project.tracks[3].items.push(page("cap-1", 1.0));
    let placed = Graphics::new().caption_placement_at(&project, 1.3).unwrap();
    assert_eq!(placed.face, FaceFit::Moved, "{placed:?}");
    let top = face.1;
    let chin = face.1 + face.3;
    let b = placed.bounds;
    assert!(
        b.y + b.h <= top || b.y >= chin,
        "caption {b:?} overlaps the face band {top}..{chin}"
    );
}

#[test]
fn a_face_filling_both_slots_is_reported_instead_of_covering_the_face() {
    let face = (0.25, 0.0, 0.50, 0.94);
    let mut project = face_project(face, 9.0);
    project.captions.size = 0.045;
    project.captions.position = 0.25;
    project.tracks[3].items.push(page("cap-1", 1.0));
    let placed = Graphics::new().caption_placement_at(&project, 1.3).unwrap();
    assert_eq!(placed.face, FaceFit::Hidden, "{placed:?}");
}

#[test]
fn captions_have_one_height_although_some_shots_are_zoomed_in() {
    // Hair to chin in the wide shots, and the chin at 0.70 of the height from second 6 on.
    let mut p = face_project((0.38, 0.12, 0.24, 0.5), 6.0);
    p.captions.position = 0.25;
    for (i, start) in [0.5, 2.0, 3.5, 6.5, 8.0].into_iter().enumerate() {
        p.tracks[3].items.push(page(&format!("cap-{i}"), start));
    }
    let mut g = Graphics::new();
    let pages = g.caption_placements(&p);
    let alike = |pages: &[CaptionPlacement]| {
        let same = pages.iter().all(|page| page.size == pages[0].size);
        placement::in_one_place(pages) && same && pages[0].slot == Slot::Lower
    };
    assert!(alike(&pages), "{pages:#?}");
    assert!(g.caption_reframes(&p, true).is_empty());

    // So close that the chin is where the captions are: the camera gives way, not the captions.
    let zoom = |p: &mut Project, to: Option<f32>| {
        let zoom = &mut p.main_mut().items[0].clip_mut().unwrap().zooms[0];
        zoom.scale = to.unwrap_or(zoom.scale);
        zoom.scale
    };
    zoom(&mut p, Some(1.7));
    assert!(!alike(&g.caption_placements(&p)));
    let ops = g.caption_reframes(&p, true);
    crate::ops::apply_all(&mut p, &ops).unwrap();
    let pages = g.caption_placements(&p);
    assert!(alike(&pages), "{pages:#?}");
    assert!(zoom(&mut p, None) < 1.7);
}

#[test]
fn captions_put_somewhere_by_hand_stay_there_and_are_drawn() {
    // Between the eyes and the chin, where VeeCut would never leave them.
    let mut project = face_project((0.25, 0.0, 0.50, 0.94), 9.0);
    project.captions.position = 0.5;
    project.captions.fixed = true;
    project.tracks[3].items.push(page("cap-1", 1.0));
    let mut graphics = Graphics::new();
    let placed = graphics.caption_placement_at(&project, 1.3).unwrap();
    let middle = placed.bounds.y + placed.bounds.h / 2.0;
    assert!((middle - 0.5).abs() < 0.01, "{placed:?}");
    assert_eq!((placed.face, placed.slot), (FaceFit::Kept, Slot::Requested));
    let mut frame = Pixmap::new(270, 480).unwrap();
    graphics.draw(&project, 1.3, &mut frame.as_mut());
    assert!(painted_rows(&frame).is_some(), "it is hidden");
}

#[test]
fn large_face_moves_the_caption_off_mouth_and_chin_in_canvas_space() {
    let face = (0.38, 0.29, 0.24, 0.39);
    let (top, bottom) = punched_in_zone(face);
    let mut project = face_project(face, 0.0);
    project.tracks[3].items.push(page("cap-1", 1.0));
    let mut g = Graphics::new();
    let at = 1.3;

    // Without face data the page sits on the chin: the bug.
    let mut blind = project.clone();
    blind.faces.clear();
    let before = g.caption_placement_at(&blind, at).unwrap();
    assert_eq!(before.face, FaceFit::Off);
    assert!(
        before.bounds.y < bottom && before.bounds.y + before.bounds.h > top,
        "{before:?} vs zone {top}..{bottom}"
    );

    let placed = g.caption_placement_at(&project, at).unwrap();
    assert_eq!(placed.face, FaceFit::Moved, "{placed:?}");
    let (a, b) = (placed.bounds.y, placed.bounds.y + placed.bounds.h);
    assert!(
        b <= top || a >= bottom,
        "{placed:?} vs zone {top}..{bottom}"
    );

    // The pixels agree with the report: painted inside the reported box, clear of the zone.
    let mut frame = Pixmap::new(1080, 1920).unwrap();
    g.draw(&project, at, &mut frame.as_mut());
    let (first, last) = painted_rows(&frame).expect("the caption is drawn");
    assert!(
        first as f32 >= a * 1920.0 - 2.0 && last as f32 <= b * 1920.0 + 2.0,
        "{first}..{last} vs {placed:?}"
    );
    assert!(last as f32 / 1920.0 <= top || first as f32 / 1920.0 >= bottom);
}

#[test]
fn a_face_the_motion_keys_moved_still_pushes_the_caption_away() {
    let face = (0.40, 0.30, 0.20, 0.14);
    let mut project = face_project(face, 9.0);
    // The whole picture sits 0.3 of the canvas lower, where the caption would have been.
    let keys = serde_json::json!({ "keys": [{ "t": 0, "y": 0.3 }] });
    project.main_mut().items[0].motion = Some(serde_json::from_value(keys).unwrap());
    project.tracks[3].items.push(page("cap", 1.0));
    let b = Graphics::new()
        .caption_placement_at(&project, 1.5)
        .unwrap()
        .bounds;
    let (top, bottom) = (face.1 + 0.3, face.1 + face.3 + 0.3);
    assert!(b.y + b.h <= top || b.y >= bottom, "{b:?} covers the face");
}

#[test]
fn a_wide_shot_keeps_the_requested_position() {
    let mut project = face_project((0.45, 0.30, 0.08, 0.14), 0.0);
    project.tracks[3].items.push(page("cap-1", 1.0));
    let mut g = Graphics::new();
    let placed = g.caption_placement_at(&project, 1.3).unwrap();
    assert_eq!(
        (placed.face, placed.slot),
        (FaceFit::Clear, Slot::Requested),
        "{placed:?}"
    );
    project.faces.clear();
    assert_eq!(
        placed.bounds,
        g.caption_placement_at(&project, 1.3).unwrap().bounds
    );
}

#[test]
fn enlarged_sample_caption_moves_or_fits_instead_of_disappearing() {
    // cap-7 and its punched-in shot from `sample` -> `edit --no-render`.
    let face = (0.42249998, 0.32055557, 0.155, 0.27555555);
    let mut project = face_project(face, 0.0);
    let clip = project.main_mut().items[0].clip_mut().unwrap();
    clip.focus = Some(Point::new(0.5, 0.35833335));
    clip.zooms[0].scale = 1.25;
    project.captions.position = 0.25;
    let mut caption = page("cap-7", 1.0);
    let ItemBody::Caption(c) = &mut caption.body else {
        unreachable!()
    };
    c.words = ["And", "sometimes", "you", "say"]
        .iter()
        .enumerate()
        .map(|(i, text)| Word {
            text: (*text).into(),
            start: i as f64 * 0.3,
            end: (i + 1) as f64 * 0.3,
            emphasis: false,
        })
        .collect();
    project.tracks[3].items.push(caption);
    let mut graphics = Graphics::new();
    for size in [0.045, 0.05, 0.05625, 0.07] {
        crate::ops::apply(
            &mut project,
            &crate::ops::Op::Set {
                path: "/captions/size".into(),
                value: serde_json::json!(size),
            },
        )
        .unwrap();
        let placed = graphics.caption_placement_at(&project, 1.5).unwrap();
        assert_ne!(placed.face, FaceFit::Hidden, "size {size}: {placed:?}");
        let clip = project.main().items[0].clip().unwrap();
        let zone = crate::render::canvas_rect(
            clip,
            (1920, 1080),
            (1080, 1920),
            1.5,
            10.0,
            Rect {
                x: face.0,
                y: face.1,
                w: face.2,
                h: face.3,
            },
        );
        let b = placed.bounds;
        assert!(
            b.y + b.h + 0.006 <= zone.y || b.y - 0.006 >= zone.y + zone.h,
            "{placed:?} covers {zone:?}"
        );
        let safe = safe_area(&project.canvas);
        assert!(b.y >= safe.y && b.y + b.h <= safe.y + safe.h + 1e-6);
        let mut frame = Pixmap::new(1080, 1920).unwrap();
        graphics.draw(&project, 1.5, &mut frame.as_mut());
        let (first, last) = painted_rows(&frame).expect("caption remains visible");
        assert!(first as f32 >= b.y * 1920.0 - 2.0 && last as f32 <= (b.y + b.h) * 1920.0 + 2.0);
    }
}

#[test]
fn an_obstructed_caption_uses_the_middle_free_band_without_shrinking() {
    let mut project = face_project((0.25, 0.0, 0.5, 0.35), 9.0);
    project.main_mut().items[0]
        .clip_mut()
        .unwrap()
        .zooms
        .clear();
    for s in project
        .faces
        .get_mut("a")
        .unwrap()
        .iter_mut()
        .filter(|s| s.t >= 1.75)
    {
        s.y = 0.65;
    }
    project.captions.size = 0.05;
    project.captions.position = 0.8;
    project.tracks[3].items.push(page("middle", 1.0));
    let placed = Graphics::new().caption_placement_at(&project, 1.5).unwrap();
    assert_eq!(placed.face, FaceFit::Moved, "{placed:?}");
    assert_eq!(placed.size, project.captions.size, "{placed:?}");
    assert!(
        placed.bounds.y >= 0.356 && placed.bounds.y + placed.bounds.h <= 0.644,
        "{placed:?}"
    );
}

#[test]
fn caption_face_fitting_stops_at_the_readability_floor() {
    let mut graphics = Graphics::new();
    for requested in [0.05_f32, 0.02] {
        let mut project = face_project((0.25, 0.0, 0.5, 0.4), 9.0);
        let clip = project.main_mut().items[0].clip_mut().unwrap();
        clip.zooms.clear();
        project.captions.position = 0.8;
        project.captions.size = requested;
        project.tracks[3].items.push(page("floor", 1.0));
        let mut sizes = Vec::new();
        for band in (2..=24).rev().map(|band| band as f32 * 0.01) {
            // The face visits both edges during the page, leaving only this middle band.
            let bottom = 0.4 + band;
            let samples = project.faces.get_mut("a").unwrap().iter_mut();
            for s in samples.filter(|s| s.t >= 1.75) {
                (s.y, s.h) = (bottom, 1.0 - bottom);
            }
            let placed = graphics.caption_placement_at(&project, 1.5).unwrap();
            if placed.face == FaceFit::Hidden {
                sizes.push(0.0);
                continue;
            }
            assert!(placed.size >= requested.min(0.025) - 1e-4, "{placed:?}");
            let (top, end) = (placed.bounds.y, placed.bounds.y + placed.bounds.h);
            assert!(top >= 0.406 && end <= bottom - 0.006, "{placed:?}");
            sizes.push(placed.size);
        }
        assert_eq!(sizes[0], requested);
        assert_eq!(sizes[sizes.len() - 1], 0.0);
        assert!(sizes.is_sorted_by(|a, b| a >= b), "{sizes:?}");
    }
}

#[test]
fn a_punch_in_inside_a_page_counts_for_the_whole_page() {
    let mut project = face_project((0.38, 0.0, 0.24, 0.2), 2.0);
    for (id, start) in [("early", 0.0), ("straddle", 1.6), ("late", 4.0)] {
        project.tracks[3].items.push(page(id, start));
    }
    let mut g = Graphics::new();
    let mut blind = project.clone();
    blind.faces.clear();
    let home = g.caption_placement_at(&blind, 0.5).unwrap().bounds;
    // Clear at 1x, but 1.15x enlarges the face into the requested slot.
    for s in project.faces.get_mut("a").unwrap() {
        s.y = home.y - 0.025 - s.h;
    }
    let early = g.caption_placement_at(&project, 0.5).unwrap();
    assert_eq!(early.face, FaceFit::Moved, "{early:?}");
    assert_ne!(early.bounds, home);
    let straddle = g.caption_placement_at(&project, 2.5).unwrap();
    let late = g.caption_placement_at(&project, 4.5).unwrap();
    assert_eq!(early.slot, straddle.slot);
    assert_eq!(early.slot, late.slot);
    assert_eq!(early.bounds, straddle.bounds);
    assert_eq!(early.bounds, late.bounds);
}

#[test]
fn missing_detections_are_reported_and_never_counted_as_clear() {
    let mut project = face_project((0.45, 0.30, 0.08, 0.14), 0.0);
    project.faces.get_mut("a").unwrap().retain(|s| s.t <= 2.0);
    for (id, start) in [("seen", 0.0), ("partly", 2.4), ("blind", 5.0)] {
        project.tracks[3].items.push(page(id, start));
    }
    let mut g = Graphics::new();
    let seen = g.caption_placement_at(&project, 0.5).unwrap();
    assert_eq!((seen.face, seen.face_gaps), (FaceFit::Clear, false));
    let partly = g.caption_placement_at(&project, 2.8).unwrap();
    assert!(partly.face_gaps, "{partly:?}");
    let blind = g.caption_placement_at(&project, 5.5).unwrap();
    assert_eq!(
        (blind.face, blind.slot, blind.face_gaps),
        (FaceFit::Unchecked, Slot::Requested, true)
    );
    let report = caption_report(&mut g, &project, 8);
    assert_eq!(
        (report.pages, report.unchecked, report.gaps),
        (3, 1, 2),
        "{report:?}"
    );
    assert_eq!(report.examples[0].item, "blind");
}

#[test]
fn a_page_with_no_clear_slot_is_not_drawn_and_is_reported() {
    // The face is high in the frame for the first half of the page and low for the second, so
    // the zone spans both slots and nothing is clear.
    let mut project = face_project((0.38, 0.34, 0.24, 0.48), 0.0);
    project.tracks[3].items.push(page("cap-1", 1.0));
    let low_only = project.clone();
    for s in project
        .faces
        .get_mut("a")
        .unwrap()
        .iter_mut()
        .filter(|s| s.t < 1.75)
    {
        (s.y, s.h) = (0.0, 0.34);
    }
    let mut g = Graphics::new();
    let placed = g.caption_placement_at(&project, 1.3).unwrap();
    assert_eq!(placed.face, FaceFit::Hidden, "{placed:?}");
    let report = caption_report(&mut g, &project, 5);
    assert_eq!(report.hidden, 1);
    assert_eq!(report.examples[0].item, "cap-1");
    let frame = |g: &mut Graphics, p: &Project| {
        let mut f = Pixmap::new(270, 480).unwrap();
        g.draw(p, 1.3, &mut f.as_mut());
        f
    };
    let mut without = project.clone();
    without.tracks[3].items.clear();
    assert_eq!(
        frame(&mut g, &project).data(),
        frame(&mut g, &without).data()
    );
    // With the face only low, the upper slot is clear, so the page moves there instead.
    let placed = g.caption_placement_at(&low_only, 1.3).unwrap();
    assert_eq!((placed.face, placed.slot), (FaceFit::Moved, Slot::Upper));
}

#[test]
fn captions_avoid_the_hook_box_where_it_really_is_and_hide_when_nothing_is_clear() {
    let hook_at = |y: f32| {
        let mut item = sample(TextPreset::Hook, "The hook");
        if let ItemBody::Text(text) = &mut item.body {
            text.position = Some(Point::new(0.5, y));
        }
        item
    };
    let mut project = face_project((0.38, 0.29, 0.24, 0.39), 0.0);
    project.tracks[3].items.push(page("cap-1", 1.0));
    project.tracks[2].items.push(hook_at(0.74));
    let at = 1.3;
    let mut g = Graphics::new();

    // The rows the low hook really paints.
    let mut only_hook = project.clone();
    only_hook.tracks[3].items.clear();
    let mut frame = Pixmap::new(1080, 1920).unwrap();
    g.draw(&only_hook, at, &mut frame.as_mut());
    let (first, last) = painted_rows(&frame).expect("the hook is drawn");
    let (top, bottom) = (first as f32 / 1920.0, (last + 1) as f32 / 1920.0);
    let overlaps = |b: Rect| b.y < bottom && b.y + b.h > top;

    // No face: captions asked for the low spot sit on a low hook, so they leave it.
    let mut no_face = project.clone();
    no_face.faces.clear();
    let mut no_hook = no_face.clone();
    no_hook.tracks[2].items.clear();
    let free = g.caption_placement_at(&no_hook, at).unwrap();
    assert!(overlaps(free.bounds), "{free:?} vs hook {top}..{bottom}");
    let placed = g.caption_placement_at(&no_face, at).unwrap();
    assert_eq!(placed.slot, Slot::Upper, "{placed:?}");
    assert!(!overlaps(placed.bounds), "{placed:?}");

    // A large face blocks the low slots; the upper slot is clear of the low hook, so it is used
    // rather than hiding the page because some text is on screen.
    let placed = g.caption_placement_at(&project, at).unwrap();
    assert_eq!((placed.face, placed.slot), (FaceFit::Moved, Slot::Upper));
    assert!(!overlaps(placed.bounds), "{placed:?}");

    // With the hook high, a smaller caption still fits below the chin.
    project.tracks[2].items = vec![hook_at(0.2)];
    let placed = g.caption_placement_at(&project, at).unwrap();
    assert_eq!((placed.face, placed.slot), (FaceFit::Moved, Slot::Lower));
    assert!(placed.size >= 0.025 && placed.size < project.captions.size);
    assert!(placed.bounds.y >= punched_in_zone((0.38, 0.29, 0.24, 0.39)).1 + 0.006);

    // Text in that last band leaves nowhere readable: keep hiding rather than covering it.
    let mut low_hook = hook_at(0.8);
    low_hook.id = "low-hook".into();
    project.tracks[2].items.push(low_hook);
    let placed = g.caption_placement_at(&project, at).unwrap();
    assert_eq!(placed.face, FaceFit::Hidden, "{placed:?}");
    assert_eq!(caption_report(&mut g, &project, 5).hidden, 1);
}

#[test]
fn captions_avoid_the_position_of_keyed_text() {
    use crate::project::{Key, Motion};

    let mut project = Project::new(
        "keyed caption obstacle",
        VideoKind::Explainer,
        Canvas::vertical(),
    );
    project.tracks[3].items.push(page("cap-1", 1.0));
    let mut graphics = Graphics::new();
    let free = graphics.caption_placement_at(&project, 1.3).unwrap();
    let mut title = sample(TextPreset::Plain, "Overlay title");
    let ItemBody::Text(text) = &mut title.body else {
        unreachable!()
    };
    // The unkeyed title is off canvas; the key moves it on top of the requested caption slot.
    text.position = Some(Point::new(0.5, -0.5));
    title.motion = Some(Motion {
        keys: vec![Key {
            y: 0.5 + free.bounds.y + free.bounds.h / 2.0,
            ..Key::default()
        }],
        ..Motion::default()
    });
    project.tracks[2].items.push(title);
    let moved = graphics.caption_placement_at(&project, 1.3).unwrap();
    assert_ne!(moved.slot, free.slot);
    assert_ne!(moved.face, FaceFit::Hidden);
}

#[test]
fn a_position_the_safe_area_overrides_is_reported_with_the_box_actually_drawn() {
    let mut project = Project::new("clamp", VideoKind::default(), Canvas::vertical());
    project.captions.size = 0.06;
    project.tracks[3].items.push(page("cap-1", 0.0));
    let mut g = Graphics::new();
    let mut at = |position: f32| {
        project.captions.position = position;
        g.caption_placement_at(&project, 0.5).unwrap()
    };
    let (low, lower) = (at(0.78), at(0.84));
    assert!(low.clamped && lower.clamped, "{low:?} {lower:?}");
    assert_eq!(lower.requested, 0.84);
    // Both land on the same box: the safe area's bottom edge (y 1600 of 1920).
    assert_eq!(low.bounds, lower.bounds);
    assert!(lower.bounds.y + lower.bounds.h <= 1600.0 / 1920.0 + 1e-4);
    assert!(lower.bounds.y + lower.bounds.h / 2.0 < 0.84 - 0.01);
    assert_eq!(lower.face, FaceFit::Off);
    assert!(!at(0.5).clamped);
}

#[test]
fn long_words_page_on_instead_of_shrinking_a_vertical_caption() {
    // Default style on 9:16: "SHADOWED LUNAR CRATERS." is three words, inside the 20-character
    // budget, but at the requested size only one or two of them fit on a line.
    let mut project = Project::new("long", VideoKind::default(), Canvas::vertical());
    project.tracks[3].items.push(Item::new(
        "cap-1",
        0.0,
        1.2,
        ItemBody::Caption(Caption {
            words: ["Shadowed", "lunar", "craters."]
                .iter()
                .enumerate()
                .map(|(i, s)| Word {
                    text: (*s).into(),
                    start: i as f64 * 0.4,
                    end: (i + 1) as f64 * 0.4,
                    emphasis: false,
                })
                .collect(),
        }),
    ));
    // `size` is the smallest text drawn across every phrase of the page.
    let placed = Graphics::new().caption_placement_at(&project, 0.2).unwrap();
    assert!(
        placed.size >= project.captions.size * 0.99,
        "shrunk: {placed:?}"
    );
}

#[test]
fn word_pop_overshoot_is_part_of_the_reported_box() {
    let mut project = Project::new("pop", VideoKind::default(), Canvas::vertical());
    project.tracks[3].items.push(Item::new(
        "cap-1",
        1.0,
        0.5,
        ItemBody::Caption(Caption {
            words: vec![Word {
                text: "Hello".into(),
                start: 0.0,
                end: 0.5,
                emphasis: false,
            }],
        }),
    ));
    let mut g = Graphics::new();
    project.captions.mode = CaptionMode::Highlight;
    let rest = g.caption_placement_at(&project, 1.2).unwrap().bounds;
    project.captions.mode = CaptionMode::WordPop;
    let popped = g.caption_placement_at(&project, 1.2).unwrap().bounds;
    // The same word, grown to the top of its pop-in so the face check covers it too.
    let peak = timing::pop_peak();
    assert!(peak > 1.0);
    assert!(
        (popped.h / rest.h - peak).abs() < 1e-3 && (popped.w / rest.w - peak).abs() < 1e-3,
        "{rest:?} {popped:?}"
    );
}

#[test]
fn pages_without_any_face_data_count_as_unchecked() {
    let mut project = face_project((0.45, 0.30, 0.08, 0.14), 0.0);
    project.faces.clear();
    for (id, start) in [("first", 0.0), ("second", 3.0)] {
        project.tracks[3].items.push(page(id, start));
    }
    let report = caption_report(&mut Graphics::new(), &project, 5);
    assert_eq!(
        (report.pages, report.unchecked, report.moved, report.hidden),
        (2, 2, 0, 0)
    );
    assert_eq!(report.examples.len(), 2);
    assert!(report.examples.iter().all(|p| p.face == FaceFit::Off));
}

fn documentary_caption(canvas: Canvas) -> Project {
    let mut p = Project::new("Documentary captions", VideoKind::Documentary, canvas);
    p.captions.mode = CaptionMode::Reveal;
    p.captions.size = 0.057;
    p.captions.position = 0.52;
    p.captions.uppercase = false;
    p.captions.boxed = false;
    p.tracks[3].items.push(Item::new(
        "reveal",
        0.0,
        2.0,
        ItemBody::Caption(Caption {
            words: ["Every", "word", "matters"]
                .into_iter()
                .enumerate()
                .map(|(i, text)| Word {
                    text: text.into(),
                    start: i as f64 * 0.5,
                    end: (i + 1) as f64 * 0.5,
                    emphasis: i == 2,
                })
                .collect(),
        }),
    ));
    p
}

#[test]
fn reveal_keeps_final_slots_leads_each_word_and_clears_at_page_end() {
    let mut g = Graphics::new();
    let p = documentary_caption(Canvas::vertical());
    let draw = |g: &mut Graphics, t| {
        let mut image = Pixmap::new(270, 480).unwrap();
        image.fill(tiny_skia::Color::BLACK);
        g.draw(&p, t, &mut image.as_mut());
        image
    };
    let first = draw(&mut g, 0.2);
    assert_eq!(first.data(), draw(&mut g, 0.42).data());
    let second = draw(&mut g, 0.44);
    assert_ne!(first.data(), second.data());
    assert_eq!(second.data(), draw(&mut g, 0.9).data());
    let final_page = draw(&mut g, 0.94);
    assert_ne!(second.data(), final_page.data());
    assert_eq!(final_page.data(), draw(&mut g, 1.49).data());
    let clear = draw(&mut g, 1.5);
    assert!(clear.data().chunks_exact(4).all(|p| p == [0, 0, 0, 255]));
    assert!(g.caption_placement_at(&p, 0.7).is_some());
    assert!(g.caption_placement_at(&p, 1.5).is_none());
    assert_eq!(g.caption_placements(&p)[0].end, 1.5);
}

#[test]
fn reveal_keeps_words_in_place_and_shares_the_first_baseline() {
    let mut p = documentary_caption(Canvas::vertical());
    p.captions.size = 0.045;
    let ItemBody::Caption(c) = &mut p.tracks[3].items[0].body else {
        unreachable!()
    };
    c.words[0].text = "THE".into();
    c.words[1].text = "MOON".into();
    c.words[2].text = "WWWWWWWW".into();
    c.words[2].emphasis = false;
    let mut single = p.tracks[3].items[0].clone();
    single.id = "single".into();
    single.start = 2.0;
    if let ItemBody::Caption(c) = &mut single.body {
        c.words.truncate(1);
    }
    p.tracks[3].items.push(single);

    let mut g = Graphics::new();
    let mut frame = |t| {
        let mut f = Pixmap::new(1080, 1920).unwrap();
        g.draw(&p, t, &mut f.as_mut());
        f
    };
    let first = frame(0.2);
    let middle = frame(0.7);
    let full = frame(1.2);
    let one_line = frame(2.2);
    let glyph = |px: &[u8]| px[0] >= 240 && px[3] >= 240;
    // The long word makes the first page smaller, so only the feet of the letters line up.
    let mut first_y = None;
    let mut next_y = None;
    for (i, (a, b)) in first
        .data()
        .chunks_exact(4)
        .zip(one_line.data().chunks_exact(4))
        .enumerate()
    {
        if glyph(a) {
            assert!(glyph(&middle.data()[i * 4..i * 4 + 4]), "first word moved");
            first_y = Some(i / 1080);
        }
        if glyph(b) {
            next_y = Some(i / 1080);
        }
        if glyph(&middle.data()[i * 4..i * 4 + 4]) {
            assert!(glyph(&full.data()[i * 4..i * 4 + 4]), "visible word moved");
        }
    }
    assert_eq!(first_y.unwrap(), next_y.unwrap());
}

#[test]
fn a_long_word_makes_only_its_own_page_smaller() {
    let mut p = Project::new("size", VideoKind::default(), Canvas::vertical());
    let words = |text: &str| -> Vec<Word> {
        let timed = text.split(' ').enumerate().map(|(i, text)| Word {
            text: text.into(),
            start: i as f64 * 0.3,
            end: i as f64 * 0.3 + 0.3,
            emphasis: false,
        });
        timed.collect()
    };
    for (i, text) in ["go", "XXXX XXXX XXXX XXXX", "something"]
        .iter()
        .enumerate()
    {
        let words = words(text);
        let body = ItemBody::Caption(Caption { words });
        let item = Item::new(format!("cap-{i}"), i as f64 * 2.0, 1.5, body);
        p.tracks[3].items.push(item);
    }
    let mut graphics = Graphics::new();
    // Words that do not fit on one line take two; nothing gets smaller.
    let placements = graphics.caption_placements(&p);
    assert!(placements.iter().all(|page| page.size == p.captions.size));
    assert!(placements[1].bounds.h > placements[0].bounds.h);
    assert_eq!(caption_report(&mut graphics, &p, 5).smaller, 0);

    // Twice as big was asked for, and twice as big it is, but for the word that has no room.
    let small = placements[0].bounds;
    p.captions.size *= 2.0;
    let placements = graphics.caption_placements(&p);
    assert_eq!(placements[0].size, p.captions.size);
    assert!(placements[0].bounds.w > 1.8 * small.w);
    assert!(placements[2].size < 0.9 * p.captions.size);
    assert!(placements[2].bounds.w > 0.9, "it has the width it needs");
    let report = caption_report(&mut graphics, &p, 5);
    assert_eq!((report.size, report.smaller), (p.captions.size, 1));
    assert_eq!(report.examples[0].item, "cap-2");

    // A page keeps one size while its words pop in one after the other.
    p.captions.mode = CaptionMode::WordPop;
    p.tracks[3].items[1].body = ItemBody::Caption(Caption {
        words: words("something so"),
    });
    graphics.ensure_caption_plan(&p);
    let sizes: Vec<f32> = graphics.caption_plan.pages["cap-1"]
        .units
        .iter()
        .map(|unit| unit.layout.geometry.size)
        .collect();
    assert!(sizes[0] == sizes[1] && sizes[0] < p.captions.size * 1920.0);
}

#[test]
fn only_the_spoken_word_uses_the_highlight_color() {
    let mut p = Project::new("accent", VideoKind::default(), Canvas::vertical());
    p.tracks[3].items.push(page("words", 1.0));
    if let ItemBody::Caption(c) = &mut p.tracks[3].items[0].body {
        c.words[1].emphasis = true;
    }
    let mut g = Graphics::new();
    let mut frame = |t| {
        let mut image = Pixmap::new(1080, 1920).unwrap();
        g.draw(&p, t, &mut image.as_mut());
        image
    };
    let yellow = |px: &[u8]| px == [p.captions.highlight.r, p.captions.highlight.g, 0, 255];
    let before = frame(0.95);
    let speaking = frame(1.2);
    let second = frame(1.6);
    let after = frame(2.25);
    assert!(!before.data().chunks_exact(4).any(yellow));
    assert!(!after.data().chunks_exact(4).any(yellow));
    let mut seen = (false, false);
    for (a, b) in speaking
        .data()
        .chunks_exact(4)
        .zip(second.data().chunks_exact(4))
    {
        assert!(
            !(yellow(a) && yellow(b)),
            "emphasis used the spoken-word color"
        );
        seen.0 |= yellow(a);
        seen.1 |= yellow(b);
    }
    assert_eq!(seen, (true, true));
}

#[test]
fn caption_slot_is_stable_and_clears_the_entire_face_track() {
    let mut p = face_project((0.38, 0.05, 0.24, 0.22), 9.0);
    p.captions.position = 0.25;
    p.captions.size = 0.045;
    let samples = p.faces.get_mut("a").unwrap();
    for s in samples.iter_mut().filter(|s| s.t < 3.0) {
        s.y = 0.24;
    }
    p.tracks[3]
        .items
        .extend([page("first", 1.0), page("second", 4.0)]);
    let placed = Graphics::new().caption_placements(&p);
    assert_eq!(placed.len(), 2);
    assert!(
        placed
            .iter()
            .all(|page| page.slot == Slot::Lower && page.face == FaceFit::Moved)
    );
    let center = |r: Rect| r.y + r.h / 2.0;
    assert!((center(placed[0].bounds) - center(placed[1].bounds)).abs() < 0.02);
    assert!(placed[0].bounds.y >= 0.56 && placed[1].bounds.y >= 0.27);

    // A later obstructed page may move without disturbing the already-clear pages.
    crate::ops::apply(
        &mut p,
        &crate::ops::Op::Split {
            at: 6.0,
            track: None,
        },
    )
    .unwrap();
    for s in p
        .faces
        .get_mut("a")
        .unwrap()
        .iter_mut()
        .filter(|s| s.t >= 6.0)
    {
        (s.y, s.h) = (0.39, 0.42);
    }
    p.tracks[3].items.push(page("fallback", 7.0));
    let mut g = Graphics::new();
    let after = g.caption_placements(&p);
    let seen = |page: &CaptionPlacement| {
        let middle = page.bounds.y + page.bounds.h / 2.0;
        ((middle * 1920.0).round(), page.size, page.slot)
    };
    let before: Vec<_> = placed.iter().map(seen).collect();
    assert_eq!(after[..2].iter().map(seen).collect::<Vec<_>>(), before);
    assert_eq!(
        (after[2].face, after[2].slot),
        (FaceFit::Moved, Slot::Upper)
    );
    assert_eq!(after[2].size, p.captions.size);
    assert!(after[2].bounds.y + after[2].bounds.h + 0.006 <= 0.39);
    assert!(g.caption_reframes(&p, false).is_empty());
}

#[test]
fn mega_draws_only_behind_with_visibility_and_animation() {
    let mut g = Graphics::new();
    let mut p = Project::new("Mega", VideoKind::Documentary, Canvas::vertical());
    p.tracks[2].items.push(sample(TextPreset::Mega, "WORLD"));
    let mut frame = Pixmap::new(270, 480).unwrap();
    g.draw(&p, 1.0, &mut frame.as_mut());
    assert!(frame.data().iter().all(|&b| b == 0));
    g.draw_behind(&p, 1.0, &mut frame.as_mut());
    assert!(frame.data().chunks_exact(4).any(|p| p[3] > 0));
    for at in [-0.1, 0.0, 4.0, f64::NAN] {
        frame.fill(tiny_skia::Color::TRANSPARENT);
        g.draw_behind(&p, at, &mut frame.as_mut());
        assert!(frame.data().iter().all(|&b| b == 0));
    }
    p.tracks[2].hidden = true;
    g.draw_behind(&p, 1.0, &mut frame.as_mut());
    assert!(frame.data().iter().all(|&b| b == 0));
}

#[test]
fn light_footage_preserves_reveal_timing_and_guards_colored_captions() {
    let mut g = Graphics::new();
    let mut project = documentary_caption(Canvas::vertical());
    let mut draw = |p: &Project, at, background| {
        let mut picture = Pixmap::new(270, 480).unwrap();
        picture.fill(background);
        g.draw(p, at, &mut picture.as_mut());
        picture
    };
    let white = tiny_skia::Color::WHITE;
    project.captions.ink_on_light = true;
    let ink_pixels = |image: Pixmap| image.data().chunks_exact(4).filter(|p| p[0] < 70).count();
    let first = ink_pixels(draw(&project, 0.2, white));
    let second = ink_pixels(draw(&project, 0.6, white));
    let all = ink_pixels(draw(&project, 1.1, white));
    assert!(
        0 < first && first < second && second < all,
        "{first}, {second}, {all}"
    );

    project.captions.color = Color::rgb(255, 224, 130);
    for background in [white, tiny_skia::Color::BLACK] {
        project.captions.ink_on_light = false;
        let guarded = draw(&project, 1.1, background);
        project.captions.ink_on_light = true;
        let with_ink = draw(&project, 1.1, background);
        assert_eq!(with_ink.data(), guarded.data());
        assert!(
            with_ink
                .data()
                .chunks_exact(4)
                .any(|p| p[..3] == [255, 224, 130])
        );
    }
    project.captions.mode = CaptionMode::Highlight;
    project.captions.color = Color::WHITE;
    project.captions.highlight = Color::YELLOW;
    let highlighted = draw(&project, 0.6, white);
    project.captions.ink_on_light = false;
    assert_eq!(highlighted.data(), draw(&project, 0.6, white).data());
}

#[test]
fn words_that_are_hard_to_read_get_an_outline_and_never_a_box() {
    let mut g = Graphics::new();
    let mut project = documentary_caption(Canvas::vertical());
    project.captions = crate::project::CaptionStyle::default();
    // How much of the picture changes to the other extreme: the outlines, or a whole box.
    let mut changed = |project: &Project, picture: tiny_skia::Color| {
        let mut frame = Pixmap::new(270, 480).unwrap();
        frame.fill(picture);
        let dark = frame.data()[0] == 0;
        g.draw(project, 1.1, &mut frame.as_mut());
        let pixels = frame.data().chunks_exact(4);
        pixels
            .filter(|p| if dark { p[0] > 200 } else { p[0] < 70 })
            .count()
    };
    let outlined = changed(&project, tiny_skia::Color::WHITE);
    project.captions.stroke = 0.0;
    let bare = changed(&project, tiny_skia::Color::WHITE);
    assert!(
        0 < bare && bare < outlined,
        "{bare} dark pixels, {outlined} with an outline"
    );
    // The outline is dark, so it does not help dark letters: they get a light one, the only light
    // thing on a black picture.
    project.captions.stroke = 0.12;
    project.captions.color = Color::rgb(30, 30, 60);
    project.captions.highlight = Color::rgb(30, 30, 60);
    let light = changed(&project, tiny_skia::Color::BLACK);
    assert!(0 < light && light < 2 * outlined, "{light}");
}

/// A picture that is white up to `edge` of its width and black from there.
fn split_picture(edge: f32) -> Pixmap {
    let mut picture = Pixmap::new(270, 480).unwrap();
    picture.fill(tiny_skia::Color::WHITE);
    let rect = tiny_skia::Rect::from_ltrb(270.0 * edge, 0.0, 270.0, 480.0).unwrap();
    let transform = tiny_skia::Transform::identity();
    picture.fill_rect(rect, &raster::paint(Color::BLACK), transform, None);
    picture
}

#[test]
fn documentary_words_are_seen_on_both_sides_of_a_dark_edge() {
    let mut g = Graphics::new();
    let mut p = documentary_caption(Canvas::vertical());
    p.captions.ink_on_light = true;
    let bounds = g.caption_placement_at(&p, 1.1).unwrap().bounds;
    // Dark trousers in a white room: under the last letters, and under the first.
    for part in [0.3, 0.7] {
        let mut frame = split_picture(bounds.x + bounds.w * part);
        let clean = frame.clone();
        g.draw(&p, 1.1, &mut frame.as_mut());
        let edge = (270.0 * (bounds.x + bounds.w * part)) as usize;
        let changed = |dark_side: bool| {
            let pairs = frame.pixels().iter().zip(clean.pixels()).enumerate();
            pairs
                .filter(|(at, _)| (at % 270 > edge) == dark_side)
                .filter(|(_, (new, old))| new.red().abs_diff(old.red()) > 180)
                .count()
        };
        assert!(changed(true) > 60, "{part}: lost on black");
        assert!(changed(false) > 60, "{part}: lost on white");
    }
}

#[test]
fn a_title_looks_the_same_before_and_after_a_cut_to_a_light_shot() {
    let mut g = Graphics::new();
    for preset in [
        TextPreset::Title,
        TextPreset::Quote,
        TextPreset::Counter,
        TextPreset::Kinetic,
    ] {
        let mut p = Project::new("cut", VideoKind::default(), Canvas::vertical());
        p.tracks[2].items.push(sample(preset, "Our trip"));
        let mut paint = |color: tiny_skia::Color| {
            let mut frame = Pixmap::new(270, 480).unwrap();
            frame.fill(color);
            g.draw(&p, 1.5, &mut frame.as_mut());
            frame
        };
        let light = paint(tiny_skia::Color::WHITE);
        let dark = paint(tiny_skia::Color::BLACK);
        // What is solid is the same on both; a box would be there on one of them only.
        let boxed = light.pixels().iter().zip(dark.pixels());
        let boxed = boxed.filter(|(on_light, on_dark)| on_light.red() < 60 && on_dark.red() == 0);
        assert_eq!(boxed.count(), 0, "{preset:?}");
    }
}

#[test]
fn large_numbers_have_no_thin_strokes() {
    let mut g = Graphics::new();
    for sign in ["1", "4", "7", "₱", "%"] {
        let mut p = Project::new("number", VideoKind::default(), Canvas::landscape());
        p.tracks[2].items.push(sample(TextPreset::Shock, sign));
        let mut frame = Pixmap::new(960, 540).unwrap();
        g.draw(&p, 1.5, &mut frame.as_mut());
        let ink = |x: usize, y: usize| frame.pixels()[y * 960 + x].red() > 120;
        // What is left when every stroke loses three pixels on each side.
        let thick = |x: usize, y: usize| (0..7).all(|d| ink(x + d - 3, y) && ink(x, y + d - 3));
        let wide = |on: &dyn Fn(usize, usize) -> bool| {
            let columns = (4..956).filter(|&x| (4..536).any(|y| on(x, y)));
            columns.count() as f32
        };
        let (whole, left) = (wide(&ink), wide(&thick));
        assert!(
            left > 0.75 * whole,
            "{sign}: {left} of {whole} columns are left"
        );
    }
}

#[test]
fn a_web_address_and_a_word_with_a_hyphen_stay_on_one_line() {
    let mut g = Graphics::new();
    let canvas = Canvas::vertical();
    let mut tall = |preset, text: &str| {
        let place = g.text_box(&canvas, &sample(preset, text), (1080, 1920));
        place.unwrap().h
    };
    for preset in [TextPreset::Card, TextPreset::Title, TextPreset::Cta] {
        let line = tall(preset, "nasa");
        assert!(tall(preset, "nasa.gov/artemis") < 1.1 * line, "{preset:?}");
        let two = tall(preset, "Paano\nipon");
        assert!(tall(preset, "Paano mag-ipon") <= two, "{preset:?}");
    }
}

#[test]
fn captions_keep_off_people_in_pictures_or_say_that_they_cannot() {
    let mut p = face_project((0.4, 0.05, 0.2, 0.1), 9.0);
    p.captions.position = 0.70;
    p.tracks[3].items.push(page("words", 1.0));
    let mut photo = p.assets[0].clone();
    (photo.id, photo.kind) = ("photo".into(), AssetKind::Image);
    (photo.width, photo.height) = (1080, 1920);
    p.assets.push(photo);
    let over = Item::new("photo-1", 0.0, 4.0, ItemBody::Clip(Clip::new("photo", 0.0)));
    p.tracks[1].items.push(over);
    let mut g = Graphics::new();
    let usual = g.caption_placement_at(&p, 1.5).unwrap();
    let mut with_face = |y: f32, h: f32| {
        let face = FaceSample {
            t: 0.0,
            x: 0.1,
            y,
            w: 0.8,
            h,
        };
        p.faces.insert("photo".into(), vec![face]);
        (g.caption_placement_at(&p, 1.5).unwrap(), y, y + h)
    };
    let (placed, top, bottom) = with_face(0.45, 0.35);
    let (from, to) = (placed.bounds.y, placed.bounds.y + placed.bounds.h);
    assert!(to < top || from > bottom, "{placed:?}");
    assert_eq!((placed.size, placed.face), (usual.size, FaceFit::Moved));
    // Somebody who fills the picture: the line is still there, and as large as the others.
    let (placed, ..) = with_face(0.05, 0.9);
    assert_eq!((placed.size, placed.face), (usual.size, FaceFit::Kept));
}

#[test]
fn making_room_for_captions_never_pushes_the_face_off_the_picture() {
    // A close-up from the hair to the chin, with captions that want to be where the mouth is.
    let mut p = face_project((0.42, 0.28, 0.16, 0.44), 9.0);
    p.captions.position = 0.62;
    p.captions.size = 0.1;
    p.tracks[3].items.push(page("words", 1.0));
    let mut g = Graphics::new();
    let face = |p: &Project| faces_between(p, 1.0, 2.0)[0];
    let was = face(&p);
    let ops = g.caption_reframes(&p, false);
    crate::ops::apply_all(&mut p, &ops).unwrap();
    let is = face(&p);
    assert!(is.y > 0.0 && is.y + is.h < 1.0, "{was:?} -> {is:?}");
    assert!(is.h < 1.35 * was.h, "{was:?} -> {is:?}");
}

#[test]
fn ink_switches_only_white_on_light_pictures() {
    let mut g = Graphics::new();
    let mut p = documentary_caption(Canvas::vertical());
    let render = |g: &mut Graphics, p: &Project, light: bool| {
        let mut frame = Pixmap::new(270, 480).unwrap();
        frame.fill(if light {
            tiny_skia::Color::WHITE
        } else {
            tiny_skia::Color::BLACK
        });
        g.draw(p, 1.0, &mut frame.as_mut());
        frame
    };
    let dark = render(&mut g, &p, false);
    let light_scrim = render(&mut g, &p, true);
    p.captions.ink_on_light = true;
    assert_eq!(dark.data(), render(&mut g, &p, false).data());
    let ink = render(&mut g, &p, true);
    assert_ne!(light_scrim.data(), ink.data());
    assert!(
        ink.data()
            .chunks_exact(4)
            .any(|p| p[0] == 17 && p[1] == 17 && p[2] == 17)
    );
    p.captions.color = Color::rgb(200, 20, 100);
    let custom = render(&mut g, &p, true);
    assert!(
        custom
            .data()
            .chunks_exact(4)
            .any(|p| p[..3] == [200, 20, 100])
    );
    // An off-white like Editorial's #EDEBE6 is white for this purpose: light on light is unreadable.
    p.captions.color = Color::rgb(0xED, 0xEB, 0xE6);
    let off_white = render(&mut g, &p, true);
    assert!(
        off_white
            .data()
            .chunks_exact(4)
            .any(|p| p[..3] == [17, 17, 17])
    );
    p.tracks[3].items.clear();
    p.tracks[2]
        .items
        .push(sample(TextPreset::Keyword, "White *accent*"));
    let ink = render(&mut g, &p, true);
    assert!(ink.data().chunks_exact(4).any(|p| p[..3] == [17, 17, 17]));
    assert!(
        ink.data()
            .chunks_exact(4)
            .any(|p| p[..3] == [ACCENT.r, ACCENT.g, ACCENT.b])
    );
    let dark = render(&mut g, &p, false);
    assert!(
        dark.data()
            .chunks_exact(4)
            .any(|p| p[..3] == [255, 255, 255])
    );
}

/// Documentary presets, motion phases and caption contrast at full export sizes.
/// Run with `cargo test -p veecut-engine --no-default-features documentary_proof -- --ignored --nocapture`.
#[test]
#[ignore]
fn documentary_proof() {
    let dir = std::path::Path::new("/tmp/veecut-doc/Graphics");
    std::fs::create_dir_all(dir).unwrap();
    let mut g = Graphics::new();
    let mut preview = Canvas::vertical();
    preview.width = 540;
    preview.height = 960;
    for canvas in [Canvas::vertical(), Canvas::landscape(), preview] {
        for (preset, text) in [
            (TextPreset::Keyword, "TRUTH"),
            (TextPreset::Chapter, "New horizons"),
            (TextPreset::Shock, "EXPOSED"),
            (TextPreset::BlackCard, "nothing"),
            (TextPreset::Mega, "WORLD"),
        ] {
            let mut p = Project::new("Documentary type", VideoKind::Documentary, canvas.clone());
            let mut item = sample(preset, text);
            if let ItemBody::Text(text) = &mut item.body {
                text.anim_in = preset.default_anim();
                text.anim_out = preset.default_anim();
            }
            p.tracks[2].items.push(item);
            for (phase, t) in [("entrance", 1.0 / 30.0), ("settled", 1.0), ("exit", 3.95)] {
                let mut frame = gradient(canvas.width, canvas.height);
                g.draw_behind(&p, t, &mut frame.as_mut());
                g.draw(&p, t, &mut frame.as_mut());
                frame
                    .save_png(dir.join(format!(
                        "{preset:?}-{phase}-{}x{}.png",
                        canvas.width, canvas.height
                    )))
                    .unwrap();
            }
        }
        for light in [false, true] {
            for ink in [false, true] {
                let mut p = documentary_caption(canvas.clone());
                p.captions.ink_on_light = ink;
                for (phase, t) in [
                    ("first", 0.1),
                    ("second", 0.6),
                    ("all", 1.1),
                    ("clear", 1.6),
                ] {
                    let mut frame = Pixmap::new(canvas.width, canvas.height).unwrap();
                    let v = if light { 235 } else { 24 };
                    frame.fill(tiny_skia::Color::from_rgba8(v, v, v, 255));
                    g.draw(&p, t, &mut frame.as_mut());
                    frame
                        .save_png(dir.join(format!(
                            "Reveal-light{light}-ink{ink}-{phase}-{}x{}.png",
                            canvas.width, canvas.height
                        )))
                        .unwrap();
                }
            }
        }
    }
    let p = documentary_caption(Canvas::vertical());
    let mut frame = Pixmap::new(1080, 1920).unwrap();
    frame.fill(tiny_skia::Color::BLACK);
    g.draw(&p, 1.0, &mut frame.as_mut());
    let start = std::time::Instant::now();
    for _ in 0..300 {
        g.draw(&p, 1.0, &mut frame.as_mut());
    }
    println!(
        "Documentary Reveal warm draw at 1080x1920: {:.3} ms/frame (300 frames, excludes clear/decode)",
        start.elapsed().as_secs_f64() * 1000.0 / 300.0
    );
}

#[test]
fn project_font_copy_is_listed_once_and_a_missing_file_is_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let fonts = tmp.path().join("fonts");
    std::fs::create_dir(&fonts).unwrap();
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets/fonts/Anton/Anton-Regular.ttf");
    std::fs::copy(&src, fonts.join("Anton-Regular.ttf")).unwrap();
    let mut project = Project::new("fonts", VideoKind::Explainer, Canvas::vertical());
    project.fonts.push("fonts/Anton-Regular.ttf".into());
    let mut g = Graphics::new();
    g.load_project_fonts(&project, tmp.path());
    assert_eq!(g.loaded_fonts.len(), 1);
    assert!(
        g.font_families()
            .iter()
            .any(|name| name.eq_ignore_ascii_case("Anton"))
    );
    g.load_project_fonts(&project, tmp.path());
    assert_eq!(g.loaded_fonts.len(), 1);
    project.fonts.push("fonts/missing.ttf".into());
    // A pipe or a device in a project from somebody else may never end.
    #[cfg(unix)]
    {
        let pipe = tmp.path().join("fonts/pipe.ttf");
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        project.fonts.push("fonts/pipe.ttf".into());
        std::thread::spawn(move || std::fs::copy(src, pipe));
    }
    g.load_project_fonts(&project, tmp.path());
    assert_eq!(g.loaded_fonts.len(), 1);
}
