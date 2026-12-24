//! What a request did, side by side: the edit before it and after it at the same moment of the
//! footage, one change after the other. Nothing here changes the project.
use std::sync::Arc;

use super::*;
use crate::{
    changes::{self, Side},
    icons::Icon,
    kit,
    timeline::fine_clock,
};

/// The two edits and what is different, read once on the worker.
struct Edits {
    before: Project,
    after: Project,
    side: Side,
    /// The last moment of either edit, on the footage of the first.
    end: f64,
}

impl Edits {
    fn load(before: &Path, after: &Path, dir: &Path) -> Result<Self> {
        let before = Project::load(before).context("Could not open the edit before this")?;
        let after = Project::load(after).context("Could not open the edit after this")?;
        let side = changes::side_by_side(&before, &after, dir);
        let end = before.duration().max(side.back.follow(after.duration()));
        Ok(Self {
            before,
            after,
            side,
            end,
        })
    }

    /// Where the second edit plays what the first plays at `at`.
    fn after(&self, at: f64) -> f64 {
        self.side.there.follow(at)
    }

    fn is_gone(&self, at: f64) -> bool {
        self.side.gone.iter().any(|gap| gap.0 <= at && at < gap.1)
    }
}

struct Frame {
    at: f64,
    /// None past the end of its edit.
    picture: Option<egui::TextureHandle>,
}

impl Frame {
    fn render(project: &Project, dir: &Path, at: f64, ctx: &egui::Context) -> Result<Self> {
        // Never hold the last frame of a shortened edit next to a later frame of the original.
        if at >= project.duration() {
            return Ok(Self { at, picture: None });
        }
        let at = playback::paused_frame_time(project, at);
        let [width, height] = playback::preview_size(&project.canvas, 640);
        let frame = render::render_frame(project, dir, at, width, height)?;
        Ok(Self {
            at,
            picture: Some(ctx.load_texture(
                "compare",
                pixmap_image(&frame),
                egui::TextureOptions::LINEAR,
            )),
        })
    }

    fn show(&self, ui: &mut egui::Ui, label: &str, gone: bool, height: f32) {
        ui.horizontal(|ui| {
            ui.strong(label);
            if self.picture.is_some() {
                ui.weak(fine_clock(self.at));
            }
            if gone {
                ui.colored_label(theme::BAD, "Cut out");
            }
        });
        let size = egui::vec2(ui.available_width(), height);
        let (area, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        ui.painter().rect_filled(area, 6.0, theme::BG_APP);
        if let Some(picture) = &self.picture {
            paint_texture(ui, area, picture);
        } else {
            ui.painter().text(
                area.center(),
                egui::Align2::CENTER_CENTER,
                "The video is over here",
                egui::TextStyle::Body.resolve(ui.style()),
                theme::TEXT_MUTED,
            );
        }
    }
}

enum Reply {
    Edits(Result<Arc<Edits>>),
    Pair(Result<[Frame; 2]>),
}

pub(super) struct Comparison {
    note: String,
    /// On the footage of the first edit.
    at: f64,
    requested: Option<f64>,
    request: mpsc::Sender<(f64, egui::Context)>,
    replies: mpsc::Receiver<Reply>,
    edits: Option<Arc<Edits>>,
    frames: Option<[Frame; 2]>,
    failed: Option<anyhow::Error>,
    loading: bool,
}

impl Comparison {
    pub(super) fn new(note: &notes::Note, dir: &Path) -> Self {
        let (before, after) = (note.before(dir), note.after(dir));
        let dir = dir.to_owned();
        let (request, requests) = mpsc::channel::<(f64, egui::Context)>();
        let (send, replies) = mpsc::channel();
        thread::spawn(move || {
            // The edits do not change while this is open. Their relative media paths start in the
            // project folder, not the hidden folder containing the JSON.
            let edits = match Edits::load(&before, &after, &dir).map(Arc::new) {
                Ok(edits) => edits,
                Err(error) => {
                    let _ = send.send(Reply::Edits(Err(error)));
                    crate::wake();
                    return;
                }
            };
            if send.send(Reply::Edits(Ok(Arc::clone(&edits)))).is_err() {
                return;
            }
            crate::wake();
            while let Ok((at, ctx)) = requests.recv() {
                let pair = || -> Result<_> {
                    Ok([
                        Frame::render(&edits.before, &dir, at, &ctx)?,
                        Frame::render(&edits.after, &dir, edits.after(at), &ctx)?,
                    ])
                };
                let pair = pair().context("Could not draw the pictures");
                if send.send(Reply::Pair(pair)).is_err() {
                    break;
                }
                crate::wake();
            }
        });
        Self {
            note: note.marker.note.clone(),
            at: note.marker.at.max(0.0),
            requested: None,
            request,
            replies,
            edits: None,
            frames: None,
            failed: None,
            loading: false,
        }
    }

