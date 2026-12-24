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
    matte::{self, Part},
};

use super::*;
use crate::{icons::Icon, kit};

/// How long a frozen picture stands, until somebody drags its end.
const FROZEN: f64 = 3.0;
/// How long words stand behind a person.
const BEHIND: f64 = 3.0;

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
    /// Blurs what is behind the person, or takes it away with a blur of 0: in this clip, or in the
    /// whole video.
    Person { blur: f32, whole: bool },
    /// Puts huge words between the person and what is behind them.
    Behind,
}

impl ClipTool {
    fn doing(self) -> &'static str {
        match self {
            Self::Freeze => "Freezing",
            Self::Reverse => "Reversing",
            Self::Ramp(..) => "Changing speed",
            Self::Steady(_) => "Stabilizing",
            Self::Sound => "Taking out the sound",
            Self::Follow => "Following",
            Self::Person { blur, .. } if blur > 0.0 => "Blurring the background",
            Self::Person { .. } => "Removing the background",
            Self::Behind => "Cutting out",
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
            Self::Person { .. } => track.kind.is_visual() && asset.kind != AssetKind::Audio,
            Self::Behind => video && track.kind == TrackKind::Main,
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
            Self::Person { blur, whole } => match (whole, blur > 0.0) {
                (false, _) => matte::person(job, project, item, blur),
                (true, true) => matte::blur_background(job, project, Part::Whole, blur),
                (true, false) => matte::remove_background(job, project, Part::Whole, None),
            },
            Self::Behind => matte::behind(job, project, item, at, BEHIND, "WORDS"),
        }
    }
}

/// What goes on: a tool, or a file of the person's own put to use.
#[derive(Clone, Debug, PartialEq)]
enum Task {
    Tool(ClipTool),
    /// A picture behind the whole video.
    Backdrop(PathBuf),
    /// A `.cube` file as the filter of an item, or of the video when there is none.
    Lut(PathBuf),
    /// Another file in the place of what a clip shows or plays.
    Swap(PathBuf),
}

impl Task {
    fn doing(&self) -> &'static str {
        match self {
            Self::Tool(tool) => tool.doing(),
            Self::Backdrop(_) | Self::Lut(_) | Self::Swap(_) => "Adding the file",
        }
    }

    fn run(&self, job: &mut derive::Job, project: &Project, item: &str, at: f64) -> Result<Made> {
        let mut next = project.clone();
        let mut items = Vec::new();
        let said = match self {
            Self::Tool(tool) => return tool.run(job, project, item, at),
            Self::Swap(file) => {
                let was = next.item(item).and_then(Item::clip);
                let was = was.and_then(|clip| next.asset(&clip.asset));
                let role = was.context("The clip is gone.")?.role;
                let asset = add_once(job, &mut next, file, role)?;
                items.push(item.to_owned());
                swap(&mut next, item, &asset)?
            }
            Self::Backdrop(file) => {
                let asset = add_once(job, &mut next, file, AssetRole::Source)?;
                let kind = next.asset(&asset).map(|asset| asset.kind);
                anyhow::ensure!(kind == Some(AssetKind::Image), "Choose a picture.");
                next.canvas.backdrop = Some(Backdrop::Image { asset });
                inspector::show_background(&mut next, item);
                "Changed the background"
            }
            Self::Lut(file) => {
                let look = FilterLook::Lut {
                    asset: add_once(job, &mut next, file, AssetRole::Source)?,
                };
                let filter = Some(Filter { look, amount: 1.0 });
                match next.item_mut(item).and_then(Item::clip_mut) {
                    Some(clip) => clip.filter = filter,
                    None => next.look.filter = filter,
                }
                "Added the filter"
            }
        };
        next.validate()?;
        Ok(Made {
            project: next,
            said: said.into(),
            items,
            moved: derive::TimeMap::default(),
        })
    }
}

