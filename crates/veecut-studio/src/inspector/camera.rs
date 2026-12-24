//! How a clip fills the picture, the camera's move over it, and how it begins.
use super::*;
use veecut_engine::render::math::cover_crop;

/// Base crop in source fractions, before any camera move or punch-in.
fn crop(asset: &Asset, canvas: &Canvas, frame: Rect, focus: Point) -> Rect {
    let (w, h) = (asset.width.max(1) as f64, asset.height.max(1) as f64);
    let r = cover_crop(
        w,
        h,
        (canvas.width as f64 * f64::from(frame.w)).max(1.0),
        (canvas.height as f64 * f64::from(frame.h)).max(1.0),
        f64::from(focus.x),
        f64::from(focus.y),
    );
    Rect {
        x: (r.x / w) as f32,
        y: (r.y / h) as f32,
        w: (r.w / w) as f32,
        h: (r.h / h) as f32,
    }
}

fn center(r: Rect) -> Point {
    Point::new(r.x + r.w / 2.0, r.y + r.h / 2.0)
}

fn reframe(c: &mut Clip, asset: &Asset, canvas: &Canvas, frame: Rect, focus: Point) {
    // Recipe moves have explicit source coordinates. Translate them with the clamped
    // crop, otherwise the camera can stick against the old edge for the entire shot.
    if let Some(kb) = &mut c.ken_burns {
        let old = center(crop(asset, canvas, frame, c.focus.unwrap_or(Point::CENTER)));
        let new = center(crop(asset, canvas, frame, focus));
        for p in [&mut kb.from_focus, &mut kb.to_focus].into_iter().flatten() {
            p.x = (p.x + (new.x - old.x)).clamp(0.0, 1.0);
            p.y = (p.y + (new.y - old.y)).clamp(0.0, 1.0);
        }
    }
    c.focus = Some(focus);
}

fn crop_picker(
    ui: &mut Ui,
    c: &mut Clip,
    asset: &Asset,
    canvas: &Canvas,
    frame: Rect,
    thumbnail: impl FnOnce(&Ui, egui::Rect, &Asset) -> bool,
) -> bool {
    if c.fit != Fit::Cover || asset.width == 0 || asset.height == 0 {
        return false;
    }
    let r = crop(asset, canvas, frame, c.focus.unwrap_or(Point::CENTER));
    let lost = 1.0 - r.w * r.h;
    if lost < 0.03 {
        return false;
    }
    let color = if lost > 0.3 { WARN } else { theme::TEXT_MUTED };
    let fit = kit::row(ui, "Crop", |ui| {
        let whole = ui.button("Show all").on_hover_ui(|ui| {
            ui.label("The whole shot, with bars");
            ui.weak("Takes away its camera move and zooms");
        });
        ui.colored_label(color, format!("{:.0}%", lost * 100.0));
        whole.clicked()
    });
    if fit {
        c.fit = Fit::Contain;
        c.ken_burns = None;
        c.zooms.clear();
        return true;
    }
    let dims = egui::vec2(asset.width as f32, asset.height as f32);
    let size = dims * (ui.available_width() / dims.x).min(94.0 / dims.y);
    let (area, response) = ui.allocate_exact_size(size, egui::Sense::click());
    if !thumbnail(ui, area, asset) {
        return false;
    }
    let visible = egui::Rect::from_min_size(
        area.min + size * egui::vec2(r.x, r.y),
        size * egui::vec2(r.w, r.h),
    );
    for outside in [
        egui::Rect::from_min_max(area.min, egui::pos2(visible.left(), area.bottom())),
        egui::Rect::from_min_max(egui::pos2(visible.right(), area.top()), area.max),
        egui::Rect::from_min_max(egui::pos2(visible.left(), area.top()), visible.right_top()),
        egui::Rect::from_min_max(
            visible.left_bottom(),
            egui::pos2(visible.right(), area.bottom()),
        ),
    ] {
        if outside.is_positive() {
            ui.painter()
                .rect_filled(outside, 0.0, egui::Color32::from_black_alpha(135));
        }
    }
    ui.painter().rect_stroke(
        visible,
        0.0,
        egui::Stroke::new(2.0, theme::ACCENT),
        egui::StrokeKind::Inside,
    );
    let response = response
        .on_hover_cursor(egui::CursorIcon::Crosshair)
        .on_hover_text("Click what to keep in view");
    if response.clicked()
        && let Some(pos) = response.interact_pointer_pos()
    {
        let p = (area.clamp(pos) - area.min) / size;
        reframe(c, asset, canvas, frame, Point::new(p.x, p.y));
        return true;
    }
    false
}

