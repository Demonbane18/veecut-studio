//! One pipeline per video kind: from raw footage to a finished draft. Recipes make every
//! decision a careful editor would make by rule (cuts, framing, punch-ins, captions, music,
//! look), so an agent, even a small free model, only has to review the draft and pass on the
//! user's notes. The rules come from Herk Edit Kit's editing playbook and free247editor (both
//! MIT); see CREDITS.md.

mod beat;
mod choose;
mod documentary;
mod edges;
pub(crate) mod faces;
pub(crate) mod finding;
mod listen;
mod moments;
mod named;
mod receipt;
pub mod sample;
mod scenery;
pub(crate) mod speaker;
mod speech;
pub(crate) mod subjects;
pub(crate) mod writing;
pub(crate) use beat::cut_twice_as_often;
pub use choose::{Missing, Need, choose, folder, quoted, quoted_path};
pub(crate) use edges::{Breath, SLIVER, by_fours};
pub use listen::{NobodySpeaks, heard, listen, unheard, whole};
pub(crate) use listen::{known, listen_downloads, no_words, speakers};
pub use named::{chosen_name, video_name};
pub(crate) use receipt::{REVIEW_PREFIX, SUMMARY_PREFIX, cut_off, retime};
pub use receipt::{open_notes, save_edit_receipt};
pub(crate) use scenery::change as change_scenery;
#[cfg(test)]
pub(crate) use scenery::lay as lay_scenery;
pub(crate) use speaker::{SOFT, aimed_by_hand, follow, note_people, punched, unsure_note};
pub(crate) use speech::{
    Camera, SPEED_LABEL, below_pictures, line_up, punch_between, speed_label, speed_place,
};

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::analyze::{self, CutSettings};
use crate::config::Config;
use crate::fix::{Fix, Stuck};
use crate::generate::{self, PictureLine, PictureQuote};
use crate::graphics::{self, FaceFit, Graphics};
use crate::ops::{self, Op};
use crate::project::{
    Anim, Asset, AssetKind, AssetRole, Canvas, CaptionMode, FaceSample, Fit, HeardWord, Item,
    ItemBody, KenBurns, Point, Project, Rect, Text, TextPreset, TextStyle, TrackKind, VideoKind,
};
use crate::render::{self, Quality, RenderOptions};
use crate::sfx::Bed;
use crate::speak::{self, Speak};
use crate::style::{Format, Pace, Sound, Style};
use crate::transcribe::{self, Provider, TranscribeOptions};
use crate::transcript::Transcript;
use crate::workspace::{Begun, Workspace};
use crate::{captions, look, media, qa, sfx};

/// Restrained native camera motion for faceless explainers.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum ExplainerMotion {
    Hold,
    Push,
    Glide,
}

impl ExplainerMotion {
    pub const ALL: [Self; 3] = [Self::Hold, Self::Push, Self::Glide];

    pub fn label(self) -> &'static str {
        match self {
            Self::Hold => "Hold",
            Self::Push => "Push",
            Self::Glide => "Glide",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Hold => "hold",
            Self::Push => "push",
            Self::Glide => "glide",
        }
    }
}

impl std::str::FromStr for ExplainerMotion {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        Self::ALL
            .into_iter()
            .find(|motion| motion.slug() == value)
            .with_context(|| {
                format!("unknown explainer motion {value:?}; choose hold, push or glide")
            })
    }
}

/// What to edit.
#[derive(Clone, Debug)]
pub struct EditRequest {
    pub kind: VideoKind,
    /// The main recordings: the talking head, the screen recording, podcast cameras, the
    /// footage for a montage.
    pub sources: Vec<PathBuf>,
    /// Cutaways and images.
    pub broll: Vec<PathBuf>,
    pub music: Option<PathBuf>,
    /// Music VeeCut makes, when there is no song. A vlog and a promo get some without it.
    pub bed: Option<Bed>,
    /// Narration or a separate microphone recording.
    pub voice: Option<PathBuf>,
    /// Narration VeeCut speaks itself, for an explainer or a documentary. `sources` are its
    /// pictures then, like `broll`.
    pub script: Option<Speak>,
    /// Text the edit shows: promo lines, list items, or lyrics (plain lines or LRC).
    pub copy: Option<String>,
    pub canvas: Option<Canvas>,
    pub name: Option<String>,
    /// Hook text for the first seconds; otherwise the recipe picks a complete short sentence.
    pub hook: Option<String>,
    /// Spoken language code (`en`, `tl`); falls back to the style, then auto-detect.
    pub language: Option<String>,
    /// Override transcription for this edit without changing the user's global config.
    pub transcribe: Option<TranscribeOptions>,
    /// How many clips the `clips` recipe makes.
    pub clips: usize,
    /// What the clips are about: words that are said in them, "navigation, descent". None takes
    /// the strongest moments.
    pub about: Option<String>,
    /// Render a draft at the end.
    pub render: bool,
    /// Documentaries and explainers: search free, licence-tracked pictures for lines without any.
    pub find: bool,
    /// Explainer camera motion; omission preserves the recipe's original motion.
    pub motion: Option<ExplainerMotion>,
    /// Make missing pictures with Higgsfield, using this style phrase. None keeps local fallbacks.
    pub picture_style: Option<String>,
    /// Installed skill name. After the recipe builds the project and before render, its look
    /// pack is applied. Missing skill or missing veecut.toml is an error.
    pub skill: Option<String>,
    /// How hard pauses are cut; otherwise as `my-style.toml` says.
    pub pace: Option<Pace>,
}

impl EditRequest {
    pub fn new(kind: VideoKind) -> Self {
        EditRequest {
            kind,
            sources: Vec::new(),
            broll: Vec::new(),
            music: None,
            bed: None,
            voice: None,
            script: None,
            copy: None,
            canvas: None,
            name: None,
            hook: None,
            language: None,
            transcribe: None,
            clips: 3,
            about: None,
            render: true,
            find: false,
            motion: None,
            picture_style: None,
            skill: None,
            pace: None,
        }
    }
}

/// What a recipe made.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct EditReport {
    /// Project folders (one, or one per clip for the `clips` recipe).
    pub projects: Vec<PathBuf>,
    /// Rendered drafts.
    pub drafts: Vec<PathBuf>,
    /// What the recipe did, in a few plain lines.
    pub summary: Vec<String>,
    /// Decisions left to a person or an agent, such as possible retakes the recipe kept.
    pub review: Vec<String>,
    /// The way out of some of the lines in `review`, by the line.
    #[serde(skip)]
    pub fixes: Vec<(String, Fix)>,
    /// Folders `Job::start` created, finished or not; failed runs delete the unfinished ones.
    #[serde(skip)]
    started: Vec<PathBuf>,
    /// Those that are not saved yet.
    #[serde(skip)]
    begun: Vec<Begun>,
    /// With several projects, what each of them is told in `summary` and `review`, in the order of
    /// `projects`. Empty when all of it is about the one project.
    #[serde(skip)]
    told: Vec<(Vec<String>, Vec<String>)>,
    /// The words that may be cut off in each of `projects`.
    #[serde(skip)]
    cut_off: Vec<Vec<HeardWord>>,
}

impl EditReport {
    /// Leaves a line to a person, with what they can do about it.
    pub(crate) fn check(&mut self, says: impl Into<String>, fix: Fix) {
        let says = says.into();
        self.fixes.push((says.clone(), fix));
        self.review.push(says);
    }

    /// The lines from `since` on, a [`EditReport::mark`], are about one of several projects: it gets
    /// them and `shared`, what there is to check in each. In the whole report its own ones to check
    /// say that they are about `name`.
    pub(crate) fn tell(&mut self, name: &str, shared: &[String], since: (usize, usize, usize)) {
        let (summary, review, fixes) = since;
        let checks = [shared, &self.review[review..]].concat();
        self.told.push((self.summary[summary..].to_vec(), checks));
        let named = |line: &mut String| *line = format!("{name}: {line}");
        self.review[review..].iter_mut().for_each(named);
        let lines = self.fixes[fixes..].iter_mut().map(|(line, _)| line);
        lines.for_each(named);
    }

    /// How many lines there are now, for [`EditReport::tell`].
    pub(crate) fn mark(&self) -> (usize, usize, usize) {
        (self.summary.len(), self.review.len(), self.fixes.len())
    }
}

/// The time of a line to check, never after what it is about: "0:14".
pub(crate) fn clock(t: f64) -> String {
    crate::actions::clock(t.floor())
}

/// "at 0:01, 0:11 and 0:13", or of many the first few.
pub(crate) fn at_clocks(starts: &[f64]) -> String {
    const MOST: usize = 6;
    let mut clocks: Vec<String> = starts.iter().map(|at| clock(*at)).collect();
    clocks.dedup();
    let more = clocks.len().saturating_sub(MOST);
    let last = match more {
        0 => clocks.pop().unwrap_or_default(),
        _ => format!("{more} more times"),
    };
    clocks.truncate(MOST);
    match clocks.is_empty() {
        true => format!("at {last}"),
        false => format!("at {} and {last}", clocks.join(", ")),
    }
}

/// What [`edit_until`] returns when it is cancelled.
pub const CANCELLED: &str = "The first cut was stopped";

/// Runs the recipe for `req.kind`. It cannot be cancelled; use [`edit_until`] for Cancel.
pub fn edit(
    ws: &Workspace,
    req: &EditRequest,
    progress: &mut dyn FnMut(&str),
    approve_pictures: &mut dyn FnMut(&PictureQuote) -> Result<f64>,
) -> Result<EditReport> {
    edit_until(
        ws,
        req,
        progress,
        approve_pictures,
        &generate::Stop::default(),
    )
}

/// Like [`edit`], but stops once `cancel` is set, from any thread: between steps, before
/// saving, and inside a picture batch before any further paid job. A stopped run deletes
/// project folders it created and did not finish; a project already saved stays.
pub fn edit_until(
    ws: &Workspace,
    req: &EditRequest,
    progress: &mut dyn FnMut(&str),
    approve_pictures: &mut dyn FnMut(&PictureQuote) -> Result<f64>,
    cancel: &generate::Stop,
) -> Result<EditReport> {
    if req.motion.is_some() && req.kind != VideoKind::Explainer {
        bail!(
            "motion is only supported for explainer edits; choose --kind explainer or omit motion"
        );
    }
    if req.about.is_some() && req.kind != VideoKind::Clips {
        bail!("about chooses the clips of a long recording; choose --kind clips or omit about");
    }
    if req.picture_style.is_some()
        && !matches!(
            req.kind,
            VideoKind::Explainer
                | VideoKind::Promo
                | VideoKind::MusicVideo
                | VideoKind::Documentary
        )
    {
        bail!(
            "generated pictures are supported for explainer, promo, music-video and documentary edits"
        );
    }
    // A script is its own narration; `narrate` checks what else it needs before it speaks.
    if req.script.is_none() {
        choose::check(ws, req)?;
    }
    let mut style = Style::load(&ws.style_path())?;
    if let Some(pace) = req.pace {
        style.pace = pace;
    }
    let mut report = EditReport::default();
    let narrated = match &req.script {
        Some(script) => Some(narrate(ws, req, script, &mut report, progress, cancel)?),
        None => None,
    };
    let req = narrated.as_ref().unwrap_or(req);
    let mut job = Job {
        ws,
        req,
        style,
        report,
        approve_pictures,
        cancel: cancel.clone(),
    };
    let mut forward = |line: &str| progress(line);
    let result = match req.kind {
        VideoKind::TalkingHeadShort | VideoKind::TalkingHeadLong | VideoKind::Tutorial => {
            speech::talking_head(&mut job, &mut forward)
        }
        VideoKind::Podcast => speech::podcast(&mut job, &mut forward),
        VideoKind::Clips => speech::clips(&mut job, &mut forward),
        VideoKind::Explainer => speech::explainer(&mut job, &mut forward),
        VideoKind::Vlog | VideoKind::Promo | VideoKind::MusicVideo => {
            beat::edit(&mut job, &mut forward)
        }
        VideoKind::Documentary => documentary::edit(&mut job, &mut forward),
    };
    if cancel.is_stopped() {
        discard_unfinished(ws, &mut job.report);
        bail!(CANCELLED);
    }
    let report = match result {
        Ok(()) => job.report,
        Err(e) => {
            discard_unfinished(ws, &mut job.report);
            return Err(e);
        }
    };
    // Success path only. A cancel or a failed recipe returns above and leaves no receipt.
    save_receipts(ws, &report);
    Ok(report)
}

