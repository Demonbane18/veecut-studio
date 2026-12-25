//! From the box to an open editor: the request, the work with how far it is, and what became of
//! it.

use veecut_engine::{recipes, speak::Speak};

use super::{files::File, *};

/// A video being made.
pub(super) struct Work {
    job: Job<Made>,
    by_hand: bool,
}

enum Made {
    Cut(EditReport),
    ByHand(PathBuf),
    /// Nothing yet: the voice is not on this computer, or costs credits.
    NeedsVoice(VoiceNeed),
}

impl Start {
    /// Files that can be used.
    fn usable(&self) -> impl Iterator<Item = &File> {
        let files = self.files.list.iter();
        files.filter(|file| !matches!(file.seen, Some(Err(_))))
    }

    /// Whether free pictures are searched for.
    pub(super) fn finds(&self, kind: VideoKind) -> bool {
        let script = self.means(Some(kind)) == Means::Script;
        self.options.find && (script || kind == VideoKind::Documentary)
    }

    /// The shape somebody asked for, else what suits the kind and the footage.
    pub(super) fn canvas(&self, kind: VideoKind) -> Canvas {
        let usual = || recipes::usual_canvas(kind, self.footage(), Canvas::vertical());
        self.shape().unwrap_or_else(usual)
    }

    /// Width and height of what was given to look at.
    fn footage(&self) -> impl Iterator<Item = (u32, u32)> {
        let seen = self.seen().filter(|(what, _)| *what != InboxKind::Audio);
        seen.map(|(_, info)| (info.width, info.height))
    }

    fn shape(&self) -> Option<Canvas> {
        let shape = self.options.shape.or(self.read.shape)?;
        Canvas::from_aspect(shape)
    }

    /// How many pictures Higgsfield would be asked for.
    pub(super) fn missing_pictures(&self, kind: VideoKind) -> usize {
        let means = self.means(Some(kind));
        let lines = match means {
            Means::Lines | Means::Lyrics => self.read.lines,
            _ => 0,
        };
        let seconds = if means == Means::Script {
            self.read.words as f64 / 2.5
        } else {
            let seen = self.seen().filter(|(what, _)| *what != InboxKind::Image);
            seen.map(|(_, info)| info.duration).fold(0.0, f64::max)
        };
        let videos = self.has(InboxKind::Video);
        // The narration's own video is no picture for it.
        let given = videos + self.has(InboxKind::Image)
            - usize::from(kind == VideoKind::Explainer && means != Means::Script && videos > 0);
        pictures::missing(kind, lines, seconds, given)
    }

    /// Everything a price for pictures depends on.
    fn follow_price(&mut self) {
        let files: Vec<_> = self.files.paths().cloned().collect();
        let options = &self.options;
        let parts = (options.shape, &options.skill, options.find);
        let motion = options.motion.map(ExplainerMotion::slug);
        let kind = self.kind_now().map(VideoKind::slug);
        self.pictures
            .follow((kind, files, self.revision, parts, motion));
    }

    /// What to make, and the files that still need a part in it.
    /// `agreed`: what the person said yes to for the voice.
    pub(super) fn request(
        &self,
        kind: VideoKind,
        agreed: Option<&VoiceNeed>,
    ) -> (EditRequest, Vec<PathBuf>) {
        let mut request = EditRequest::new(kind);
        let options = &self.options;
        let words = self.words.trim();
        request.canvas = self.shape();
        match self.means(Some(kind)) {
            Means::Script => {
                request.script = Some(Speak {
                    voice: options.voice.clone(),
                    download: matches!(agreed, Some(VoiceNeed::Download(_))),
                    credits: match agreed {
                        Some(VoiceNeed::Credits(need)) => Some(need.credits),
                        _ => None,
                    },
                    ..Speak::new(words)
                });
            }
            Means::Lines | Means::Lyrics => request.copy = Some(words.to_owned()),
            Means::Nothing | Means::Wish => {}
        }
        request.find = self.finds(kind);
        if let Some(Song::Made(bed)) = self.song(Some(kind)) {
            request.bed = Some(bed);
        }
        if request.kind == VideoKind::Explainer {
            request.motion = options.motion;
        }
        let name = options.name.trim();
        let name = (!name.is_empty()).then(|| name.to_owned());
        request.name = name.or_else(|| self.files.name.clone());
        request.skill = options.skill.clone();
        request.pace = options.pace;
        request.clips = options.clips;
        if self.pictures.accepted().is_some() {
            request.picture_style = Some(generate::DEFAULT_PICTURE_STYLE.to_owned());
        }
        // The editor shows it as it is; Export makes the video.
        request.render = false;
        let mut rest = Vec::new();
        for file in self.usable() {
            let path = file.path.clone();
            match file.part {
                Some(Part::Voice) if request.script.is_none() => request.voice = Some(path),
                Some(Part::Cutaway) => request.broll.push(path),
                // VeeCut reads the script itself, so a sound beside it can only be its music.
                part if part == Some(Part::Song)
                    || request.script.is_some() && file.what == InboxKind::Audio =>
                {
                    request.music.get_or_insert(path);
                }
                _ => rest.push(path),
            }
        }
        (request, rest)
    }
}