fn pan(r: Rect, x: f32, y: f32) -> KenBurns {
    // Keep the endpoints inside the 1.12x zoom's available travel on both axes.
    let mid = center(r);
    let point = |d: f32| Point::new(mid.x + x * d * r.w, mid.y + y * d * r.h);
    KenBurns {
        from_scale: 1.12,
        to_scale: 1.12,
        from_focus: Some(point(-0.045)),
        to_focus: Some(point(0.045)),
        smooth: true,
        phase: [0.0, 1.0],
    }
}

fn reverse(kb: &mut KenBurns) {
    std::mem::swap(&mut kb.from_scale, &mut kb.to_scale);
    std::mem::swap(&mut kb.from_focus, &mut kb.to_focus);
    kb.phase = [1.0 - kb.phase[1], 1.0 - kb.phase[0]];
}

/// Not one of the moves there is a name for.
const OWN: usize = usize::MAX;

fn movement(ui: &mut Ui, c: &mut Clip, region: Rect) -> bool {
    let push = |from_scale, to_scale| KenBurns {
        from_scale,
        to_scale,
        from_focus: None,
        to_focus: None,
        smooth: true,
        phase: [0.0, 1.0],
    };
    let moves = [
        ("Still", None),
        ("Push in", Some(push(1.0, 1.12))),
        ("Pull back", Some(push(1.12, 1.0))),
        ("Pan left", Some(pan(region, -1.0, 0.0))),
        ("Pan right", Some(pan(region, 1.0, 0.0))),
        ("Tilt up", Some(pan(region, 0.0, -1.0))),
        ("Tilt down", Some(pan(region, 0.0, 1.0))),
    ];
    let now = moves.iter().position(|(_, value)| *value == c.ken_burns);
    let mut choice = now.unwrap_or(OWN);
    let own = now.is_none().then_some(OWN);
    let mut changed = pick(
        ui,
        "Camera",
        &mut choice,
        (0..moves.len()).chain(own),
        |at| moves.get(at).map_or("Own", |(name, _)| name),
    );
    if changed && let Some((_, value)) = moves.into_iter().nth(choice) {
        c.ken_burns = value;
    }
    let Some(kb) = &mut c.ken_burns else {
        return changed;
    };
    let mut turn = false;
    let back = |ui: &mut Ui| {
        let icon = Icon::ARROWS_HORIZONTAL;
        turn = ui.add(kit::icon_button(icon, "Reverse")).clicked();
    };
    changed |= kit::section(ui, "Move", false, back, |ui| {
        let scales = 1.0..=4.0;
        let unit = Unit::PERCENT;
        let mut edit = slider(ui, "From", &mut kb.from_scale, scales.clone(), unit, 1.0);
        edit |= slider(ui, "To", &mut kb.to_scale, scales, unit, 1.12);
        edit |= toggle(ui, "Smooth", &mut kb.smooth);
        let base = c.focus.unwrap_or(Point::CENTER);
        edit |= optional_rows(ui, "Aim at the start", &mut kb.from_focus, base, point);
        edit |= optional_rows(ui, "Aim at the end", &mut kb.to_focus, base, point);
        if kb.phase != [0.0, 1.0] && ui.button("Fit the move to this trim").clicked() {
            kb.phase = [0.0, 1.0];
            edit = true;
        }
        edit
    })
    .unwrap_or(false);
    if turn {
        reverse(kb);
    }
    changed || turn
}

fn transition_limit(kind: TransitionKind, track: &Track, item: &Item) -> Option<f64> {
    match kind {
        TransitionKind::Crossfade | TransitionKind::Whip if track.kind == TrackKind::Main => {
            let index = track.items.iter().position(|other| other.id == item.id)?;
            let previous = &track.items[index.checked_sub(1)?];
            Some(if kind == TransitionKind::Crossfade {
                previous.duration.min(item.duration) * 0.5
            } else {
                previous.duration.min(item.duration)
            })
        }
        // Whip moves the outgoing shot and has no effect across a gap.
        TransitionKind::Whip => track
            .items
            .iter()
            .find(|other| {
                other.id != item.id
                    && other.clip().is_some()
                    && (other.end() - item.start).abs() < 1e-3
            })
            .map(|other| other.duration.min(item.duration)),
        _ => Some(item.duration),
    }
}