/// Puts `asset` in the place of what the clip `id` shows or plays. The clip keeps its length, its
/// place and its look; only a file that is too short makes it shorter. Says what it did.
fn swap(project: &mut Project, id: &str, asset: &str) -> Result<&'static str> {
    let new = project.asset(asset).context("The file is gone.")?.clone();
    let (track, index) = project.find(id).context("The clip is gone.")?;
    let item = project.tracks[track].items[index].clone();
    let clip = item.clip().context("The clip is gone.")?;
    if project.tracks[track].kind.is_visual() {
        anyhow::ensure!(
            matches!(new.kind, AssetKind::Video | AssetKind::Image),
            "Choose a video or a picture."
        );
    } else {
        anyhow::ensure!(new.kind == AssetKind::Audio, "Choose a sound.");
    }
    let still = new.kind == AssetKind::Image;
    // Files round their length to a frame.
    let short = !still && new.duration + 0.05 < clip.src_len(item.duration);
    if short {
        let end = item.start + new.duration / clip.speed;
        let trim = Op::Trim {
            item: id.to_owned(),
            start: None,
            end: Some(end),
        };
        ops::apply(project, &trim)?;
    }
    // Which part of the old footage showed, and who was cut out of it, says nothing about this.
    let mut patch = json!({
        "asset": asset, "src_in": 0.0, "crop": null, "focus": null, "mask": null,
    });
    if still {
        patch["speed"] = json!(1.0);
    }
    let item = id.to_owned();
    ops::apply(project, &Op::Patch { item, patch })?;
    Ok(if short {
        "Replaced. The new file is shorter, and so is the clip"
    } else {
        "Replaced"
    })
}

/// The asset of `file`, which may be in the project already.
fn add_once(
    job: &derive::Job,
    project: &mut Project,
    file: &Path,
    role: AssetRole,
) -> Result<String> {
    let known = project
        .assets
        .iter()
        .find(|asset| project.asset_path(job.dir, asset) == file);
    match known {
        Some(asset) => Ok(asset.id.clone()),
        None => job.ws.add_asset(project, job.dir, file, role),
    }
}

/// A tool at work.
struct Making {
    task: Task,
    item: String,
    at: f64,
    /// The project it started from, and which one that is of those opened so far.
    base: Project,
    epoch: u64,
    /// Hundredths.
    done: Arc<AtomicU32>,
    began: Instant,
    stop: Stop,
    rx: mpsc::Receiver<Result<Made>>,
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

impl ClipTools {
    pub(super) fn busy(&self) -> bool {
        self.making.is_some()
    }

    /// How strongly the background is being blurred, 0 while it is taken away.
    pub(super) fn blurs(&self) -> Option<f32> {
        match self.making.as_ref()?.task {
            Task::Tool(ClipTool::Person { blur, .. }) => Some(blur),
            _ => None,
        }
    }
}

impl Studio {
    /// Uses a tool on the clip `id`. Does nothing but say so while another one runs.
    pub(super) fn use_tool(&mut self, tool: ClipTool, id: String) {
        self.use_task(Task::Tool(tool), id);
    }

    /// Puts a picture from anywhere on this computer behind the video, and shows the main clip
    /// `id`, or all of them, whole over it.
    pub(super) fn use_backdrop(&mut self, file: PathBuf, id: Option<String>) {
        self.use_task(Task::Backdrop(file), id.unwrap_or_default());
    }

    /// Uses a `.cube` file as the filter of the item `id`, or of the whole video without one.
    pub(super) fn use_lut(&mut self, file: PathBuf, id: Option<String>) {
        self.use_task(Task::Lut(file), id.unwrap_or_default());
    }