/// What a line of the engine means to somebody who waits.
pub(super) fn step(line: &str) -> String {
    let words = [
        ("Looking at", "Looking at your files"),
        ("Loading the", "Listening to what is said"),
        ("Finding the spoken", "Listening to what is said"),
        ("Transcribing", "Listening to what is said"),
        ("Finding pauses", "Listening to what is said"),
        ("Downloading the voice", "Downloading the voice"),
        ("Downloading the program", "Downloading the voice"),
        ("Downloading the ff", "Getting ffmpeg"),
        ("Downloading the", "Downloading what listens to speech"),
        ("Model download", "Downloading"),
        ("Planning cuts", "Cutting the pauses"),
        ("Finding the face", "Keeping faces in the picture"),
        ("Finding the beat", "Finding the beat"),
        ("Syncing cameras", "Lining up the cameras"),
        ("Checking the words", "Checking what the voice said"),
        ("Finding footage", "Looking for pictures"),
        ("Checking picture prices", "Checking the price"),
        ("Checking the current price", "Checking the price again"),
        ("Creating a Higgsfield job", "Sending it to Higgsfield"),
        ("Waiting for Higgsfield", "Higgsfield is making it"),
        ("Downloading AI-generated", "Bringing it here"),
    ];
    if let Some(name) = line.strip_prefix("Preparing the voice of ") {
        return format!("Getting {name} ready");
    }
    if let Some(part) = line.strip_prefix("Voice download ") {
        return format!("Downloading the voice, {part}");
    }
    if let Some(rest) = line.strip_prefix("Searching footage for ") {
        return format!("Looking for {rest}");
    }
    if let Some(which) = line.strip_prefix("Speaking ") {
        return format!("Reading line {which}");
    }
    let known = words.iter().find(|(start, _)| line.starts_with(start));
    known.map_or_else(|| line.to_owned(), |(_, words)| (*words).to_owned())
}

/// A reason a person can act on, for the few the engine puts in the words of its command line.
fn plain(error: &str) -> String {
    let words = [
        (
            "nothing is left after cutting",
            "Nobody talks in this recording.",
        ),
        (
            "no words to say",
            "There is nothing to read out in this script.",
        ),
    ];
    let known = words.iter().find(|(part, _)| error.contains(part));
    known.map_or_else(|| error.to_owned(), |(_, words)| (*words).to_owned())
}

