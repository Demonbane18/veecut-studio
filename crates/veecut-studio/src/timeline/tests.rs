use std::collections::{HashMap, HashSet};

use eframe::egui::{self, Pos2, Rect, Vec2};
use serde_json::json;
use veecut_engine::ops::{self, Op, apply_all};

use super::{
    hand::{Grab, edit_bounds, trim_label},
    rows::{LOOK_LANE, LOW, Row},
    *,
};
use crate::testing::{click_at, find};

#[test]
fn style_group_keeps_manual_items_and_stacks_overlaps_when_expanded() {
    let make_item =
        |id, start, duration| Item::new(id, start, duration, ItemBody::Adjust(Adjust::default()));
    let track = Track {
        id: "overlay".into(),
        name: "Overlay".into(),
        kind: TrackKind::Overlay,
        hidden: false,
        muted: false,
        locked: false,
        items: vec![
            make_item("manual", 0.0, 4.0),
            make_item("look-card", 0.5, 1.0),
            make_item("look-ink", 0.5, 0.75),
            make_item("look-later", 2.0, 1.0),
        ],
    };
    let project = Project::new("Rows", VideoKind::default(), Canvas::vertical());
    let mut row = Row::default();
    row.update(&project, &track, false, 0.0);
    let span = row.look.as_ref().unwrap();
    assert_eq!((span.start, span.end, span.count), (0.5, 3.0, 3));
    let own = LOW;
    assert_eq!(row.height(), own + LOOK_LANE);
    assert!(row.look_items.is_empty());

    row.update(&project, &track, true, 0.0);
    assert_eq!(row.look_items, [(1, 0), (2, 1), (3, 0)]);
    assert_eq!(row.height(), 3.0 * own + LOOK_LANE);

    let mut track = track;
    track.items.remove(0);
    row.update(&project, &track, false, 0.0);
    assert_eq!(row.height(), LOOK_LANE);
    assert!(row.look_items.is_empty());
    // An empty track takes no room at all.
    track.items.clear();
    row.update(&project, &track, false, 0.0);
    assert_eq!(row.height(), 0.0);
}

#[test]
fn a_row_over_the_main_one_has_room_in_the_smallest_window() {
    let mut project = cut_project();
    let captions = project.track_of_kind(TrackKind::Captions).unwrap();
    let page = ItemBody::Caption(Caption { words: Vec::new() });
    project.tracks[captions].items = vec![Item::new("page", 0.0, 1.0, page)];
    let mut rows = rows::Rows::default();
    for (room, tall) in [(200.0, 80.0), (84.0, 54.0), (20.0, 50.0)] {
        rows.update(&project, &HashSet::new(), room);
        let over = rows.get(captions).unwrap().height();
        assert_eq!((rows.main_height(), over), (tall, 30.0), "{room}");
    }
}

#[test]
fn fit_keeps_the_end_visible_even_for_long_edits() {
    for duration in [54.0, 7_200.0] {
        let viewport = 1_400.0;
        let pps = fit_zoom(viewport, duration) * BASE_PPS;
        let end = time_to_x(duration, GUTTER, pps);
        assert!((viewport - 32.0 - end).abs() < 0.01);
    }
}

#[test]
fn fit_tracks_window_resizes_but_preserves_a_manual_zoom() {
    let ctx = egui::Context::default();
    ctx.set_theme(egui::Theme::Dark);
    theme::set_motion(&ctx, true);
    let mut project = Project::new("Resize", VideoKind::Podcast, Canvas::landscape());
    project.main_mut().items.push(Item::new(
        "clip",
        0.0,
        90.0,
        ItemBody::Clip(Clip::new("source", 0.0)),
    ));
    let frame = |timeline: &mut Timeline, width| {
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 340.0))),
                ..Default::default()
            },
            |ui| {
                timeline.show(
                    ui,
                    &project,
                    &mut HashSet::new(),
                    &mut 0.0,
                    &HashMap::new(),
                    &Notes::default(),
                );
            },
        );
        output.drop_without_applying_deltas();
        timeline.x_at(project.duration()).unwrap()
    };
    let mut timeline = Timeline::default();
    assert!(frame(&mut timeline, 1440.0) > 1300.0);
    assert!((650.0..738.0).contains(&frame(&mut timeline, 738.0)));
    timeline.zoom_in();
    assert!(frame(&mut timeline, 738.0) > 738.0);
    let zoom = timeline.zoom;
    frame(&mut timeline, 960.0);
    assert_eq!(zoom, timeline.zoom);
    timeline.fit_zoom();
    assert!((870.0..960.0).contains(&frame(&mut timeline, 960.0)));
}

/// A timeline drawn frame by frame, without the rest of the editor.
struct Rig {
    ctx: egui::Context,
    project: Project,
    timeline: Timeline,
    playhead: f64,
    selection: HashSet<String>,
    time: f64,
    /// What can be found by its name, once `ctx.enable_accesskit()` was called.
    parts: Vec<crate::testing::Part>,
}

impl Rig {
    fn new(project: Project) -> Self {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut rig = Self {
            ctx,
            project,
            timeline: Timeline::default(),
            playhead: 0.0,
            selection: HashSet::new(),
            time: 0.0,
            parts: Vec::new(),
        };
        rig.frame(vec![]);
        rig
    }

    /// One frame at 60 Hz.
    fn frame(&mut self, events: Vec<egui::Event>) -> Vec<Op> {
        self.frame_after(1.0 / 60.0, events)
    }

    fn frame_after(&mut self, dt: f64, events: Vec<egui::Event>) -> Vec<Op> {
        self.time += dt;
        let mut ops = Vec::new();
        let output = self.ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 400.0))),
                time: Some(self.time),
                predicted_dt: dt as f32,
                events,
                ..Default::default()
            },
            |ui| {
                ops = self.timeline.show(
                    ui,
                    &self.project,
                    &mut self.selection,
                    &mut self.playhead,
                    &HashMap::new(),
                    &Notes::default(),
                );
            },
        );
        self.parts = crate::testing::parts(&output);
        output.drop_without_applying_deltas();
        ops
    }

    /// The x of `at`, from the left of the visible tracks.
    fn x(&self, at: f64) -> f32 {
        self.timeline.x_at(at).unwrap() - self.timeline.tracks().unwrap().left()
    }

    fn width(&self) -> f32 {
        self.timeline.tracks().unwrap().width()
    }

    /// Frames at 60 Hz until nothing moves.
    fn settle(&mut self) {
        for _ in 0..120 {
            self.frame(vec![]);
            if self.timeline.panning.is_some() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        assert!(self.timeline.zooming.is_none() && self.timeline.panning.is_none());
    }
}

/// Two minutes in four main clips.
fn long_project() -> Project {
    let mut project = Project::new("Long", VideoKind::Podcast, Canvas::landscape());
    project.assets = cut_project().assets;
    project.assets[0].duration = 120.0;
    for n in 0..4 {
        project.main_mut().items.push(Item::new(
            format!("clip-{n}"),
            f64::from(n) * 30.0,
            30.0,
            ItemBody::Clip(Clip::new("asset-1", f64::from(n) * 30.0)),
        ));
    }
    project
}

#[test]
fn pinch_and_both_kinds_of_wheel_zoom_around_the_pointer() {
    use egui::{Event, Modifiers, MouseWheelUnit, TouchPhase};
    let wheel = |unit, y| Event::MouseWheel {
        unit,
        delta: Vec2::new(0.0, y),
        phase: TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: Modifiers::COMMAND,
    };
    // One notch of a mouse that counts lines, the same distance in points, and a pinch.
    for (event, want) in [
        (wheel(MouseWheelUnit::Line, 1.0), 1.2214),
        (wheel(MouseWheelUnit::Point, 40.0), 1.2214),
        (Event::Zoom(1.5), 1.5),
    ] {
        let mut rig = Rig::new(long_project());
        let pointer = Pos2::new(700.0, 200.0);
        rig.frame(vec![Event::PointerMoved(pointer)]);
        let g = rig.timeline.geometry.unwrap();
        let at = x_to_time(pointer.x, g.origin, g.pps);
        rig.frame(vec![event]);
        for _ in 0..30 {
            rig.frame(vec![]);
        }
        let zoomed = rig.timeline.geometry.unwrap().pps / g.pps;
        assert!((zoomed - want).abs() < 0.01, "{zoomed} is not {want}");
        let moved = rig.timeline.x_at(at).unwrap() - pointer.x;
        assert!(
            moved.abs() < 1.0,
            "the time under the pointer moved {moved}"
        );
    }
}

#[test]
fn zoom_keys_ease_around_the_playhead_the_same_at_every_frame_rate() {
    // The zoom and the playhead's place 0.1 s after the second of two presses.
    let run = |hz: f64| {
        let mut rig = Rig::new(long_project());
        rig.playhead = 40.0;
        rig.frame(vec![]);
        let (x, zoom) = (rig.x(40.0), rig.timeline.zoom);
        rig.timeline.zoom_in();
        rig.timeline.zoom_in();
        for _ in 0..(hz * 0.1).round() as usize {
            rig.frame_after(1.0 / hz, vec![]);
            assert!((rig.x(40.0) - x).abs() < 0.5, "the playhead moved");
        }
        let part = rig.timeline.zoom / zoom;
        assert!(part > 1.5 && part < 2.8, "{part}");
        rig.settle();
        let whole = rig.timeline.zoom / zoom;
        assert!((whole - ZOOM_STEP * ZOOM_STEP).abs() < 1e-3, "{whole}");
        assert!((rig.x(40.0) - x).abs() < 0.5);
        // Fit eases back and then follows the window again.
        rig.timeline.fit_zoom();
        rig.frame(vec![]);
        assert!(!rig.timeline.fitted);
        rig.settle();
        assert!(rig.timeline.fitted && (rig.timeline.zoom - zoom).abs() < 1e-6);
        part
    };
    let (slow, middle, fast) = (run(30.0), run(60.0), run(120.0));
    assert!((slow - fast).abs() < 1e-3, "{slow} {middle} {fast}");
    assert!((middle - fast).abs() < 1e-3, "{slow} {middle} {fast}");
}