fn cut(ui: &mut Ui, track: &Track, item: &Item, clip: &mut Clip, fps: f64) -> bool {
    let now = clip.transition.as_ref().map(|tr| tr.kind);
    let mut choice = now;
    let label = if track.kind == TrackKind::Main {
        "Transition"
    } else {
        "Entrance"
    };
    let kinds = TransitionKind::ALL
        .iter()
        .copied()
        .filter(|&kind| now == Some(kind) || transition_limit(kind, track, item).is_some());
    let options = std::iter::once(None).chain(kinds.map(Some));
    let mut changed = pick(ui, label, &mut choice, options, |value| {
        value.map_or("None", TransitionKind::label)
    });
    if changed {
        clip.transition = choice.map(|kind| Transition {
            kind,
            duration: transition_default(
                kind,
                fps,
                transition_limit(kind, track, item).unwrap_or(item.duration),
            ),
        });
    }
    if let Some(tr) = &mut clip.transition {
        if let Some(limit) = transition_limit(tr.kind, track, item) {
            let max_frames = (limit * fps + 1e-7).floor().max(1.0) as u32;
            let mut frames = (tr.duration.min(limit) * fps).round().max(1.0) as u32;
            kit::row(ui, "Length", |ui| {
                if ui.add(kit::icon_button(Icon::PLAY, "Play it")).clicked() {
                    request_play(ui.ctx(), (item.start - tr.duration.max(0.5)).max(0.0));
                }
                let unit = Unit::new(1.0, 0, " fr");
                if number(ui, &mut frames, 1..=max_frames, 0.2, unit) {
                    tr.duration = (f64::from(frames) / fps).min(limit);
                    changed = true;
                }
            });
        } else {
            ui.weak("Needs a shot before it.");
        }
    }
    changed
}

fn transition_default(kind: TransitionKind, fps: f64, duration: f64) -> f64 {
    let seconds = match kind {
        TransitionKind::Crossfade | TransitionKind::Dip => 0.5,
        TransitionKind::Flash => 1.0 / fps,
        TransitionKind::Negative | TransitionKind::Glitch | TransitionKind::Whip => 4.0 / fps,
        TransitionKind::Tiles | TransitionKind::Focus => 9.0 / fps,
        TransitionKind::Pixelate => 0.4,
        _ => 0.5,
    };
    seconds.min(duration)
}

