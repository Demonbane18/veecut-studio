//! The engine's clip tools that make a new file: freeze, reverse, speed ramps, steady, the sound
//! on its own, and following the subject. One runs at a time, off the UI thread, with its progress
//! and Stop over the picture, and what it made is one step to undo. The toolbar and the inspector
//! both start them here: `self.use_tool(ClipTool::Reverse, id)`.
use std::sync::{
    Arc,
    atomic::{AtomicU32, Ordering},
};

use veecut_engine::{
    derive::{self, Curve, Made, Strength},
    generate::Stop,
};

use super::*;
use crate::{icons::Icon, kit};

/// How long a frozen picture stands, until somebody drags its end.
const FROZEN: f64 = 3.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ClipTool {
    /// Holds the frame at the playhead.
    Freeze,
    /// Backwards; a second time it plays forwards again.
    Reverse,
    /// None takes the ramp off.
    Ramp(Option<Curve>, Strength),
    /// None shows the clip as it was filmed.
    Steady(Option<Strength>),
    /// Puts the clip's sound on a track of its own.
    Sound,
    /// Keeps the crop on who or what moves.
    Follow,
}

impl ClipTool {
    fn doing(self) -> &'static str {
        match self {
            Self::Freeze => "Freezing",
            Self::Reverse => "Reversing",
            Self::Ramp(..) => "Changing speed",
            Self::Steady(_) => "Steadying",
            Self::Sound => "Taking out the sound",
            Self::Follow => "Following",
        }
    }

    /// Whether the tool can work on this item at all, to dim its button.
    pub(super) fn fits(self, project: &Project, id: &str) -> bool {
        let Some((t, i)) = project.find(id) else {
            return false;
        };
        let (track, item) = (&project.tracks[t], &project.tracks[t].items[i]);
        let Some(asset) = item.clip().and_then(|clip| project.asset(&clip.asset)) else {
            return false;
        };
        let video = asset.kind == AssetKind::Video && track.kind.is_visual();
        match self {
            Self::Freeze | Self::Steady(_) | Self::Follow => video,
            Self::Reverse | Self::Ramp(..) => video || asset.kind == AssetKind::Audio,
            Self::Sound => video && asset.has_audio,
        }
    }

    fn run(self, job: &mut derive::Job, project: &Project, item: &str, at: f64) -> Result<Made> {
        match self {
            Self::Freeze => derive::freeze(job, project, item, at, FROZEN),
            Self::Reverse => derive::reverse(job, project, item, true),
            Self::Ramp(curve, strength) => derive::ramp(job, project, item, curve, strength, false),
            Self::Steady(strength) => derive::steady(job, project, item, strength),
            Self::Sound => derive::sound(job, project, item),
            Self::Follow => derive::follow(job, project, item),
        }
    }
}

/// A tool at work.
struct Making {
    tool: ClipTool,
    item: String,
    at: f64,
    /// The project it started from, and which one that is of those opened so far.
    base: Project,
    epoch: u64,
    /// Hundredths.
    done: Arc<AtomicU32>,
    stop: Stop,
    rx: mpsc::Receiver<Result<Made, String>>,
}

impl Drop for Making {
    /// Closing the project ends the tool; it leaves no half-made file.
    fn drop(&mut self) {
        self.stop.stop();
    }
}

#[derive(Default)]
pub(super) struct ClipTools {
    making: Option<Making>,
}

impl Studio {
    /// Uses a tool on the clip `id`. Does nothing but say so while another one runs.
    pub(super) fn use_tool(&mut self, tool: ClipTool, id: String) {
        if let Some(making) = &self.clip_tools.making {
            let message = format!("{} is not done yet.", making.tool.doing());
            self.post_status(StatusKind::Warning, message);
            return;
        }
        if let Some(ctx) = self.context.clone() {
            self.apply(inspector::take_draft(&ctx));
        }
        self.start_making(tool, id, self.playhead);
    }

    /// The tool that runs and how far it is, 0 to 1.
    pub(super) fn making(&self) -> Option<(ClipTool, &str, f32)> {
        let making = self.clip_tools.making.as_ref()?;
        let done = making.done.load(Ordering::Relaxed) as f32 / 100.0;
        Some((making.tool, &making.item, done))
    }