/// "0:28 → 0:18 · 12 captions · 1 to check", from the edit itself.
fn result_line(project: &Project) -> String {
    let after = project.duration();
    let mut parts = Vec::new();
    let used: HashSet<_> = project
        .main()
        .items
        .iter()
        .filter_map(|item| Some(item.clip()?.asset.as_str()))
        .collect();
    let lengths = project
        .assets
        .iter()
        .filter(|asset| asset.role == AssetRole::Source && asset.kind == AssetKind::Video)
        .filter(|asset| used.contains(asset.id.as_str()))
        .map(|asset| asset.duration);
    // The cameras of a podcast recorded the same talk.
    let recorded = match project.kind {
        VideoKind::Podcast => lengths.fold(0.0, f64::max),
        _ => lengths.sum(),
    };
    let (before, after) = (short_duration(recorded), short_duration(after));
    if cut_by_speech(project.kind) && recorded > project.duration() && before != after {
        parts.push(format!("{before} → {after}"));
    } else {
        parts.push(format!("{after} long"));
    }
    let count = |n: usize, one: &str, more: &str| {
        (n > 0).then(|| format!("{n} {}", if n == 1 { one } else { more }))
    };
    if !cut_by_speech(project.kind) {
        parts.extend(count(project.main().items.len(), "shot", "shots"));
    }
    let captions = project.tracks.iter();
    let captions = captions.filter(|track| track.kind == TrackKind::Captions);
    let captions = captions.map(|track| track.items.len()).sum();
    parts.extend(count(captions, "caption", "captions"));
    let open = inspector::pending_reviews(project).count();
    parts.extend(count(open, "to check", "to check"));
    parts.join(" · ")
}

/// A project with the files on its timeline as they are: videos and pictures one after another,
/// sounds under them.
fn lay_out(
    ws: &Workspace,
    name: &str,
    kind: VideoKind,
    canvas: Canvas,
    style: Option<&Path>,
    files: &[(PathBuf, InboxKind)],
    stop: &generate::Stop,
) -> Result<PathBuf> {
    /// How long a picture stays.
    const STILL: f64 = 4.0;
    let (dir, mut project) = ws.create_project(name, kind, canvas)?;
    // Sounds come last, once the pictures say how long the video is.
    let sound = |file: &&(PathBuf, InboxKind)| file.1 == InboxKind::Audio;
    let (sounds, pictures): (Vec<_>, Vec<_>) = files.iter().partition(sound);
    let fill = || -> Result<()> {
        for (path, what) in pictures.into_iter().chain(sounds) {
            anyhow::ensure!(!stop.is_stopped(), recipes::CANCELLED);
            let role = match what {
                InboxKind::Video => AssetRole::Source,
                InboxKind::Image => AssetRole::Image,
                InboxKind::Audio => AssetRole::Music,
            };
            let asset = ws.add_asset(&mut project, &dir, path, role)?;
            let mut op = add_clip(asset, 0.0);
            if let Op::AddClip {
                track,
                start,
                duration,
                ..
            } = &mut op
                && *what != InboxKind::Audio
            {
                *track = Some("main".into());
                *start = None;
                *duration = (*what == InboxKind::Image).then_some(STILL);
            }
            ops::apply(&mut project, &op)?;
        }
        if let Some(style) = style {
            let input = look::ApplyInput::default();
            look::apply(ws, &mut project, &dir, style, &input)?;
        }
        anyhow::ensure!(!stop.is_stopped(), recipes::CANCELLED);
        ws.save_project(&dir, &project)
    };
    if let Err(error) = fill() {
        // Nothing of the person's is in it: files stay where they are.
        let _ = std::fs::remove_dir_all(&dir);
        return Err(error);
    }
    Ok(dir)
}

/// The moment of a finished draft to look at first. Many begin black, with a title card or a fade,
/// so it is where somebody begins to speak.
fn greeting(project: &Project) -> f64 {
    let fade = project.main().items.first();
    let fade = fade.and_then(|item| Some(item.clip()?.fade_in));
    let pages = (project.tracks.iter()).filter(|track| track.kind == TrackKind::Captions);
    let first = pages.filter_map(|track| track.items.first());
    // The words have come in by then.
    let spoken = first.map(|page| page.start + (page.duration / 2.0).min(0.3));
    let spoken = spoken.min_by(f64::total_cmp);
    spoken.unwrap_or(0.0).max(fade.unwrap_or(0.0))
}