pub(super) fn form(
    ui: &mut Ui,
    project: &Project,
    track: &Track,
    item: &Item,
    c: &mut Clip,
    asset: &Asset,
    thumbnail: impl FnOnce(&Ui, egui::Rect, &Asset) -> bool,
) -> bool {
    let frame = if track.kind == TrackKind::Overlay {
        c.frame.unwrap_or(Rect::FULL)
    } else {
        Rect::FULL
    };
    let mut changed = kit::row(ui, "Fit", |ui| {
        kit::segments(
            ui,
            &mut c.fit,
            &[(Fit::Cover, "Fill"), (Fit::Contain, "Whole")],
        )
    });
    changed |= crop_picker(ui, c, asset, &project.canvas, frame, thumbnail);
    let region = if c.fit == Fit::Cover {
        crop(
            asset,
            &project.canvas,
            frame,
            c.focus.unwrap_or(Point::CENTER),
        )
    } else {
        Rect::FULL
    };
    changed |= movement(ui, c, region);
    changed |= cut(ui, track, item, c, project.canvas.fps);
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use veecut_engine::ops;

    fn still() -> Asset {
        Asset {
            id: "photo".into(),
            path: "coast.png".into(),
            kind: AssetKind::Image,
            role: AssetRole::Source,
            duration: 0.0,
            width: 1344,
            height: 752,
            fps: 0.0,
            has_audio: false,
        }
    }

    #[test]
    fn clicking_the_edge_of_a_wide_source_moves_the_crop_and_its_pan_in_one_patch() {
        let mut project = Project::new("Coast", VideoKind::Explainer, Canvas::vertical());
        project.assets.push(still());
        let mut clip = Clip::new("photo", 0.0);
        let initial = crop(
            &project.assets[0],
            &project.canvas,
            Rect::FULL,
            Point::CENTER,
        );
        assert!(initial.x + initial.w < 0.91);
        clip.ken_burns = Some(pan(initial, 1.0, 0.0));
        project
            .main_mut()
            .items
            .push(Item::new("water", 0.0, 3.0, ItemBody::Clip(clip)));

        let ctx = egui::Context::default();
        let frame = |events| {
            let mut area = egui::Rect::NOTHING;
            let mut patch = None;
            let output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(248.0, 900.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| {
                    patch = item_form(
                        ui,
                        &project,
                        project.main(),
                        &project.main().items[0],
                        Path::new("."),
                        0.0,
                        |_, rect, _| {
                            area = rect;
                            true
                        },
                    );
                },
            );
            output.drop_without_applying_deltas();
            (area, patch)
        };
        let (area, no_edit) = frame(Vec::new());
        assert!(no_edit.is_none());
        let pos = egui::pos2(area.left() + area.width() * 0.91, area.center().y);
        let click = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(vec![egui::Event::PointerMoved(pos), click(true)]);
        let patch = frame(vec![click(false)]).1.unwrap();
        ops::apply(&mut project, &patch).unwrap();
        let clip = project.main().items[0].clip().unwrap();
        let after = crop(
            &project.assets[0],
            &project.canvas,
            Rect::FULL,
            clip.focus.unwrap(),
        );
        assert!(after.x < 0.91 && after.x + after.w >= 0.99);
        let kb = clip.ken_burns.as_ref().unwrap();
        let (from, to) = (kb.from_focus.unwrap(), kb.to_focus.unwrap());
        assert!(from.x > after.x && from.x < to.x && to.x < after.x + after.w);
    }

    #[test]
    fn reversing_a_trim_uses_its_retained_interval_not_the_full_move() {
        let mut move_ = pan(Rect::FULL, 0.0, -1.0);
        move_.phase = [0.125, 0.5];
        move_.to_scale = 1.25;
        let old = move_.clone();
        reverse(&mut move_);
        assert_eq!(move_.phase, [0.5, 0.875]);
        assert_eq!(move_.from_focus, old.to_focus);
        assert_eq!(move_.to_scale, old.from_scale);
        reverse(&mut move_);
        assert_eq!(old, move_);
    }

    #[test]
    fn transition_defaults_use_project_frames_and_fit_clip() {
        for fps in [24.0, 60.0] {
            for &kind in TransitionKind::ALL {
                let expected = match kind {
                    TransitionKind::Crossfade | TransitionKind::Dip => 0.5,
                    TransitionKind::Flash => 1.0 / fps,
                    TransitionKind::Negative | TransitionKind::Glitch | TransitionKind::Whip => {
                        4.0 / fps
                    }
                    TransitionKind::Tiles | TransitionKind::Focus => 9.0 / fps,
                    TransitionKind::Pixelate => 0.4,
                    _ => 0.5,
                };
                assert_eq!(transition_default(kind, fps, 2.0), expected);
                assert_eq!(transition_default(kind, fps, 0.01), 0.01);
            }
        }
    }

    #[test]
    fn cuts_respect_short_neighbors_and_overlay_gaps() {
        let mut project = Project::new("Cuts", VideoKind::Vlog, Canvas::landscape());
        let track = project.main_mut();
        let shot = |id, at, dur| Item::new(id, at, dur, ItemBody::Clip(Clip::new("photo", 0.0)));
        track.items = vec![shot("a", 0.0, 0.2), shot("b", 0.2, 4.0)];
        let cross = TransitionKind::Crossfade;
        let whip = TransitionKind::Whip;
        assert_eq!(transition_limit(cross, track, &track.items[0]), None);
        assert_eq!(transition_limit(cross, track, &track.items[1]), Some(0.1));
        assert_eq!(transition_limit(whip, track, &track.items[1]), Some(0.2));
        track.kind = TrackKind::Overlay;
        assert_eq!(transition_limit(cross, track, &track.items[1]), Some(4.0));
        assert_eq!(transition_limit(whip, track, &track.items[1]), Some(0.2));
        track.items[1].start = 1.0;
        assert_eq!(transition_limit(whip, track, &track.items[1]), None);
    }
}