    fn start_making(&mut self, tool: ClipTool, item: String, at: f64) {
        let Some(doc) = &self.document else { return };
        if let Some(field) = &doc.locked {
            self.notice(document::locked_message(field));
            return;
        }
        let base = doc.project.clone();
        let (ws, dir) = (self.workspace.clone(), doc.dir().to_owned());
        let (done, stop) = (Arc::new(AtomicU32::new(0)), Stop::default());
        let (tx, rx) = mpsc::channel();
        self.clip_tools.making = Some(Making {
            tool,
            item: item.clone(),
            at,
            base: base.clone(),
            epoch: self.epoch,
            done: done.clone(),
            stop: stop.clone(),
            rx,
        });
        thread::spawn(move || {
            let mut progress = |part: f64| {
                let hundredths = (part * 100.0) as u32;
                if done.swap(hundredths, Ordering::Relaxed) != hundredths {
                    crate::wake();
                }
            };
            let mut job = derive::Job {
                ws: &ws,
                dir: &dir,
                stop: &stop,
                progress: &mut progress,
            };
            let made = tool.run(&mut job, &base, &item, at);
            let _ = tx.send(made.map_err(|error| format!("{error:#}")));
            crate::wake();
        });
    }

    /// Shows the tool at work over the picture, and puts what it made on the timeline.
    pub(super) fn poll_clip_tools(&mut self, ctx: &egui::Context) {
        let Some(making) = &self.clip_tools.making else {
            return;
        };
        if making.epoch != self.epoch {
            self.clip_tools.making = None;
            return;
        }
        let result = match making.rx.try_recv() {
            Err(mpsc::TryRecvError::Empty) => {
                self.making_strip(ctx);
                return;
            }
            Err(mpsc::TryRecvError::Disconnected) => Err("It stopped unexpectedly.".to_owned()),
            Ok(result) => result,
        };
        let Some(making) = self.clip_tools.making.take() else {
            return;
        };
        match result {
            Err(error) if error == derive::STOPPED => {
                self.post_status(StatusKind::Status, "Stopped. Nothing changed.");
            }
            Err(error) => self.notice(error),
            Ok(made) => {
                let project = self.document.as_ref().map(|doc| &doc.project);
                if project != Some(&making.base) {
                    // Somebody went on editing. The file is there now, so once more is quick.
                    self.start_making(making.tool, making.item.clone(), making.at);
                    return;
                }
                let at = made.moved.start(self.playhead);
                if self.apply(derive::changes(&making.base, &made.project)) {
                    let here = |id: &&String| made.project.find(id).is_some();
                    self.selection = made.items.iter().find(here).cloned().into_iter().collect();
                    self.seek(at);
                }
                self.post_status(StatusKind::Success, format!("{}.", made.said));
            }
        }
    }

