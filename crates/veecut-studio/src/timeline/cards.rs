//! Cards of the browser on their way to the timeline: a line or a block shows where one lands, and
//! letting go there adds it, one step to undo.

use eframe::egui::{self, Pos2, Stroke};
use veecut_engine::{
    ops::{self, Op},
    project::*,
};

use super::{
    Geometry, Timeline, box_of, draw,
    edit::{self, landing, nearest_cut, takes},
    format_clock, preset_text,
    rows::{Aim, TOP, row_height},
    snap_time,
};
use crate::theme::{ACCENT, BAD};

/// An edit of the project as it is when something is let go, from the second and the track that is
/// at. Without a track the usual one.
type Landed = Box<dyn Fn(&Project, f64, Option<&str>) -> Vec<Op> + Send + Sync>;

/// Something from the browser on its way to the timeline, which shows where it will land and what
/// letting go does. A file's payload is its asset's id; a transition's is its [`TransitionKind`],
/// which lands on a cut.
pub(crate) struct Dragged {
    /// What the hover says.
    pub name: String,
    /// The kind of track it goes on.
    pub onto: TrackKind,
    /// The one track it goes on, also when that is full or not there yet.
    pub home: Option<&'static str>,
    /// How long it will be, to find it a track with room.
    pub seconds: f64,
    pub ops: Landed,
}

impl Dragged {
    /// A text preset with placeholder words.
    fn preset(preset: TextPreset) -> Self {
        Self {
            name: preset.label().to_owned(),
            onto: TrackKind::Text,
            home: None,
            seconds: 3.0,
            ops: Box::new(move |_, at, track| {
                let mut op = preset_text(preset, at);
                if let Op::AddText { track: to, .. } = &mut op {
                    *to = track.map(str::to_owned);
                }
                vec![op]
            }),
        }
    }

    /// A file of the project, on the kind of track it is held over when that takes it.
    fn file(project: &Project, asset: &Asset, aim: Aim) -> Option<Self> {
        if asset.kind == AssetKind::Lut {
            return None;
        }
        let over = match aim {
            Aim::Row(index) => Some(project.tracks[index].kind),
            Aim::Above | Aim::Below => None,
        };
        let onto = match (asset.kind, over) {
            (AssetKind::Audio, _) => TrackKind::Audio,
            (_, Some(kind)) if kind.is_visual() && takes(kind, asset.kind) => kind,
            // The first clip of an edit is the video itself.
            _ if project.main().items.is_empty() => TrackKind::Main,
            (_, Some(TrackKind::Text | TrackKind::Captions)) => TrackKind::Overlay,
            _ if aim == Aim::Above => TrackKind::Overlay,
            _ => TrackKind::Main,
        };
        let id = asset.id.clone();
        Some(Self {
            name: asset
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            onto,
            home: None,
            seconds: match asset.kind {
                AssetKind::Image => 3.0,
                _ => asset.duration,
            },
            ops: Box::new(move |_, at, track| {
                vec![Op::AddClip {
                    asset: id.clone(),
                    track: track.map(str::to_owned),
                    start: Some(at),
                    index: None,
                    src_in: 0.0,
                    duration: None,
                    frame: None,
                    volume: None,
                    duck: None,
                }]
            }),
        })
    }
}