/// Leaves with each project what the recipe did and what there is to check in it.
fn save_receipts(ws: &Workspace, report: &EditReport) {
    for (at, dir) in report.projects.iter().enumerate() {
        let (summary, review) = match report.told.get(at) {
            Some((summary, review)) => (summary, review),
            None => (&report.summary, &report.review),
        };
        let words = report.cut_off.get(at).map_or(&[][..], Vec::as_slice);
        if let Err(error) = save_edit_receipt(ws, dir, summary, review, words) {
            eprintln!(
                "Could not save the review notes with {}: {error:#}",
                dir.display()
            );
        }
    }
}

/// Speaks the script of `req`. The edit then runs on that recording as on any other narration.
fn narrate(
    ws: &Workspace,
    req: &EditRequest,
    script: &Speak,
    report: &mut EditReport,
    progress: &mut dyn FnMut(&str),
    cancel: &generate::Stop,
) -> Result<EditRequest> {
    if !matches!(req.kind, VideoKind::Explainer | VideoKind::Documentary) {
        bail!(
            "a script becomes an explainer or a documentary; {} needs a recording",
            req.kind.slug()
        );
    }
    if req.voice.is_some() {
        bail!("pass a script or a narration recording, not both");
    }
    let mut req = req.clone();
    let pictures = std::mem::take(&mut req.sources);
    req.broll.splice(0..0, pictures);
    if req.kind == VideoKind::Documentary
        && req.broll.is_empty()
        && !req.find
        && req.picture_style.is_none()
    {
        bail!(Stuck::new(
            "A documentary from a script needs pictures. Add your own, or let VeeCut look for free ones.",
            Fix::Pictures
        ));
    }
    // A picture that cannot be used is found out before the voice takes its time.
    for picture in &req.broll {
        if media::probe(picture)?.kind == AssetKind::Audio {
            bail!(
                "visual {} has no picture; pass an image or video",
                picture.display()
            );
        }
    }
    let spoken = speak::speak(script, progress, cancel).map_err(|error| {
        if cancel.is_stopped() {
            anyhow::anyhow!(CANCELLED)
        } else {
            error
        }
    })?;
    if req.name.is_none() {
        let words = spoken.transcript.words.iter().take(5);
        let title = words.map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
        req.name = Some(title.trim_matches(|c: char| !c.is_alphanumeric()).into());
    }
    req.voice = Some(speak::save_footage(ws, &spoken)?);
    report.summary.push(format!(
        "Voice-over by {}, {:.1} s",
        spoken.voice.name, spoken.seconds
    ));
    if let Some(credit) = spoken.voice.credit {
        report
            .review
            .push(format!("{}: {credit}.", spoken.voice.name));
    }
    for line in &spoken.review {
        report.review.push(format!(
            "Listen to \"{line}\". VeeCut heard other words there."
        ));
    }
    Ok(req)
}

