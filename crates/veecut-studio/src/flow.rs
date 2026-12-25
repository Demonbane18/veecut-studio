//! Opt-in walk through a first edit with the app's own code, so the whole path is checked
//! without desktop automation: the start screen, the sample clip, the first cut, playing the
//! draft, Export, and the exported video found again after the dialog closed.
//! `VEECUT_STUDIO_FLOW=<empty folder>` in a workspace without projects starts it. Each step saves
//! a screenshot there, playback is silent, and Studio exits with an error when a step fails.
//! `VEECUT_STUDIO_GIVE=<paths>` (separated like `PATH`) and `VEECUT_STUDIO_QUERY=<words>` go in
//! the box instead of the sample, as the kind in `VEECUT_STUDIO_NEW_KIND`; that walk ends with the
//! draft open in the editor. `VEECUT_STUDIO_ASK=<request|request>` goes on from there: it types each
//! request, says what came of it, and exports.
use std::collections::VecDeque;
use std::sync::atomic::AtomicBool;

use anyhow::{bail, ensure};

use super::*;

static FAILED: AtomicBool = AtomicBool::new(false);

/// Whether the walk failed, for the exit code.
pub(crate) fn failed() -> bool {
    FAILED.load(Ordering::Relaxed)
}

/// Playback stays silent during the walk and in tests.
pub(crate) fn muted() -> bool {
    cfg!(test) || std::env::var_os("VEECUT_STUDIO_FLOW").is_some()
}

#[derive(Clone, Copy)]
enum Step {
    /// The start screen with nothing in its box.
    Start,
    /// What was given is being looked at, until the first cut can be made.
    Box,
    /// The first cut is on its way.
    Making,
    Draft,
    /// A request was sent.
    Asked,
    Starting,
    Watching,
    PreviewPart,
    ExportForm,
    Exporting,
    /// The dialog is closed; a message offers the result.
    Closed,
    /// Export is open again on the finished video.
    Found,
}

impl Step {
    /// The screenshot's name and what the step waits for, with how long it may take.
    fn about(self) -> (&'static str, &'static str, u64) {
        match self {
            Self::Start => ("09-start.png", "the start screen", 60),
            Self::Box => ("10-ready.png", "the files in the box", 120),
            Self::Making => ("10b-working.png", "the first cut to start", 30),
            Self::Draft => ("11-draft.png", "the first cut", 900),
            Self::Asked => ("asked.png", "the request", 900),
            Self::Starting => ("11b-started.png", "the first moment of playback", 90),
            Self::Watching => ("12-playing.png", "playback", 120),
            Self::PreviewPart => ("12b-captions.png", "the caption preview", 30),
            Self::ExportForm => ("13-export.png", "the Export dialog", 30),
            Self::Exporting => ("14-exported.png", "the export and its check", 900),
            Self::Closed => ("15-closed.png", "the dialog to close", 30),
            Self::Found => ("16-found.png", "Export to reopen on the video", 30),
        }
    }
}

pub(super) struct Flow {
    dir: PathBuf,
    /// What goes in the box: files and words. Without any, the sample.
    give: Option<(Vec<PathBuf>, String)>,
    kind: Option<VideoKind>,
    /// What is still to be asked of the draft. None ends the walk there.
    asks: Option<VecDeque<String>>,
    asked: usize,
    /// How many requests did not end in a change.
    refused: usize,
    step: Step,
    since: Instant,
    tx: mpsc::Sender<Result<()>>,
    rx: mpsc::Receiver<Result<()>>,
    /// The step's screenshot is being written; the walk goes on once it is saved.
    shooting: bool,
}

impl Flow {
    pub(super) fn from_env() -> Result<Option<Self>> {
        let Some(dir) = std::env::var_os("VEECUT_STUDIO_FLOW") else {
            return Ok(None);
        };
        ensure!(
            std::env::var_os("VEECUT_STUDIO_SHOTS").is_none(),
            "set VEECUT_STUDIO_FLOW or VEECUT_STUDIO_SHOTS, not both"
        );
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("creating screenshot directory {}", dir.display()))?;
        let files = std::env::var_os("VEECUT_STUDIO_GIVE");
        let words = std::env::var("VEECUT_STUDIO_QUERY").ok();
        let give = (files.is_some() || words.is_some()).then(|| {
            let files = files.unwrap_or_default();
            let files = std::env::split_paths(&files).filter(|path| path.is_absolute());
            (files.collect(), words.unwrap_or_default())
        });
        let kind = std::env::var("VEECUT_STUDIO_NEW_KIND").ok();
        let kind = kind.map(|kind| {
            VideoKind::from_slug(&kind)
                .with_context(|| format!("VEECUT_STUDIO_NEW_KIND: there is no kind {kind:?}"))
        });
        let asks = std::env::var("VEECUT_STUDIO_ASK").ok();
        let words = |asks: String| {
            let asks = asks.split('|').map(str::trim).filter(|ask| !ask.is_empty());
            asks.map(str::to_owned).collect()
        };
        let (tx, rx) = mpsc::channel();
        Ok(Some(Self {
            dir,
            give,
            kind: kind.transpose()?,
            asks: asks.map(words),
            asked: 0,
            refused: 0,
            step: Step::Start,
            since: Instant::now(),
            tx,
            rx,
            shooting: false,
        }))
    }

    fn go(&mut self, step: Step) {
        self.step = step;
        self.since = Instant::now();
    }
}