    /// Asks for the file that takes the place of what the clip `id` shows or plays.
    pub(super) fn choose_replacement(&mut self, id: String) {
        let Some(doc) = &self.document else { return };
        let Some((track, _)) = doc.project.find(&id) else {
            return;
        };
        let sound = !doc.project.tracks[track].kind.is_visual();
        let fits = |ending: &&&str| {
            let kind = inbox_kind(&Path::new("file").with_extension(**ending));
            (kind == Some(InboxKind::Audio)) == sound
        };
        let endings: Vec<&str> = MEDIA_EXTENSIONS.iter().filter(fits).copied().collect();
        let name = if sound { "Sound" } else { "Video or picture" };
        let dialog = rfd::FileDialog::new().add_filter(name, &endings);
        if let Some(file) = dialog.pick_file() {
            self.use_task(Task::Swap(file), id);
        }
    }

    fn use_task(&mut self, task: Task, id: String) {
        if let Some(making) = &self.clip_tools.making {
            let message = format!("{} is not done yet.", making.task.doing());
            self.post_status(StatusKind::Warning, message);
            return;
        }
        if let Some(ctx) = self.context.clone() {
            self.apply(inspector::take_draft(&ctx));
        }
        self.start_making(task, id, self.playhead);
    }

    /// The tool that runs and how far it is, 0 to 1.
    pub(super) fn making(&self) -> Option<(ClipTool, &str, f32)> {
        let making = self.clip_tools.making.as_ref()?;
        let done = making.done.load(Ordering::Relaxed) as f32 / 100.0;
        let Task::Tool(tool) = making.task else {
            return None;
        };
        Some((tool, &making.item, done))
    }

    fn start_making(&mut self, task: Task, item: String, at: f64) {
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
            task: task.clone(),
            item: item.clone(),
            at,
            base: base.clone(),
            epoch: self.epoch,
            done: done.clone(),
            began: Instant::now(),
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
            let made = task.run(&mut job, &base, &item, at);
            let _ = tx.send(made);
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
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!("It stopped unexpectedly."))
            }
            Ok(result) => result,
        };
        let Some(making) = self.clip_tools.making.take() else {
            return;
        };
        match result {
            Err(error) if error.to_string() == derive::STOPPED => {
                self.post_status(StatusKind::Status, "Stopped. Nothing changed.");
            }
            Err(error) => self.refused(&error),
            Ok(made) => {
                let project = self.document.as_ref().map(|doc| &doc.project);
                if project != Some(&making.base) {
                    // Somebody went on editing. The file is there now, so once more is quick.
                    self.start_making(making.task.clone(), making.item.clone(), making.at);
                    return;
                }
                let at = made.moved.start(self.playhead);
                if self.apply(derive::changes(&making.base, &made.project)) {
                    let here = |id: &&String| made.project.find(id).is_some();
                    if let Some(id) = made.items.iter().find(here) {
                        self.selection = HashSet::from([id.clone()]);
                    }
                    self.seek(at);
                    if making.task == Task::Tool(ClipTool::Behind)
                        && let (Some(id), Some(doc)) = (made.items.first(), &self.document)
                    {
                        // The person's own words go in at once.
                        self.picture.type_in(&doc.project, id);
                    }
                }
                self.inspector.forget_model();
                self.post_status(StatusKind::Success, format!("{}.", made.said));
            }
        }
    }

    fn making_strip(&self, ctx: &egui::Context) {
        let (Some(making), Some(player)) = (&self.clip_tools.making, self.drops.picture) else {
            return;
        };
        let done = making.done.load(Ordering::Relaxed) as f32 / 100.0;
        egui::Area::new(egui::Id::unique("clip tool"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::CENTER_TOP)
            .fixed_pos(player.center_top() + egui::vec2(0.0, 10.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .inner_margin(egui::Margin::symmetric(12, 6))
                    .show(ui, |ui| {
                        ui.set_width(320.0_f32.min(player.width() - 40.0));
                        ui.spacing_mut().item_spacing.y = 4.0;
                        let layout = egui::Layout::right_to_left(egui::Align::Center);
                        ui.horizontal(|ui| {
                            ui.with_layout(layout, |ui| {
                                if ui.add(kit::quiet((Icon::STOP, "Stop"))).clicked() {
                                    making.stop.stop();
                                }
                                let rest = ui.available_rect_before_wrap();
                                let doing = making.task.doing();
                                kit::line(ui, rest, doing, theme::TEXT, egui::Align::Min);
                            });
                        });
                        kit::progress(ui, Some(done));
                        let mut words = format!("{:.0}%", done * 100.0);
                        if let Some(left) = left(making.began.elapsed(), done) {
                            words.push_str(", ");
                            words.push_str(&left);
                        }
                        let font = egui::FontId::proportional(11.5);
                        ui.label(kit::digits(ui.ctx(), &words, font, theme::TEXT_MUTED));
                    });
            });
    }
}

