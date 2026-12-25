//! The start of each row: what the track is, and whether it is locked, seen and heard. They stay
//! at the left while the tracks scroll.

use eframe::egui::{self, Pos2, Rect, Stroke, StrokeKind, Vec2, pos2};
use veecut_engine::{ops::Op, project::*};

use super::{
    Geometry, Timeline,
    rows::{LOOK_LANE, ordered_tracks},
};
use crate::{
    icons::{self, Icon},
    kit,
    theme::{self, ACCENT, TEXT_MUTED, WARN},
};

pub(super) const GUTTER: f32 = 100.0;

/// A picture for the track, and what it is in a word or two.
fn kind(track: &Track) -> (Icon, &'static str) {
    match track.kind {
        TrackKind::Main => (Icon::FILM_STRIP, "Main video"),
        TrackKind::Overlay => (Icon::STACK, "Over the video"),
        TrackKind::Text => (Icon::TEXT_T, "Text"),
        TrackKind::Captions => (Icon::CLOSED_CAPTIONING, "Captions"),
        TrackKind::Audio if track.id.contains("voice") => (Icon::MICROPHONE, "Voice"),
        TrackKind::Audio if track.id.contains("sfx") => (Icon::WAVEFORM, "Sounds"),
        TrackKind::Audio => (Icon::MUSIC_NOTES, "Music"),
    }
}

/// The switches of a track: the field of the project, whether it is set, its icon and what a
/// press does. Each kind of switch has a column of its own.
fn switches(track: &Track) -> [Option<(&'static str, bool, Icon, &'static str)>; 3] {
    let lock = if track.locked {
        ("locked", true, Icon::LOCK_SIMPLE, "Unlock")
    } else {
        ("locked", false, Icon::LOCK_SIMPLE_OPEN, "Lock")
    };
    let eye = if track.hidden {
        ("hidden", true, Icon::EYE_SLASH, "Show")
    } else {
        ("hidden", false, Icon::EYE, "Hide")
    };
    let speaker = if track.muted {
        ("muted", true, Icon::SPEAKER_SLASH, "Unmute")
    } else {
        ("muted", false, Icon::SPEAKER_HIGH, "Mute")
    };
    let heard =
        track.muted || (track.items.iter()).any(|item| item.clip().is_some_and(|clip| clip.heard));
    match track.kind {
        TrackKind::Main => [Some(lock), Some(eye), Some(speaker)],
        TrackKind::Overlay if heard => [Some(lock), Some(eye), Some(speaker)],
        TrackKind::Overlay | TrackKind::Text | TrackKind::Captions => [Some(lock), Some(eye), None],
        TrackKind::Audio => [Some(lock), Some(speaker), None],
    }
}

impl Timeline {
    /// The lock of a track somebody just tried to change lights up.
    pub(super) fn heads(
        &self,
        ui: &mut egui::Ui,
        project: &Project,
        g: &Geometry,
        ops: &mut Vec<Op>,
    ) {
        let refused = self.refused_at;
        for (index, track) in ordered_tracks(project) {
            let Some(layout) = self.rows.get(index).filter(|row| row.height() > 0.0) else {
                continue;
            };
            let seen = self.view(g, index);
            let column = seen.translate(egui::vec2(-GUTTER, 0.0));
            let column = column.with_max_x(g.tracks.left());
            if !column.is_positive() {
                continue;
            }
            let painter = ui
                .painter()
                .with_clip_rect(column.intersect(ui.clip_rect()));
            let height = if layout.base_height > 0.0 {
                layout.base_height
            } else {
                LOOK_LANE
            };
            let place = pos2(column.left(), g.first + layout.top);
            let row = Rect::from_min_size(place, Vec2::new(GUTTER, height));
            if !row.intersects(painter.clip_rect()) {
                continue;
            }
            let (icon, kind) = kind(track);
            let center = Pos2::new(row.left() + 13.0, row.center().y);
            icon.size(icons::TOOLBAR)
                .paint(&painter, center, TEXT_MUTED);
            ui.interact(
                Rect::from_center_size(center, Vec2::splat(24.0)).intersect(column),
                ui.make_persistent_id(("track", &track.id)),
                egui::Sense::hover(),
            )
            .on_hover_ui(|ui| {
                ui.label(&track.name);
                if !track.name.eq_ignore_ascii_case(kind) {
                    ui.weak(kind);
                }
            });
            for (n, switch) in switches(track).into_iter().enumerate() {
                let Some((field, on, icon, action)) = switch else {
                    continue;
                };
                let name = format!("{action} {}", track.name);
                let center = Pos2::new(row.left() + 38.0 + 24.0 * n as f32, row.center().y);
                let place = Rect::from_center_size(center, Vec2::splat(26.0));
                let cell = egui::UiBuilder::new()
                    .id_salt((&track.id, field))
                    .max_rect(place);
                let mut cell = ui.new_child(cell);
                cell.shrink_clip_rect(column);
                let icon = icon.tint(if on { WARN } else { TEXT_MUTED });
                if cell.put(place, kit::icon_button(icon, &name)).clicked() {
                    ops.push(Op::Set {
                        path: format!("/tracks/{index}/{field}"),
                        value: serde_json::Value::Bool(!on),
                    });
                }
                if field == "locked"
                    && let Some((_, since)) = refused.filter(|(track, _)| *track == index)
                {
                    let left = 1.0 - theme::glide(ui.ctx(), since, 1.2);
                    let ring = Stroke::new(2.0, ACCENT.gamma_multiply(left));
                    painter.rect_stroke(place, theme::RADIUS, ring, StrokeKind::Inside);
                }
            }
        }
    }
}
