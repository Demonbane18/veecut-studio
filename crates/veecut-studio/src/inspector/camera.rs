//! The camera over a clip: a slow move, zooms at a moment, and how the clip takes over from the
//! one before it.
use super::*;
use crop::center;
use pictures::{Footage, Strip};
use veecut_engine::{ops::every_cut, render::Sample};

/// How close and how fast a new zoom goes.
const CLOSER: f32 = 1.3;
const ZOOM_EASE: f64 = 0.25;
const ZOOM_SECONDS: f64 = 1.5;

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

/// The slow moves, by the icon that shows which way they go. None is a still camera.
fn moves(region: Rect) -> [(&'static str, Icon, Option<KenBurns>); 7] {
    let push = |from_scale, to_scale| KenBurns {
        from_scale,
        to_scale,
        from_focus: None,
        to_focus: None,
        smooth: true,
        phase: [0.0, 1.0],
    };
    [
        ("Still", Icon::PROHIBIT, None),
        ("Push in", Icon::ARROWS_IN, Some(push(1.0, 1.12))),
        ("Pull back", Icon::ARROWS_OUT, Some(push(1.12, 1.0))),
        ("Pan left", Icon::ARROW_LEFT, Some(pan(region, -1.0, 0.0))),
        ("Pan right", Icon::ARROW_RIGHT, Some(pan(region, 1.0, 0.0))),
        ("Tilt up", Icon::ARROW_UP, Some(pan(region, 0.0, -1.0))),
        ("Tilt down", Icon::ARROW_DOWN, Some(pan(region, 0.0, 1.0))),
    ]
}

/// The part of the footage the camera sees, a little into the move or, under the pointer, as it
/// goes. The moves are small, so the card shows them larger than they are.
fn view(ui: &Ui, strip: &Strip, region: Rect, step: &KenBurns, moving: bool) -> egui::Rect {
    let t = if moving && !theme::still(ui.ctx()) {
        ui.ctx().request_repaint();
        (ui.input(|input| input.time) / 1.8).fract() as f32
    } else {
        1.0
    };
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    let more = |scale: f32| 1.0 + (scale - 1.0) * 3.0;
    let scale = lerp(more(step.from_scale), more(step.to_scale));
    let base = center(region);
    let (from, to) = (
        step.from_focus.unwrap_or(base),
        step.to_focus.unwrap_or(base),
    );
    let far = |at: f32, base: f32| base + (at - base) * 3.0;
    let middle = egui::pos2(
        far(lerp(from.x, to.x), base.x),
        far(lerp(from.y, to.y), base.y),
    );
    // In the shape of the card.
    let size = strip.size();
    let wide = (CARD / (size.x / size.y)).min(1.0);
    let whole = egui::vec2(wide, (1.0 / (CARD / (size.x / size.y))).min(1.0)) / scale;
    let low = (whole / 2.0).to_pos2();
    let high = egui::pos2(1.0, 1.0) - whole / 2.0;
    egui::Rect::from_center_size(middle.clamp(low, high), whole)
}

/// The width of a small card's picture over its height.
const CARD: f32 = kit::TILE;

pub(super) fn movement(
    ui: &mut Ui,
    state: &mut Inspector,
    scene: &Scene,
    kind: TrackKind,
    item: &mut Item,
) -> bool {
    let own = item.clip().and_then(|clip| Footage::of(scene, item, clip));
    let strip = own.and_then(|own| state.pictures.footage(own.whole()));
    let Some(clip) = item.clip_mut() else {
        return false;
    };
    let region = crop::window(scene.project, kind, clip);
    let still = own_still(scene.project, clip);
    let open = still || clip.ken_burns.is_some();
    section(ui, "Camera", open, |ui| {
        let all = moves(region);
        let now = all
            .iter()
            .position(|(_, _, value)| *value == clip.ken_burns);
        let mut chosen = None;
        kit::tiles(ui, all.len(), |ui, index| {
            let (name, icon, step) = &all[index];
            let card = kit::Card::new(name)
                .selected(now == Some(index))
                .without_plus();
            let card = card.show(ui, |ui, rect| {
                let over = ui.rect_contains_pointer(rect);
                if let (Some(strip), Some(step)) = (&strip, step) {
                    strip.view(ui, rect, view(ui, strip, region, step, over));
                    ui.painter()
                        .circle_filled(rect.center(), 12.0, theme::IMAGE_BADGE);
                }
                let ink = if step.is_some() {
                    egui::Color32::WHITE
                } else {
                    theme::TEXT_MUTED
                };
                icon.size(16.0).paint(ui.painter(), rect.center(), ink);
            });
            if card.card.clicked() {
                chosen = Some(index);
            }
        });
        let mut changed = false;
        if let Some((_, _, step)) = chosen.and_then(|index| all.into_iter().nth(index)) {
            changed = clip.ken_burns != step;
            clip.ken_burns = step;
        }
        changed | own_move(ui, clip)
    })
}

/// A picture, which stands still without a move.
fn own_still(project: &Project, clip: &Clip) -> bool {
    let asset = project.asset(&clip.asset);
    asset.is_some_and(|asset| asset.kind == AssetKind::Image)
}

/// The move in numbers.
fn own_move(ui: &mut Ui, clip: &mut Clip) -> bool {
    let base = clip.focus.unwrap_or(Point::CENTER);
    let Some(kb) = &mut clip.ken_burns else {
        return false;
    };
    let mut turn = false;
    let back = |ui: &mut Ui| {
        let icon = Icon::ARROWS_HORIZONTAL;
        turn = ui.add(kit::icon_button(icon, "Other way")).clicked();
    };
    let changed = kit::section(ui, "Move", false, back, |ui| {
        let scales = 1.0..=4.0;
        let unit = Unit::PERCENT;
        let mut edit = slider(ui, "From", &mut kb.from_scale, scales.clone(), unit, 1.0);
        edit |= slider(ui, "To", &mut kb.to_scale, scales, unit, 1.12);
        edit |= toggle(ui, "Smooth", &mut kb.smooth);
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

/// Zooms in at the playhead, and the ones there are.
pub(super) fn zooms(ui: &mut Ui, state: &mut Inspector, scene: &Scene, item: &mut Item) -> bool {
    let (start, duration) = (item.start, item.duration);
    let inside = item.contains(scene.playhead);
    let at = scene.local(item);
    let Some(clip) = item.clip_mut() else {
        return false;
    };
    let zooms = &mut clip.zooms;
    section(ui, "Zoom", !zooms.is_empty(), |ui| {
        let mut changed = false;
        let mut remove = None;
        for (index, zoom) in zooms.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                let away = |ui: &mut Ui| {
                    if ui.add(kit::icon_button(Icon::TRASH, "Remove")).clicked() {
                        remove = Some(index);
                    }
                };
                let title = format!("At {}", crate::timeline::fine_clock(start + zoom.at));
                let here = (zoom.at..zoom.at + zoom.duration).contains(&at);
                let edit = kit::section(ui, &title, here, away, |ui| {
                    let long = 0.05..=duration.max(0.05);
                    let ease = 0.0..=1.0_f64.min(duration);
                    slider(
                        ui,
                        "Closer",
                        &mut zoom.scale,
                        1.0..=4.0,
                        Unit::PERCENT,
                        CLOSER,
                    ) | drag(ui, "Starts at", &mut zoom.at, 0.0..=duration, 0.02, TIME)
                        | slider(ui, "Length", &mut zoom.duration, long, TIME, ZOOM_SECONDS)
                        | slider(ui, "Glide", &mut zoom.ease, ease, TIME, ZOOM_EASE)
                        | optional_rows(ui, "Aim", &mut zoom.focus, Point::CENTER, point)
                });
                changed |= edit.unwrap_or(false);
            });
        }
        if let Some(index) = remove {
            zooms.remove(index);
            changed = true;
        }
        let add = egui::Button::new((Icon::MAGNIFYING_GLASS_PLUS, "Zoom in here"));
        if ui.add_enabled(inside, add).clicked() {
            let zoom = zoom_here(at, duration);
            let to = start + zoom.at + zoom.duration;
            state.wish = Some(Wish::Play(start + zoom.at, to));
            zooms.push(zoom);
            zooms.sort_by(|a, b| a.at.total_cmp(&b.at));
            changed = true;
        }
        changed
    })
}

/// A zoom from `at` on, as long as the clip still goes.
fn zoom_here(at: f64, duration: f64) -> Zoom {
    let left = (duration - at).max(0.05);
    let duration = ZOOM_SECONDS.min(left);
    Zoom {
        at,
        duration,
        scale: CLOSER,
        focus: None,
        ease: ZOOM_EASE.min(duration / 2.0),
    }
}

/// How the clip takes over from the one before it, how long that takes, and the same on every
/// other cut.
pub(super) fn transition(
    ui: &mut Ui,
    state: &mut Inspector,
    scene: &Scene,
    item: &mut Item,
    ops: &mut Vec<Op>,
) -> bool {
    let project = scene.project;
    let fps = project.canvas.fps;
    let Some((t, _)) = project.find(&item.id) else {
        return false;
    };
    let track = &project.tracks[t];
    let was = item.clone();
    let Some(clip) = item.clip_mut() else {
        return false;
    };
    let main = track.kind == TrackKind::Main;
    let name = if main { "Transition" } else { "Entrance" };
    section(ui, name, clip.transition.is_some(), |ui| {
        let now = clip.transition.as_ref().map(|tr| tr.kind);
        let fits = |kind| now == Some(kind) || transition_limit(kind, track, &was).is_some();
        let kinds = TransitionKind::ALL
            .iter()
            .copied()
            .filter(|&kind| fits(kind));
        let all: Vec<_> = std::iter::once(None).chain(kinds.map(Some)).collect();
        if all.len() == 1 {
            ui.weak("Needs a clip before it");
            return false;
        }
        let mut chosen = None;
        kit::tiles(ui, all.len(), |ui, index| {
            let kind = all[index];
            let sample = kind.map(Sample::Transition);
            let name = kind.map_or("None", TransitionKind::label);
            if moves::tile(ui, state, name, kind == now, sample, &None) {
                chosen = Some(kind);
            }
        });
        let mut changed = false;
        if let Some(kind) = chosen.filter(|kind| *kind != now) {
            clip.transition = kind.map(|kind| {
                let limit = transition_limit(kind, track, &was).unwrap_or(was.duration);
                let duration = kind.usual_length(fps).min(limit);
                // The picture shows the cut it was chosen for.
                let from = (was.start - duration.max(0.5)).max(0.0);
                state.wish = Some(Wish::Play(from, was.start + duration + 0.3));
                Transition { kind, duration }
            });
            changed = true;
        }
        let Some(tr) = &mut clip.transition else {
            return changed;
        };
        if let Some(limit) = transition_limit(tr.kind, track, &was) {
            let least = 1.0 / fps;
            let usual = tr.kind.usual_length(fps).min(limit);
            let long = least..=limit.max(least);
            changed |= slider(ui, "Length", &mut tr.duration, long, TIME, usual);
            ui.horizontal(|ui| {
                if ui.button((Icon::PLAY, "Play")).clicked() {
                    request_play(ui.ctx(), (was.start - tr.duration.max(0.5)).max(0.0));
                }
                if main && ui.button((Icon::STACK, "On every cut")).clicked() {
                    ops.extend(every_cut(project, Some(tr)).ops);
                }
            });
        } else {
            ui.weak("Needs a clip before it");
        }
        changed
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zoom_starts_at_the_playhead_and_ends_with_the_clip() {
        for (at, duration, long) in [(0.0, 6.0, 1.5), (2.0, 6.0, 1.5), (5.5, 6.0, 0.5)] {
            let zoom = zoom_here(at, duration);
            assert_eq!(zoom.at, at);
            assert!((zoom.duration - long).abs() < 1e-9, "{zoom:?}");
            assert!(zoom.at + zoom.duration <= duration + 1e-9 && zoom.ease * 2.0 <= long);
        }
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