    pub(super) fn ready(&self) -> bool {
        self.failed.is_some() || self.frames.is_some() && !self.loading
    }

    /// At most one pair in flight. Scrubbing replaces the next requested time, never a queue.
    fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(reply) = self.replies.try_recv() {
            match reply {
                Reply::Edits(Ok(edits)) => {
                    if let Some(first) = edits.side.stops.first() {
                        self.at = first.at;
                    }
                    self.edits = Some(edits);
                }
                Reply::Pair(Ok(pair)) => {
                    self.loading = false;
                    self.frames = Some(pair);
                }
                Reply::Edits(Err(error)) | Reply::Pair(Err(error)) => {
                    self.loading = false;
                    self.failed = Some(error);
                }
            }
        }
        if self.edits.is_some()
            && self.failed.is_none()
            && !self.loading
            && self.requested != Some(self.at)
        {
            self.requested = Some(self.at);
            self.loading = self.request.send((self.at, ctx.clone())).is_ok();
        }
    }

    pub(super) fn show(&mut self, ctx: &egui::Context) -> bool {
        self.poll(ctx);
        let window = ctx.content_rect();
        let width = (window.width() - 72.0).clamp(240.0, 920.0);
        let dialog = kit::dialog(ctx, "Before and after", width, |ui| {
            let note = egui::RichText::new(&self.note).color(theme::TEXT_MUTED);
            ui.add(egui::Label::new(note).truncate());
            ui.add_space(6.0);
            if let Some(error) = &self.failed {
                ui.colored_label(theme::BAD, format!("{error}."));
                ui.collapsing("Details", |ui| ui.label(format!("{error:#}")));
                return;
            }
            let Some(edits) = self.edits.clone() else {
                theme::busy(ui);
                return;
            };
            self.stops_ui(ui, &edits.side.stops);
            let height = (window.height() - 300.0).clamp(80.0, 520.0);
            let gone = edits.is_gone(self.at);
            match &self.frames {
                Some([before, after]) => ui.columns(2, |sides| {
                    before.show(&mut sides[0], "Before", gone, height);
                    after.show(&mut sides[1], "After", false, height);
                }),
                None => {
                    ui.allocate_space(egui::vec2(ui.available_width(), height + 22.0));
                }
            }
            ui.add_space(8.0);
            self.lanes_ui(ui, &edits);
        });
        dialog.close
    }

    /// "Change 3 of 14", what it is, and the way to the ones beside it.
    fn stops_ui(&mut self, ui: &mut egui::Ui, stops: &[changes::Stop]) {
        if stops.is_empty() {
            return;
        }
        // The last one at or before the picture.
        let now = stops.iter().rposition(|stop| stop.at <= self.at + 1e-6);
        ui.horizontal(|ui| {
            let back = ui.add_enabled(
                now.is_some_and(|now| now > 0 || stops[0].at < self.at - 1e-6),
                kit::icon_button(Icon::CARET_LEFT, "Previous change"),
            );
            if back.clicked()
                && let Some(now) = now
            {
                let on_it = (stops[now].at - self.at).abs() < 1e-6;
                self.at = stops[now - usize::from(on_it && now > 0)].at;
            }
            let next = now.map_or(0, |now| now + 1);
            let forward = ui.add_enabled(
                next < stops.len(),
                kit::icon_button(Icon::CARET_RIGHT, "Next change"),
            );
            if forward.clicked() {
                self.at = stops[next].at;
            }
            if let Some(now) = now {
                ui.strong(format!("Change {} of {}", now + 1, stops.len()));
                ui.add(egui::Label::new(&stops[now].what).truncate());
            } else {
                ui.strong(crate::changes::count(stops.len(), "change"));
            }
        });
        ui.add_space(4.0);
    }