impl Timeline {
    /// Shows where the card in the air would land, and adds it when it is let go.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn cards(
        &mut self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        project: &Project,
        g: &Geometry,
        pos: Option<Pos2>,
        playhead: f64,
        changes: &mut Vec<Op>,
    ) {
        use egui::DragAndDrop as Air;
        let ctx = ui.ctx();
        let Some(pos) = pos.filter(|_| Air::has_any_payload(ctx)) else {
            return;
        };
        let let_go = ui.input(|i| i.pointer.any_released());
        let hint = |text: String| draw::hint(painter, g.board(), pos, text);
        if let Some(kind) = Air::payload::<TransitionKind>(ctx) {
            let Some(item) = nearest_cut(project, g.time(pos.x)) else {
                hint("Needs two clips".into());
                return;
            };
            let mut made = Vec::new();
            let selected = self.cut.take();
            let fits =
                !project.main().locked && self.put_on_cut(project, &item.id, *kind, &mut made);
            let color = if fits { ACCENT } else { BAD };
            draw::guide(painter, g.x(item.start), 3.0, color);
            hint(if fits {
                format!("{} at {}", kind.label(), format_clock(item.start))
            } else {
                "No room on this cut".into()
            });
            if let_go && fits {
                changes.extend(made);
                self.last_transition = *kind;
            } else {
                self.cut = selected;
            }
            if let_go {
                Air::take_payload::<TransitionKind>(ctx);
            }
            return;
        }
        let aim = self.rows.at(pos.y - g.first);
        if let Some(card) = Air::payload::<Dragged>(ctx) {
            self.card(
                ui, painter, project, g, pos, playhead, &card, aim, let_go, changes,
            );
            if let_go {
                Air::take_payload::<Dragged>(ctx);
            }
        } else if let Some(preset) = Air::payload::<TextPreset>(ctx) {
            let card = Dragged::preset(*preset);
            self.card(
                ui, painter, project, g, pos, playhead, &card, aim, let_go, changes,
            );
            if let_go {
                Air::take_payload::<TextPreset>(ctx);
            }
        } else if let Some(id) = Air::payload::<String>(ctx) {
            let asset = project.asset(id.as_str());
            match asset.and_then(|asset| Dragged::file(project, asset, aim)) {
                Some(card) => {
                    self.card(
                        ui, painter, project, g, pos, playhead, &card, aim, let_go, changes,
                    );
                }
                None => {
                    ui.set_cursor_icon(egui::CursorIcon::NotAllowed);
                    hint("Not on the timeline".into());
                }
            }
            if let_go {
                Air::take_payload::<String>(ctx);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn card(
        &mut self,
        ui: &egui::Ui,
        painter: &egui::Painter,
        project: &Project,
        g: &Geometry,
        pos: Pos2,
        playhead: f64,
        card: &Dragged,
        aim: Aim,
        let_go: bool,
        changes: &mut Vec<Op>,
    ) {
        let raw = g.time(pos.x).min(project.duration());
        let row_top = |index: usize| g.first + self.rows.get(index).map_or(0.0, |row| row.top);
        if card.onto == TrackKind::Main {
            let main = project.main();
            if main.locked {
                ui.set_cursor_icon(egui::CursorIcon::NotAllowed);
                draw::hint(painter, g.board(), pos, "The main video is locked".into());
                return;
            }
            // The line shows where the clip will start, which is the next cut, not the pointer.
            let at = landing(main, raw);
            let height = row_height(TrackKind::Main);
            let block = box_of(at, at + card.seconds, row_top(0), height, g);
            draw::place(painter, block);
            draw::guide(painter, g.x(at), 2.0, ACCENT);
            let text = format!("{} at {}", card.name, format_clock(at));
            draw::hint(painter, g.board(), pos, text);
            if let_go {
                changes.extend((card.ops)(project, at, Some(&main.id)));
                self.added = true;
            }
            return;
        }
        let targets: Vec<f64> = if self.snapping {
            let clips = project.main().items.iter().flat_map(|i| [i.start, i.end()]);
            clips.chain([0.0, playhead]).collect()
        } else {
            Vec::new()
        };
        let at = snap_time(raw, targets.into_iter(), g.pps).unwrap_or(raw);
        let span = (at, at + card.seconds);
        let (add, track) = if let Some(home) = card.home {
            (Vec::new(), home.to_owned())
        } else {
            let over = match aim {
                Aim::Row(index) if project.tracks[index].kind == card.onto => Some(index),
                _ => None,
            };
            let prefer = over.or_else(|| project.track_of_kind(card.onto));
            edit::room_for(project, card.onto, prefer, span)
        };
        let row = project
            .track_index(&track)
            .and_then(|index| self.rows.get(index));
        let height = row_height(card.onto);
        let (top, height) = match row.filter(|row| row.height() > 0.0) {
            Some(row) => (g.first + row.top, row.item_height),
            // Its track shows once something is on it.
            None if card.onto == TrackKind::Audio => (g.first + self.rows.height(), height),
            None => (g.first - TOP - height * 0.4, height),
        };
        let block = box_of(span.0, span.1, top, height, g);
        draw::place(&painter.with_clip_rect(g.board()), block);
        painter.vline(g.x(at), g.tracks.y_range(), Stroke::new(1.0, ACCENT));
        let text = format!("{} at {}", card.name, format_clock(at));
        draw::hint(painter, g.board(), pos, text);
        if let_go {
            // The card sees the track that was made for it.
            let mut with_track = project.clone();
            let made = match ops::apply_all(&mut with_track, &add) {
                Ok(_) => (card.ops)(&with_track, at, Some(&track)),
                Err(_) => Vec::new(),
            };
            if !made.is_empty() {
                changes.extend(add);
                changes.extend(made);
                self.added = true;
            }
        }
    }
}