/// How long it still takes at the pace so far, once that says anything and is worth saying.
fn left(spent: Duration, done: f32) -> Option<String> {
    if done < 0.03 || spent < Duration::from_secs(5) {
        return None;
    }
    let left = spent.as_secs_f32() * (1.0 - done) / done;
    match left {
        ..10.0 => None,
        ..60.0 => Some("under a minute left".into()),
        _ => Some(format!("{:.0} min left", (left / 60.0).ceil())),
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
    fn another_file_takes_the_place_of_a_clip_and_its_look_stays() {
        let mut project = Project::new("Swap", VideoKind::default(), Canvas::vertical());
        for (id, kind, duration) in [
            ("old", AssetKind::Video, 10.0),
            ("long", AssetKind::Video, 30.0),
            ("short", AssetKind::Video, 3.0),
            ("photo", AssetKind::Image, 0.0),
            ("song", AssetKind::Audio, 60.0),
        ] {
            project.assets.push(Asset {
                id: id.into(),
                path: id.into(),
                kind,
                role: AssetRole::Source,
                duration,
                width: 64,
                height: 64,
                fps: 30.0,
                has_audio: kind == AssetKind::Audio,
            });
        }
        for (id, start) in [("first", 0.0), ("second", 4.0)] {
            let mut clip = Clip::new("old", 2.0);
            (clip.speed, clip.volume, clip.flip_x) = (2.0, 0.4, true);
            clip.focus = Some(Point::new(0.9, 0.1));
            let item = Item::new(id, start, 4.0, ItemBody::Clip(clip));
            project.main_mut().items.push(item);
        }
        let was = project.item("first").unwrap().clip().unwrap().clone();

        let mut next = project.clone();
        swap(&mut next, "first", "long").unwrap();
        next.validate().unwrap();
        let item = next.item("first").unwrap();
        assert_eq!((item.start, item.duration), (0.0, 4.0));
        let wanted = Clip {
            asset: "long".into(),
            src_in: 0.0,
            focus: None,
            ..was
        };
        assert_eq!(item.clip().unwrap(), &wanted);
        assert_eq!(next.item("second"), project.item("second"));

        // Three seconds at double speed: the clip gets as short, and the next one follows it.
        let mut next = project.clone();
        swap(&mut next, "first", "short").unwrap();
        next.validate().unwrap();
        assert_eq!(next.item("first").unwrap().duration, 1.5);
        assert_eq!(next.item("second").unwrap().start, 1.5);

        // A photo stays for as long as the clip did.
        let mut next = project.clone();
        swap(&mut next, "first", "photo").unwrap();
        next.validate().unwrap();
        assert_eq!(next.item("first").unwrap().duration, 4.0);
        assert!(swap(&mut project.clone(), "first", "song").is_err());
    }

    #[test]
    fn a_slow_tool_says_how_long_it_still_takes() {
        let left = |spent, done| left(Duration::from_secs(spent), done);
        assert_eq!(left(2, 0.5), None, "too early to tell");
        assert_eq!(left(30, 0.9), None, "nearly there");
        assert_eq!(left(30, 0.5).as_deref(), Some("under a minute left"));
        assert_eq!(left(60, 0.1).as_deref(), Some("9 min left"));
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