    /// Both edits as rows of clips on one ruler: what was cut is a hole in the second.
    fn lanes_ui(&mut self, ui: &mut egui::Ui, edits: &Edits) {
        const LANE: f32 = 18.0;
        const NAME: f32 = 52.0;
        let size = egui::vec2(ui.available_width(), 2.0 * LANE + 6.0);
        let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
        response
            .widget_info(|| egui::WidgetInfo::slider(true, self.at, "Where to look in both edits"));
        let lanes = rect.with_min_x(rect.left() + NAME);
        let end = edits.end.max(0.1);
        let x = |at: f64| lanes.left() + (at / end) as f32 * lanes.width();
        if let Some(pointer) = response.interact_pointer_pos() {
            let part = ((pointer.x - lanes.left()) / lanes.width()).clamp(0.0, 1.0);
            self.at = f64::from(part) * end;
        }
        let painter = ui.painter();
        let small = egui::TextStyle::Small.resolve(ui.style());
        for (row, name) in ["Before", "After"].into_iter().enumerate() {
            let top = rect.top() + row as f32 * (LANE + 6.0);
            painter.text(
                egui::pos2(rect.left(), top + LANE / 2.0),
                egui::Align2::LEFT_CENTER,
                name,
                small.clone(),
                theme::TEXT_MUTED,
            );
            let block = |from: f64, to: f64, color| {
                let area = egui::Rect::from_min_max(
                    egui::pos2(x(from), top),
                    egui::pos2((x(to) - 1.0).max(x(from) + 1.0), top + LANE),
                );
                painter.rect_filled(area, 3.0, color);
            };
            if row == 0 {
                for item in &edits.before.main().items {
                    block(item.start, item.end(), theme::LINE_STRONG);
                }
                for &(from, to) in &edits.side.gone {
                    block(from, to, theme::BAD.gamma_multiply(0.7));
                }
            } else {
                for item in &edits.after.main().items {
                    // From its middle: at its edges the footage may belong to a neighbour.
                    let middle = item.start + item.duration / 2.0;
                    let from = edits.side.back.follow(middle) - item.duration / 2.0;
                    block(from.max(0.0), from + item.duration, theme::LINE_STRONG);
                }
            }
        }
        for stop in &edits.side.stops {
            let at = egui::pos2(x(stop.at), rect.top() + LANE + 3.0);
            painter.circle_filled(at, 2.5, theme::ACCENT);
        }
        painter.vline(
            x(self.at),
            rect.y_range(),
            egui::Stroke::new(1.5, theme::HOT),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Three seconds of title, then a cut in the middle of the second of three clips.
    fn cut() -> (tempfile::TempDir, Comparison) {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let mut project = Project::new("Note", VideoKind::default(), Canvas::square());
        project.assets.push(Asset {
            id: "talk".into(),
            path: "missing.mp4".into(),
            kind: AssetKind::Video,
            role: AssetRole::Source,
            duration: 60.0,
            width: 64,
            height: 64,
            fps: 30.0,
            has_audio: false,
        });
        for n in 0..3 {
            let mut clip = Clip::new("talk", 4.0 * f64::from(n));
            clip.opacity = 0.0;
            let item = Item::new(
                format!("c{n}"),
                4.0 * f64::from(n),
                4.0,
                ItemBody::Clip(clip),
            );
            project.main_mut().items.push(item);
        }
        let mut notes = Notes::default();
        let request = notes::Request {
            words: "Cut the pause".into(),
            typed: true,
            ..Default::default()
        };
        let id = notes
            .enqueue(dir, &project, request, &Draft::default())
            .unwrap();
        let note = notes.get(id).unwrap();
        project.save(&note.before(dir)).unwrap();
        ops::apply(&mut project, &Op::CutRange { from: 5.0, to: 7.0 }).unwrap();
        project.save(&note.after(dir)).unwrap();
        // The open project may be another edit by now.
        Project::new("Other edit", VideoKind::default(), Canvas::vertical())
            .save(&dir.join(PROJECT_FILE))
            .unwrap();
        let mut view = Comparison::new(note, dir);
        let start = Instant::now();
        while view.edits.is_none() {
            assert!(start.elapsed() < Duration::from_secs(10));
            view.poll(&egui::Context::default());
        }
        (tmp, view)
    }

    #[test]
    fn both_sides_show_the_same_moment_of_the_footage_after_a_cut() {
        let (_tmp, view) = cut();
        let edits = view.edits.as_ref().unwrap();
        // It opens on the cut: what went at the left, where it closed at the right.
        let shown = [view.at, edits.after(view.at)].map(|at| (at * 100.0).round() / 100.0);
        assert_eq!(shown, [6.0, 5.0]);
        assert!(edits.is_gone(view.at));
        // The third clip starts at 8 seconds before, and at 6 after.
        for (before, after) in [(1.0, 1.0), (4.5, 4.5), (7.5, 5.5), (8.0, 6.0), (11.0, 9.0)] {
            assert!((edits.after(before) - after).abs() < 1e-6, "{before}");
            assert!((edits.side.back.follow(after) - before).abs() < 1e-6);
            assert!(!edits.is_gone(before));
        }
        assert_eq!((edits.end, edits.after.duration()), (12.0, 10.0));
    }

    #[test]
    fn a_shorter_edit_is_over_before_the_other_one() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = Project::new("Cut", VideoKind::default(), Canvas::landscape());
        ops::apply(
            &mut project,
            &crate::timeline::preset_text(TextPreset::Hook, 0.0),
        )
        .unwrap();
        let ctx = egui::Context::default();
        let frame = Frame::render(&project, dir.path(), 2.999, &ctx).unwrap();
        assert!(frame.at < 3.0 && frame.picture.is_some());
        let end = Frame::render(&project, dir.path(), 3.0, &ctx).unwrap();
        assert!(end.picture.is_none());
    }
}