#[test]
fn a_zoom_with_the_playhead_out_of_view_holds_the_middle() {
    let mut rig = Rig::new(long_project());
    theme::set_motion(&rig.ctx, true);
    rig.timeline.zoom_in();
    rig.timeline.zoom_in();
    rig.frame(vec![]);
    rig.timeline.scroll_x = 1500.0;
    rig.frame(vec![]);
    assert!(rig.x(0.0) < 0.0);
    let g = rig.timeline.geometry.unwrap();
    let middle = x_to_time(g.tracks.center().x, g.origin, g.pps);
    rig.timeline.zoom_out();
    rig.frame(vec![]);
    assert!((rig.x(middle) - rig.width() * 0.5).abs() < 1.0);
    assert!(rig.timeline.zooming.is_none(), "with less motion it jumps");
}

#[test]
fn the_view_follows_seeks_and_playback_until_someone_scrolls_away() {
    let mut rig = Rig::new(long_project());
    for _ in 0..3 {
        rig.timeline.zoom_in();
    }
    rig.settle();
    // A seek out of the view pans; one inside it does not.
    rig.timeline.reveal(90.0);
    rig.settle();
    assert!((rig.x(90.0) - rig.width() * REVEAL_AT).abs() < 1.0);
    let scroll = rig.timeline.scroll_x;
    rig.timeline.reveal(91.0);
    rig.settle();
    assert_eq!(rig.timeline.scroll_x, scroll);
    // The end shows at the right, with no empty timeline behind it.
    rig.timeline.reveal(120.0);
    rig.settle();
    assert!((rig.width() - rig.x(120.0) - FIT_PADDING).abs() < 1.0);
    // Playback turns the page as the playhead leaves the view.
    rig.timeline.reveal(30.0);
    rig.settle();
    let g = rig.timeline.geometry.unwrap();
    let edge = x_to_time(g.tracks.right(), g.origin, g.pps);
    rig.timeline.follow(edge - 0.01, edge + 0.01);
    rig.frame(vec![]);
    assert!((rig.x(edge) - rig.width() * REVEAL_AT).abs() < 2.0);
    // Scrolled away from, it leaves the view alone.
    rig.timeline.scroll_x = 0.0;
    rig.frame(vec![]);
    rig.timeline.follow(edge, edge + 0.02);
    assert_eq!(rig.timeline.scroll_x, 0.0);
}

#[test]
fn a_drag_at_the_edge_scrolls_as_far_at_every_frame_rate() {
    assert_eq!(edge_speed(500.0, egui::Rangef::new(100.0, 900.0)), 0.0);
    assert_eq!(
        edge_speed(884.0, egui::Rangef::new(100.0, 900.0)),
        EDGE_SPEED * 0.5
    );
    assert_eq!(
        edge_speed(990.0, egui::Rangef::new(100.0, 900.0)),
        EDGE_SPEED
    );
    assert_eq!(
        edge_speed(20.0, egui::Rangef::new(100.0, 900.0)),
        -EDGE_SPEED
    );
    let run = |hz: f64| {
        let mut rig = Rig::new(long_project());
        rig.timeline.zoom_in();
        rig.timeline.zoom_in();
        rig.settle();
        let tracks = rig.timeline.tracks().unwrap();
        let ruler = Pos2::new(tracks.right() + 5.0, tracks.top() - 8.0);
        let press = |pos| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        };
        let start = Pos2::new(tracks.center().x, ruler.y);
        rig.frame(vec![egui::Event::PointerMoved(start), press(start)]);
        let before = rig.timeline.scroll_x;
        rig.frame_after(1.0 / hz, vec![egui::Event::PointerMoved(ruler)]);
        for _ in 1..(hz * 0.5) as usize {
            rig.frame_after(1.0 / hz, vec![]);
        }
        assert!(rig.timeline.scrubbing());
        // The playhead stays under the pointer.
        assert!((rig.timeline.x_at(rig.playhead).unwrap() - ruler.x).abs() < 1.0);
        rig.timeline.scroll_x - before
    };
    let (slow, fast) = (run(30.0), run(120.0));
    assert!((slow - EDGE_SPEED * 0.5).abs() < 30.0, "{slow}");
    assert!((slow - fast).abs() < 30.0, "{slow} {fast}");
}

#[test]
fn ruler_stays_on_whole_seconds_until_it_can_use_frames() {
    assert_eq!(format_clock(126.0), "2:06");
    assert_eq!(fine_clock(61.5), "1:01.50");
    assert_eq!(fine_clock(10.0 / 30.0), "0:00.33");
    for (desired, step) in [
        (0.6, 1.0),
        (2.2, 5.0),
        (12.0, 15.0),
        (61.0, 120.0),
        (4e3, 7200.0),
    ] {
        assert_eq!(ruler_step(desired, 30.0), step);
    }
    // Below a second the marks still meet every whole second.
    for fps in [24.0, 25.0, 30.0, 60.0] {
        for desired in [0.01, 0.1, 0.3] {
            let marks = 1.0 / ruler_step(desired, fps);
            assert!((marks - marks.round()).abs() < 1e-9, "{desired} at {fps}");
        }
    }
}

#[test]
fn time_pixel_mapping_round_trips_zoom_and_scroll() {
    for zoom in [0.1, 1.0, 100.0] {
        for origin in [-143.0, 124.0] {
            for time in [0.0, 0.125, 12.5, 3600.0] {
                let pps = 50.0 * zoom;
                let actual = x_to_time(time_to_x(time, origin, pps), origin, pps);
                assert!((actual - time).abs() < 0.001);
            }
            assert_eq!(x_to_time(origin - 20.0, origin, 50.0 * zoom), 0.0);
        }
    }
}

#[test]
fn snapping_uses_nearest_edge_within_ten_pixels_at_every_zoom() {
    assert_eq!(snap_time(4.12, [4.0, 4.15].into_iter(), 50.0), Some(4.15));
    assert_eq!(snap_time(4.0, [4.2].into_iter(), 50.0), Some(4.2));
    assert_eq!(snap_time(4.0, [4.21].into_iter(), 50.0), None);
    assert_eq!(snap_time(4.12, [4.0].into_iter(), 5000.0), None);
    assert_eq!(snap_time(4.12, [4.0].into_iter(), 5.0), Some(4.0));
    assert_eq!(snap_time(0.05, [-0.05].into_iter(), 50.0), None);
    assert_eq!(snap_time(3.0, [].into_iter(), 50.0), None);
}

#[test]
fn a_clip_dropped_on_the_main_track_starts_at_the_next_cut() {
    let mut project = Project::new("drop", VideoKind::default(), Canvas::vertical());
    for (id, start) in [("clip-1", 0.0), ("clip-2", 4.0)] {
        project.tracks[0].items.push(Item::new(
            id,
            start,
            4.0,
            ItemBody::Clip(Clip::new("asset-1", 0.0)),
        ));
    }
    let main = &project.tracks[0];
    // Inside the first clip: after it. On a cut: there. Past the last clip: at the end.
    assert_eq!(landing(main, 2.0), 4.0);
    assert_eq!(landing(main, 4.0), 4.0);
    assert_eq!(landing(main, 0.0), 0.0);
    assert_eq!(landing(main, 5.0), 8.0);
    assert_eq!(landing(main, 30.0), 8.0);
    // Any other track takes the time under the pointer.
    assert_eq!(landing(&project.tracks[1], 2.0), 2.0);
    // What the editor shows is what the engine does.
    project.assets.push(Asset {
        id: "asset-1".into(),
        path: "a.mp4".into(),
        kind: AssetKind::Video,
        role: AssetRole::Source,
        duration: 10.0,
        width: 1920,
        height: 1080,
        fps: 30.0,
        has_audio: true,
    });
    let mut edited = project.clone();
    let applied = ops::apply(
        &mut edited,
        &Op::AddClip {
            asset: "asset-1".into(),
            track: None,
            start: Some(2.0),
            index: None,
            src_in: 0.0,
            duration: Some(1.0),
            frame: None,
            volume: None,
            duck: None,
        },
    )
    .unwrap();
    let added = edited.tracks[0]
        .items
        .iter()
        .find(|item| item.id == applied.items[0])
        .unwrap();
    assert_eq!(added.start, landing(&project.tracks[0], 2.0));
}

#[test]
fn clicking_a_caption_moves_the_playhead_into_it() {
    let mut project = Project::new("cap", VideoKind::default(), Canvas::vertical());
    project.tracks[0].items.push(Item::new(
        "clip-1",
        0.0,
        10.0,
        ItemBody::Clip(Clip::new("asset-1", 0.0)),
    ));
    let captions = project
        .tracks
        .iter()
        .position(|track| track.kind == TrackKind::Captions)
        .unwrap();
    project.tracks[captions].items.push(Item::new(
        "cap-1",
        4.0,
        2.0,
        ItemBody::Caption(Caption {
            words: vec![Word {
                text: "Hello".into(),
                start: 0.0,
                end: 2.0,
                emphasis: false,
            }],
        }),
    ));
    let ctx = egui::Context::default();
    let mut timeline = Timeline::default();
    let notes = Notes::default();
    let mut playhead = 0.0;
    let mut selection = HashSet::new();
    let mut frame = |timeline: &mut Timeline, playhead: &mut f64, events: Vec<egui::Event>| {
        let output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1200.0, 400.0))),
                events,
                ..Default::default()
            },
            |ui| {
                timeline.show(
                    ui,
                    &project,
                    &mut selection,
                    playhead,
                    &HashMap::new(),
                    &notes,
                );
            },
        );
        output.drop_without_applying_deltas();
    };
    frame(&mut timeline, &mut playhead, Vec::new());
    let geometry = timeline.geometry.unwrap();
    let row = timeline.row_span(captions).unwrap();
    let at = Pos2::new(geometry.origin + 5.0 * geometry.pps, row.center());
    let button = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(
        &mut timeline,
        &mut playhead,
        vec![egui::Event::PointerMoved(at), button(true)],
    );
    frame(&mut timeline, &mut playhead, vec![button(false)]);
    frame(&mut timeline, &mut playhead, Vec::new());
    assert!((4.0..6.0).contains(&playhead), "{playhead}");
}