impl Studio {
    /// Runs the recipe for what is in the box on a worker thread; `poll_work` opens the result.
    /// `agreed`: what the person said yes to for the voice.
    pub(in crate::app) fn make_first_cut(&mut self, agreed: Option<VoiceNeed>) {
        let Some(kind) = self.start.kind_now().filter(|_| !self.start.working()) else {
            return;
        };
        let cap = self.start.pictures.accepted().map(|paid| paid.cap);
        let (mut request, files) = self.start.request(kind, agreed.as_ref());
        let ws = self.workspace.clone();
        self.start.error = None;
        self.start.more = false;
        self.start.voices_open = false;
        self.start.songs_open = false;
        self.browse.audio.player.stop();
        self.new_projects.clear();
        self.start.projects.made = 0;
        let job = Job::spawn_cancellable(move |progress, cancel| {
            let kind = request.kind;
            recipes::choose(&ws, &files, Some(kind), &mut request, progress)?;
            let mut approve = |quote: &_| pictures::approve(cap, quote);
            match recipes::edit_until(&ws, &request, progress, &mut approve, cancel) {
                Ok(report) => Ok(Made::Cut(report)),
                Err(error) => match VoiceNeed::of(&error) {
                    Some(need) => Ok(Made::NeedsVoice(need)),
                    None => Err(error),
                },
            }
        });
        self.start.work = Some(Work {
            job,
            by_hand: false,
        });
    }

    /// Opens the editor on the files as they are, or on nothing.
    pub(super) fn edit_by_hand(&mut self) {
        let start = &self.start;
        let kind = start.kind_now().unwrap_or_default();
        // Every kind keeps the shape of the footage here, unless somebody chose one.
        let canvas = start
            .shape()
            .or_else(|| recipes::footage_canvas(start.footage()))
            .unwrap_or_else(|| start.canvas(kind));
        let name = match (start.options.name.trim(), &start.files.name) {
            ("", Some(folder)) => folder.clone(),
            ("", None) => recipes::video_name(start.files.paths().map(PathBuf::as_path), kind),
            (name, _) => name.to_owned(),
        };
        let files: Vec<_> = start
            .usable()
            .map(|file| (file.path.clone(), file.what))
            .collect();
        let style = start.options.skill.as_ref().and_then(|name| {
            let mut styles = self.services.look_skills();
            Some(styles.find(|skill| skill.name == *name)?.dir.clone())
        });
        let ws = self.workspace.clone();
        let job = Job::spawn_cancellable(move |_, stop| {
            lay_out(&ws, &name, kind, canvas, style.as_deref(), &files, stop).map(Made::ByHand)
        });
        self.start.error = None;
        self.start.work = Some(Work { job, by_hand: true });
    }