impl Studio {
    pub(super) fn advance_flow(&mut self, ctx: &egui::Context) {
        let Some(mut flow) = self.flow.take() else {
            return;
        };
        match self.flow_step(&mut flow, ctx) {
            Ok(false) => {
                self.flow = Some(flow);
                ctx.request_repaint_after(Duration::from_millis(100));
                return;
            }
            Ok(true) => eprintln!("Studio first-edit walk passed"),
            Err(error) => {
                eprintln!("Studio first-edit walk failed: {error:#}");
                FAILED.store(true, Ordering::Relaxed);
            }
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// One frame of the walk: wait for the step, save its screenshot, then do what a person
    /// would do next. True once the last step passed.
    fn flow_step(&mut self, flow: &mut Flow, ctx: &egui::Context) -> Result<bool> {
        let (shot, waiting_for, limit) = flow.step.about();
        if let Some(error) = self.notices.first_error() {
            bail!("Studio showed an error while waiting for {waiting_for}: {error}");
        }
        if flow.shooting {
            return match flow.rx.try_recv() {
                Ok(saved) => {
                    saved?;
                    flow.shooting = false;
                    self.flow_next(flow, ctx)
                }
                Err(_) => Ok(false),
            };
        }
        if self.flow_ready(flow.step, flow.since.elapsed())? {
            let shot = match flow.step {
                Step::Asked => format!("11-asked-{}.png", flow.asked),
                _ => shot.to_owned(),
            };
            capture::shoot(ctx, flow.dir.join(shot), self.playhead, flow.tx.clone());
            flow.shooting = true;
        } else if flow.since.elapsed() >= Duration::from_secs(limit) {
            bail!("{waiting_for} took more than {limit} seconds");
        }
        Ok(false)
    }

    /// Whether the step's screen is there to capture. Errs when it shows a failure instead.
    fn flow_ready(&self, step: Step, waited: Duration) -> Result<bool> {
        // A beat for the layout to settle after the state changed.
        let settled = waited >= Duration::from_millis(400);
        Ok(match step {
            Step::Start => settled && self.readiness.result.is_some(),
            Step::Box => settled && self.first_cut_ready(),
            // A short one can be done before anybody looks.
            Step::Making => self.document.is_some() || waited >= Duration::from_millis(1500),
            Step::Draft => {
                if let Some(problem) = self.start.stopped_by() {
                    bail!("{problem}");
                }
                let Some(doc) = &self.document else {
                    return Ok(false);
                };
                if self.texture.is_none() || !settled {
                    return Ok(false);
                }
                ensure!(
                    doc.project
                        .markers
                        .iter()
                        .any(|marker| marker.note.starts_with(AUTO_SUMMARY_PREFIX)),
                    "the draft opened without what VeeCut did to the recording"
                );
                ensure!(
                    self.menus.steps
                        && matches!(
                            guide::current(&self.guide_facts()),
                            Some(guide::Step::Watch)
                        ),
                    "the draft opened without First steps on \"Play the draft\""
                );
                true
            }
            Step::Asked => {
                settled
                    && !self.ask.sending
                    && self.ask.run.is_none()
                    && !self.services.agent_busy
                    && self.notes.waiting().next().is_none()
                    && self.texture_generation == Some(self.playback.generation())
                    && self.preview_due.is_none()
            }
            Step::Starting => self.playback.playing && self.playhead >= 0.15,
            Step::Watching => self.playhead >= 3.5 && self.services.styles_ready(),
            Step::PreviewPart => {
                let doc = self
                    .document
                    .as_ref()
                    .context("draft closed during preview")?;
                let trial = self.style_trial.as_ref().context("no caption preview")?;
                ensure!(
                    trial.project.captions != doc.project.captions
                        && trial.project.style == doc.project.style
                        && trial.project.tracks == doc.project.tracks,
                    "expected only the caption look to change"
                );
                settled
                    && self.texture_generation == Some(self.playback.generation())
                    && self.preview_due.is_none()
            }
            Step::ExportForm => settled && self.export.preview_ready(),
            Step::Closed => settled,
            Step::Exporting => match self.export.outcome() {
                None => false,
                Some(Err(error)) => bail!("the export failed: {error}"),
                Some(Ok((path, report))) => {
                    ensure!(path.is_file(), "{} was not written", path.display());
                    ensure!(
                        report.problems.is_empty(),
                        "the exported video has problems: {}",
                        report.problems.join(" ")
                    );
                    settled
                }
            },
            Step::Found => {
                ensure!(
                    self.export.open
                        && matches!(&self.export.result, Some(Ok(path)) if path.is_file()),
                    "the exported video was not there after the dialog was reopened"
                );
                settled
            }
        })
    }

    /// What a person does after the step's screen: the same calls the buttons make.
    fn flow_next(&mut self, flow: &mut Flow, ctx: &egui::Context) -> Result<bool> {
        match flow.step {
            Step::Start => {
                if let Some((files, words)) = &flow.give {
                    self.start.give(files.clone());
                    self.start.say(words.clone());
                    if flow.kind.is_some() {
                        self.start.choose(flow.kind);
                    }
                } else {
                    self.use_sample();
                }
                flow.go(Step::Box);
            }
            Step::Box => {
                self.make_first_cut(false);
                flow.go(Step::Making);
            }
            Step::Making => flow.go(Step::Draft),
            Step::Draft if flow.give.is_some() => match &flow.asks {
                None => return Ok(true),
                Some(_) => self.flow_ask(flow, ctx)?,
            },
            Step::Asked => {
                let (done, said) = self.came_of_it();
                eprintln!("  {}: {said}", if done { "done" } else { "NOT DONE" });
                flow.refused += usize::from(!done);
                self.flow_ask(flow, ctx)?;
            }
            Step::Draft => {
                self.guide_act(guide::Act::Play, ctx);
                flow.go(Step::Starting);
            }
            Step::Starting => flow.go(Step::Watching),
            Step::Watching => {
                self.toggle_play(ctx);
                ensure!(
                    self.guide.watched,
                    "three seconds of playback did not tick \"Play the draft\""
                );
                self.browse.tab = Tab::Looks;
                self.browse.looks.part = looks::Part::Styles;
                let arcade = self
                    .services
                    .look_skills()
                    .find(|skill| skill.name == "veecut-arcade")
                    .context("the sample walk needs the built-in Arcade style")?
                    .dir
                    .clone();
                self.try_style("Arcade", &arcade, Some("captions"));
                flow.go(Step::PreviewPart);
            }
            Step::PreviewPart => {
                let expected = self
                    .style_trial
                    .as_ref()
                    .context("preview ended early")?
                    .project
                    .captions
                    .clone();
                self.finish_style_trial(true);
                ensure!(
                    self.document
                        .as_ref()
                        .is_some_and(|doc| doc.project.captions == expected),
                    "the applied captions did not match the preview"
                );
                self.flow_export(flow)?;
            }
            Step::ExportForm => {
                self.start_export(ctx).map_err(anyhow::Error::msg)?;
                flow.go(Step::Exporting);
            }
            Step::Exporting if flow.asks.is_some() => {
                let (asked, refused) = (flow.asked, flow.refused);
                ensure!(refused == 0, "{refused} of {asked} requests were not done");
                return Ok(true);
            }
            Step::Exporting => {
                ensure!(
                    self.guide.exported.is_some(),
                    "the guide did not notice the export"
                );
                self.export.open = false;
                flow.go(Step::Closed);
            }
            Step::Closed => {
                // What Show beside "Video exported." does.
                self.open_export();
                flow.go(Step::Found);
            }
            Step::Found => return Ok(true),
        }
        Ok(false)
    }

    /// Types the next request and sends it. After the last one comes the export.
    fn flow_ask(&mut self, flow: &mut Flow, ctx: &egui::Context) -> Result<()> {
        let Some(words) = flow.asks.as_mut().and_then(VecDeque::pop_front) else {
            return self.flow_export(flow);
        };
        flow.asked += 1;
        eprintln!("asked {}: {words}", flow.asked);
        self.ask.says = None;
        self.services.prompt = words;
        self.send(ctx);
        flow.go(Step::Asked);
        Ok(())
    }

    /// Whether the request changed something, and what the box says about it.
    fn came_of_it(&self) -> (bool, String) {
        use ask::Says;
        match &self.ask.says {
            Some(Says::Did(change)) => (true, format!("{}. {}", change.title, change.detail)),
            Some(Says::Failed(id)) => {
                let why = self.notes.get(*id).and_then(notes::Note::sentence);
                (false, why.unwrap_or_else(|| "it failed".into()))
            }
            Some(Says::NeedsAgent) => (false, "it needs an agent".into()),
            Some(Says::Ideas) => (false, "it offers the next steps".into()),
            Some(Says::Which(_)) => (false, "it asks which one".into()),
            Some(Says::CannotRun(why)) => (false, why.clone()),
            Some(Says::Model(..) | Says::VoiceModel(_)) => (false, "it needs a download".into()),
            Some(Says::GoBack(..)) | None => (false, "nothing was said".into()),
        }
    }

    fn flow_export(&mut self, flow: &mut Flow) -> Result<()> {
        self.open_export();
        ensure!(self.export.open, "Export did not open");
        flow.go(Step::ExportForm);
        Ok(())
    }
}