/// A failed edit must not leave an empty project behind: drops every folder the run created and
/// never finished (finished ones are valid projects and stay).
fn discard_unfinished(ws: &Workspace, report: &mut EditReport) {
    report.begun.clear();
    for dir in &report.started {
        if !report.projects.contains(dir) && dir.starts_with(ws.projects()) {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

/// The shape most of the footage was filmed in, from the width and height of each file. None when
/// nothing says.
pub fn footage_canvas(footage: impl IntoIterator<Item = (u32, u32)>) -> Option<Canvas> {
    let (mut wide, mut tall) = (0, 0);
    for (width, height) in footage {
        wide += usize::from(width > height);
        tall += usize::from(height > width);
    }
    match wide.cmp(&tall) {
        std::cmp::Ordering::Greater => Some(Canvas::landscape()),
        std::cmp::Ordering::Less => Some(Canvas::vertical()),
        std::cmp::Ordering::Equal => None,
    }
}

/// Whether the shape of the video cuts off so much of a main clip's picture that it matters which
/// part stays.
pub(crate) fn cuts_much(p: &Project, item: &Item) -> bool {
    let Some(clip) = item.clip().filter(|clip| clip.fit == Fit::Cover) else {
        return false;
    };
    let part = clip.crop.unwrap_or(Rect::FULL);
    p.asset(&clip.asset).is_some_and(|asset| {
        let source = asset.width as f32 * part.w / (asset.height as f32 * part.h).max(1.0);
        let shown = p.canvas.width as f32 / p.canvas.height as f32;
        source > 0.0 && (source / shown).min(shown / source) < 0.7
    })
}

/// The canvas of a first cut when nobody asked for a shape. Shorts and clips are for a phone, and a
/// faceless video follows the style. Everything else keeps the shape of its footage, so little of
/// it is cut off.
pub fn usual_canvas(
    kind: VideoKind,
    footage: impl IntoIterator<Item = (u32, u32)>,
    style: Canvas,
) -> Canvas {
    match kind {
        VideoKind::TalkingHeadShort | VideoKind::Clips => Canvas::vertical(),
        VideoKind::Explainer => style,
        VideoKind::Vlog | VideoKind::Promo | VideoKind::MusicVideo => {
            footage_canvas(footage).unwrap_or(style)
        }
        VideoKind::TalkingHeadLong
        | VideoKind::Tutorial
        | VideoKind::Podcast
        | VideoKind::Documentary => footage_canvas(footage).unwrap_or_else(Canvas::landscape),
    }
}

pub(crate) struct Job<'a> {
    pub ws: &'a Workspace,
    pub req: &'a EditRequest,
    pub style: Style,
    pub report: EditReport,
    approve_pictures: &'a mut dyn FnMut(&PictureQuote) -> Result<f64>,
    cancel: generate::Stop,
}

impl Job<'_> {
    /// Fails with [`CANCELLED`] once the edit was cancelled.
    fn gate(&self) -> Result<()> {
        gate(&self.cancel)
    }

    /// The music somebody asked for: their file, or `seconds` of what VeeCut makes.
    fn asked_music(&self, dir: &Path, seconds: f64) -> Result<Option<PathBuf>> {
        let made = |bed| sfx::bed(&dir.join("media"), bed, seconds.max(sfx::SHORTEST));
        match (&self.req.music, self.req.bed) {
            (Some(file), _) => Ok(Some(file.clone())),
            (None, bed) => bed.map(made).transpose(),
        }
    }
}

fn gate(cancel: &generate::Stop) -> Result<()> {
    if cancel.is_stopped() {
        bail!(CANCELLED);
    }
    Ok(())
}

impl Job<'_> {
    /// `topic` is the video's opening line (or name) from the recipe's full list, so pictures for
    /// later lines stay on the subject.
    fn pictures(
        &mut self,
        dir: &Path,
        project: &mut Project,
        lines: &[PictureLine<'_>],
        topic: &str,
        progress: &mut dyn FnMut(&str),
    ) -> Result<Vec<Option<String>>> {
        if lines.is_empty() {
            return Ok(Vec::new());
        }
        self.gate()?;
        let style = self
            .req
            .picture_style
            .as_deref()
            .context("picture generation is not enabled")?;
        let hf = generate::Higgsfield::find()
            .context("Higgsfield is not installed; install its official CLI, then run `veecut connect higgsfield`")?;
        let pictures = generate::pictures_for_lines_until(
            self.ws,
            &hf,
            lines,
            topic,
            style,
            project,
            dir,
            &Config::load()?.higgsfield_limits(),
            self.approve_pictures,
            progress,
            &self.cancel,
        )?;
        let count = pictures.files.iter().flatten().count();
        self.report.summary.push(format!(
            "{count} AI-generated pictures made with Higgsfield"
        ));
        self.report.review.extend(pictures.review);
        self.report.fixes.extend(pictures.fixes);
        Ok(pictures
            .files
            .into_iter()
            .map(|picture| picture.map(|p| p.asset))
            .collect())
    }

    /// The canvas for this edit: the request's, else see [`usual_canvas`].
    fn canvas(&self, source_fps: f64) -> Canvas {
        let mut canvas = self.req.canvas.clone().unwrap_or_else(|| {
            let cutaways = match self.req.kind {
                VideoKind::Vlog | VideoKind::Promo | VideoKind::MusicVideo => &self.req.broll[..],
                _ => &[],
            };
            let files = self.req.sources.iter().chain(cutaways);
            let footage = files.filter_map(|file| media::probe(file).ok());
            let style = self.style.canvases().swap_remove(0);
            usual_canvas(self.req.kind, footage.map(|f| (f.width, f.height)), style)
        });
        if self.req.canvas.is_none() {
            canvas.fps = match source_fps {
                f if (f - 25.0).abs() < 0.6 => 25.0,
                f if (f - 24.0).abs() < 0.6 || (f - 23.976).abs() < 0.05 => 24.0,
                _ => 30.0,
            };
        }
        canvas
    }

    /// Creates the project with the user's style applied and the chosen canvas.
    fn start(&mut self, name: &str, canvas: Canvas) -> Result<(PathBuf, Project)> {
        self.gate()?;
        let (begun, mut project) = self.ws.begin_project(name, self.req.kind, canvas.clone())?;
        let dir = begun.dir.clone();
        self.report.begun.push(begun);
        self.style.apply_to(&mut project);
        project.canvas = canvas;
        self.report.started.push(dir.clone());
        Ok((dir, project))
    }

    /// What somebody called it, else what its files are called. A story told over pictures takes
    /// it from the voice, which has the name of its script.
    fn name(&self) -> String {
        let req = self.req;
        let faceless = req.script.is_some() || req.kind == VideoKind::Explainer;
        let voice = req.voice.as_slice();
        let files = match () {
            () if faceless && !voice.is_empty() => voice,
            () if !req.sources.is_empty() => &req.sources,
            () if !voice.is_empty() => voice,
            () => req.music.as_slice(),
        };
        let named = || named::video_name(files.iter().map(PathBuf::as_path), req.kind);
        req.name.clone().unwrap_or_else(named)
    }

    fn cut_settings(&self) -> CutSettings {
        let tight = self.style.pace() == Pace::Tight || self.req.kind == VideoKind::Clips;
        // Herk Edit Kit: 0.55 s keeps natural rhythm; its measured reel style leaves pauses
        // between phrases under about 0.2 s.
        let min_silence = match (tight, self.req.kind) {
            (true, _) => 0.25,
            _ if self.style.pace() == Pace::Calm => crate::style::LONG_PAUSE,
            (false, VideoKind::Podcast) => 0.8,
            (false, _) => 0.55,
        };
        CutSettings {
            min_silence,
            ..CutSettings::default()
        }
    }

    fn language(&self) -> Option<String> {
        self.req
            .language
            .clone()
            .or_else(|| style_language(&self.style))
    }

    /// The words of an asset, saved in the project folder. `samples` is its sound, see [`pcm`].
    fn transcript(
        &self,
        dir: &Path,
        project: &Project,
        asset_id: &str,
        samples: &[f32],
        progress: &mut dyn FnMut(&str),
    ) -> Result<Transcript> {
        self.gate()?;
        let asset = project
            .asset(asset_id)
            .context("transcript of an unknown asset")?;
        let transcript = hear(
            self.ws,
            &Recording {
                file: &project.asset_path(dir, asset),
                duration: asset.duration,
                samples,
            },
            asset_id,
            &self.transcribe_options()?,
            &self.cancel,
            progress,
        )?;
        transcript.save(&transcript_path(dir, asset_id))?;
        Ok(transcript)
    }

    fn transcribe_options(&self) -> Result<TranscribeOptions> {
        let opts = if let Some(opts) = &self.req.transcribe {
            let mut opts = opts.clone();
            if opts.language.is_none() {
                opts.language = self.language();
            }
            opts
        } else {
            transcribe_options(self.language())?
        };
        Ok(opts)
    }

    /// Saves, renders a draft when asked, checks it, and records the result.
    fn finish(
        &mut self,
        dir: &Path,
        project: &mut Project,
        progress: &mut dyn FnMut(&str),
    ) -> Result<()> {
        self.gate()?;
        aim_clips_at_faces(project);
        faces::keep_whole(project, &[])?;
        if let Some(name) = self.req.skill.clone() {
            let skill_dir = skill_look_dir(self.ws, &name)?;
            let n = crate::look::apply(
                self.ws,
                project,
                dir,
                &skill_dir,
                &crate::look::ApplyInput::default(),
            )?;
            self.report
                .summary
                .push(format!("Applied look {name} ({n} changes)"));
        }
        finalize_caption_placement(self, dir, project)?;
        project.normalize();
        project
            .validate()
            .context("the recipe built an invalid project")?;
        self.gate()?;
        self.ws.save_project(dir, project)?;
        if let Some(at) = self.report.begun.iter().position(|begun| begun.dir == dir) {
            self.report.begun.remove(at).done();
        }
        self.report.projects.push(dir.to_path_buf());
        if !self.req.render {
            return self.check_words(dir, project, None, progress);
        }
        let slug = dir
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        let out = self.ws.next_draft_path(&slug)?;
        self.render_draft(dir, project, &out, progress)?;
        self.check_words(dir, project, Some(&out), progress)?;
        // Style format `both`: the other shape too, from the same edit. Positions are fractions
        // of the frame and the crop follows the face, so text and framing re-place themselves.
        if self.style.format == Format::Both && self.req.canvas.is_none() {
            let mut other = project.clone();
            let flip = if other.canvas.height > other.canvas.width {
                Canvas::landscape()
            } else {
                Canvas::vertical()
            };
            other.canvas.width = flip.width;
            other.canvas.height = flip.height;
            follow(&mut other, &[])?;
            faces::keep_whole(&mut other, &[])?;
            let stem = out
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string();
            let alt = out.with_file_name(format!(
                "{stem}-{}.mp4",
                flip.aspect_name().replace(':', "x")
            ));
            self.render_draft(dir, &other, &alt, progress)?;
        }
        Ok(())
    }

    /// Recipes that cut speech listen to what they made, the draft or else the edit's sound, and
    /// say which words are gone. The rest of the checks cannot tell a ruined edit from a good one.
    fn check_words(
        &mut self,
        dir: &Path,
        project: &Project,
        draft: Option<&Path>,
        progress: &mut dyn FnMut(&str),
    ) -> Result<()> {
        self.report.cut_off.push(Vec::new());
        if matches!(
            self.req.kind,
            VideoKind::Vlog | VideoKind::Promo | VideoKind::MusicVideo
        ) || Transcript::load(&dir.join("transcript.json")).is_ok_and(|t| sample::is_script(&t))
        {
            return Ok(());
        }
        self.gate()?;
        progress("Checking that no word was lost");
        let checked = (|| {
            let opts = self.transcribe_options()?;
            let mix = tempfile::Builder::new().suffix(".wav").tempfile()?;
            let sound = match draft {
                Some(draft) => draft,
                None => {
                    render::mix_audio(project, dir, mix.path(), None, false)?;
                    mix.path()
                }
            };
            qa::check_words(project, dir, sound, &opts, progress, &self.cancel)
        })();
        self.gate()?;
        match checked {
            Ok(checked) => {
                let words = checked.cut_off();
                match cut_off(project, &words) {
                    Some(says) => self.report.review.push(says),
                    None => self.report.summary.push(format!(
                        "Checked the words: all {} are in the edit",
                        checked.expected
                    )),
                }
                if let Some(last) = self.report.cut_off.last_mut() {
                    *last = words;
                }
            }
            Err(e) => self.report.review.push(format!(
                "VeeCut could not check that no word was lost ({e:#}). Listen to the whole edit once."
            )),
        }
        Ok(())
    }

    fn render_draft(
        &mut self,
        dir: &Path,
        project: &Project,
        out: &Path,
        progress: &mut dyn FnMut(&str),
    ) -> Result<()> {
        self.gate()?;
        progress(&format!("Rendering {}", out.display()));
        self.gate()?;
        let mut opts = RenderOptions::for_canvas(&project.canvas, Quality::Draft);
        opts.replace_existing = false;
        let mut last = -1.0;
        let cancel = self.cancel.clone();
        let exported = render::export(project, dir, out, &opts, &mut |p| {
            if cancel.is_stopped() {
                return false;
            }
            if p.total > 0.0 && p.done - last >= p.total / 10.0 {
                last = p.done;
                progress(&format!("{} {:.0}%", p.stage, 100.0 * p.done / p.total));
                if cancel.is_stopped() {
                    return false;
                }
            }
            true
        })?;
        self.gate()?;
        match qa::check_with(out, exported.loudness) {
            Ok(report) => self
                .report
                .summary
                .extend(report.problems.iter().map(|p| format!("Check: {p}"))),
            Err(e) => self
                .report
                .summary
                .push(format!("Check could not run: {e:#}")),
        }
        self.report.drafts.push(out.to_path_buf());
        Ok(())
    }
}

fn skill_look_dir(ws: &Workspace, name: &str) -> Result<PathBuf> {
    if name.is_empty()
        || name.contains(['/', '\\', '\0'])
        || name == "."
        || name == ".."
        || name.contains("..")
    {
        bail!("skill {name:?} is not an installed skill name");
    }
    let dir = ws.skill_dirs()[0].join(name);
    if !dir.is_dir() {
        bail!("skill {name} is not installed");
    }
    if !dir.join(crate::look::LOOK_FILE).is_file() {
        bail!("skill {name} has no veecut.toml");
    }
    Ok(dir)
}

/// Per clip: the speaker's face where this part of the source shows it, so a crop and the
/// punch-ins inside it follow a speaker who moves, and one false detection cannot drag them off.
/// Only clips a recipe already aimed (focus set) and whose source has face boxes change. A zoom
/// without its own focus gets the face over its own stretch. Where another person speaks, or the
/// recording shows another shot, their face says nothing about this one's.
pub(crate) fn aim_clips_at_faces(project: &mut Project) {
    let faces = project.faces.clone();
    let cameras = project.cameras.clone();
    for item in &mut project.main_mut().items {
        let len = item.duration;
        let Some(clip) = item.clip_mut() else {
            continue;
        };
        let track = clip.focus.and(faces_of(&faces, &cameras, clip, len));
        let Some(track) = track else {
            continue;
        };
        let (src_in, speed) = (clip.src_in, clip.speed);
        if let Some(f) = face_between(track, src_in, src_in + len * speed) {
            clip.focus = Some(f);
        }
        for z in clip.zooms.iter_mut().filter(|z| z.focus.is_none()) {
            let (a, b) = (z.at.max(0.0), (z.at + z.duration).min(len));
            if b > a {
                z.focus = face_between(track, src_in + a * speed, src_in + b * speed);
            }
        }
    }
}

/// The faces that count for a clip `len` seconds long: those of whoever speaks in it.
fn faces_of<'f>(
    faces: &'f BTreeMap<String, Vec<FaceSample>>,
    cameras: &BTreeMap<String, crate::project::Camera>,
    clip: &crate::project::Clip,
    len: f64,
) -> Option<&'f [FaceSample]> {
    let track = faces.get(&clip.asset)?;
    let camera = cameras.get(&clip.asset);
    let turn = camera.and_then(|camera| camera.turn(clip.src_in + len * clip.speed / 2.0));
    Some(match turn {
        Some(turn) => {
            let from = track.partition_point(|face| face.t < turn.from);
            &track[from..track.partition_point(|face| face.t < turn.to).max(from)]
        }
        None => track,
    })
}

/// Face samples farther than this from a stretch (seconds) no longer say where the face is.
const FACE_REACH: f64 = 5.0;
/// Fewest samples a median is taken over; short stretches borrow their nearest neighbours.
const FACE_MIN_SAMPLES: usize = 5;

/// Median face center over source seconds `a..b`. A stretch with fewer than five samples borrows
/// the nearest ones within five seconds, so a single false detection in a short clip is outvoted.
fn face_between(track: &[FaceSample], a: f64, b: f64) -> Option<Point> {
    let gap = |s: &FaceSample| (a - s.t).max(s.t - b).max(0.0);
    let mut near: Vec<(f64, FaceSample)> = track
        .iter()
        .map(|s| (gap(s), *s))
        .filter(|(d, _)| *d <= FACE_REACH)
        .collect();
    near.sort_by(|x, y| x.0.total_cmp(&y.0));
    let inside = near.iter().take_while(|(d, _)| *d == 0.0).count();
    let picked: Vec<FaceSample> = near
        .into_iter()
        .take(inside.max(FACE_MIN_SAMPLES))
        .map(|(_, s)| s)
        .collect();
    analyze::focus(&picked)
}

/// The language `my-style.toml` names, or None to detect it.
fn style_language(style: &Style) -> Option<String> {
    let language = style.language.trim();
    (!language.is_empty() && language != "auto").then(|| language.to_string())
}

/// How config.toml says to transcribe.
pub(crate) fn transcribe_options(language: Option<String>) -> Result<TranscribeOptions> {
    let config = Config::load()?;
    Ok(TranscribeOptions {
        provider: match config.transcribe.provider.as_str() {
            "groq" => Some(Provider::Groq),
            "local" => Some(Provider::Local),
            _ => None,
        },
        language,
        model: Some(config.transcribe.local_model).filter(|m| !m.is_empty()),
        ..Default::default()
    })
}

/// A recording to listen to: its file, its length and its sound (see [`pcm`]).
struct Recording<'a> {
    file: &'a Path,
    duration: f64,
    samples: &'a [f32],
}

/// The words of `recording`. The workspace keeps them by what is heard, so another project with the
/// same recording, under any file name, does not listen to it again.
fn hear(
    ws: &Workspace,
    recording: &Recording,
    asset_id: &str,
    opts: &TranscribeOptions,
    cancel: &generate::Stop,
    progress: &mut dyn FnMut(&str),
) -> Result<Transcript> {
    // The sample recording carries its own words: no transcriber, speech model or network.
    if let Some(words) = sample::transcript(recording.file, asset_id) {
        return Ok(words);
    }
    // So does a voice-over, in the spelling of its script.
    if let Some(words) = speak::words_of(recording.file, asset_id) {
        return Ok(words);
    }
    let name = recording.file.file_name().unwrap_or_default();
    let name = name.to_string_lossy();
    let kept = ws
        .projects()
        .join(".sources")
        .join(heard_key(recording, opts)?)
        .join("transcript.json");
    if let Ok(mut words) = Transcript::load(&kept) {
        progress(&format!("Using the words already heard in {name}"));
        words.asset = asset_id.to_string();
        return Ok(words);
    }
    progress(&format!("Transcribing {name}"));
    gate(cancel)?;
    let words = transcribe::transcribe(recording.file, asset_id, opts, progress, cancel)?;
    gate(cancel)?;
    words.save(&kept)?;
    Ok(words)
}