#[test]
fn main_clip_label_uses_caption_words_and_keeps_the_file_in_the_tip() {
    let mut project = Project::new("t", VideoKind::default(), Canvas::vertical());
    project.assets.push(Asset {
        id: "asset-1".into(),
        path: "inbox/veecut-sample.mp4".into(),
        kind: AssetKind::Video,
        role: AssetRole::Source,
        duration: 28.0,
        width: 1080,
        height: 1920,
        fps: 30.0,
        has_audio: true,
    });
    let clip = Item::new(
        "clip-1",
        0.0,
        4.0,
        ItemBody::Clip(Clip::new("asset-1", 0.0)),
    );
    project.tracks[0].items.push(clip.clone());
    project.tracks[3].items.push(Item::new(
        "cap-1",
        0.2,
        1.5,
        ItemBody::Caption(Caption {
            words: vec![
                Word {
                    text: "Hi".into(),
                    start: 0.0,
                    end: 0.3,
                    emphasis: false,
                },
                Word {
                    text: "this".into(),
                    start: 0.3,
                    end: 0.6,
                    emphasis: false,
                },
                Word {
                    text: "is".into(),
                    start: 0.6,
                    end: 0.8,
                    emphasis: false,
                },
                Word {
                    text: "*VeeCut*".into(),
                    start: 0.8,
                    end: 1.2,
                    emphasis: true,
                },
            ],
        }),
    ));
    assert_eq!(
        item_label(&clip, &project, TrackKind::Main),
        "Hi this is VeeCut"
    );
    assert_eq!(
        item_tip(&clip, &project, TrackKind::Main),
        "Hi this is VeeCut\nveecut-sample.mp4"
    );
    // A clip with no caption under it keeps the file name.
    let later = Item::new(
        "clip-2",
        10.0,
        2.0,
        ItemBody::Clip(Clip::new("asset-1", 0.0)),
    );
    assert_eq!(
        item_label(&later, &project, TrackKind::Main),
        "veecut-sample.mp4"
    );
}

#[test]
fn labels_strip_paired_emphasis_marks_and_keep_a_loose_asterisk() {
    let project = Project::new("t", VideoKind::default(), Canvas::vertical());
    let text = Item::new(
        "text-1",
        0.0,
        2.0,
        ItemBody::Text(Text {
            text: "recording for *VeeCut* and a 2* price".into(),
            preset: TextPreset::Card,
            style: TextStyle::default(),
            position: None,
            anim_in: Anim::None,
            anim_out: Anim::None,
            ..Default::default()
        }),
    );
    assert_eq!(
        item_label(&text, &project, TrackKind::Text),
        "recording for VeeCut and a 2* price"
    );
}

#[test]
fn a_name_tag_is_read_on_one_line_and_shapes_and_stickers_have_names() {
    let mut project = Project::new("t", VideoKind::default(), Canvas::vertical());
    let tag = Text {
        text: "Katelynn Greer\nResearch scientist".into(),
        ..Default::default()
    };
    let tag = Item::new("tag", 0.0, 2.0, ItemBody::Text(tag));
    let label = item_label(&tag, &project, TrackKind::Text);
    assert_eq!(label, "Katelynn Greer Research scientist");
    let dir = tempfile::tempdir().unwrap();
    let mut names = Vec::new();
    for name in ["fire", "arrow", "star"] {
        let sticker = veecut_engine::stickers::find(name).unwrap();
        let put = veecut_engine::stickers::Put::at(0.0);
        let id = veecut_engine::stickers::add(&mut project, dir.path(), sticker, &put).unwrap();
        let item = project.item(&id).unwrap();
        names.push(item_label(item, &project, TrackKind::Overlay));
    }
    assert_eq!(names, ["Fire", "Arrow", "Star"]);
}

#[test]
fn shortcut_names_follow_the_platform() {
    use egui::{Key, Modifiers};
    let redo = Modifiers::COMMAND | Modifiers::SHIFT;
    for (modifiers, key, mac, elsewhere) in [
        (Modifiers::COMMAND, Key::Minus, "⌘-", "Ctrl+-"),
        (Modifiers::SHIFT, Key::Z, "⇧Z", "Shift+Z"),
        (redo, Key::Z, "⇧⌘Z", "Ctrl+Shift+Z"),
        (Modifiers::NONE, Key::Backspace, "⌫", "Backspace"),
        (Modifiers::NONE, Key::ArrowUp, "↑", "↑"),
    ] {
        assert_eq!(shortcut_name(modifiers, key, true), mac);
        assert_eq!(shortcut_name(modifiers, key, false), elsewhere);
    }
}

#[test]
fn the_zoom_slider_goes_from_the_whole_edit_to_single_frames_and_back() {
    let mut rig = Rig::new(long_project());
    theme::set_motion(&rig.ctx, true);
    assert_eq!(rig.timeline.zoom_level(), 0.0);
    rig.timeline.set_zoom_level(0.5);
    rig.frame(vec![]);
    assert!((rig.timeline.zoom_level() - 0.5).abs() < 1e-3);
    assert!(!rig.timeline.fitted);
    rig.timeline.set_zoom_level(1.0);
    rig.frame(vec![]);
    assert!((rig.timeline.zoom - MAX_ZOOM).abs() < 0.01);
    rig.timeline.set_zoom_level(0.0);
    rig.frame(vec![]);
    assert!(rig.timeline.fitted);
}

/// Two main clips with a title over both and two captions over the first.
fn cut_project() -> Project {
    let mut project = Project::new("Cut", VideoKind::default(), Canvas::vertical());
    project.assets.push(Asset {
        id: "asset-1".into(),
        path: "a.mp4".into(),
        kind: AssetKind::Video,
        role: AssetRole::Source,
        duration: 20.0,
        width: 1080,
        height: 1920,
        fps: 30.0,
        has_audio: true,
    });
    for (id, start) in [("clip-1", 0.0), ("clip-2", 4.0)] {
        project.main_mut().items.push(Item::new(
            id,
            start,
            4.0,
            ItemBody::Clip(Clip::new("asset-1", start)),
        ));
    }
    let track = |project: &Project, kind| {
        let mut tracks = project.tracks.iter();
        tracks.position(|track| track.kind == kind).unwrap()
    };
    let text = track(&project, TrackKind::Text);
    let title = Text {
        text: "Title".into(),
        preset: TextPreset::Card,
        style: TextStyle::default(),
        position: None,
        anim_in: Anim::None,
        anim_out: Anim::None,
        ..Default::default()
    };
    let title = Item::new("title", 1.0, 6.0, ItemBody::Text(title));
    project.tracks[text].items.push(title);
    let captions = track(&project, TrackKind::Captions);
    for (id, start) in [("cap-1", 0.5), ("cap-2", 2.0)] {
        let word = |text: &str, start| Word {
            text: text.into(),
            start,
            end: start + 0.6,
            emphasis: false,
        };
        project.tracks[captions].items.push(Item::new(
            id,
            start,
            1.4,
            ItemBody::Caption(Caption {
                words: vec![word("one", 0.0), word("two", 0.7)],
            }),
        ));
    }
    project
}

/// Item ids by track, and the project after `ops`.
fn cut_result(project: &Project, ops: &[Op]) -> (Vec<Vec<String>>, Project) {
    let mut edited = project.clone();
    apply_all(&mut edited, ops).unwrap();
    let ids = edited
        .tracks
        .iter()
        .filter(|track| !track.items.is_empty())
        .map(|track| track.items.iter().map(|item| item.id.clone()).collect())
        .collect();
    (ids, edited)
}