    fn making_strip(&self, ctx: &egui::Context) {
        let (Some((tool, _, done)), Some(player)) = (self.making(), self.drops.picture) else {
            return;
        };
        egui::Area::new(egui::Id::unique("clip tool"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::CENTER_TOP)
            .fixed_pos(player.center_top() + egui::vec2(0.0, 10.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(egui::Margin::symmetric(12, 6))
                    .show(ui, |ui| {
                        ui.set_width(240.0_f32.min(player.width() - 40.0));
                        ui.horizontal(|ui| {
                            let words = format!("{} {:.0}%", tool.doing(), done * 100.0);
                            ui.label(words);
                            let right = egui::Layout::right_to_left(egui::Align::Center);
                            ui.with_layout(right, |ui| {
                                if ui.add(kit::quiet((Icon::STOP, "Stop"))).clicked()
                                    && let Some(making) = &self.clip_tools.making
                                {
                                    making.stop.stop();
                                }
                            });
                        });
                        kit::progress(ui, Some(done));
                    });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::{super::tests::Rig, *};

    /// Six seconds of silence on the audio track, to work on without ffmpeg having to be there
    /// for a picture.
    fn studio(dir: &Path) -> Option<Rig> {
        veecut_engine::media::ffmpeg().ok()?;
        let ws = Workspace::init(dir).unwrap();
        let (folder, _) = ws
            .create_project("Tools", VideoKind::default(), Canvas::square())
            .unwrap();
        let clip = dir.join("inbox/clip.mp4");
        let made = std::process::Command::new(veecut_engine::media::ffmpeg().unwrap())
            .args(["-v", "error", "-f", "lavfi", "-i"])
            .arg("testsrc2=s=128x128:r=30:d=2")
            .args(["-f", "lavfi", "-i", "sine=f=440:d=2"])
            .args(["-pix_fmt", "yuv420p"])
            .arg(&clip)
            .status()
            .unwrap();
        assert!(made.success());
        let mut project = Project::load(&folder.join(PROJECT_FILE)).unwrap();
        let asset = ws
            .add_asset(&mut project, &folder, &clip, AssetRole::Source)
            .unwrap();
        ops::apply(&mut project, &add_clip(asset, 0.0)).unwrap();
        project.save(&folder.join(PROJECT_FILE)).unwrap();
        Some(Rig::on(folder.join(PROJECT_FILE)))
    }

    fn finish(rig: &mut Rig) {
        let start = Instant::now();
        while rig.studio.making().is_some() {
            assert!(start.elapsed() < Duration::from_secs(60), "never done");
            rig.frame(vec![]);
        }
    }

    #[test]
    fn a_tool_is_one_step_and_survives_edits_made_meanwhile() {
        if std::env::var_os("VEECUT_TEST_TOOLS").is_none() {
            // In a process and a home of its own, but with ffmpeg.
            let Ok(ffmpeg) = veecut_engine::media::ffmpeg() else {
                return;
            };
            let home = tempfile::tempdir().unwrap();
            std::fs::write(
                home.path().join("config.toml"),
                "[skills]\nauto_sync_hours = 0\n",
            )
            .unwrap();
            let (_, module) = module_path!().split_once("::").unwrap();
            let name = "a_tool_is_one_step_and_survives_edits_made_meanwhile";
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", &format!("{module}::{name}"), "--nocapture"])
                .env_clear()
                .env("VEECUT_TEST_TOOLS", "1")
                .env("HOME", home.path())
                .env("VEECUT_HOME", home.path())
                .env("PATH", ffmpeg.parent().unwrap())
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&output.stdout);
            let errors = String::from_utf8_lossy(&output.stderr);
            assert!(
                output.status.success() && said.contains("1 passed"),
                "{said}\n{errors}"
            );
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut rig = studio(dir.path()).unwrap();
        let original = rig.project().clone();
        let id = original.main().items[0].id.clone();
        rig.studio.selection = HashSet::from([id.clone()]);
        assert!(ClipTool::Reverse.fits(&original, &id));
        assert!(!ClipTool::Reverse.fits(&original, "gone"));

        rig.studio.use_tool(ClipTool::Reverse, id.clone());
        rig.frame(vec![]);
        rig.frame(vec![]);
        // A second one waits for the first.
        rig.studio.use_tool(ClipTool::Freeze, id.clone());
        assert_eq!(rig.studio.making().unwrap().0, ClipTool::Reverse);
        // Somebody goes on working.
        rig.studio.apply(vec![Op::Set {
            path: "/captions/size".into(),
            value: json!(0.08),
        }]);
        finish(&mut rig);
        assert_eq!(rig.studio.notices.first_error(), None);
        let project = rig.project();
        assert_eq!(project.captions.size, 0.08, "the edit made meanwhile stays");
        assert_ne!(project.main().items[0], original.main().items[0]);
        assert!((project.duration() - original.duration()).abs() < 0.05);
        assert_eq!(rig.studio.document.as_ref().unwrap().undo.len(), 2);
        rig.studio.undo(false);
        rig.studio.undo(false);
        assert_eq!(*rig.project(), original);

        // Stop leaves everything as it was.
        let slow = ClipTool::Ramp(Some(Curve::Pulse), Strength::Strong);
        rig.studio.use_tool(slow, id.clone());
        rig.studio.clip_tools.making.as_ref().unwrap().stop.stop();
        finish(&mut rig);
        assert_eq!(*rig.project(), original);
        assert_eq!(rig.studio.notices.first_error(), None);

        // Freeze holds the frame at the playhead for as long as it says.
        rig.studio.seek(1.0);
        rig.studio.use_tool(ClipTool::Freeze, id);
        finish(&mut rig);
        let longer = rig.project().duration() - original.duration();
        assert!((longer - FROZEN).abs() < 0.05, "{longer}");
    }
}