/// Names the words of a recording by its sound, which is much smaller than the video file, and by
/// how it is listened to.
fn heard_key(recording: &Recording, opts: &TranscribeOptions) -> Result<String> {
    use sha2::{Digest, Sha256};
    /// Raise it when words or their times are worked out another way, so that old ones are not used
    /// again.
    const HEARD: u32 = 4;
    let mut hash = Sha256::new();
    hash.update(serde_json::to_vec(&(
        HEARD,
        opts,
        transcribe::resolved_mode(opts),
    ))?);
    hash.update(recording.duration.to_le_bytes());
    let (blocks, tail) = recording.samples.as_chunks::<1024>();
    for block in blocks {
        hash.update(block.map(f32::to_le_bytes).as_flattened());
    }
    for sample in tail {
        hash.update(sample.to_le_bytes());
    }
    Ok(format!("{:x}", hash.finalize()))
}

/// The first asset transcribed in a project owns `transcript.json` (what `veecut transcript` and
/// caption rebuilds read); any other asset gets `transcript-<asset>.json`.
pub(crate) fn transcript_path(dir: &Path, asset_id: &str) -> PathBuf {
    let main = dir.join("transcript.json");
    match Transcript::load(&main) {
        Ok(t) if t.asset != asset_id => dir.join(format!("transcript-{asset_id}.json")),
        _ => main,
    }
}

/// Lays source ranges back to back on the main track.
pub(crate) fn lay_main(project: &mut Project, asset: &str, keeps: &[(f64, f64)]) -> Result<()> {
    let ops: Vec<Op> = keeps
        .iter()
        .filter(|(a, b)| b - a > 1.0 / project.canvas.fps)
        .map(|&(a, b)| Op::AddClip {
            asset: asset.into(),
            track: Some("main".into()),
            start: None,
            index: None,
            src_in: a,
            duration: Some(b - a),
            frame: None,
            volume: None,
            duck: None,
        })
        .collect();
    if ops.is_empty() {
        bail!("nothing is left after cutting; is there speech in this recording?");
    }
    ops::apply_all(project, &ops)?;
    Ok(())
}

/// Places a clip on an audio track at an exact time.
pub(crate) fn place_audio(
    project: &mut Project,
    track: &str,
    asset: &str,
    start: f64,
    src_in: f64,
    duration: f64,
    volume: f32,
    duck: bool,
) -> Result<String> {
    let done = ops::apply(
        project,
        &Op::AddClip {
            asset: asset.into(),
            track: Some(track.into()),
            start: Some(start),
            index: None,
            src_in,
            duration: Some(duration),
            frame: None,
            volume: Some(volume),
            duck: Some(duck),
        },
    )?;
    Ok(done.items[0].clone())
}

/// A track id for an audio track named `name`, created when missing.
pub(crate) fn audio_track(project: &mut Project, id_hint: &str, name: &str) -> Result<String> {
    if let Some(t) = project
        .tracks
        .iter()
        .find(|t| t.kind == TrackKind::Audio && (t.id == id_hint || t.name == name))
    {
        return Ok(t.id.clone());
    }
    let done = ops::apply(
        project,
        &Op::AddTrack {
            kind: TrackKind::Audio,
            name: Some(name.into()),
        },
    )?;
    Ok(done.items[0].clone())
}

/// The music bed: what was requested, or the first file in `my-sounds/music` when the style asks
/// for music. Herk Edit Kit: the bed sits about 11 dB under the voice and ducks under speech; the
/// first seconds are quieter.
pub(crate) fn music_bed(
    job: &mut Job,
    dir: &Path,
    project: &mut Project,
    ducked: bool,
) -> Result<()> {
    let file = match job.asked_music(dir, project.duration())? {
        None if job.style.sound() == Sound::SfxMusic => {
            first_audio(&job.ws.root.join("my-sounds/music"))
        }
        asked => asked,
    };
    let Some(file) = file else { return Ok(()) };
    if lay_music(job.ws, project, dir, &file, ducked)? {
        let summary = format!("Music: {}", music_name(&file));
        job.report.summary.push(summary);
    }
    Ok(())
}

/// What a report calls the music in `file`.
pub(crate) fn music_name(file: &Path) -> String {
    match sfx::made_bed(file) {
        Some(bed) => format!("{}, made by VeeCut", bed.label()),
        None => file
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into(),
    }
}

/// Whether an edit has something for music to play under.
pub fn has_content(project: &Project) -> bool {
    ops::end_without_music(project) > 0.0
}

/// The music of an edit: the first music file that plays on an audio track.
pub fn music(project: &Project) -> Option<&Asset> {
    project
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Audio)
        .flat_map(|track| &track.items)
        .filter_map(|item| project.asset(&item.clip()?.asset))
        .find(|asset| asset.role == AssetRole::Music)
}

/// Takes the music off the timeline. Its file stays in the project.
pub fn remove_music(project: &mut Project) -> Result<()> {
    let ops: Vec<Op> = project
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Audio)
        .flat_map(|track| &track.items)
        .filter(|item| {
            item.clip()
                .and_then(|clip| project.asset(&clip.asset))
                .is_some_and(|asset| asset.role == AssetRole::Music)
        })
        .map(|item| Op::Delete {
            item: item.id.clone(),
        })
        .collect();
    ops::apply_all(project, &ops)?;
    Ok(())
}

/// Puts `file` under the whole edit as its music, the way recipes do, in place of the music
/// there. It ducks when someone speaks in the edit. Does not save.
pub fn set_music(ws: &Workspace, project: &mut Project, dir: &Path, file: &Path) -> Result<()> {
    remove_music(project)?;
    if !has_content(project) {
        bail!("Add a clip first. Music follows the length of the edit.");
    }
    let ducked = !listen::speakers(project).is_empty();
    if !lay_music(ws, project, dir, file, ducked)? {
        bail!("{} is shorter than a second.", file.display());
    }
    Ok(())
}

/// A video without a camera became longer than `was` at its end: its background, its music and its
/// end card go on to the new end. `said` is every voice in it.
pub(crate) fn go_on(
    ws: &Workspace,
    project: &mut Project,
    dir: &Path,
    was: f64,
    said: &[Transcript],
) -> Result<()> {
    let end = ops::end_without_music(project);
    let ends = |item: &Item| (item.end() - was).abs() < 0.3;
    let cards = project.tracks.iter().flat_map(|track| &track.items);
    let cards = cards.filter(|item| {
        matches!(&item.body, ItemBody::Text(text) if text.preset == TextPreset::Cta) && ends(item)
    });
    let cards: Vec<Op> = cards
        .map(|item| Op::Move {
            item: item.id.clone(),
            start: Some(item.start + end - was),
            track: None,
            index: None,
        })
        .collect();
    ops::apply_all(project, &cards)?;
    let mut starts: Vec<f64> = (said.iter())
        .flat_map(|voice| finding::timeline(voice, project).sentences())
        .map(|sentence| sentence.start)
        .collect();
    starts.sort_by(f64::total_cmp);
    scenery::follow(project, &starts, end)?;
    // One song under all of it. Music that somebody put under a part stays there.
    let bed: Vec<Item> = project
        .tracks
        .iter()
        .flat_map(|track| &track.items)
        .filter(|item| {
            let asset = item.clip().and_then(|clip| project.asset(&clip.asset));
            asset.is_some_and(|asset| asset.role == AssetRole::Music)
        })
        .cloned()
        .collect();
    let song = |item: &Item| item.clip().map(|clip| clip.asset.clone());
    let (Some(first), Some(last)) = (bed.first(), bed.last()) else {
        return Ok(());
    };
    if first.start > 0.1 || !ends(last) || bed.iter().any(|item| song(item) != song(first)) {
        return Ok(());
    }
    let (Some(clip), Some(asset)) = (first.clip(), music(project)) else {
        return Ok(());
    };
    let file = project.asset_path(dir, asset);
    match sfx::made_bed(&file) {
        Some(kind) => {
            sfx::lay_bed(ws, project, dir, kind)?;
        }
        None => set_music(ws, project, dir, &file)?,
    }
    let as_it_was =
        serde_json::json!({ "volume": clip.volume, "duck": clip.duck, "muted": clip.muted });
    let id = music(project).map(|asset| asset.id.clone());
    let items = project.tracks.iter().flat_map(|track| &track.items);
    let laid: Vec<Op> = items
        .filter(|item| song(item).is_some() && song(item) == id)
        .map(|item| Op::Patch {
            item: item.id.clone(),
            patch: as_it_was.clone(),
        })
        .collect();
    ops::apply_all(project, &laid)?;
    Ok(())
}

/// The volume that keeps the music in `file` under the voice. A finished song is far louder than
/// somebody talking quietly, and quiet speech takes the music down less.
fn under_voice(project: &Project, dir: &Path, file: &Path) -> f32 {
    /// Right for most voices and songs, in dB. It never gets louder.
    const USUAL: f32 = -11.0;
    /// How far the music stays below somebody speaking, in dB.
    const BELOW: f32 = 14.0;
    let voice = look::voice_level(project, dir);
    let ducked = render::ducked_by(voice, project.audio.duck_db);
    let volume = sfx::loudness(file, None).map_or(USUAL, |song| voice - BELOW + ducked - song);
    10f32.powf(volume.min(USUAL) / 20.0)
}

/// Repeats `file` on the music track to the end of the edit, faded in and out. False when either
/// is too short.
fn lay_music(
    ws: &Workspace,
    project: &mut Project,
    dir: &Path,
    file: &Path,
    ducked: bool,
) -> Result<bool> {
    let id = ws.add_asset(project, dir, file, AssetRole::Music)?;
    let asset_len = project.asset(&id).map(|a| a.duration).unwrap_or(0.0);
    let total = project.duration();
    if asset_len < 1.0 || total <= 0.0 {
        return Ok(false);
    }
    let volume = if ducked {
        under_voice(project, dir, file)
    } else {
        1.0
    };
    let track = audio_track(project, "music", "Music")?;
    let mut t = 0.0;
    let mut ids = Vec::new();
    while total - t > 0.05 {
        let len = asset_len.min(total - t);
        ids.push(place_audio(
            project, &track, &id, t, 0.0, len, volume, ducked,
        )?);
        t += len;
    }
    if let (Some(first), Some(last)) = (ids.first().cloned(), ids.last().cloned()) {
        ops::apply(
            project,
            &Op::Patch {
                item: first,
                patch: serde_json::json!({ "fade_in": ops::MUSIC_FADE }),
            },
        )?;
        ops::apply(
            project,
            &Op::Patch {
                item: last,
                patch: serde_json::json!({ "fade_out": ops::MUSIC_FADE }),
            },
        )?;
    }
    Ok(true)
}

/// Sound effects on visible actions (text landing), never on every cut, cycling through the
/// files in `my-sounds/sfx` so repeats do not sound like a loop; without files, a soft tick from
/// the built-in synthesized kit (an idea from NextPhase Editor V1, whose kit is made in code).
/// Skipped for voice-only styles.
pub(crate) fn text_sfx(job: &mut Job, dir: &Path, project: &mut Project) -> Result<()> {
    if job.style.sound() == Sound::VoiceOnly {
        return Ok(());
    }
    let starts: Vec<f64> = project
        .tracks
        .iter()
        .filter(|t| !t.hidden)
        .flat_map(|t| t.items.iter())
        .filter(|i| matches!(i.body, ItemBody::Text(_)))
        .map(|i| i.start)
        .collect();
    if starts.is_empty() {
        return Ok(());
    }
    let own = sounds_at(job.ws, project, dir, &starts, 0.0)?;
    job.report.summary.push(if own {
        format!("Sound effects on {}", count(starts.len(), "text moment"))
    } else {
        "Put a soft tick where text appears".into()
    });
    Ok(())
}