fn button(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

impl Rig {
    /// Presses `id` at `at` seconds and drags it by `by` points, without letting go.
    fn drag(&mut self, id: &str, at: f64, by: f32) -> Pos2 {
        let (track, _) = self.project.find(id).unwrap();
        let row = self.timeline.row_span(track).unwrap();
        let from = Pos2::new(self.timeline.x_at(at).unwrap(), row.center());
        let to = from + Vec2::new(by, 0.0);
        self.frame(vec![egui::Event::PointerMoved(from), button(from, true)]);
        assert!(self.frame(vec![egui::Event::PointerMoved(to)]).is_empty());
        to
    }
}

impl Rig {
    /// Applies `ops` the way `Studio::apply` does, or as an edit from outside.
    fn edit(&mut self, ops: &[Op], by_agent: bool) {
        let old = self.project.clone();
        apply_all(&mut self.project, ops).unwrap();
        self.timeline.landed(&old, &self.project, by_agent);
    }

    fn placed(&self, id: &str) -> (f64, f64) {
        let landing = self.timeline.landing.as_ref().unwrap();
        landing.place(self.project.item(id).unwrap(), 0.0)
    }
}

#[test]
fn an_agents_changes_stay_marked_until_an_edit_made_here() {
    let mut rig = Rig::new(cut_project());
    let cut = Op::CutRange { from: 4.5, to: 5.5 };
    rig.edit(&[cut], true);
    assert!(rig.timeline.landing.is_some());
    let seam = Seam {
        at: 4.5,
        removed: 1.0,
    };
    assert_eq!(rig.timeline.seams, [seam]);
    // The next edit of the same run moves the first seam along with the footage.
    let text = Op::Set {
        path: format!(
            "/tracks/{}/items/0/text",
            rig.project.find("title").unwrap().0
        ),
        value: "New".into(),
    };
    rig.edit(&[Op::CutRange { from: 0.0, to: 0.5 }, text], true);
    let at: Vec<_> = rig.timeline.seams.iter().map(|seam| seam.at).collect();
    assert_eq!(at, [0.0, 4.0]);
    assert_eq!(rig.timeline.marks, ["title".to_string()].into());
    assert_eq!(rig.timeline.first_change(&rig.project), Some(0.0));
    rig.frame(vec![]);
    std::thread::sleep(std::time::Duration::from_secs_f32(theme::LARGE + 0.02));
    rig.frame(vec![]);
    assert!(rig.timeline.landing.is_none(), "it ends");
    assert_eq!(rig.timeline.marks.len(), 1, "the marks do not");
    let trim = Op::Trim {
        item: rig.project.main().items[0].id.clone(),
        start: None,
        end: Some(2.0),
    };
    rig.edit(&[trim], false);
    assert!(rig.timeline.marks.is_empty() && rig.timeline.seams.is_empty());
}

#[test]
fn with_reduced_motion_an_edit_is_drawn_where_it_ends_at_once() {
    let mut rig = Rig::new(cut_project());
    theme::set_motion(&rig.ctx, true);
    rig.edit(
        &[Op::Delete {
            item: "clip-1".into(),
        }],
        true,
    );
    rig.frame(vec![]);
    assert!(rig.timeline.landing.is_none());
    let g = rig.timeline.geometry.unwrap();
    // Fitted to the new length, not to one on its way there.
    assert_eq!(g.duration, 4.0);
    assert!((rig.width() - rig.x(4.0) - FIT_PADDING).abs() < 0.1);
    assert_eq!(rig.timeline.seams.len(), 1, "and still says what was cut");
}

#[test]
fn a_dragged_item_lands_from_where_it_was_let_go() {
    let mut rig = Rig::new(cut_project());
    rig.timeline.snapping = false;
    let pps = f64::from(rig.timeline.geometry.unwrap().pps);
    // The first clip goes behind the second, from under the pointer.
    let pos = rig.drag("clip-1", 1.0, (6.0 * pps) as f32);
    let ops = rig.frame(vec![button(pos, false)]);
    rig.edit(&ops, false);
    assert_eq!(rig.project.main().items[0].id, "clip-2");
    assert!(
        (rig.placed("clip-1").0 - 6.0).abs() < 0.01,
        "{:?}",
        rig.placed("clip-1")
    );
    assert_eq!(rig.placed("clip-2").0, 4.0);
    // A trimmed start: the clip closes up from the edge that was dragged.
    let mut rig = Rig::new(cut_project());
    rig.timeline.snapping = false;
    let pos = rig.drag("clip-2", 4.01, pps as f32);
    let ops = rig.frame(vec![button(pos, false)]);
    rig.edit(&ops, false);
    let (start, duration) = rig.placed("clip-2");
    assert!(
        (start - 5.0).abs() < 0.01 && (duration - 3.0).abs() < 0.01,
        "{start}"
    );
    assert_eq!(rig.project.item("clip-2").unwrap().start, 4.0);
}

#[test]
fn pressing_a_selected_item_keeps_the_group_until_it_is_let_go() {
    let mut rig = Rig::new(cut_project());
    let group: HashSet<_> = ["clip-1", "title"].map(String::from).into();
    rig.selection = group.clone();
    // A drag cancelled half way leaves the group; one let go keeps the item it moved.
    let pos = rig.drag("title", 3.0, 30.0);
    assert_eq!(rig.selection, group);
    rig.timeline.cancel_drag();
    rig.frame(vec![button(pos, false)]);
    assert_eq!(rig.selection, group);
    let pos = rig.drag("title", 3.0, 30.0);
    rig.frame(vec![button(pos, false)]);
    assert_eq!(rig.selection, ["title".to_string()].into());
    // A plain click on one of them selects that one; Shift takes it out of the group.
    rig.selection = group.clone();
    let pos = rig.drag("title", 3.0, 0.0);
    rig.frame(vec![button(pos, false)]);
    assert_eq!(rig.selection, ["title".to_string()].into());
    rig.selection = group;
    let shift = egui::Modifiers::SHIFT;
    rig.frame(vec![egui::Event::ModifiersChanged(shift)]);
    let pos = rig.drag("title", 3.0, 0.0);
    rig.frame(vec![button(pos, false)]);
    assert_eq!(rig.selection, ["clip-1".to_string()].into());
}

#[test]
fn a_dragged_selection_moves_together_and_leaves_main_clips_in_place() {
    let mut rig = Rig::new(cut_project());
    let group: HashSet<_> = ["clip-2", "title", "cap-1", "cap-2"]
        .map(String::from)
        .into();
    rig.selection = group.clone();
    let starts = |rig: &Rig| {
        ["clip-2", "title", "cap-1", "cap-2"]
            .map(|id| (rig.project.item(id).unwrap().start * 100.0).round() / 100.0)
    };
    assert_eq!(starts(&rig), [4.0, 1.0, 0.5, 2.0]);
    rig.timeline.snapping = false;
    let pps = rig.timeline.geometry.unwrap().pps;
    let pos = rig.drag("title", 3.0, pps);
    let ops = rig.frame(vec![button(pos, false)]);
    assert_eq!((ops.len(), &rig.selection), (3, &group));
    rig.edit(&ops, false);
    assert_eq!(starts(&rig), [4.0, 2.0, 1.5, 3.0]);
    // Each lands from where it was let go, so nothing jumps back first.
    assert!((rig.placed("cap-1").0 - 1.5).abs() < 0.01);
    // The earliest one stops at the start of the edit and keeps its distance to the others.
    let pos = rig.drag("title", 3.0, -9.0 * pps);
    let ops = rig.frame(vec![button(pos, false)]);
    rig.edit(&ops, false);
    assert_eq!(starts(&rig), [4.0, 0.5, 0.0, 1.5]);
    // With snapping on, the group does not stick to its own edges: this puts the end of the
    // first caption near the old start of the second.
    rig.timeline.snapping = true;
    rig.playhead = 7.0;
    rig.drag("cap-1", 0.7, 0.1 * pps + 6.0);
    assert!(rig.timeline.gesture.as_ref().unwrap().snapped.is_none());
}

#[test]
fn escape_ends_a_drag_without_an_edit() {
    let mut rig = Rig::new(cut_project());
    rig.timeline.snapping = false;
    let pps = f64::from(rig.timeline.geometry.unwrap().pps);
    // An edge, and the whole item.
    for (id, at) in [("clip-1", 3.99), ("title", 3.0)] {
        let pos = rig.drag(id, at, -40.0);
        assert_eq!(rig.timeline.trim.is_some(), id == "clip-1");
        assert!(rig.timeline.cancel_drag(), "{id}");
        assert!(rig.frame(vec![]).is_empty() && rig.timeline.trim.is_none());
        assert!(rig.frame(vec![button(pos, false)]).is_empty(), "{id}");
        assert!(!rig.timeline.cancel_drag(), "nothing left to cancel");
        // Without Escape the same drag edits.
        let pos = rig.drag(id, at, -40.0);
        let ops = rig.frame(vec![button(pos, false)]);
        let moved = 40.0 / pps;
        match ops.as_slice() {
            [Op::Trim { end: Some(end), .. }] => assert!((4.0 - moved - end).abs() < 1e-3),
            [
                Op::Move {
                    start: Some(start), ..
                },
            ] => {
                assert!((1.0 - moved - start).abs() < 1e-3);
            }
            other => panic!("{id}: {other:?}"),
        }
    }
}

#[test]
fn a_drag_says_what_it_does_and_draws_what_it_snapped_to() {
    assert_eq!(trim_label(2.84, 3.36), "0:02.84 (-0.52 s)");
    assert_eq!(trim_label(1.0 / 3.0 + 1.0, 1.0), "0:01.33 (+0.33 s)");
    let mut project = cut_project();
    let captions = project.find("cap-1").unwrap().0;
    project.tracks[captions].items.clear();
    let title = project.item("title").unwrap();
    let texts = &project.tracks[project.find("title").unwrap().0];
    // The edges of the main clips, and the playhead.
    let pulls = [0.0, 4.0, 8.0, 5.5];
    let bounds = |grab, delta| edit_bounds(&project, texts, title, grab, delta, Some(&pulls), 50.0);
    // Ten points are 0.2 s here. The end of the title reaches 8 s, the end of the edit.
    assert_eq!(bounds(Grab::Move, 0.9), (2.0, 8.0, Some(8.0)));
    assert_eq!(bounds(Grab::Move, -0.9), (0.0, 6.0, Some(0.0)));
    assert_eq!(bounds(Grab::Right, -1.6), (1.0, 5.5, Some(5.5)));
    let (start, _, target) = bounds(Grab::Left, 1.35);
    assert!((start - 2.35).abs() < 1e-9 && target.is_none());
    // Stopping at the first frame of the recording is a limit, not a snap.
    let clip = project.item("clip-1").unwrap();
    let main = project.main();
    let (start, _, target) =
        edit_bounds(&project, main, clip, Grab::Left, -1.0, Some(&pulls), 50.0);
    assert_eq!((start, target), (0.0, None));
    // The line appears with the snap, and stays put while the edge does.
    let mut rig = Rig::new(project);
    let pps = rig.timeline.geometry.unwrap().pps;
    let pos = rig.drag("title", 3.0, pps * 0.97);
    let held = rig.timeline.gesture.as_ref().unwrap().snapped.unwrap();
    assert_eq!(held.0, 8.0);
    rig.frame(vec![egui::Event::PointerMoved(pos + Vec2::new(1.0, 0.0))]);
    let gesture = rig.timeline.gesture.as_ref().unwrap();
    assert_eq!(gesture.snapped.unwrap().1, held.1);
}

#[test]
fn cutting_under_a_title_and_a_caption_leaves_them_whole() {
    let project = cut_project();
    let none = HashSet::new();
    // S at 1.3 s lies inside clip-1, the title and cap-1. Only the clip is cut.
    let split = cut_ops(&project, &none, 1.3, Cut::Split);
    let (ids, _) = cut_result(&project, &split);
    assert_eq!(ids[0].len(), 3);
    assert_eq!(ids[1], ["title"]);
    assert_eq!(ids[2], ["cap-1", "cap-2"]);
    // Q takes the time before the playhead off the clip and every track, W the time after it.
    // What a cut crosses goes on under a new id, in one piece.
    let (ids, before) = cut_result(&project, &cut_ops(&project, &none, 1.3, Cut::Before));
    assert_eq!(ids[0], ["clip-1", "clip-2"]);
    assert_eq!((ids[1].len(), ids[2].len()), (1, 2));
    assert!((before.duration() - 6.7).abs() < 1e-6);
    assert_eq!(before.item("clip-1").unwrap().clip().unwrap().src_in, 1.3);
    let (_, after) = cut_result(&project, &cut_ops(&project, &none, 1.3, Cut::After));
    assert!((after.duration() - 5.3).abs() < 1e-6);
    assert!(
        after.item("cap-2").is_none(),
        "its words were cut with the clip"
    );
}

#[test]
fn cutting_keys_take_the_selected_items_under_the_playhead_or_else_the_main_clip() {
    let project = cut_project();
    let ops = |ids: &[&str], at, cut| {
        let selection = ids.iter().map(|id| id.to_string()).collect();
        cut_ops(&project, &selection, at, cut)
    };
    let trim = |item: &str, start, end| Op::Trim {
        item: item.into(),
        start,
        end,
    };
    assert_eq!(
        ops(&["title"], 2.5, Cut::Before),
        [trim("title", Some(2.5), None)]
    );
    assert_eq!(
        ops(&["title"], 2.5, Cut::After),
        [trim("title", None, Some(2.5))]
    );
    // With the main clip among them, its trim already moves the rest.
    assert_eq!(
        ops(&["title", "clip-1"], 2.5, Cut::After),
        [trim("clip-1", None, Some(2.5))]
    );
    // Selected but elsewhere: the clip under the playhead.
    assert_eq!(
        ops(&["cap-1"], 5.0, Cut::After),
        [trim("clip-2", None, Some(5.0))]
    );
    // A caption with no word left on the kept side goes instead of failing the edit.
    let gone = Op::Delete {
        item: "cap-2".into(),
    };
    assert_eq!(
        ops(&["cap-2"], 2.2, Cut::After),
        std::slice::from_ref(&gone)
    );
    assert_eq!(ops(&["cap-2"], 3.3, Cut::Before), [gone]);
    for cut in [Cut::Before, Cut::After] {
        for at in [2.2, 2.6, 3.3] {
            cut_result(&project, &ops(&["cap-2"], at, cut));
        }
    }
    // On a cut or past the end there is nothing to cut.
    assert!(ops(&[], 4.0, Cut::Split).is_empty());
    assert!(ops(&[], 9.0, Cut::Before).is_empty());
}

#[test]
fn deleting_a_clip_with_its_caption_takes_the_main_track_last() {
    let project = cut_project();
    let selection = ["clip-1", "cap-1", "cap-2"].map(String::from).into();
    let ops = edit::delete_ops(&project, &selection);
    assert_eq!(
        ops.last(),
        Some(&Op::Delete {
            item: "clip-1".into()
        })
    );
    let (ids, edited) = cut_result(&project, &ops);
    assert_eq!((&ids[0][..], ids.len()), (&["clip-2".to_string()][..], 2));
    assert_eq!(edited.duration(), 4.0);
    // The project lists the main track first, which is what failed.
    let mut wrong = ops.clone();
    wrong.rotate_right(1);
    assert!(apply_all(&mut project.clone(), &wrong).is_err());
}

#[test]
fn split_is_only_possible_inside_a_clip() {
    let item = Item::new(
        "clip-1",
        2.0,
        4.0,
        ItemBody::Clip(Clip::new("asset-1", 0.0)),
    );
    assert!(!edit::can_split_at(&item, 0.0));
    assert!(!edit::can_split_at(&item, 2.0));
    assert!(edit::can_split_at(&item, 3.0));
    assert!(!edit::can_split_at(&item, 6.0));
}

/// [`cut_project`] with a second recording 20 s long, a sound of 2 s at 1 s, and room for more.
fn busy_project() -> Project {
    let mut project = cut_project();
    project.assets.push(Asset {
        id: "song".into(),
        path: "song.wav".into(),
        kind: AssetKind::Audio,
        role: AssetRole::Music,
        duration: 60.0,
        width: 0,
        height: 0,
        fps: 0.0,
        has_audio: true,
    });
    let sound = project.track_index("music").unwrap();
    let song = Item::new("song-1", 1.0, 6.0, ItemBody::Clip(Clip::new("song", 0.0)));
    project.tracks[sound].items.push(song);
    let layer = project.track_index("broll").unwrap();
    let clip = Item::new("layer", 5.0, 2.0, ItemBody::Clip(Clip::new("asset-1", 9.0)));
    project.tracks[layer].items.push(clip);
    project
}

impl Rig {
    /// The middle of the row `id` is on, at `at` seconds.
    fn at(&self, id: &str, at: f64) -> Pos2 {
        let (track, _) = self.project.find(id).unwrap();
        let row = self.timeline.row_span(track).unwrap();
        Pos2::new(self.timeline.x_at(at).unwrap(), row.center())
    }

    /// Presses at the first point and lets go at the last one. The edit is made, and its ops are
    /// returned.
    fn swipe(&mut self, points: &[Pos2]) -> Vec<Op> {
        let (from, to) = (points[0], *points.last().unwrap());
        self.frame(vec![egui::Event::PointerMoved(from), button(from, true)]);
        for point in points {
            assert!(
                self.frame(vec![egui::Event::PointerMoved(*point)])
                    .is_empty()
            );
        }
        let ops = self.frame(vec![button(to, false)]);
        self.edit(&ops, false);
        self.frame(vec![]);
        ops
    }

    fn start(&self, id: &str) -> f64 {
        (self.project.item(id).unwrap().start * 100.0).round() / 100.0
    }

    fn track_of(&self, id: &str) -> &Track {
        &self.project.tracks[self.project.find(id).unwrap().0]
    }

    fn ids(&self) -> Vec<&str> {
        let mut ids: Vec<&str> = self.selection.iter().map(String::as_str).collect();
        ids.sort();
        ids
    }
}

/// A rig whose steps are easy to count: no motion, nothing snaps.
fn plain_rig(project: Project) -> Rig {
    let mut rig = Rig::new(project);
    theme::set_motion(&rig.ctx, true);
    rig.timeline.snapping = false;
    rig.frame(vec![]);
    rig
}

#[test]
fn a_main_clip_takes_its_captions_and_layers_along() {
    let mut rig = plain_rig(busy_project());
    // The first clip has both captions over it; the layer lies over the second.
    let ops = rig.swipe(&[rig.at("clip-1", 2.0), rig.at("clip-1", 7.5)]);
    assert_eq!(ops.len(), 1, "{ops:?}");
    let order: Vec<&str> = (rig.project.main().items.iter())
        .map(|i| i.id.as_str())
        .collect();
    assert_eq!(order, ["clip-2", "clip-1"]);
    assert_eq!((rig.start("cap-1"), rig.start("cap-2")), (4.5, 6.0));
    assert_eq!(rig.start("layer"), 1.0);
    // While it is held they are drawn where they will be let go, and faintly where they were.
    let from = rig.at("clip-1", 5.0);
    rig.frame(vec![egui::Event::PointerMoved(from), button(from, true)]);
    rig.frame(vec![egui::Event::PointerMoved(
        from + Vec2::new(-90.0, 0.0),
    )]);
    let gesture = rig.timeline.gesture.as_ref().unwrap();
    assert!(gesture.moves("clip-1") && gesture.moves("cap-1") && !gesture.moves("layer"));
    rig.timeline.cancel_drag();
    assert!(rig.frame(vec![button(from, false)]).is_empty());
}

#[test]
fn several_main_clips_go_together_in_their_order() {
    let mut rig = plain_rig(long_project());
    rig.selection = ["clip-0", "clip-2"].map(String::from).into();
    rig.swipe(&[rig.at("clip-0", 10.0), rig.at("clip-0", 118.0)]);
    let order: Vec<&str> = (rig.project.main().items.iter())
        .map(|i| i.id.as_str())
        .collect();
    assert_eq!(order, ["clip-1", "clip-3", "clip-0", "clip-2"]);
    assert_eq!(rig.ids(), ["clip-0", "clip-2"], "they stay selected");
}

#[test]
fn a_box_selects_what_it_touches_and_escape_gives_back_what_was() {
    let mut rig = plain_rig(busy_project());
    let all = rig.project.clone();
    rig.selection = ["song-1".to_owned()].into();
    // From the empty end of the title's row down to the layer.
    let (from, to) = (rig.at("title", 7.5), rig.at("layer", 6.5));
    rig.frame(vec![egui::Event::PointerMoved(from), button(from, true)]);
    rig.frame(vec![egui::Event::PointerMoved(to)]);
    assert_eq!(rig.ids(), ["layer", "title"]);
    assert!(rig.timeline.cancel_drag());
    rig.frame(vec![]);
    assert_eq!(rig.ids(), ["song-1"]);
    rig.frame(vec![button(to, false)]);
    assert!(rig.swipe(&[from, to]).is_empty(), "selecting is no edit");
    assert_eq!(rig.ids(), ["layer", "title"]);
    // With Shift the box adds.
    rig.frame(vec![egui::Event::ModifiersChanged(egui::Modifiers::SHIFT)]);
    let from = rig.at("song-1", 7.5);
    rig.swipe(&[from, rig.at("song-1", 6.5)]);
    assert_eq!(rig.ids(), ["layer", "song-1", "title"]);
    rig.frame(vec![egui::Event::ModifiersChanged(egui::Modifiers::NONE)]);
    // A click on nothing lets go of them and goes there.
    rig.swipe(&[from]);
    assert!(rig.selection.is_empty());
    assert!((rig.playhead - 7.5).abs() < 0.05, "{}", rig.playhead);
    assert_eq!(rig.project, all);
}

#[test]
fn a_locked_track_keeps_its_items_whatever_is_done() {
    let mut project = busy_project();
    let text = project.find("title").unwrap().0;
    project.tracks[text].locked = true;
    let mut rig = plain_rig(project);
    let pos = rig.at("title", 3.0);
    rig.frame(vec![egui::Event::PointerMoved(pos), button(pos, true)]);
    assert_eq!(rig.timeline.refused, Some(text));
    rig.frame(vec![egui::Event::PointerMoved(pos + Vec2::new(80.0, 0.0))]);
    assert!(rig.frame(vec![button(pos, false)]).is_empty());
    assert!(rig.selection.is_empty());
    // The box and the keys leave it alone too.
    rig.swipe(&[rig.at("title", 7.8), rig.at("layer", 5.5)]);
    assert_eq!(rig.ids(), ["layer"]);
    let every: HashSet<String> = ["title", "layer"].map(String::from).into();
    let ops = edit::delete_ops(&rig.project, &every);
    assert_eq!(
        ops,
        [Op::Delete {
            item: "layer".into()
        }]
    );
    let title = ["title".to_owned()].into();
    assert!(
        edit::duplicate(&rig.project, &title)
            .unwrap()
            .ops
            .is_empty()
    );
    // A locked main track is not cut under the playhead either.
    rig.project.tracks[0].locked = true;
    assert!(cut_ops(&rig.project, &HashSet::new(), 2.0, Cut::Split).is_empty());
    // Its lock is at the start of the row, and opens it.
    rig.ctx.enable_accesskit();
    rig.frame(vec![]);
    let lock = find(&rig.parts, "Unlock Text").unwrap().rect.center();
    let mut ops = Vec::new();
    for event in click_at(lock) {
        ops.extend(rig.frame(vec![event]));
    }
    rig.edit(&ops, false);
    assert!(!rig.project.tracks[text].locked);
}

#[test]
fn an_item_moves_to_another_track_and_never_under_something_else() {
    let mut rig = plain_rig(busy_project());
    let first = rig.track_of("title").id.clone();
    // Above everything: a track of its own, where nothing covers it.
    let top = Pos2::new(
        rig.at("title", 3.0).x,
        rig.timeline.tracks().unwrap().top() + 2.0,
    );
    let title = ["title".to_owned()].into();
    let copied = Copied::of(&rig.project, &title);
    let pasted = edit::paste(&rig.project, &copied, 2.0).unwrap();
    rig.edit(&pasted.ops, false);
    rig.frame(vec![]);
    let [second] = &pasted.selection.iter().collect::<Vec<_>>()[..] else {
        panic!("one copy");
    };
    assert_ne!(
        rig.track_of(second).id,
        first,
        "it would have covered the title"
    );
    // Back beside the first one there is no room, so it stays off it.
    let tracks = rig.project.tracks.len();
    rig.swipe(&[rig.at(second, 4.0), rig.at("title", 4.0)]);
    assert_ne!(rig.track_of(second).id, first);
    // Where there is room it goes on the same track.
    let end = rig.timeline.geometry.unwrap();
    let past = Pos2::new(end.x(10.2), rig.at("title", 3.0).y);
    rig.swipe(&[rig.at(second, 3.0), past]);
    assert_eq!(rig.track_of(second).id, first);
    assert_eq!(rig.project.tracks.len(), tracks);
    // The track it left is empty and is used again before another one is made.
    let ops = rig.swipe(&[rig.at("title", 3.0), top]);
    assert!(!ops.is_empty());
    assert_ne!(rig.track_of("title").id, first);
    assert_eq!(rig.project.tracks.len(), tracks);
    rig.project.validate().unwrap();
}

#[test]
fn a_clip_leaves_the_main_track_as_a_layer_and_comes_back() {
    let mut rig = plain_rig(busy_project());
    // Up onto the captions' row: over the video at that time, with its sound.
    let to = Pos2::new(rig.at("clip-2", 3.0).x, rig.at("cap-1", 1.0).y);
    rig.swipe(&[rig.at("clip-2", 5.0), to]);
    assert_eq!(rig.track_of("clip-2").kind, TrackKind::Overlay);
    let clip = rig.project.item("clip-2").unwrap().clip().unwrap();
    assert!(clip.heard);
    assert_eq!(rig.start("clip-2"), 2.0);
    assert_eq!(rig.project.main().items.len(), 1);
    // The edit stays valid, and Down again puts it back between the clips.
    let ops = rig.swipe(&[rig.at("clip-2", 3.0), rig.at("clip-1", 0.5)]);
    assert!(!ops.is_empty());
    let order: Vec<&str> = (rig.project.main().items.iter())
        .map(|i| i.id.as_str())
        .collect();
    assert_eq!(order, ["clip-2", "clip-1"]);
    assert!(!rig.project.item("clip-2").unwrap().clip().unwrap().muted);
    // A sound has no place among the pictures and stays on its row.
    let sound = rig.track_of("song-1").id.clone();
    let start = rig.start("song-1");
    let to = Pos2::new(rig.at("song-1", start + 1.5).x, rig.at("clip-1", 0.0).y);
    rig.swipe(&[rig.at("song-1", start + 1.0), to]);
    assert_eq!(rig.track_of("song-1").id, sound);
    assert_eq!(rig.start("song-1"), start + 0.5);
}

#[test]
fn fades_and_volume_are_dragged_on_the_clip() {
    let mut rig = plain_rig(busy_project());
    let g = rig.timeline.geometry.unwrap();
    let row = rig
        .timeline
        .row_span(rig.project.find("song-1").unwrap().0)
        .unwrap();
    let top = row.min + 10.0;
    // The dot at the start of the song, one second to the right.
    let dot = Pos2::new(g.x(1.0) + 12.0, top);
    let to = Pos2::new(g.x(2.0), top + 3.0);
    let ops = rig.swipe(&[dot, to]);
    assert_eq!(ops.len(), 1);
    let song = |rig: &Rig| rig.project.item("song-1").unwrap().clip().unwrap().clone();
    assert!(
        (song(&rig).fade_in - 1.0).abs() < 0.02,
        "{}",
        song(&rig).fade_in
    );
    // Its volume line is there once it is selected, and down is quieter.
    assert_eq!(rig.ids(), ["song-1"]);
    let body = Rect::from_x_y_ranges(g.x(1.0)..=g.x(7.0) - 2.0, row.min + 4.0..=row.max - 4.0);
    let line = Pos2::new(g.x(4.0), hand::level_at(body, 1.0));
    let ops = rig.swipe(&[line, line + Vec2::new(1.0, 8.0)]);
    assert_eq!(ops.len(), 1);
    let volume = song(&rig).volume;
    assert!(volume > 0.2 && volume < 0.8, "{volume}");
    // Sideways the same press moves the song.
    let line = Pos2::new(g.x(4.0), hand::level_at(body, volume));
    rig.swipe(&[line, line + Vec2::new(g.pps, 2.0)]);
    assert_eq!((rig.start("song-1"), song(&rig).volume), (2.0, volume));
    // Escape leaves a fade as it was.
    let before = rig.project.clone();
    let dot = hand::fade_at(
        draw::body(box_of(2.0, 8.0, row.min, row.span(), &g)),
        rig.project.item("song-1").unwrap(),
        None,
        g.pps,
    )[0];
    assert_eq!(dot.0, Grab::FadeIn);
    rig.frame(vec![egui::Event::PointerMoved(dot.1), button(dot.1, true)]);
    rig.frame(vec![egui::Event::PointerMoved(
        dot.1 + Vec2::new(60.0, 0.0),
    )]);
    assert!(rig.timeline.cancel_drag());
    assert!(rig.frame(vec![button(dot.1, false)]).is_empty());
    assert_eq!(rig.project, before);
}

#[test]
fn a_cut_gets_a_transition_with_a_click_and_a_length_with_a_drag() {
    let mut rig = plain_rig(cut_project());
    rig.ctx.enable_accesskit();
    let cut = rig.at("clip-1", 4.0);
    rig.frame(vec![egui::Event::PointerMoved(cut)]);
    rig.frame(vec![]);
    assert!(find(&rig.parts, "Add transition").is_some());
    let mut ops = Vec::new();
    for event in click_at(cut) {
        ops.extend(rig.frame(vec![event]));
    }
    rig.edit(&ops, false);
    let own = |rig: &Rig| {
        let clip = rig.project.item("clip-2").unwrap().clip().unwrap();
        clip.transition.clone()
    };
    let first = own(&rig).expect("a transition");
    assert_eq!(
        (first.kind, first.duration),
        (TransitionKind::Crossfade, 0.5)
    );
    assert_eq!(rig.timeline.cut.as_deref(), Some("clip-2"));
    assert_eq!(rig.start("clip-2"), 4.0, "nothing moved");
    assert!(rig.timeline.take_clicked_cut(), "its cards are to be shown");
    rig.frame(vec![]);
    // A drag on its mark to the right makes it longer.
    let pps = rig.timeline.geometry.unwrap().pps;
    let mark = rig.at("clip-1", 4.25);
    let ops = rig.swipe(&[
        mark,
        mark + Vec2::new(8.0, 0.0),
        mark + Vec2::new(0.25 * pps, 0.0),
    ]);
    assert!(!ops.is_empty());
    let longer = own(&rig).unwrap().duration;
    assert!((longer - 1.0).abs() < 0.05, "{longer}");
    // Over a cut without one a drag still trims the clip beside the pointer.
    rig.edit(&cuts::remove(&rig.project, "clip-2"), false);
    rig.timeline.cut = None;
    rig.frame(vec![]);
    let cut = rig.at("clip-1", 4.0) - Vec2::new(4.0, 0.0);
    rig.swipe(&[cut, cut - Vec2::new(20.0, 0.0), cut - Vec2::new(pps, 0.0)]);
    let clip = rig.project.item("clip-1").unwrap();
    assert!((clip.duration - 3.0).abs() < 0.1, "{}", clip.duration);
}

#[test]
fn a_card_lands_where_it_was_let_go_on_a_track_with_room() {
    let mut rig = plain_rig(busy_project());
    let text = rig.project.find("title").unwrap().0;
    // Over the title there is no room, so a new track comes with it.
    egui::DragAndDrop::set_payload(&rig.ctx, TextPreset::Hook);
    let pos = rig.at("title", 2.0);
    assert!(rig.frame(vec![egui::Event::PointerMoved(pos)]).is_empty());
    let ops = rig.frame(vec![button(pos, false)]);
    let [Op::AddTrack { .. }, Op::AddText { start, track, .. }] = &ops[..] else {
        panic!("{ops:?}");
    };
    assert!((start - 2.0).abs() < 0.05);
    assert_ne!(track.as_ref(), Some(&rig.project.tracks[text].id));
    assert!(rig.timeline.added);
    rig.edit(&ops, false);
    assert!(!egui::DragAndDrop::has_any_payload(&rig.ctx));
    // A song goes under the pictures wherever it is held, a video among them at the next cut.
    for (asset, at, kind, start) in [
        ("song", 7.2, TrackKind::Audio, 7.2),
        ("asset-1", 1.0, TrackKind::Main, 4.0),
    ] {
        rig.frame(vec![]);
        egui::DragAndDrop::set_payload(&rig.ctx, asset.to_owned());
        let pos = rig.at("clip-1", at);
        rig.frame(vec![egui::Event::PointerMoved(pos)]);
        let ops = rig.frame(vec![button(pos, false)]);
        let known: Vec<String> = (rig.project.tracks.iter().flat_map(|t| &t.items))
            .map(|item| item.id.clone())
            .collect();
        rig.edit(&ops, false);
        let new = (rig.project.tracks.iter())
            .flat_map(|track| track.items.iter().map(move |item| (track.kind, item)))
            .find(|(_, item)| !known.contains(&item.id));
        let (on, item) = new.unwrap();
        assert_eq!(on, kind);
        assert!((item.start - start).abs() < 0.05, "{asset}: {}", item.start);
    }
    // A transition lands on the cut nearest to it.
    rig.frame(vec![]);
    egui::DragAndDrop::set_payload(&rig.ctx, TransitionKind::SlideLeft);
    let pos = rig.at("clip-1", 4.6);
    assert!(rig.frame(vec![egui::Event::PointerMoved(pos)]).is_empty());
    let ops = rig.frame(vec![button(pos, false)]);
    rig.edit(&ops, false);
    let cut = rig.timeline.cut.clone().unwrap();
    let clip = rig.project.item(&cut).unwrap();
    assert_eq!(clip.start, 4.0);
    let kind = clip.clip().unwrap().transition.as_ref().unwrap().kind;
    assert_eq!(kind, TransitionKind::SlideLeft);
}

#[test]
fn a_copy_keeps_its_distances_its_groups_and_what_lies_over_a_clip() {
    let mut project = busy_project();
    let pair: HashSet<String> = ["title", "layer"].map(String::from).into();
    let grouped = edit::group_ops(&project, &pair);
    apply_all(&mut project, &grouped).unwrap();
    assert!(!edit::can_group(&project, &pair), "it is one already");
    // Pressing one of a group takes both, and they are copied as another group.
    let mut rig = plain_rig(project);
    rig.swipe(&[rig.at("layer", 6.0)]);
    assert_eq!(rig.ids(), ["layer", "title"]);
    let pasted = edit::paste(&rig.project, &Copied::of(&rig.project, &pair), 10.0).unwrap();
    rig.edit(&pasted.ops, false);
    let copies: Vec<&Item> = (pasted.selection.iter())
        .map(|id| rig.project.item(id).unwrap())
        .collect();
    let mut starts: Vec<f64> = copies.iter().map(|item| item.start).collect();
    starts.sort_by(f64::total_cmp);
    assert_eq!(starts, [10.0, 14.0]);
    assert!(copies[0].group.is_some() && copies[0].group == copies[1].group);
    assert_ne!(copies[0].group, rig.project.item("title").unwrap().group);
    let ungrouped = edit::ungroup_ops(&rig.project, &pair);
    rig.edit(&ungrouped, false);
    assert!(rig.project.item("title").unwrap().group.is_none());

    // A main clip goes in at the next cut and makes room; its caption stays over it.
    let project = busy_project();
    let clip: HashSet<String> = ["clip-1", "cap-1"].map(String::from).into();
    let pasted = edit::paste(&project, &Copied::of(&project, &clip), 3.0).unwrap();
    let mut next = project.clone();
    apply_all(&mut next, &pasted.ops).unwrap();
    assert_eq!(next.main().items.len(), 3);
    let copy = next.main().items[1].clone();
    assert!(pasted.selection.contains(&copy.id) && copy.start == 4.0);
    let caption = pasted.selection.iter().find(|id| **id != copy.id).unwrap();
    assert_eq!(next.item(caption).unwrap().start, 4.5);
    assert_eq!(next.item("clip-2").unwrap().start, 8.0);
    assert_eq!(next.item("layer").unwrap().start, 9.0);
    // Twice in a row, and duplicating several, still gives valid edits.
    let twice = edit::duplicate(&next, &pasted.selection).unwrap();
    apply_all(&mut next, &twice.ops).unwrap();
    assert_eq!(next.main().items.len(), 4);
    next.validate().unwrap();
}

#[test]
fn a_look_is_pasted_without_the_footage_and_the_time() {
    let mut project = busy_project();
    let set = |project: &mut Project, item: &str, patch: serde_json::Value| {
        let item = item.into();
        ops::apply(project, &Op::Patch { item, patch }).unwrap();
    };
    set(
        &mut project,
        "clip-1",
        json!({"volume": 0.4, "flip_x": true, "opacity": 0.5, "fade_out": 3.0, "speed": 1.0}),
    );
    let copied = Copied::of(&project, &["clip-1".to_owned()].into());
    let onto: HashSet<String> = ["layer", "clip-2", "song-1", "title"]
        .map(String::from)
        .into();
    let was = project.clone();
    let look = edit::paste_look(&project, &copied, &onto);
    assert_eq!(look.len(), 3, "a title has no use for it");
    apply_all(&mut project, &look).unwrap();
    for id in ["layer", "clip-2"] {
        let (item, old) = (project.item(id).unwrap(), was.item(id).unwrap());
        let clip = item.clip().unwrap();
        assert_eq!((clip.volume, clip.flip_x, clip.opacity), (0.4, true, 0.5));
        assert_eq!((item.start, item.duration), (old.start, old.duration));
        assert_eq!(clip.src_in, old.clip().unwrap().src_in);
    }
    assert_eq!(project.item("layer").unwrap().clip().unwrap().fade_out, 1.0);
    let song = project.item("song-1").unwrap().clip().unwrap();
    assert_eq!((song.volume, song.flip_x), (0.4, false));
}

#[test]
fn turning_four_times_and_mirroring_twice_ends_where_it_began() {
    let mut project = busy_project();
    let was = project.clone();
    let clips: HashSet<String> = ["clip-1", "layer", "song-1"].map(String::from).into();
    let turn = |project: &mut Project| {
        let ops = edit::turn_ops(project, &clips);
        assert_eq!(ops.len(), 2, "a song has nothing to turn");
        apply_all(project, &ops).unwrap();
        project.item("clip-1").unwrap().clip().unwrap().turn
    };
    assert_eq!(turn(&mut project), 1);
    // Mirrored, to the right on screen is one back.
    let mirror = edit::mirror_ops(&project, &clips);
    apply_all(&mut project, &mirror).unwrap();
    assert_eq!(turn(&mut project), 0);
    turn(&mut project);
    let mirror = edit::mirror_ops(&project, &clips);
    apply_all(&mut project, &mirror).unwrap();
    assert_eq!(turn(&mut project), 0);
    assert_eq!(project, was);
}

#[test]
fn a_layer_that_gets_slower_moves_to_a_track_with_room() {
    let mut project = busy_project();
    let layer = project.track_index("broll").unwrap();
    let next = Item::new("next", 7.5, 1.0, ItemBody::Clip(Clip::new("asset-1", 0.0)));
    project.tracks[layer].items.push(next);
    let slower = ["layer", "clip-1"].map(|item| Op::SetSpeed {
        item: item.into(),
        speed: 0.5,
    });
    let slower = edit::with_room(&project, slower.into());
    apply_all(&mut project, &slower).unwrap();
    // The main clip is twice as long and moved everything after it.
    assert_eq!(project.item("clip-1").unwrap().duration, 8.0);
    assert_eq!(project.item("clip-2").unwrap().start, 8.0);
    let slow = project.item("layer").unwrap();
    assert_eq!((slow.start, slow.duration), (9.0, 4.0));
    assert_ne!(
        project.find("layer").unwrap().0,
        project.find("next").unwrap().0
    );
    project.validate().unwrap();
}

#[test]
fn edges_snap_to_beats_only_while_they_are_apart() {
    let song = beats::Beats {
        beats: (0..120).map(|n| f64::from(n) * 0.5).collect(),
        bars: (0..30).map(|n| f64::from(n) * 2.0).collect(),
    };
    let songs = HashMap::from([("song".to_owned(), song)]);
    let mut item = Item::new("song-1", 1.0, 6.0, ItemBody::Clip(Clip::new("song", 0.25)));
    let at = |item: &Item, pps| beats::heard(item, &songs, pps).collect::<Vec<_>>();
    assert_eq!(at(&item, 100.0)[..3], [1.25, 1.75, 2.25]);
    assert_eq!(at(&item, 20.0), [2.75, 4.75, 6.75], "whole bars");
    assert!(at(&item, 5.0).is_empty());
    item.clip_mut().unwrap().speed = 2.0;
    assert_eq!(at(&item, 100.0)[..2], [1.125, 1.375]);
}

#[test]
fn the_ruler_and_the_track_heads_stay_while_the_tracks_scroll() {
    let mut project = busy_project();
    for n in 0..8 {
        let mut track = project.tracks[project.find("title").unwrap().0].clone();
        track.id = format!("text-{n}");
        track.name = format!("Text {n}");
        track.items[0].id = format!("title-{n}");
        project.tracks.push(track);
    }
    let mut rig = plain_rig(project);
    rig.ctx.enable_accesskit();
    for _ in 0..3 {
        rig.timeline.zoom_in();
    }
    rig.frame(vec![]);
    rig.frame(vec![]);
    let place = |rig: &Rig, name: &str| find(&rig.parts, name).unwrap().rect;
    let (ruler, main) = (
        rig.timeline.geometry.unwrap().ruler,
        place(&rig, "Hide Main"),
    );
    let first = rig.timeline.geometry.unwrap().first;
    rig.frame(vec![egui::Event::PointerMoved(
        rig.timeline.tracks().unwrap().center(),
    )]);
    for _ in 0..30 {
        rig.frame(vec![egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: Vec2::new(-40.0, -10.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        }]);
    }
    rig.settle();
    let g = rig.timeline.geometry.unwrap();
    assert!(g.first < first - 20.0 && rig.timeline.scroll_x > 500.0);
    assert_eq!(g.ruler, ruler);
    let moved = place(&rig, "Hide Main");
    assert_eq!(moved.left(), main.left());
    assert!(moved.top() < main.top() - 20.0);
    let row = rig.timeline.row_span(0).unwrap();
    assert!(
        (moved.center().y - row.center()).abs() < 1.0,
        "beside its row"
    );
    // A press on the ruler goes to its time, whatever row is behind it.
    let pos = Pos2::new(g.tracks.center().x, ruler.center().y);
    rig.frame(vec![egui::Event::PointerMoved(pos), button(pos, true)]);
    let there = g.time(pos.x).min(g.duration);
    assert!(
        (rig.playhead - there).abs() < 0.01,
        "{} is not {there}",
        rig.playhead
    );
    assert!(rig.selection.is_empty());
}

#[test]
fn what_is_selected_elsewhere_comes_into_view() {
    let mut project = busy_project();
    // Eight layers over the video, more than fit.
    for n in 0..8 {
        let mut track = project.tracks[project.find("title").unwrap().0].clone();
        track.id = format!("text-{n}");
        track.items[0].id = format!("title-{n}");
        project.tracks.push(track);
    }
    let mut rig = plain_rig(project);
    rig.settle();
    let seen = |rig: &Rig, id: &str| {
        let index = rig.project.find(id).unwrap().0;
        let span = rig.timeline.row_span(index);
        span.is_some_and(|span| span.span() >= 28.0)
    };
    assert!(seen(&rig, "clip-1") && !seen(&rig, "title-7"));
    // The last one lies on top, over the rows that show.
    rig.selection = HashSet::from(["title-7".into()]);
    rig.settle();
    assert!(seen(&rig, "title-7"));
    // What shows already moves nothing.
    let first = rig.timeline.geometry.unwrap().first;
    rig.selection = HashSet::from(["title-6".into()]);
    rig.settle();
    assert_eq!(rig.timeline.geometry.unwrap().first, first);
    // Back down, and along to its time once that is out of view.
    for _ in 0..3 {
        rig.timeline.zoom_in();
    }
    rig.settle();
    rig.selection = HashSet::from(["clip-2".into()]);
    rig.settle();
    assert!(seen(&rig, "clip-2"));
    let start = rig.project.item("clip-2").unwrap().start;
    let x = rig.x(start);
    assert!((0.0..rig.width()).contains(&x), "{x}");
    // A press on the timeline itself does not move it away from under the pointer.
    let before = rig.timeline.geometry.unwrap().first;
    let at = rig.at("clip-2", start + 0.3);
    for event in click_at(at) {
        rig.frame(vec![event]);
    }
    rig.settle();
    assert_eq!(rig.timeline.geometry.unwrap().first, before);
}

#[test]
fn the_main_video_stays_in_sight_whatever_is_scrolled_to() {
    let mut project = busy_project();
    for n in 0..8 {
        let mut track = project.tracks[project.find("title").unwrap().0].clone();
        track.id = format!("text-{n}");
        track.items[0].id = format!("title-{n}");
        project.tracks.push(track);
    }
    let mut rig = plain_rig(project);
    rig.settle();
    let titles = (0..8).map(|n| format!("title-{n}"));
    let all: Vec<String> = titles.chain(["song-1".into(), "cap-1".into()]).collect();
    for id in &all {
        rig.selection = HashSet::from([id.clone()]);
        rig.settle();
        let span = |index| rig.timeline.row_span(index).unwrap();
        let (main, row) = (span(0), span(rig.project.find(id).unwrap().0));
        assert!(main.span() > 79.0, "{main:?} for {id}");
        assert!(row.span() > 28.0, "{row:?} for {id}");
        assert!(row.max <= main.min || row.min >= main.max, "{id} is behind");
        // What lies there is the clip, also where another row goes on behind it.
        let clip = Pos2::new(rig.timeline.x_at(0.3).unwrap(), main.center());
        for event in click_at(clip) {
            rig.frame(vec![event]);
        }
        assert_eq!(rig.ids(), ["clip-1"], "{id}");
    }
}

#[test]
fn what_a_request_adds_comes_into_view() {
    let mut project = busy_project();
    for n in 0..8 {
        let mut track = project.tracks[project.find("title").unwrap().0].clone();
        track.id = format!("text-{n}");
        track.items[0].id = format!("title-{n}");
        project.tracks.push(track);
    }
    let mut rig = plain_rig(project);
    rig.settle();
    let first = rig.timeline.geometry.unwrap().first;
    let mut track = rig.project.tracks.last().unwrap().clone();
    track.id = "text-new".into();
    track.items[0].id = "new".into();
    let old = rig.project.clone();
    rig.project.tracks.push(track);
    rig.timeline.landed(&old, &rig.project, true);
    rig.settle();
    let index = rig.project.find("new").unwrap().0;
    let shows = rig.timeline.row_span(index).unwrap();
    assert!(shows.span() >= 28.0, "{shows:?}");
    assert!(rig.timeline.geometry.unwrap().first > first);
}

/// A two-hour recording in 600 clips with 2,000 captions, and a song.
fn huge_project() -> Project {
    let mut project = busy_project();
    project.assets[0].duration = 10_000.0;
    project.assets[1].duration = 10_000.0;
    for track in &mut project.tracks {
        track.items.clear();
    }
    for n in 0..600 {
        let start = f64::from(n) * 12.0;
        let clip = ItemBody::Clip(Clip::new("asset-1", start));
        let item = Item::new(format!("clip-{n}"), start, 12.0, clip);
        project.main_mut().items.push(item);
    }
    let captions = project.track_of_kind(TrackKind::Captions).unwrap();
    for n in 0..2_000 {
        let words = (0..4).map(|w| Word {
            text: format!("word{w}"),
            start: f64::from(w) * 0.8,
            end: f64::from(w) * 0.8 + 0.7,
            emphasis: false,
        });
        let words = words.collect();
        project.tracks[captions].items.push(Item::new(
            format!("cap-{n}"),
            f64::from(n) * 3.6,
            3.4,
            ItemBody::Caption(Caption { words }),
        ));
    }
    let music = project.track_index("music").unwrap();
    let song = ItemBody::Clip(Clip::new("song", 0.0));
    project.tracks[music]
        .items
        .push(Item::new("song-1", 0.0, 7_200.0, song));
    project.normalize();
    project.validate().unwrap();
    project
}

/// Milliseconds a frame of the timeline takes, drawing included, in a two-hour project:
/// `cargo test -p veecut-studio frame_time -- --ignored --nocapture`. The limit is 8.
#[test]
#[ignore = "benchmark"]
fn frame_time() {
    let mut rig = Rig::new(huge_project());
    theme::set_motion(&rig.ctx, true);
    let waves = HashMap::from([
        ("asset-1".to_owned(), vec![0.4; 1_000_000]),
        ("song".to_owned(), vec![0.4; 1_000_000]),
    ]);
    let song = beats::Beats {
        beats: (0..14_400).map(|n| f64::from(n) * 0.5).collect(),
        bars: (0..3_600).map(|n| f64::from(n) * 2.0).collect(),
    };
    rig.timeline.beats.insert("song".to_owned(), song);
    let measure = |rig: &mut Rig, what: &str, events: &mut dyn FnMut(u32) -> Vec<egui::Event>| {
        let mut times: Vec<f64> = (0..60)
            .map(|n| {
                let events = events(n);
                rig.time += 1.0 / 60.0;
                let began = Instant::now();
                let output = rig.ctx.run_ui(
                    egui::RawInput {
                        time: Some(rig.time),
                        screen_rect: Some(Rect::from_min_size(
                            Pos2::ZERO,
                            Vec2::new(1440.0, 320.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        rig.timeline.show(
                            ui,
                            &rig.project,
                            &mut rig.selection,
                            &mut rig.playhead,
                            &waves,
                            &Notes::default(),
                        );
                    },
                );
                let shapes = output.shapes.clone();
                output.drop_without_applying_deltas();
                std::hint::black_box(rig.ctx.tessellate(shapes, 2.0));
                began.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        times.sort_by(f64::total_cmp);
        println!("{what}: {:.1} ms, at worst {:.1} ms", times[30], times[58]);
        assert!(times[30] < 8.0, "{what} takes {:.1} ms", times[30]);
    };
    let still = &mut |_| vec![];
    measure(&mut rig, "whole edit", still);
    rig.selection = (rig.project.tracks.iter().flat_map(|track| &track.items))
        .map(|item| item.id.clone())
        .collect();
    measure(&mut rig, "everything selected", still);
    rig.selection.clear();
    let (from, to) = (Pos2::new(130.0, 60.0), Pos2::new(1300.0, 200.0));
    let step = |n: u32| from + (to - from) * (n as f32 / 60.0);
    rig.frame(vec![egui::Event::PointerMoved(from), button(from, true)]);
    measure(&mut rig, "box", &mut |n| {
        vec![egui::Event::PointerMoved(step(n))]
    });
    rig.frame(vec![button(to, false)]);
    rig.selection.clear();
    rig.timeline.set_zoom_level(0.55);
    rig.frame(vec![]);
    measure(&mut rig, "close", still);
    let main = rig.at("clip-3", 40.0);
    rig.frame(vec![egui::Event::PointerMoved(main), button(main, true)]);
    measure(&mut rig, "dragging a clip", &mut |n| {
        vec![egui::Event::PointerMoved(
            main + Vec2::new(n as f32 * 3.0, 0.0),
        )]
    });
    rig.frame(vec![button(main, false)]);
    let caption = rig.at("cap-9", 34.0);
    rig.frame(vec![
        egui::Event::PointerMoved(caption),
        button(caption, true),
    ]);
    measure(&mut rig, "dragging a caption", &mut |n| {
        vec![egui::Event::PointerMoved(
            caption + Vec2::new(n as f32 * 3.0, 0.0),
        )]
    });
}