    /// The box while a video is made: what it is made from, the step, how far, and Stop.
    pub(super) fn work_ui(&mut self, ui: &mut egui::Ui) {
        const PICTURE: egui::Vec2 = egui::vec2(168.0, 106.0);
        let kind = self.start.kind_now().unwrap_or_default();
        let Some(work) = &self.start.work else { return };
        let picture = self.start.files.list.iter();
        let picture = picture.filter_map(|file| file.picture.as_ref()).next();
        let stopping = work.job.cancelling();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            let (rect, _) = ui.allocate_exact_size(PICTURE, egui::Sense::hover());
            match picture {
                Some(picture) => kit::cover_face(ui, rect, picture),
                None => kinds::paint(ui, rect, kind),
            }
            ui.vertical(|ui| {
                ui.add_space(12.0);
                let title = if work.by_hand {
                    "Opening your files"
                } else {
                    "Making your first cut"
                };
                ui.label(egui::RichText::new(title).text_style(theme::title()));
                let line = work.job.line.as_deref().unwrap_or("Getting ready");
                let part = line_fraction(line);
                ui.horizontal(|ui| {
                    let words = if stopping {
                        "Stopping".into()
                    } else {
                        step(line)
                    };
                    ui.add(
                        egui::Label::new(egui::RichText::new(words).color(theme::TEXT_MUTED))
                            .truncate(),
                    );
                });
                ui.add_space(4.0);
                kit::progress(ui, part.filter(|_| !stopping));
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    let icon = crate::icons::Icon::STOP;
                    let stop = ui.add_enabled(!stopping, egui::Button::new((icon, "Stop")));
                    if stop.clicked() {
                        work.job.cancel();
                    }
                    let clock = short_duration(work.job.started.elapsed().as_secs_f64());
                    kit::clock(ui, &clock, theme::TEXT_MUTED);
                });
            });
        });
    }

    pub(super) fn poll_work(&mut self) {
        self.start.follow_price();
        let Some(work) = &mut self.start.work else {
            return;
        };
        let Some(result) = work.job.finished() else {
            return;
        };
        self.start.work = None;
        match result {
            Ok(Made::Cut(report)) => self.show_first_cut(report),
            Ok(Made::ByHand(dir)) => {
                let seen = self.start.files.pictures();
                self.start.reset();
                self.open_made(dir, seen);
            }
            Ok(Made::NeedsVoice(need)) => {
                if self.document.is_some() {
                    let said = "Your first cut needs a voice first. Go to Projects to get it.";
                    self.post_status(StatusKind::Warning, said);
                }
                self.start.question = Some(need);
            }
            Err(error) if error.contains(recipes::CANCELLED) => {
                self.post_status(StatusKind::Status, "Stopped. Your files are still here.");
            }
            Err(error) => {
                let error = plain(&error);
                if self.document.is_some() {
                    // The box that says so is not on screen.
                    self.notice(format!("Your first cut did not work: {error}"));
                }
                self.start.error = Some(error);
            }
        }
    }

    /// True when the editor shows it. Somebody who opened another project meanwhile keeps that.
    /// `seen` are the pictures this screen had of its files.
    fn open_made(&mut self, dir: PathBuf, seen: Vec<(PathBuf, egui::TextureHandle)>) -> bool {
        self.refresh_projects();
        if self.document.is_some() {
            self.new_projects.insert(dir);
            self.post_status(StatusKind::Success, "Your first cut is ready in Projects.");
            return false;
        }
        if let Err(error) = self.open_project(dir) {
            self.notice(format!("Could not open the project: {error:#}"));
            return false;
        }
        if let Some(doc) = &self.document {
            (self.services).know_files(self.epoch, doc.dir(), &doc.project, seen);
        }
        true
    }

    /// Opens the draft, or lists every clip the run made. What there is to check is saved with each.
    pub(super) fn show_first_cut(&mut self, report: EditReport) {
        // What a wish asks beyond a kind goes on in the prompt box, and so do words that nobody
        // understood: they are not in the video.
        let kind = self.start.kind_now();
        let read = &self.start.read;
        let wish = self.start.means(kind) == Means::Wish && (read.more || !read.wish);
        let wish = wish.then(|| self.start.words.trim().to_owned());
        let seen = self.start.files.pictures();
        self.start.reset();
        self.new_projects = report.projects.iter().cloned().collect();
        match report.projects.as_slice() {
            [] => {}
            [dir] => {
                if self.open_made(dir.clone(), seen)
                    && let Some(doc) = &self.document
                {
                    let line = result_line(&doc.project);
                    let at = greeting(&doc.project);
                    self.seek(at);
                    self.greets = Some(self.playhead);
                    self.say_done("Your first cut is ready", line);
                    if let Some(wish) = wish {
                        self.services.prompt = wish;
                    }
                } else if self.document.is_some()
                    && let Some(wish) = wish
                {
                    let wish = crate::changes::quote(&wish);
                    let said = format!("Your first cut is ready in Projects, but without {wish}.");
                    self.post_status(StatusKind::Warning, said);
                }
            }
            several => {
                self.refresh_projects();
                let mut said = format!("{} clips are ready", several.len());
                if self.document.is_some() {
                    said += " in Projects";
                }
                self.post_status(StatusKind::Success, said + ".");
                let list = &mut self.start.projects;
                (list.made, list.reveal) = (several.len(), true);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_greets_with_somebody_speaking() {
        let mut project = Project::new("Greeting", VideoKind::default(), Canvas::vertical());
        assert_eq!(greeting(&project), 0.0);
        let mut card = Clip::new("film", 0.0);
        card.fade_in = 0.5;
        let card = Item::new("card", 0.0, 9.0, ItemBody::Clip(card));
        project.main_mut().items.push(card);
        assert_eq!(greeting(&project), 0.5);
        let pages = project.track_of_kind(TrackKind::Captions).unwrap();
        for start in [4.0, 6.0] {
            let page = ItemBody::Caption(Caption { words: Vec::new() });
            let page = Item::new(format!("page-{start}"), start, 2.0, page);
            project.tracks[pages].items.push(page);
        }
        let at = greeting(&project);
        assert!(at > 4.0 && at < 6.0, "{at}");
    }

    #[test]
    fn two_cameras_of_one_talk_count_once() {
        let line = |kind| {
            let mut project = Project::new("Talk", kind, Canvas::landscape());
            for (n, id) in ["left", "right"].into_iter().enumerate() {
                let start = n as f64 * 100.0;
                let shot = Item::new(id, start, 100.0, ItemBody::Clip(Clip::new(id, start)));
                project.main_mut().items.push(shot);
                project.assets.push(Asset {
                    id: id.into(),
                    path: format!("{id}.mp4").into(),
                    kind: AssetKind::Video,
                    role: AssetRole::Source,
                    duration: 600.0,
                    width: 1920,
                    height: 1080,
                    fps: 30.0,
                    has_audio: true,
                });
            }
            result_line(&project)
        };
        let podcast = line(VideoKind::Podcast);
        assert!(podcast.starts_with("10:00 →"), "{podcast}");
        // Recordings that follow each other are all counted.
        let talk = line(VideoKind::TalkingHeadLong);
        assert!(talk.starts_with("20:00 →"), "{talk}");
    }

    #[test]
    fn waiting_says_what_happens_and_not_how() {
        for (line, words) in [
            ("Transcribing take-2.mp4", "Listening to what is said"),
            ("Transcribing: 40%", "Listening to what is said"),
            ("Preparing the voice of Ximena", "Getting Ximena ready"),
            ("Searching footage for \"coffee\"", "Looking for \"coffee\""),
            ("Speaking 2 of 9", "Reading line 2 of 9"),
            ("Voice download 40%", "Downloading the voice, 40%"),
        ] {
            assert_eq!(step(line), words);
        }
    }

    #[test]
    fn files_opened_by_hand_lie_on_the_timeline_uncut() {
        if media::ffmpeg().is_err() {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let ws = Workspace::init(temp.path()).unwrap();
        let film = temp.path().join("film.mp4");
        let song = temp.path().join("song.wav");
        let photo = temp.path().join("photo.png");
        let run = |args: &str, out: &Path| {
            let mut cmd = media::ffmpeg_command().unwrap();
            media::run(cmd.arg("-y").args(args.split_whitespace()).arg(out)).unwrap();
        };
        run("-f lavfi -i testsrc=s=64x36:r=10:d=2 -c:v mpeg4", &film);
        run("-f lavfi -i sine=d=3", &song);
        run("-f lavfi -i testsrc=s=64x36:d=1 -frames:v 1", &photo);
        let files = [
            (film, InboxKind::Video),
            (song, InboxKind::Audio),
            (photo, InboxKind::Image),
        ];
        let kind = VideoKind::Vlog;
        let stop = generate::Stop::default();
        let shape = Canvas::landscape;
        let dir = lay_out(&ws, "By hand", kind, shape(), None, &files, &stop).unwrap();
        let project = Project::load(&dir.join(PROJECT_FILE)).unwrap();
        let lengths: Vec<_> = project
            .main()
            .items
            .iter()
            .map(|item| item.duration)
            .collect();
        assert_eq!(lengths, [2.0, 4.0]);
        let sounds = project.tracks.iter().filter(|t| t.kind == TrackKind::Audio);
        assert_eq!(sounds.map(|track| track.items.len()).sum::<usize>(), 1);

        // A file that cannot be used leaves no half project behind.
        let broken = [(temp.path().join("gone.mp4"), InboxKind::Video)];
        assert!(lay_out(&ws, "Broken", kind, shape(), None, &broken, &stop).is_err());
        // Nor does somebody who stops it.
        stop.stop();
        let stopped = lay_out(&ws, "Stopped", kind, shape(), None, &files, &stop).unwrap_err();
        assert_eq!(stopped.to_string(), recipes::CANCELLED);
        assert_eq!(ws.list_projects().unwrap().len(), 1);
    }
}