/// A sound at each of `starts`: the user's own from `my-sounds/sfx` in turn (then true), else the
/// kit's soft tick set against the voice. `louder` moves both up or down in dB.
pub(crate) fn sounds_at(
    ws: &Workspace,
    project: &mut Project,
    dir: &Path,
    starts: &[f64],
    louder: f32,
) -> Result<bool> {
    let files = audio_files(&ws.root.join("my-sounds/sfx"));
    if files.is_empty() {
        let cues: Vec<sfx::Cue> = starts
            .iter()
            .map(|&at| sfx::Cue {
                at,
                sound: sfx::Sound::Tick,
            })
            .collect();
        let voice = project
            .assets
            .iter()
            .find(|a| matches!(a.role, AssetRole::Source | AssetRole::Voice) && a.has_audio)
            .and_then(|a| sfx::loudness(&project.asset_path(dir, a), None).ok())
            .unwrap_or(sfx::DEFAULT_VOICE_LUFS);
        sfx::place(ws, project, dir, &cues, Some(voice + louder))?;
        return Ok(false);
    }
    let mut ids = Vec::new();
    for file in &files {
        ids.push(ws.add_asset(project, dir, file, AssetRole::Sfx)?);
    }
    let track = audio_track(project, "sfx", "Sound effects")?;
    for (n, start) in starts.iter().enumerate() {
        let id = &ids[n % ids.len()];
        let len = project
            .asset(id)
            .map(|a| a.duration)
            .unwrap_or(0.0)
            .min(2.0);
        if len > 0.05 {
            place_audio(
                project,
                &track,
                id,
                (start - 0.05).max(0.0),
                0.0,
                len,
                0.5 * 10f32.powf(louder / 20.0),
                false,
            )?;
        }
    }
    Ok(true)
}

/// "1 pause", "5 pauses": a count with its noun, for the lines a recipe reports.
pub(crate) fn count(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

/// Big hook text over the first seconds, placed clear of the captions and, when known, the face.
pub(crate) fn hook(
    project: &mut Project,
    text: &str,
    until: f64,
    face: Option<Point>,
) -> Result<()> {
    let captions = if project.captions.mode == CaptionMode::Off {
        -1.0
    } else {
        project.captions.position
    };
    let clear =
        |y: f32| (y - captions).abs() >= 0.16 && face.is_none_or(|f| (y - f.y).abs() >= 0.2);
    let y = [0.52, 0.30, 0.15, 0.82]
        .into_iter()
        .find(|&y| clear(y))
        .unwrap_or(0.52);
    // Frame the shot first: the text has to clear the face where people see it.
    aim_clips_at_faces(project);
    faces::keep_whole(project, &[])?;
    let duration = until.clamp(1.5, 3.0);
    let mut text = Text {
        text: text.into(),
        preset: TextPreset::Hook,
        style: TextStyle::default(),
        position: Some(Point::new(0.5, y)),
        anim_in: Anim::Pop,
        anim_out: Anim::Fade,
        ..Default::default()
    };
    graphics::clear_text(project, &mut text, (0.0, duration), true);
    ops::apply(
        project,
        &Op::AddText {
            text: text.text,
            start: 0.0,
            duration,
            preset: text.preset,
            position: text.position,
            style: Some(text.style),
            anim_in: Some(text.anim_in),
            anim_out: Some(text.anim_out),
            track: None,
        },
    )?;
    Ok(())
}

/// Openings of a hello (lowercase, letters only). It is no reason to keep watching.
const GREETINGS: &[&str] = &[
    "hey",
    "yo",
    "welcome",
    "greetings",
    "good morning",
    "good afternoon",
    "good evening",
    "what's up",
    "kamusta",
    "kumusta",
    "magandang",
    "hola",
    "hallo",
    "bonjour",
    "salut",
    "ciao",
    "namaste",
    "salam",
];

/// A complete sentence that can stand alone as the opener: it ends with punctuation, needs nothing
/// that was said before it ([`analyze::stands_alone`]) and is not just a hello.
pub(crate) fn can_open(text: &str) -> bool {
    let text = text.trim();
    let said: Vec<String> = text
        .split_whitespace()
        .map(|word| {
            word.chars()
                .filter(|c| c.is_alphanumeric() || *c == '\'')
                .flat_map(char::to_lowercase)
                .collect()
        })
        .collect();
    let word = said.first().map_or("", String::as_str);
    // "Hey, stop wasting money on ads." says something after its hello. What follows a hi is the
    // speaker's name or what the video is about.
    let hello = ["hi", "hello"].contains(&word)
        || said.len() <= 6
            && (GREETINGS.contains(&word)
                || GREETINGS.contains(&said[..said.len().min(2)].join(" ").as_str()));
    !hello
        && text.ends_with(['.', '?', '!'])
        // "Did it?" and "That is why." need what was said before them.
        && analyze::stands_alone(text) > 0.9
}

/// A complete sentence of at most ten words that can open the video, preferring the opener or the
/// question in it, then the strongest one. None when nothing qualifies: a mid-video fragment is
/// worse than no hook.
pub(crate) fn hook_from(transcript: &Transcript) -> Option<(String, f64)> {
    // Whether a line stands alone nobody can tell here in another language.
    let known = |language: &str| {
        let language = language.to_lowercase();
        ["en", "tl", "fil"]
            .iter()
            .any(|known| language.starts_with(known))
    };
    if !transcript.language.as_deref().is_none_or(known) {
        return None;
    }
    // A pause inside a sentence would make two of it, and the second is a broken piece.
    let sentences = analyze::whole_sentences(transcript);
    // Where the speech model wrote no full stops, nobody knows for sure where a sentence begins.
    let ends = |at: usize| analyze::ended(&transcript.words[at].text);
    let fits = |s: &&crate::transcript::Sentence| {
        let sure = ends(s.end_word - 1) && (s.first == 0 || ends(s.first - 1));
        s.end_word - s.first <= 10 && sure && can_open(&s.text)
    };
    let first = sentences.first()?;
    let said: Vec<&str> = (transcript.words[first.first..first.end_word].iter())
        .map(|word| word.text.as_str())
        .collect();
    let picked = if fits(&first) {
        first.first..first.end_word
    } else if let Some(asked) = analyze::question_in(&said, 10) {
        first.first + asked.start..first.first + asked.end
    } else {
        // Further in only a strong line says more than none.
        const EARLY: usize = 3;
        const STRONG: f64 = 0.1;
        let strengths = analyze::strengths(transcript, &sentences);
        let lines = sentences.iter().zip(strengths).enumerate();
        let mut best: Option<(f64, &crate::transcript::Sentence)> = None;
        for (at, (line, strength)) in lines.filter(|(_, (line, _))| fits(line)) {
            let good = at < EARLY || strength.score >= STRONG;
            if good && best.is_none_or(|(score, _)| strength.score > score) {
                best = Some((strength.score, line));
            }
        }
        let line = best?.1;
        line.first..line.end_word
    };
    let asked = first.end_word > picked.start && first.text.trim_end().ends_with('?');
    let words = &transcript.words[picked];
    let last = words.len() - 1;
    let emphasis = analyze::emphasis(words);
    let mut marked = false;
    let mut text = String::new();
    for (at, (word, strong)) in words.iter().zip(emphasis).enumerate() {
        let said = word.text.trim();
        let core = said.trim_matches(|c: char| ",.;:!?".contains(c));
        // A question without its mark is no question.
        let mark = match said.rsplit_once(core).map_or("", |(_, mark)| mark) {
            _ if at == last && (asked || said.ends_with('?')) => "?",
            _ if at == last => "",
            mark => mark,
        };
        if core.is_empty() {
            continue;
        }
        if !text.is_empty() {
            text.push(' ');
        }
        if strong && !marked {
            marked = true;
            text.push_str(&format!("*{core}*{mark}"));
        } else {
            text.push_str(&format!("{core}{mark}"));
        }
    }
    let mut letters = text.chars();
    let start = letters.next()?.to_uppercase();
    Some((start.chain(letters).collect(), words[last].end))
}

/// Finds the speaker's face over time in `range` of `source` and keeps the boxes in the project
/// (`/faces`), where caption placement reads them. Returns the median face center, where
/// framing and punch-ins aim.
pub(crate) fn track_face(
    job: &mut Job,
    project: &mut Project,
    asset: &str,
    source: &Path,
    range: (f64, f64),
) -> Option<Point> {
    let seen = speaker::look(source, range, &job.cancel);
    let noted =
        seen.and_then(|seen| speaker::note_people(project, asset, source, &seen, &[], range));
    faces_found(job, project, asset, noted)
}

/// Reports whether the faces of `asset` are in the project now. A failed or empty search goes on
/// the review list: captions are then not checked against the face, and the report must not
/// suggest they were.
fn faces_found(job: &mut Job, project: &Project, asset: &str, noted: Result<()>) -> Option<Point> {
    if let Err(e) = noted {
        job.report.review.push(format!(
            "VeeCut could not look for your face ({e:#}). Check that the captions do not cover it."
        ));
        return None;
    }
    let focus = project
        .faces
        .get(asset)
        .and_then(|track| analyze::focus(track));
    // Once, also with several cameras or recordings.
    let (list, line) = match focus {
        Some(_) => (
            &mut job.report.summary,
            "Found your face, to keep captions off it",
        ),
        None => (
            &mut job.report.review,
            "VeeCut found no face. Check that the captions do not cover one.",
        ),
    };
    if !list.iter().any(|known| known == line) {
        list.push(line.into());
    }
    focus
}

/// Finish after recipe framing and look operations so review notes describe the saved draft.
fn finalize_caption_placement(job: &mut Job, dir: &Path, project: &mut Project) -> Result<()> {
    let text = project.tracks.iter().any(|t| {
        matches!(t.kind, TrackKind::Text | TrackKind::Overlay)
            && t.items.iter().any(|i| matches!(i.body, ItemBody::Text(_)))
    });
    if project.faces.is_empty() && !text {
        return Ok(());
    }
    let mut graphics = Graphics::new();
    graphics.load_project_fonts(project, dir);
    let reframes = graphics.caption_reframes(project, true);
    if !reframes.is_empty() {
        ops::apply_all(project, &reframes)?;
        job.report.summary.push(format!(
            "Moved the picture in {}, to make room for the captions",
            count(reframes.len(), "shot")
        ));
    }
    let report = graphics::caption_report(&mut graphics, project, 8);
    let first = |fit: FaceFit| {
        report
            .examples
            .iter()
            .find(|p| p.face == fit)
            .map(|p| p.start)
    };
    if report.moved > 0 {
        let one = graphics::in_one_place(&graphics.caption_placements(project));
        let place = if one { " in one place," } else { "" };
        (job.report.summary).push(format!("Kept captions{place} clear of faces and text"));
    }
    if report.hidden > 0 {
        let review: Vec<_> = graphics.caption_placements(project).into_iter()
            .filter(|page| page.face == FaceFit::Hidden)
            .map(|page| {
                Op::AddMarker {
                    at: -1.0,
                    note: format!(
                        "{REVIEW_PREFIX}The caption at {} is hidden: it has no free place. Zoom out there, or move the text it meets.",
                        clock(page.start),
                    ),
                }
            })
            .collect();
        ops::apply_all(project, &review)?;
        job.report.summary.push(format!(
            "Hid {} without a free place",
            count(report.hidden, "caption")
        ));
    }
    let over = |page: &&graphics::CaptionPlacement| page.face == FaceFit::Kept;
    let pages = graphics.caption_placements(project);
    if let Some(page) = pages.iter().find(over)
        && !project.captions.fixed
    {
        job.report.review.push(format!(
            "The caption at {} lies on somebody's face, since that picture leaves no room.",
            clock(page.start)
        ));
    }
    if report.gaps > 0 {
        let near = first(FaceFit::Unchecked)
            .map(|t| format!(" near {}", clock(t)))
            .unwrap_or_default();
        job.report.review.push(format!(
            "Look at the captions{near}. They may cover your face: VeeCut could not always see it."
        ));
    }
    Ok(())
}

/// Looks for people in the pictures and in the footage over the speaker, and moves the titles that
/// are there already off them. Captions keep clear of them by themselves.
pub(crate) fn find_picture_faces(job: &mut Job, project: &mut Project) -> Result<()> {
    let Some(dir) = job.report.started.last().cloned() else {
        return Ok(());
    };
    let clips = faces::pictures(project);
    faces::find(project, &dir, &clips, &mut || job.gate())?;
    faces::aim(project, &clips)?;
    let texts = project.tracks.iter().flat_map(|track| &track.items);
    let texts = texts.filter(|item| matches!(item.body, ItemBody::Text(_)));
    let texts: Vec<String> = texts.map(|item| item.id.clone()).collect();
    for covered in graphics::covered_faces(project, &texts) {
        if let Some(fix) = covered.fix {
            ops::apply(project, &fix)?;
        }
    }
    Ok(())
}

/// Captions from the transcripts, unless the style turns them off.
pub(crate) fn add_captions(
    job: &mut Job,
    project: &mut Project,
    transcripts: &[Transcript],
) -> Result<()> {
    if project.captions.mode == CaptionMode::Off {
        return Ok(());
    }
    find_picture_faces(job, project)?;
    if project.canvas.width > project.canvas.height && project.captions.position < 0.4 {
        // Under people and not beside their heads.
        project.captions.position = 0.8;
    }
    let pages = captions::apply(project, transcripts)?;
    job.report
        .summary
        .push(format!("Added {}", count(pages, "caption")));
    Ok(())
}

/// B-roll cutaways from `--broll`, Herk Edit Kit style: each file used once, full frame over the
/// speaker at a sentence start after the hook, spread evenly through the edit, never longer than
/// 3 s so the speaker is not gone for long. Footage plays muted; stills get a slow push-in.
pub(crate) fn place_broll(
    job: &mut Job,
    dir: &Path,
    project: &mut Project,
    transcripts: &[Transcript],
) -> Result<()> {
    if job.req.broll.is_empty() {
        return Ok(());
    }
    let mut ids = Vec::new();
    for file in &job.req.broll {
        ids.push(job.ws.add_asset(project, dir, file, AssetRole::Broll)?);
    }
    let total = project.duration();
    let sentences = transcripts.iter().flat_map(|transcript| {
        let sentences = transcript.sentences().into_iter();
        sentences.map(move |sentence| (&transcript.asset, sentence))
    });
    let moments: Vec<(f64, f64)> = sentences
        .filter_map(|(asset, s)| {
            let a = project.source_to_timeline(asset, s.start)?;
            let b = project
                .source_to_timeline(asset, (s.end - 0.05).max(s.start))
                .unwrap_or(a + 3.0);
            (a >= 3.0 && a < total - 2.0).then_some((a, b.max(a + 1.5)))
        })
        .collect();
    let placed = ids.len().min(moments.len());
    for (k, id) in ids.iter().take(placed).enumerate() {
        let (a, b) = moments[k * moments.len() / placed];
        cut_away(dir, project, id, "broll", a, (b - a).clamp(1.5, 3.0))?;
    }
    if placed < ids.len() {
        job.report.review.push(format!(
            "{} not used: you gave more than there are sentences.",
            count(ids.len() - placed, "extra clip or picture")
        ));
    }
    if placed > 0 {
        job.report.summary.push(format!(
            "Showed {} over your words",
            count(placed, "clip or picture")
        ));
    }
    Ok(())
}

/// Where in `source`, a video of `duration` seconds, to begin with `len` seconds of it: at or after
/// `from`, past the slate or title card it opens with, and without a black frame.
pub(crate) fn shows_from(source: &Path, duration: f64, from: f64, len: f64) -> f64 {
    let last = (duration - len).max(0.0);
    let from = from.max(edges::past_card(source)).min(last);
    beat::lit_run(source, from, len, duration)
        .or_else(|| beat::lit_run(source, 0.0, len, duration))
        .unwrap_or(from)
}

/// One full-frame cutaway over `track` from `start`, for `len` seconds or as long as the footage
/// lasts. Footage plays muted; stills get a slow push-in. Returns the new item's id.
pub(crate) fn cut_away(
    dir: &Path,
    project: &mut Project,
    asset: &str,
    track: &str,
    start: f64,
    len: f64,
) -> Result<String> {
    let footage = project.asset(asset).context("B-roll asset vanished")?;
    let is_image = footage.kind == AssetKind::Image;
    let (len, src_in) = if is_image {
        (len, 0.0)
    } else {
        let (long, file) = (footage.duration, project.asset_path(dir, footage));
        let len = len.min(long);
        (len, shows_from(&file, long, long * 0.1, len))
    };
    let done = ops::apply(
        project,
        &Op::AddClip {
            asset: asset.into(),
            track: Some(track.into()),
            start: Some(start),
            index: None,
            src_in,
            duration: Some(len),
            frame: None,
            volume: None,
            duck: None,
        },
    )?;
    let id = done.items[0].clone();
    let patch = if is_image {
        serde_json::json!({ "muted": true, "ken_burns": KenBurns { from_scale: 1.0, to_scale: 1.08, from_focus: None, to_focus: None, smooth: false, phase: [0.0, 1.0] } })
    } else {
        serde_json::json!({ "muted": true })
    };
    ops::apply(
        project,
        &Op::Patch {
            item: id.clone(),
            patch,
        },
    )?;
    Ok(id)
}

pub(crate) fn audio_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| media::kind_by_name(p) == Some(AssetKind::Audio))
                .collect()
        })
        .unwrap_or_default();
    files.sort();
    files
}

