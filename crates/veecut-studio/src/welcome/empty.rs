//! An edit with nothing in it: where the picture will be is a place to drop videos on.

use super::*;
use crate::app::{MEDIA_EXTENSIONS, browse::media::Done};

/// The size of it, where there is room.
const ZONE: egui::Vec2 = egui::vec2(480.0, 270.0);
/// What the words and the buttons under the drawing take.
const BELOW: f32 = 116.0;

impl Studio {
    /// The first step of an edit, in `room`: drop videos, choose them, or begin with the sample.
    pub(in crate::app) fn empty_stage(&mut self, ui: &mut egui::Ui, room: egui::Rect) {
        let Some(doc) = &self.document else { return };
        // Files that came in by the left card, and not on the timeline yet.
        let waiting = browse::media::in_order(&doc.project, &doc.project.assets);
        let zone = egui::Rect::from_center_size(room.center(), ZONE.min(room.size()));
        let over = super::super::drops::files_hovering(ui);
        let edge = if over {
            theme::ACCENT
        } else {
            theme::LINE_STRONG
        };
        ui.painter().rect_filled(zone, 14, theme::BG_RAISED);
        ui.painter().rect_stroke(
            zone,
            14,
            egui::Stroke::new(1.5, edge),
            egui::StrokeKind::Inside,
        );
        let tall = (zone.height() - BELOW - 32.0).min(112.0);
        let column = egui::UiBuilder::new()
            .max_rect(zone.shrink(8.0))
            .layout(egui::Layout::top_down(egui::Align::Center));
        let ui = &mut ui.new_child(column);
        ui.spacing_mut().item_spacing.y = 8.0;
        if tall >= 40.0 {
            ui.add_space((zone.height() - BELOW - tall) / 2.0 - 8.0);
            let picture = egui::vec2(tall * 1.6, tall);
            let (rect, _) = ui.allocate_exact_size(picture, egui::Sense::hover());
            kinds::paint(ui, rect, VideoKind::Vlog);
        } else {
            ui.add_space(((zone.height() - BELOW) / 2.0 - 8.0).max(0.0));
        }
        let busy = self.drops.importing() || self.browse.job.is_some();
        let title = |words: &str| egui::RichText::new(words).text_style(theme::title());
        if busy {
            ui.label(title("Adding your videos"));
            theme::busy(ui);
            return;
        }
        if !waiting.is_empty() {
            ui.label(title("Your files are ready"));
            if ui.add(kit::primary("Put them in the video")).clicked() {
                self.apply(waiting);
            }
            return;
        }
        ui.label(title("Drop your videos here"));
        ui.add_space(4.0);
        let import = kit::primary((Icon::PLUS, "Import")).min_size(egui::vec2(120.0, 34.0));
        let import = ui.add(import).clicked();
        let sample = ui.add(kit::quiet((Icon::PLAY, "Try the sample")));
        if import
            && let Some(files) = rfd::FileDialog::new()
                .add_filter("Videos, pictures and sounds", MEDIA_EXTENSIONS)
                .pick_files()
        {
            self.add_first(ui.ctx(), files);
        }
        if sample.clicked() {
            let workspace = self.workspace.clone();
            self.run_file_job(ui.ctx(), None, move || {
                let sample = recipes::sample::install(&workspace, &mut |_| {});
                let sample =
                    sample.map_err(|error| format!("Could not make the sample: {error:#}"))?;
                Ok(Done::First(vec![sample]))
            });
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::app::tests::Rig;
    use crate::testing;

    fn until(rig: &mut Rig, what: &str, done: impl Fn(&Studio) -> bool) {
        let start = Instant::now();
        while !done(&rig.studio) {
            assert!(start.elapsed() < Duration::from_secs(40), "{what}");
            rig.frame(vec![]);
        }
        rig.frame(vec![]);
    }

    fn lengths(rig: &Rig) -> Vec<f64> {
        let items = rig.project().main().items.iter();
        items.map(|item| item.duration.round()).collect()
    }

    #[test]
    fn the_first_files_become_the_video_in_order_and_one_undo_empties_it() {
        let name = "the_first_files_become_the_video_in_order_and_one_undo_empties_it";
        if !testing::with_ffmpeg(module_path!(), name, &[]) {
            return;
        }
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let ws = Workspace::init(&home.join("videos")).unwrap();
        let (dir, _) = ws
            .create_project("Empty", VideoKind::default(), Canvas::vertical())
            .unwrap();
        let film = |name: &str, seconds: u32| {
            let file = home.join(name);
            let mut cmd = media::ffmpeg_command().unwrap();
            let input = format!("testsrc=s=64x36:r=10:d={seconds}");
            cmd.args(["-y", "-f", "lavfi", "-i", &input, "-c:v", "mpeg4"]);
            media::run(cmd.arg(&file)).unwrap();
            file
        };
        let files = vec![film("b.mp4", 3), film("a.mp4", 1), film("c.mp4", 2)];
        let mut rig = Rig::on(dir.join(PROJECT_FILE));
        rig.frame(vec![]);
        // One way in, not three of the same, and no settings for a video that is not there.
        let ways = rig.parts.iter().filter(|part| part.name == "Import");
        assert_eq!(ways.count(), 1);
        assert!(rig.sees("Try the sample") && rig.sees("Shape"));
        assert!(!rig.sees("Canvas") && !rig.sees("Clean up voices"));

        rig.hold(files.clone());
        until(&mut rig, "the drop", |s| !s.drops.importing());
        assert_eq!(rig.studio.notices.first_error(), None);
        assert_eq!(lengths(&rig), [3.0, 1.0, 2.0], "as they were dropped");
        assert!(!rig.sees("Try the sample") && rig.sees("Canvas"));
        rig.studio.undo(false);
        rig.frame(vec![]);
        assert!(lengths(&rig).is_empty() && rig.sees("Try the sample"));

        // Files that are only in Files are one press from being the video.
        rig.studio.undo(true);
        rig.frame(vec![]);
        let clips = rig.project().main().items.iter();
        let away: Vec<Op> = clips
            .map(|item| Op::Delete {
                item: item.id.clone(),
            })
            .collect();
        rig.studio.apply(away);
        rig.frame(vec![]);
        assert!(lengths(&rig).is_empty());
        rig.click("Put them in the video", false);
        assert_eq!(lengths(&rig), [3.0, 1.0, 2.0]);
    }
}