/// The first sound file in a folder.
pub fn first_audio(dir: &Path) -> Option<PathBuf> {
    audio_files(dir).into_iter().next()
}

/// Mono PCM of an asset at 16 kHz, for analysis.
pub(crate) fn pcm(project: &Project, dir: &Path, asset_id: &str) -> Result<Vec<f32>> {
    let asset = project.asset(asset_id).context("unknown asset")?;
    media::pcm_mono(&project.asset_path(dir, asset), SAMPLE_RATE, None)
}

pub(crate) const SAMPLE_RATE: u32 = 16_000;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explainer_motion_api_and_invalid_kind_fail_before_workspace_access() {
        assert_eq!(EditRequest::new(VideoKind::Explainer).motion, None);
        for motion in ExplainerMotion::ALL {
            assert_eq!(motion.slug().parse::<ExplainerMotion>().unwrap(), motion);
            assert_eq!(serde_json::to_value(motion).unwrap(), motion.slug());
            assert!(!motion.label().is_empty());
        }
        assert!(
            "orbit"
                .parse::<ExplainerMotion>()
                .unwrap_err()
                .to_string()
                .contains("hold, push or glide")
        );
        let ws = Workspace {
            root: "/nonexistent/veecut-motion-test".into(),
        };
        let mut req = EditRequest::new(VideoKind::Podcast);
        req.motion = Some(ExplainerMotion::Hold);
        let error = edit(&ws, &req, &mut |_| {}, &mut |q| Ok(q.credits))
            .unwrap_err()
            .to_string();
        assert!(error.contains("only supported for explainer"), "{error}");
    }

    #[test]
    fn unsupported_picture_kind_refuses_before_workspace_or_approval() {
        let ws = Workspace {
            root: "/nonexistent/veecut-pictures-test".into(),
        };
        let mut req = EditRequest::new(VideoKind::Podcast);
        req.picture_style = Some("paper collage".into());
        let error = edit(&ws, &req, &mut |_| {}, &mut |_| {
            panic!("must not quote unsupported kinds")
        })
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("explainer, promo, music-video and documentary"),
            "{error}"
        );
    }

    fn words(text: &str) -> Transcript {
        let words = text
            .split_whitespace()
            .enumerate()
            .map(|(i, w)| crate::transcript::TranscriptWord {
                text: w.into(),
                start: i as f64 * 0.4,
                end: i as f64 * 0.4 + 0.3,
                confidence: None,
            })
            .collect::<Vec<_>>();
        Transcript {
            asset: "a".into(),
            provider: "test".into(),
            language: None,
            duration: words.last().map_or(0.0, |w| w.end),
            words,
        }
    }

    #[test]
    fn a_script_needs_a_kind_without_a_face_and_pictures_before_it_is_spoken() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(tmp.path()).unwrap();
        let error = |change: fn(&mut EditRequest)| {
            let mut req = EditRequest::new(VideoKind::Documentary);
            req.script = Some(Speak::new("Nobody says this."));
            change(&mut req);
            let mut spoke = false;
            let error = edit(&ws, &req, &mut |_| spoke = true, &mut |q| Ok(q.credits));
            assert!(!spoke);
            error.unwrap_err().to_string()
        };
        assert!(error(|_| {}).contains("needs pictures"));
        assert!(error(|req| req.kind = VideoKind::Vlog).contains("vlog needs a recording"));
        assert!(error(|req| req.voice = Some("me.m4a".into())).contains("not both"));
        assert!(std::fs::read_dir(ws.projects()).unwrap().next().is_none());
    }

    #[test]
    fn a_spoken_script_is_edited_whole_in_its_own_words_under_pictures() {
        // A person who repeats himself like this is cut.
        let text = "This is a very, very good day. This is a very good story. It costs ₱1,500 to tell, and the last line says goodbye.";
        for kind in [VideoKind::Explainer, VideoKind::Documentary] {
            let tmp = tempfile::tempdir().unwrap();
            let ws = Workspace::init(&tmp.path().join("ws")).unwrap();
            let spoken = speak::tests::spoken(tmp.path(), text);
            let mut req = EditRequest::new(kind);
            req.script = Some(Speak::new(text));
            req.voice = Some(speak::save_footage(&ws, &spoken).unwrap());
            req.name = Some("Script".into());
            req.render = false;
            for shade in [90, 160] {
                let picture = tmp.path().join(format!("{shade}.png"));
                image::RgbImage::from_pixel(640, 360, image::Rgb([shade; 3]))
                    .save(&picture)
                    .unwrap();
                req.broll.push(picture);
            }
            let mut job = Job {
                ws: &ws,
                req: &req,
                style: Style::default(),
                report: EditReport::default(),
                approve_pictures: &mut |q| Ok(q.credits),
                cancel: Default::default(),
            };
            match kind {
                VideoKind::Explainer => speech::explainer(&mut job, &mut |_| {}).unwrap(),
                _ => documentary::edit(&mut job, &mut |_| {}).unwrap(),
            }
            let p = ws.load_project(&job.report.projects[0]).unwrap().project;
            let voice = p.tracks.iter().find(|t| t.name == "Voice").unwrap();
            assert_eq!(voice.items.len(), 1, "{kind:?}");
            assert!((voice.items[0].duration - spoken.seconds).abs() < 0.05);
            let shown: Vec<&str> = captions::current(&p)
                .iter()
                .flat_map(|page| match &page.body {
                    ItemBody::Caption(caption) => &caption.words[..],
                    _ => &[],
                })
                .map(|word| word.text.as_str())
                .collect();
            assert_eq!(shown.join(" "), text, "{kind:?}");
            // Pictures from the first moment to the last.
            let mut pictures: Vec<(f64, f64)> = p
                .tracks
                .iter()
                .flat_map(|t| &t.items)
                .filter(|item| {
                    item.clip()
                        .and_then(|clip| p.asset(&clip.asset))
                        .is_some_and(|asset| asset.kind == AssetKind::Image)
                })
                .map(|item| (item.start, item.end()))
                .collect();
            pictures.sort_by(|a, b| a.0.total_cmp(&b.0));
            assert!(pictures.len() >= 2 && pictures[0].0 == 0.0, "{pictures:?}");
            for pair in pictures.windows(2) {
                assert!((pair[1].0 - pair[0].1).abs() < 1e-6, "{kind:?} {pair:?}");
            }
            assert!((pictures.last().unwrap().1 - spoken.seconds).abs() < 0.05);
        }
    }

    #[test]
    fn a_first_cut_keeps_the_shape_of_its_footage() {
        let (wide, tall) = ((1920, 1080), (1080, 1920));
        let shape = |kind, footage: &[(u32, u32)]| {
            usual_canvas(kind, footage.iter().copied(), Canvas::vertical()).aspect_name()
        };
        use VideoKind::{MusicVideo, Podcast, TalkingHeadShort, Vlog};
        assert_eq!(shape(Vlog, &[wide, tall, wide]), "16:9");
        assert_eq!(shape(MusicVideo, &[tall, tall, wide]), "9:16");
        assert_eq!(shape(Podcast, &[tall]), "9:16");
        assert_eq!(shape(TalkingHeadShort, &[wide]), "9:16", "for a phone");
        assert_eq!(
            (shape(Vlog, &[]), shape(Podcast, &[])),
            ("9:16".into(), "16:9".into())
        );
    }

    #[test]
    fn hook_never_opens_on_a_fragment_or_a_dangling_pronoun() {
        let long = "You know I got the opportunity to visit a place far away yesterday.";
        // Only fragments to choose from: no hook, so the recipe asks for one in the review.
        for tail in [
            "and covered by protective coverings.",
            "And covered by protective coverings.",
            "It was late.",
            "But then we left!",
        ] {
            assert!(
                hook_from(&words(&format!("{long} {tail}"))).is_none(),
                "{tail}"
            );
        }
        // Without a full stop before it, this may be the end of a sentence.
        let run = "we go on and on about the things we did in all of those years".repeat(3);
        assert!(hook_from(&words(&format!("{run} so the best part is hard. We left."))).is_none());
        // A fragment that would have been the opener is skipped for the next whole sentence.
        let (text, _) = hook_from(&words("And then we left. Why do you always quit?")).unwrap();
        assert_eq!(text.replace('*', ""), "Why do you always quit?");
        assert!(!can_open("Kasi ang Pilipino ay ginagamit sa Pilipinas."));
        // The second half of a sentence somebody paused in.
        let mut paused = words("We stacked some Pathfinder segments, and now we go!");
        for word in &mut paused.words[3..] {
            (word.start, word.end) = (word.start + 2.0, word.end + 2.0);
        }
        paused.words[0].text = "And".into();
        assert!(hook_from(&paused).is_none());
        // Unaffected: a plain sentence and a non-English opener.
        assert!(hook_from(&words("We walked home. Why do you quit?")).is_some());
        assert!(hook_from(&words("Kumusta. Ang Tagalog ay may apat na dialekto.")).is_some());
        // Tagalog fragments: nobody knows who or what these are about.
        for lost in [
            "Pilipino pa lang.",
            "Wala na akong masabi.",
            "Tulad ng iba sa Maynila.",
        ] {
            assert!(!can_open(lost), "{lost}");
        }
        assert!(can_open("Umalis na ako."));
        // In a language whose lines it cannot judge, it leaves the title out.
        let mut spanish = words("El vino de casa. Por eso nadie lo sabe todavía.");
        spanish.language = Some("es".into());
        assert!(hook_from(&spanish).is_none());
        // An answer, a reaction, and a question about something that is not in it.
        for lost in [
            "Did it?",
            "They did.",
            "No, I was an oddity.",
            "How do you feel about it?",
            "I mean, my husband was a teacher.",
            "Ibig sabihin, ang mga tao ay umuwi na.",
        ] {
            assert!(!can_open(lost), "{lost}");
        }
    }

    #[test]
    fn the_question_of_an_interview_is_the_title() {
        let title = |text: &str| hook_from(&words(text)).map(|(text, _)| text.replace('*', ""));
        let asked = "So Joanne, tell me, like, I have to think back, how did you decide to become \
                     an engineer and your drive to be in this room? No, I was an oddity.";
        let said = title(asked);
        assert_eq!(
            said.as_deref(),
            Some("How did you decide to become an engineer?")
        );
        for lost in [
            "If you had the chance to go to the moon, what would you do there first?",
            "Okay, tell me what happened next, what did they say about it?",
        ] {
            assert_eq!(title(&format!("{lost} They laughed.")), None, "{lost}");
        }
        let whole = title("Well, yes. Stop buying gear, start making videos.");
        assert_eq!(
            whole.as_deref(),
            Some("Stop buying gear, start making videos")
        );
    }

    #[test]
    fn a_hello_is_not_a_hook() {
        for hello in [
            "Hi everyone.",
            "Hi, this is Karl and today we fix a sink.",
            "Hello guys, welcome back!",
            "Welcome back to my channel.",
            "Good morning po sa lahat.",
            "What's up guys?",
            "Magandang umaga sa inyong lahat!",
        ] {
            assert!(!can_open(hello), "{hello}");
            let (text, _) = hook_from(&words(&format!("{hello} Why do you always quit?"))).unwrap();
            assert_eq!(text.replace('*', ""), "Why do you always quit?", "{hello}");
        }
        assert!(can_open("Hey, stop wasting your money on ads."));
        assert!(can_open("Good ideas start small."));
        assert!(!can_open(""));
    }

    #[test]
    fn each_clip_lists_only_what_there_is_to_check_in_it() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: dir.path().to_path_buf(),
        };
        let mut report = EditReport::default();
        report
            .review
            .push("The recording has two sound tracks.".into());
        let shared = report.review.clone();
        report.summary.push("Made 2 clips".into());
        for n in 1..=2 {
            let since = report.mark();
            let name = format!("Clip {n}");
            let made = ws.create_project(&name, VideoKind::Clips, Canvas::vertical());
            report.projects.push(made.unwrap().0);
            report.summary.push(format!("Added {n} captions"));
            report.review.push(format!("Listen at 0:0{n}."));
            if n == 2 {
                report.check("No opening title yet", Fix::OpeningTitle);
            }
            report.tell(&name, &shared, since);
        }
        save_receipts(&ws, &report);
        let checks = |at: usize| {
            let file = report.projects[at].join(crate::project::PROJECT_FILE);
            let project = Project::load(&file).unwrap();
            let notes: Vec<String> = open_notes(&project).map(|(_, note)| note.into()).collect();
            notes
        };
        let both = "The recording has two sound tracks.";
        assert_eq!(checks(0), [both, "Listen at 0:01."]);
        assert_eq!(checks(1), [both, "Listen at 0:02.", "No opening title yet"]);
        // The whole run says which clip a line is about, and still knows the way out of it.
        assert_eq!(report.review[1], "Clip 1: Listen at 0:01.");
        let help = &report.fixes[0];
        assert_eq!(help.0, "Clip 2: No opening title yet");
        assert!(report.review.contains(&help.0));
    }

    #[test]
    fn failed_edit_removes_the_project_it_started_but_keeps_finished_ones() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: dir.path().to_path_buf(),
        };
        let req = EditRequest::new(VideoKind::Clips);
        let mut job = Job {
            ws: &ws,
            req: &req,
            style: Style::default(),
            report: EditReport::default(),
            approve_pictures: &mut |q| Ok(q.credits),
            cancel: Default::default(),
        };
        let (done, _) = job.start("done", Canvas::vertical()).unwrap();
        job.report.projects.push(done.clone());
        let (half, _) = job.start("half", Canvas::vertical()).unwrap();
        assert!(half.exists());
        // Until it is finished no command takes it for a project, and none for one that was left.
        assert!(ws.list_projects().unwrap().is_empty());
        assert!(ws.take_back() && half.exists());
        discard_unfinished(&ws, &mut job.report);
        assert!(!half.exists());
        assert!(done.exists());
    }

    /// Two takes with sound and words that are known already, so no speech model runs.
    #[test]
    fn several_recordings_follow_each_other_with_their_own_words() {
        if crate::media::ffmpeg().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::init(dir.path()).unwrap();
        let mut req = EditRequest::new(VideoKind::Tutorial);
        req.render = false;
        let opts = TranscribeOptions {
            provider: Some(Provider::Local),
            // No such model: only words that are kept from before come back.
            model: Some("none".into()),
            ..Default::default()
        };
        req.transcribe = Some(opts.clone());
        for (name, tone, said) in [
            ("one.mp4", 440, "Open the first menu."),
            ("two.mp4", 550, "Then press the second button."),
        ] {
            let file = dir.path().join(name);
            let mut cmd = crate::media::ffmpeg_command().unwrap();
            cmd.args(["-y", "-f", "lavfi", "-i", "color=c=gray:s=320x180:r=10:d=4"])
                .args(["-f", "lavfi", "-i"])
                .arg(format!("sine=frequency={tone}:duration=4"))
                .args(["-c:v", "libx264", "-preset", "ultrafast", "-c:a", "aac"])
                .arg(&file);
            crate::media::run(&mut cmd).unwrap();
            let recording = Recording {
                file: &file,
                duration: media::probe(&file).unwrap().duration,
                samples: &media::pcm_mono(&file, SAMPLE_RATE, None).unwrap(),
            };
            let key = heard_key(&recording, &opts).unwrap();
            let kept = ws.projects().join(".sources").join(key);
            words(said).save(&kept.join("transcript.json")).unwrap();
            req.sources.push(file);
        }
        let report = edit(&ws, &req, &mut |_| {}, &mut |q| Ok(q.credits)).unwrap();
        let project = ws.load_project(&report.projects[0]).unwrap().project;
        let shown: Vec<_> = (project.main().items.iter())
            .map(|item| project.asset(&item.clip().unwrap().asset).unwrap())
            .map(|asset| asset.path.file_name().unwrap().to_owned())
            .collect();
        assert!(shown.contains(&"one.mp4".into()) && shown.contains(&"two.mp4".into()));
        assert!(shown.is_sorted(), "{shown:?}");
        let captions = project.track_of_kind(TrackKind::Captions).unwrap();
        let said: Vec<String> = (project.tracks[captions].items.iter())
            .filter_map(|item| match &item.body {
                ItemBody::Caption(page) => Some(page.words.iter().map(|w| w.text.clone())),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(
            said.join(" "),
            "Open the first menu. Then press the second button."
        );
    }

    #[test]
    fn a_recipe_that_cuts_speech_never_ends_without_a_word_check() {
        if crate::media::ffprobe().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::init(dir.path()).unwrap();
        let (edit, mut project) = ws
            .create_project("Talk", VideoKind::Tutorial, Canvas::landscape())
            .unwrap();
        let sound = sfx::kit(&ws).unwrap().remove(0).path;
        project.assets.push(Asset {
            id: "a".into(),
            path: sound.clone(),
            kind: AssetKind::Audio,
            role: AssetRole::Voice,
            duration: 9.0,
            width: 0,
            height: 0,
            fps: 0.0,
            has_audio: true,
        });
        place_audio(&mut project, "music", "a", 0.0, 0.0, 3.0, 1.0, false).unwrap();
        let check = |kind, saved: &Transcript| {
            saved.save(&edit.join("transcript.json")).unwrap();
            let mut req = EditRequest::new(kind);
            // No such model: the check itself fails, without a download.
            req.transcribe = Some(TranscribeOptions {
                provider: Some(Provider::Local),
                model: Some("none".into()),
                ..Default::default()
            });
            let mut job = Job {
                ws: &ws,
                req: &req,
                style: Style::default(),
                report: EditReport::default(),
                approve_pictures: &mut |q| Ok(q.credits),
                cancel: Default::default(),
            };
            job.check_words(&edit, &project, Some(&sound), &mut |_| {})
                .unwrap();
            job.report.review
        };
        let said = words("Open the settings.");
        for kind in [
            VideoKind::Tutorial,
            VideoKind::Podcast,
            VideoKind::Explainer,
        ] {
            let review = check(kind, &said);
            assert!(review[0].contains("could not check"), "{review:?}");
        }
        // Nobody's speech is cut in a montage, and the sample recording needs no speech model.
        assert!(check(VideoKind::Vlog, &said).is_empty());
        let mut script = said;
        script.provider = "local:large-v3-turbo, misheard words corrected by hand".into();
        assert!(check(VideoKind::Tutorial, &script).is_empty());
    }

    #[test]
    fn a_recording_is_listened_to_once_in_a_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::init(dir.path()).unwrap();
        // No such files: whatever is not kept from before fails to be transcribed.
        let hear = |file: &str, samples: &[f32], duration, opts: &TranscribeOptions| {
            let recording = Recording {
                file: Path::new(file),
                duration,
                samples,
            };
            super::hear(
                &ws,
                &recording,
                "asset-7",
                opts,
                &Default::default(),
                &mut |_| {},
            )
        };
        let mut sound = vec![0.1; 3000];
        let mut opts = TranscribeOptions {
            provider: Some(Provider::Local),
            ..Default::default()
        };
        let first = Recording {
            file: Path::new("take.mp4"),
            duration: 24.0,
            samples: &sound,
        };
        assert!(hear("take.mp4", &sound, 24.0, &opts).is_err());
        let kept = ws
            .projects()
            .join(".sources")
            .join(heard_key(&first, &opts).unwrap());
        words("Kept from the first project.")
            .save(&kept.join("transcript.json"))
            .unwrap();

        let again = hear("renamed copy.mp4", &sound, 24.0, &opts).unwrap();
        assert_eq!(again.text(), "Kept from the first project.");
        assert_eq!(
            again.asset, "asset-7",
            "the words belong to the new project"
        );
        // Other sound at either end, another length or another language is another recording.
        assert!(hear("take.mp4", &sound, 25.0, &opts).is_err());
        sound[2999] = 0.2;
        assert!(hear("take.mp4", &sound, 24.0, &opts).is_err());
        sound[2999] = 0.1;
        sound[0] = 0.2;
        assert!(hear("take.mp4", &sound, 24.0, &opts).is_err());
        sound[0] = 0.1;
        opts.language = Some("tl".into());
        assert!(hear("take.mp4", &sound, 24.0, &opts).is_err());
    }

    #[test]
    fn the_hook_clears_the_face_as_it_is_framed_in_the_end() {
        let mut p = Project::new("t", VideoKind::TalkingHeadShort, Canvas::vertical());
        p.assets.push(Asset {
            id: "talk".into(),
            path: "talk.mp4".into(),
            kind: AssetKind::Video,
            role: AssetRole::Source,
            duration: 10.0,
            width: 1080,
            height: 1920,
            fps: 30.0,
            has_audio: true,
        });
        let faces = (0..40).map(|i| FaceSample {
            t: i as f64 * 0.25,
            x: 0.30,
            y: 0.36,
            w: 0.40,
            h: 0.24,
        });
        p.faces.insert("talk".into(), faces.collect());
        lay_main(&mut p, "talk", &[(0.0, 10.0)]).unwrap();
        let clip = p.main_mut().items[0].clip_mut().unwrap();
        clip.focus = Some(Point::new(0.5, 0.48));
        // The shot opens on a punch-in, which makes the face bigger.
        clip.zooms.push(crate::project::Zoom {
            at: 0.0,
            duration: 10.0,
            scale: 1.2,
            focus: Some(Point::new(0.5, 0.48)),
            ease: 0.0,
        });
        hook(
            &mut p,
            "Nobody tells you *this*",
            3.0,
            Some(Point::new(0.5, 0.48)),
        )
        .unwrap();
        let id = p.tracks[2].items[0].id.clone();
        let covered = graphics::covered_faces(&p, &[id]);
        assert!(covered.is_empty(), "{covered:?}");
    }

    #[test]
    fn new_music_replaces_the_old_and_follows_the_edit() {
        if crate::media::ffprobe().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::init(dir.path()).unwrap();
        let (edit, mut project) = ws
            .create_project("Music", VideoKind::default(), Canvas::square())
            .unwrap();
        let kit = sfx::kit(&ws).unwrap();
        let file = |sound| kit.iter().find(|k| k.sound == sound).unwrap().path.clone();
        let (outro, tick) = (file(sfx::Sound::Outro), file(sfx::Sound::Tick));
        let error = set_music(&ws, &mut project, &edit, &outro).unwrap_err();
        assert!(error.to_string().contains("Add a clip first"));

        let main_clip = |project: &mut Project, id: &str, kind, has_audio| {
            project.assets.push(Asset {
                id: id.into(),
                path: id.into(),
                kind,
                role: AssetRole::Source,
                duration: 9.0,
                width: 100,
                height: 100,
                fps: 30.0,
                has_audio,
            });
            lay_main(project, id, &[(0.0, 3.0)]).unwrap();
        };
        let bed = |project: &Project| -> Vec<(f64, f64, bool)> {
            let track = project.track_of_kind(TrackKind::Audio).unwrap();
            project.tracks[track]
                .items
                .iter()
                .map(|item| (item.start, item.end(), item.clip().unwrap().duck))
                .collect()
        };
        main_clip(&mut project, "picture", AssetKind::Video, false);
        // 2.5 s of music under 3 s of silent picture: twice, cut at the end, never ducked.
        set_music(&ws, &mut project, &edit, &outro).unwrap();
        let [first, second] = bed(&project)[..] else {
            panic!("{:?}", bed(&project));
        };
        assert!(first.0 == 0.0 && (second.1 - 3.0).abs() < 1e-6 && !first.2 && !second.2);

        main_clip(&mut project, "speaker", AssetKind::Video, true);
        set_music(&ws, &mut project, &edit, &outro).unwrap();
        let bed_now = bed(&project);
        assert!((bed_now.last().unwrap().1 - 6.0).abs() < 1e-6);
        assert!(bed_now.iter().all(|&(_, _, ducked)| ducked));
        assert_eq!(bed_now.len(), 3, "the old music is gone");
        project.validate().unwrap();

        assert!(music(&project).is_some());
        assert!(set_music(&ws, &mut project.clone(), &edit, &tick).is_err());
        remove_music(&mut project).unwrap();
        assert!(bed(&project).is_empty() && music(&project).is_none());
    }

    #[test]
    fn cancel_on_the_first_progress_line_leaves_no_project_folder() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::init(dir.path()).unwrap();
        let video = dir.path().join("talk.mp4");
        let mut cmd = crate::media::ffmpeg_command().unwrap();
        crate::media::run(
            cmd.args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=64x36:r=10:d=1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-shortest",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
            ])
            .arg(&video),
        )
        .unwrap();
        let mut req = EditRequest::new(VideoKind::TalkingHeadShort);
        req.sources = vec![video];
        req.render = false;
        req.name = Some("cancel-me".into());
        let cancel = generate::Stop::default();
        let error = edit_until(
            &ws,
            &req,
            &mut |_| cancel.stop(),
            &mut |quote| Ok(quote.credits),
            &cancel,
        )
        .unwrap_err()
        .to_string();
        assert!(error.contains(CANCELLED), "{error}");
        let left: Vec<_> = std::fs::read_dir(ws.projects())
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name())
            .collect();
        assert!(left.is_empty(), "unfinished project left behind: {left:?}");

        // The flag is read at every step, not only when a progress line arrives: one set
        // without any further line (as Studio's Cancel button does) stops the edit too.
        let silent = generate::Stop::default();
        silent.stop();
        let error = edit_until(&ws, &req, &mut |_| {}, &mut |q| Ok(q.credits), &silent)
            .unwrap_err()
            .to_string();
        assert!(error.contains(CANCELLED), "{error}");
        assert_eq!(std::fs::read_dir(ws.projects()).unwrap().count(), 0);
    }

    #[test]
    fn clips_aim_at_the_face_where_they_are_and_ignore_one_false_detection() {
        use crate::project::{Asset, Zoom};
        let mut p = Project::new("t", VideoKind::TalkingHeadShort, Canvas::vertical());
        p.assets.push(Asset {
            id: "a".into(),
            path: "a.mp4".into(),
            kind: AssetKind::Video,
            role: AssetRole::Source,
            duration: 30.0,
            width: 1920,
            height: 1080,
            fps: 30.0,
            has_audio: true,
        });
        // The speaker sits left for ten seconds, then right; one detection at 5.5 s is wrong.
        let track: Vec<FaceSample> = (0..40)
            .map(|k| {
                let t = k as f64 * 0.5;
                let x = if (t - 5.5).abs() < 1e-9 {
                    0.8
                } else if t < 10.0 {
                    0.3
                } else {
                    0.7
                };
                FaceSample {
                    t,
                    x,
                    y: 0.3,
                    w: 0.2,
                    h: 0.2,
                }
            })
            .collect();
        p.faces.insert("a".into(), track);
        for (src_in, duration) in [(0.0, 8.0), (5.0, 1.0), (12.0, 8.0)] {
            ops::apply(
                &mut p,
                &Op::AddClip {
                    asset: "a".into(),
                    track: Some("main".into()),
                    start: None,
                    index: None,
                    src_in,
                    duration: Some(duration),
                    frame: None,
                    volume: None,
                    duck: None,
                },
            )
            .unwrap();
        }
        for item in &mut p.main_mut().items {
            let clip = item.clip_mut().unwrap();
            clip.focus = Some(Point::new(0.5, 0.4));
        }
        p.main_mut().items[2].clip_mut().unwrap().zooms.push(Zoom {
            at: 1.0,
            duration: 2.0,
            scale: 1.15,
            focus: None,
            ease: 0.0,
        });
        aim_clips_at_faces(&mut p);
        let focus: Vec<Point> = p
            .main()
            .items
            .iter()
            .map(|i| i.clip().unwrap().focus.unwrap())
            .collect();
        assert!((focus[0].x - 0.4).abs() < 1e-5, "{focus:?}");
        // The one-second clip holds the false detection; its neighbours outvote it.
        assert!((focus[1].x - 0.4).abs() < 1e-5, "{focus:?}");
        assert!((focus[2].x - 0.8).abs() < 1e-5, "{focus:?}");
        assert!((focus[2].y - 0.4).abs() < 1e-5, "{focus:?}");
        let zoom = &p.main().items[2].clip().unwrap().zooms[0];
        assert!((zoom.focus.unwrap().x - 0.8).abs() < 1e-5);
    }
}
