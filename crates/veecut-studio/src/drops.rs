//! Files from the operating system. While they hover, a layer over the window says what a drop
//! will do, and a drop does exactly that: both come from [`resolve`]. With a project open, files
//! are imported into it away from the UI; otherwise they go in the box of the start screen.
use super::*;
use crate::{
    services::SkillJob,
    timeline::{landing, takes},
};

/// What a dropped path is, from its name and, for a folder, what it holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Video,
    Audio,
    Picture,
    /// A project folder, or its `project.json`.
    Project,
    /// A folder holding `SKILL.md`, or an archive the skill importer reads.
    Skill,
    /// Any other folder, for the files in it.
    Folder,
    /// A `.cube` file, which colors a video.
    Color,
    /// An `.srt` or `.vtt` file.
    Subtitles,
    Other,
}

impl Kind {
    /// Does something of its own, so nothing else can come with it.
    fn alone(self) -> bool {
        matches!(
            self,
            Self::Project | Self::Skill | Self::Folder | Self::Color
        )
    }
}

fn classify(path: &Path) -> Kind {
    if path.is_dir() {
        return if path.join(PROJECT_FILE).is_file() {
            Kind::Project
        } else if path.join("SKILL.md").is_file() {
            Kind::Skill
        } else {
            Kind::Folder
        };
    }
    if !path.is_file() {
        return Kind::Other;
    }
    let name = filename(path).to_ascii_lowercase();
    match inbox_kind(path) {
        Some(InboxKind::Video) => Kind::Video,
        Some(InboxKind::Audio) => Kind::Audio,
        Some(InboxKind::Image) => Kind::Picture,
        None if name == PROJECT_FILE => Kind::Project,
        None if name.ends_with(".cube") => Kind::Color,
        None if [".zip", ".tgz", ".tar.gz"]
            .iter()
            .any(|ext| name.ends_with(*ext)) =>
        {
            Kind::Skill
        }
        None if name.ends_with(".srt") || name.ends_with(".vtt") => Kind::Subtitles,
        None => Kind::Other,
    }
}

/// The part of the window under the pointer while files hover.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Zone {
    /// Anywhere else, or nowhere known.
    #[default]
    Window,
    Timeline,
    Picture,
    /// The left panel, which lists the project's files.
    Files,
}

/// The track under the pointer on the timeline, and where a clip dropped there will start.
#[derive(Clone, Debug, PartialEq)]
struct Spot {
    track: usize,
    kind: TrackKind,
    /// On this track.
    at: f64,
    /// On the main track, where a video goes when this track cannot take it.
    main_at: f64,
    /// The names the hover shows: this row and the main track.
    row: String,
    main: String,
    /// Whether inserting at `at` on this row, or at `main_at` on the main track, pushes the clips
    /// after it along (only the main track does, and not at its end).
    row_moves: bool,
    main_moves: bool,
}

/// Where files hover. Worked out on each hover frame and kept, so the drop goes where the last
/// frame said.
#[derive(Clone, Default)]
struct Target {
    zone: Zone,
    spot: Option<Spot>,
}

/// What the window shows when files arrive.
#[derive(Clone, Copy)]
enum Screen {
    Start,
    Editor,
}

/// Where an imported file goes on the timeline.
#[derive(Clone, Debug, PartialEq)]
enum Place {
    /// At the playhead, on the track the engine picks.
    Playhead,
    /// Several into an edit with nothing in it, one after another.
    InOrder,
    /// At `at` seconds on track `track`, or on the engine's pick when `track` is none. `name` is
    /// the receiving track when it is known before the drop, and `moves` says whether the clips
    /// after it move along.
    At {
        track: Option<usize>,
        at: f64,
        name: Option<String>,
        moves: bool,
    },
}

type Files = Vec<(PathBuf, Kind)>;

/// What a drop does.
#[derive(Debug, PartialEq)]
enum Plan {
    /// Put them in the box of the start screen, which reads what they are.
    Give(Vec<PathBuf>),
    /// Import media into the open project, and place the one file dropped when `place` is set.
    Import {
        files: Files,
        place: Option<Place>,
        skipped: Files,
    },
    /// Add the files in this folder to the project.
    AddFolder(PathBuf),
    /// Color the video with this file.
    Color(PathBuf),
    /// Generate something from this picture.
    StartFrom(PathBuf),
    Open(PathBuf),
    AddSkill(PathBuf),
    /// Take the captions of the open project from this file.
    Captions(PathBuf),
    /// Nothing here can be used, or not in one drop.
    Refuse(Files),
    /// Something already running has to finish first.
    Wait(&'static str),
}

/// Decides what dropping `files` on `target` does. The hover layer shows [`Plan::hover`] and the
/// drop runs the same plan.
fn resolve(files: Files, screen: Screen, target: Target) -> Plan {
    if let [(path, kind)] = files.as_slice() {
        match (kind, screen) {
            (Kind::Project, _) => return Plan::Open(path.clone()),
            (Kind::Skill, _) => return Plan::AddSkill(path.clone()),
            (Kind::Folder, Screen::Editor) => return Plan::AddFolder(path.clone()),
            (Kind::Color, Screen::Editor) => return Plan::Color(path.clone()),
            (Kind::Subtitles, Screen::Editor) => return Plan::Captions(path.clone()),
            _ => {}
        }
    }
    if matches!(screen, Screen::Start) {
        // Folders and texts too: the box says what it could not use.
        let usable = |(path, kind): &&(PathBuf, Kind)| match kind {
            Kind::Video | Kind::Audio | Kind::Picture | Kind::Folder => true,
            Kind::Project | Kind::Skill | Kind::Color => false,
            Kind::Other | Kind::Subtitles => welcome::usable(path),
        };
        let given: Vec<_> = files
            .iter()
            .filter(usable)
            .map(|file| file.0.clone())
            .collect();
        return if given.is_empty() {
            Plan::Refuse(files)
        } else {
            Plan::Give(given)
        };
    }
    let single = files.len() == 1;
    let (files, skipped): (Files, Files) = files
        .into_iter()
        .partition(|(_, kind)| matches!(kind, Kind::Video | Kind::Audio | Kind::Picture));
    if files.is_empty() {
        return Plan::Refuse(skipped);
    }
    let place = match target.zone {
        _ if !single => None,
        Zone::Files => None,
        Zone::Window | Zone::Picture => Some(Place::Playhead),
        Zone::Timeline => Some(target.spot.map_or(Place::Playhead, |spot| {
            // Pictures and videos go on the track under the pointer when a Files card
            // could go there too. Otherwise the engine picks: the main track for a
            // video, at its next cut, and its own track for a picture or for music.
            match files[0].1 {
                Kind::Video if takes(spot.kind, AssetKind::Video) => Place::At {
                    track: Some(spot.track),
                    at: spot.at,
                    name: Some(spot.row),
                    moves: spot.row_moves,
                },
                Kind::Video => Place::At {
                    track: None,
                    at: spot.main_at,
                    name: Some(spot.main),
                    moves: spot.main_moves,
                },
                Kind::Picture if takes(spot.kind, AssetKind::Image) => Place::At {
                    track: Some(spot.track),
                    at: spot.at,
                    name: Some(spot.row),
                    moves: spot.row_moves,
                },
                _ => Place::At {
                    track: None,
                    at: spot.at,
                    name: None,
                    moves: false,
                },
            }
        })),
    };
    Plan::Import {
        files,
        place,
        skipped,
    }
}

impl Plan {
    /// The line the hover layer shows, and whether it is a warning.
    fn hover(&self) -> (String, bool) {
        let text = match self {
            Plan::Give(files) => match files.as_slice() {
                [one] => format!("Drop {} here", filename(one)),
                several => format!("Drop {} files here", several.len()),
            },
            Plan::Import {
                files,
                place,
                skipped,
            } => match (files.as_slice(), place) {
                ([(path, kind)], Some(place)) => {
                    let file = filename(path);
                    match (place, kind) {
                        (
                            Place::At {
                                at,
                                name: Some(name),
                                moves,
                                ..
                            },
                            _,
                        ) => format!(
                            "Insert {file} on {name} at {}{}",
                            short_duration(*at),
                            if *moves { " · later clips move" } else { "" }
                        ),
                        (Place::At { at, .. }, Kind::Audio) => {
                            format!("Add {file} as music at {}", short_duration(*at))
                        }
                        (Place::At { at, .. }, _) => {
                            format!("Add {file} as a picture at {}", short_duration(*at))
                        }
                        (Place::Playhead | Place::InOrder, Kind::Audio) => {
                            format!("Add {file} as music")
                        }
                        (Place::Playhead | Place::InOrder, Kind::Picture) => {
                            format!("Add {file} as a picture")
                        }
                        (Place::Playhead | Place::InOrder, _) => {
                            format!("Add {file} at the playhead")
                        }
                    }
                }
                ([_], None) if skipped.is_empty() => "Drop to add to Files".into(),
                _ => count(files.len(), skipped.len()),
            },
            Plan::AddFolder(path) => format!("Drop to add the files in {}", filename(path)),
            Plan::Color(path) => format!("Drop to color the video with {}", filename(path)),
            Plan::StartFrom(_) => "Drop to start from this picture".into(),
            Plan::Open(_) => "Drop to open this project".into(),
            Plan::AddSkill(_) => "Drop to add this style or skill".into(),
            Plan::Captions(_) => "Drop to import these subtitles".into(),
            Plan::Refuse(files) => {
                let text = if files.len() > 1 && files.iter().any(|(_, kind)| kind.alone()) {
                    "Drop these one at a time"
                } else if files.len() == 1 {
                    "VeeCut cannot use this file"
                } else {
                    "VeeCut cannot use these files"
                };
                return (text.into(), true);
            }
            Plan::Wait(message) => return ((*message).into(), true),
        };
        (text, false)
    }

    /// The zone to outline: where the result will show. None for a drop that does nothing.
    fn border(&self, zone: Zone) -> Option<Zone> {
        match self {
            Plan::Import { place: Some(_), .. } => Some(zone),
            Plan::Import { place: None, .. } | Plan::AddFolder(_) | Plan::StartFrom(_) => {
                Some(Zone::Files)
            }
            Plan::Color(_) => Some(Zone::Picture),
            Plan::Give(_) | Plan::Open(_) | Plan::AddSkill(_) | Plan::Captions(_) => {
                Some(Zone::Window)
            }
            Plan::Refuse(_) | Plan::Wait(_) => None,
        }
    }
}

fn count(added: usize, skipped: usize) -> String {
    if skipped == 0 {
        format!("Drop to add {added} files")
    } else {
        format!("Drop to add {added} of {} files", added + skipped)
    }
}

/// The banner for what a drop could not use, naming each file.
fn refusal(files: &[(PathBuf, Kind)]) -> String {
    let several = files.len() > 1;
    let (alone, unusable): (Vec<_>, Vec<_>) =
        (files.iter()).partition(|(_, kind)| several && kind.alone());
    let names = |files: Vec<&(PathBuf, Kind)>| {
        list(files.into_iter().map(|(path, _)| filename(path)).collect())
    };
    let mut message = Vec::new();
    match alone.len() {
        0 => {}
        1 => message.push(format!("Drop {} by itself.", names(alone))),
        _ => message.push(format!("Drop {} one at a time.", names(alone))),
    }
    if !unusable.is_empty() {
        message.push(format!(
            "VeeCut cannot use {}. Drop videos, pictures, sound or a folder.",
            names(unusable)
        ));
    }
    message.join(" ")
}

/// "a", "a and b", "a, b and c".
fn list(mut names: Vec<String>) -> String {
    match names.pop() {
        Some(last) if names.is_empty() => last,
        Some(last) => format!("{} and {last}", names.join(", ")),
        None => String::new(),
    }
}

/// Files dragged in from the operating system, and imports into the open project.
#[derive(Default)]
pub(super) struct Drops {
    /// Where the last frame drew the picture and the left panel.
    pub(super) picture: Option<egui::Rect>,
    pub(super) files: Option<egui::Rect>,
    /// When the files now hovering arrived.
    since: Option<f64>,
    /// What the last hover frame showed, which the drop then does.
    target: Option<Target>,
    import: Option<Import>,
}

impl Drops {
    /// Files are still being probed for the open project.
    pub(super) fn importing(&self) -> bool {
        self.import.is_some()
    }
}

/// Files being probed for the open project away from the UI, added as one undo step after.
struct Import {
    /// Studio's `epoch` when they were dropped: the project they are for.
    epoch: u64,
    /// The track (None: the engine's pick) and time for the one file to place.
    place: Option<(Option<String>, f64)>,
    /// The probed assets in a scratch project, and what could not be added.
    rx: mpsc::Receiver<(Project, Vec<String>)>,
}

impl Studio {
    /// Paints the hover layer while files hover, and runs the plan once they drop.
    pub(super) fn file_drops(&mut self, ctx: &egui::Context) {
        let (hovered, dropped, pointer, now, last_move) = ctx.input_mut(|input| {
            let hovered: Vec<PathBuf> = input
                .raw
                .hovered_files
                .iter()
                .filter_map(|file| file.path.clone())
                .filter(|path| path.is_absolute())
                .collect();
            let dropped: Vec<PathBuf> = std::mem::take(&mut input.raw.dropped_files)
                .iter()
                .map(|file| file.path().to_path_buf())
                .collect();
            let last_move = input.time - f64::from(input.pointer.time_since_last_movement());
            (
                hovered,
                dropped,
                input.pointer.hover_pos(),
                input.time,
                last_move,
            )
        });
        if !dropped.is_empty() {
            let target = self.drops.target.take().unwrap_or_default();
            match self.held(ctx, &dropped, target.zone) {
                Some(plan) => self.carry_out(ctx, plan),
                None => self.drop_files(ctx, dropped, target),
            }
        }
        if hovered.is_empty() {
            self.drops.since = None;
            self.drops.target = None;
            return;
        }
        // ponytail: winit 0.30's file events carry no position and the system's drag hides the
        // pointer's motion, so a position from before the drag would point at the wrong place.
        // It counts only once it moves during the hover; until then a drop lands on the whole
        // window and media goes to the playhead. Zones under the pointer start working as soon
        // as egui-winit passes the drag position.
        let since = *self.drops.since.get_or_insert(now);
        let target = self.target(pointer.filter(|_| last_move >= since));
        let plan = self.held(ctx, &hovered, target.zone);
        let plan = plan.unwrap_or_else(|| self.plan(&hovered, target.clone()));
        self.paint_drop(ctx, &plan, &target);
        self.drops.target = Some(target);
    }

    /// What a file in a person's hand is for where the screen says it: a folder over the Skills
    /// window, which may hold several, and a picture over the form of Generate.
    fn held(&self, ctx: &egui::Context, paths: &[PathBuf], zone: Zone) -> Option<Plan> {
        let [path] = paths else { return None };
        let form = matches!(zone, Zone::Window | Zone::Files) && self.generating(ctx);
        match classify(path) {
            Kind::Folder if self.services.skills_open() && self.services.styles_ready() => {
                Some(Plan::AddSkill(path.clone()))
            }
            Kind::Picture if form => Some(Plan::StartFrom(path.clone())),
            _ => None,
        }
    }

    /// Import files...: the same as dropping them on the left panel.
    pub(super) fn import_files(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        let target = Target {
            zone: Zone::Files,
            spot: None,
        };
        self.drop_files(ctx, paths, target);
    }

    /// The first files of an empty edit: they go on the timeline.
    pub(super) fn add_first(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>) {
        let target = Target {
            zone: Zone::Timeline,
            spot: None,
        };
        self.drop_files(ctx, paths, target);
    }

    fn drop_files(&mut self, ctx: &egui::Context, paths: Vec<PathBuf>, target: Target) {
        // egui 0.37 always gives a path; only native absolute ones are files on this computer.
        let paths: Vec<PathBuf> = paths
            .into_iter()
            .filter(|path| path.is_absolute())
            .collect();
        if paths.is_empty() {
            self.notice("Save the files to your computer before dropping them here.");
            return;
        }
        let plan = self.plan(&paths, target);
        self.carry_out(ctx, plan);
    }

    fn carry_out(&mut self, ctx: &egui::Context, plan: Plan) {
        match plan {
            Plan::Wait(message) => self.post_status(StatusKind::Warning, message),
            Plan::Refuse(files) => self.notice(refusal(&files)),
            Plan::Open(path) => {
                if let Err(error) = self.open_project(path) {
                    self.notice(format!("Could not open the project: {error:#}"));
                }
            }
            Plan::AddSkill(path) => {
                // The window shows what is being added; nothing reaches the project until the
                // person applies a style there.
                self.services
                    .skill_job(&self.workspace, SkillJob::Add(path.display().to_string()));
                self.services.open_skills();
            }
            Plan::Captions(file) => {
                self.finish_typing();
                // Where it asks what they are for.
                self.browse.tab = Tab::Captions;
                self.import_subtitles(&file);
            }
            Plan::Give(files) => self.start.give(files),
            Plan::AddFolder(path) => self.import_from(ctx, path),
            Plan::Color(path) => self.import_lut(ctx, path, None),
            Plan::StartFrom(path) => self.services.generate.start_from(path),
            Plan::Import {
                files,
                place,
                skipped,
            } => {
                if !skipped.is_empty() {
                    self.notice(refusal(&skipped));
                }
                self.start_import(ctx, files, place);
            }
        }
    }

    /// [`resolve`] for this screen, held back while earlier work has to finish.
    fn plan(&self, paths: &[PathBuf], target: Target) -> Plan {
        let files = paths
            .iter()
            .map(|path| (path.clone(), classify(path)))
            .collect();
        let screen = if self.document.is_some() {
            Screen::Editor
        } else {
            Screen::Start
        };
        let nothing = |doc: &Document| doc.project.duration() <= 0.0;
        let begins = target.zone != Zone::Files && self.document.as_ref().is_some_and(nothing);
        match resolve(files, screen, target) {
            // ponytail: one batch at a time; queue batches if people drop again before the last
            // one lands.
            Plan::Import { .. } | Plan::AddFolder(_) if self.drops.import.is_some() => {
                Plan::Wait("Wait for the files being added, then add more.")
            }
            Plan::Give(_) if self.start.working() => {
                Plan::Wait("Wait for your first cut, or stop it.")
            }
            Plan::AddSkill(_) if !self.services.styles_ready() => {
                Plan::Wait("Wait for the style library to finish updating.")
            }
            // Like Projects in the top bar: the running request belongs to this project.
            Plan::Open(_) if self.services.agent_busy => {
                Plan::Wait("Stop the agent or wait until it is done.")
            }
            Plan::Import {
                files,
                place: None,
                skipped,
            } if begins => Plan::Import {
                files,
                place: Some(Place::InOrder),
                skipped,
            },
            plan => plan,
        }
    }

    /// The zone under a pointer whose position is known, and on the timeline the track and time.
    fn target(&self, pointer: Option<egui::Pos2>) -> Target {
        let (Some(pos), Some(doc)) = (pointer, &self.document) else {
            return Target::default();
        };
        let over = |rect: Option<egui::Rect>| rect.is_some_and(|rect| rect.contains(pos));
        let zone = if over(self.timeline.panel()) {
            Zone::Timeline
        } else if over(self.drops.picture) {
            Zone::Picture
        } else if over(self.drops.files) {
            Zone::Files
        } else {
            Zone::Window
        };
        let spot = match zone {
            Zone::Timeline => self.timeline.spot(&doc.project, pos),
            _ => None,
        }
        .map(|(track, at)| {
            let project = &doc.project;
            let main = project.main();
            let main_at = landing(main, at);
            // Inserting before the main track's end pushes what follows; other tracks overlap.
            let pushes = |time: f64| time < main.items.last().map_or(0.0, |item| item.end()) - 1e-6;
            let kind = project.tracks[track].kind;
            Spot {
                track,
                kind,
                at,
                main_at,
                row: project.tracks[track].name.clone(),
                main: main.name.clone(),
                row_moves: kind == TrackKind::Main && pushes(at),
                main_moves: pushes(main_at),
            }
        });
        Target { zone, spot }
    }

    fn zone_rect(&self, zone: Zone) -> Option<egui::Rect> {
        match zone {
            Zone::Window if self.document.is_none() => self.start.area,
            Zone::Window => None,
            Zone::Timeline => self.timeline.panel(),
            Zone::Picture => self.drops.picture,
            Zone::Files => self.drops.files,
        }
    }

    /// Where the drop capture points for `zone`: its middle, and on the timeline the main track,
    /// the first row under the ruler. None for the whole window and on the welcome screen.
    pub(super) fn drop_aim(&self, zone: Zone) -> Option<egui::Pos2> {
        self.document.as_ref()?;
        if zone == Zone::Timeline {
            return self
                .timeline
                .tracks()
                .map(|rows| egui::pos2(rows.center().x, rows.top() + 12.0));
        }
        self.zone_rect(zone).map(|rect| rect.center())
    }

    /// Dims the window, outlines the zone that takes the drop and names the result, on egui's
    /// foreground layer so no panel has to make room.
    fn paint_drop(&self, ctx: &egui::Context, plan: &Plan, target: &Target) {
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("file_drop"),
        ));
        let window = ctx.content_rect();
        painter.rect_filled(window, 0.0, theme::BG_APP.gamma_multiply(0.7));
        let mut middle = window.center();
        if let Some(zone) = plan.border(target.zone) {
            let rect = self.zone_rect(zone).unwrap_or(window).shrink(1.0);
            painter.rect_stroke(
                rect,
                theme::CARD_RADIUS,
                egui::Stroke::new(2.0, theme::ACCENT),
                egui::StrokeKind::Inside,
            );
            middle = rect.center();
        }
        // As for a Files card dragged onto a track, a line marks where the file will start: on
        // the receiving row when it is known, else across every row.
        if let (
            Plan::Import {
                place: Some(Place::At {
                    at, track, name, ..
                }),
                ..
            },
            Some(rows),
            Some(doc),
        ) = (plan, self.timeline.tracks(), &self.document)
            && let Some(x) = self
                .timeline
                .x_at(*at)
                .filter(|x| rows.x_range().contains(*x))
        {
            let receiving = track.or_else(|| {
                name.as_ref().and_then(|_| {
                    doc.project
                        .tracks
                        .iter()
                        .position(|t| t.kind == TrackKind::Main)
                })
            });
            let span = receiving
                .and_then(|index| self.timeline.row_span(index))
                .unwrap_or(rows.y_range());
            painter.vline(x, span, egui::Stroke::new(2.0, theme::ACCENT));
        }
        let (text, warn) = plan.hover();
        let galley = painter.layout_no_wrap(
            text,
            theme::title().resolve(&ctx.global_style()),
            if warn { theme::WARN } else { theme::TEXT },
        );
        let rect = egui::Align2::CENTER_CENTER.anchor_size(middle, galley.size());
        painter.rect_filled(
            rect.expand2(egui::vec2(16.0, 10.0)),
            theme::CARD_RADIUS,
            theme::BG_PANEL,
        );
        painter.galley(rect.min, galley, theme::TEXT);
    }

    /// Probes the files on a worker; [`Studio::poll_import`] adds them when it finishes.
    fn start_import(&mut self, ctx: &egui::Context, files: Files, place: Option<Place>) {
        let Some(doc) = &self.document else { return };
        let place = place.map(|place| match place {
            Place::Playhead | Place::InOrder => (None, self.playhead),
            Place::At { track, at, .. } => (
                track
                    .and_then(|index| doc.project.tracks.get(index))
                    .map(|track| track.id.clone()),
                at,
            ),
        });
        let dir = doc.dir().to_owned();
        let workspace = self.workspace.clone();
        let names = match files.len() {
            1..=3 => list(files.iter().map(|(path, _)| filename(path)).collect()),
            count => format!("{count} files"),
        };
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            // The assets land in a scratch project; the open one gives them their ids on arrival.
            let mut probed = Project::new("", VideoKind::default(), Canvas::vertical());
            let errors: Vec<String> = files
                .into_iter()
                .filter_map(|(path, kind)| {
                    let role = match kind {
                        Kind::Audio => AssetRole::Music,
                        Kind::Picture => AssetRole::Image,
                        _ => AssetRole::Source,
                    };
                    let added = workspace.add_asset(&mut probed, &dir, &path, role);
                    added
                        .err()
                        .map(|error| format!("Could not add {}: {error:#}", filename(&path)))
                })
                .collect();
            let _ = tx.send((probed, errors));
            ctx.request_repaint();
        });
        self.drops.import = Some(Import {
            epoch: self.epoch,
            place,
            rx,
        });
        self.post_status(StatusKind::Status, format!("Adding {names}..."));
    }

    /// Adds what the import probed, with the placed clip, as one undo step. A result for a
    /// project that is no longer open is dropped, never applied to another.
    pub(super) fn poll_import(&mut self) {
        let Some(import) = &self.drops.import else {
            return;
        };
        let (mut probed, errors) = match import.rx.try_recv() {
            Ok(done) => done,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => (
                Project::new("", VideoKind::default(), Canvas::vertical()),
                vec!["Adding the files stopped before it finished.".into()],
            ),
        };
        let Some(import) = self.drops.import.take() else {
            return;
        };
        for error in errors {
            self.notice(error);
        }
        if probed.assets.is_empty() {
            return;
        }
        let Some(doc) = self
            .document
            .as_ref()
            .filter(|_| self.epoch == import.epoch)
        else {
            let names = list(
                probed
                    .assets
                    .iter()
                    .map(|asset| filename(&asset.path))
                    .collect(),
            );
            self.post_status(
                StatusKind::Warning,
                format!("Not added because its project was closed: {names}."),
            );
            return;
        };
        let mut next = doc.project.clone();
        let mut added = Vec::new();
        for mut asset in probed.assets {
            let source = probed.sources.remove(&asset.id);
            asset.id = next.new_id("asset");
            if let Some(source) = source {
                next.sources.insert(asset.id.clone(), source);
            }
            added.push((asset.id.clone(), filename(&asset.path)));
            next.assets.push(asset);
        }
        // add_asset also imports a fetched file's `.source.json` licence record into sources.
        let mut changes = vec![
            Op::Set {
                path: "/assets".into(),
                value: json!(next.assets),
            },
            Op::Set {
                path: "/sources".into(),
                value: json!(next.sources),
            },
        ];
        let placed = match (import.place, added.as_slice()) {
            (Some((track, at)), [(id, _)]) => {
                let mut op = add_clip(id.clone(), at);
                if let Op::AddClip { track: target, .. } = &mut op {
                    // A track removed meanwhile leaves the choice to the engine.
                    *target = track.filter(|track| next.track_index(track).is_some());
                }
                changes.push(op);
                true
            }
            (Some(_), [_, ..]) => {
                let files = &next.assets[next.assets.len() - added.len()..];
                changes.extend(media::in_order(&next, files));
                true
            }
            _ => false,
        };
        self.apply(changes);
        self.report_import(&added, placed);
    }

    /// Says what the import added, and where a placed clip landed: the main track starts it at
    /// the next cut. Silent when applying failed, which already shows its error.
    fn report_import(&mut self, added: &[(String, String)], placed: bool) {
        let Some(doc) = &self.document else { return };
        let message = match added {
            [(id, name)] if placed => doc
                .project
                .tracks
                .iter()
                .flat_map(|track| &track.items)
                .find(|item| matches!(&item.body, ItemBody::Clip(clip) if clip.asset == *id))
                .map(|item| format!("Added {name} at {}.", short_duration(item.start))),
            _ if added.iter().all(|(id, _)| doc.project.asset(id).is_some()) => Some(match added {
                [(id, name)] => {
                    let generated =
                        doc.project.sources.get(id).is_some_and(|source| {
                            source.provider.eq_ignore_ascii_case("higgsfield")
                        });
                    if generated {
                        self.browse.media.selected = Some(id.clone());
                        self.browse.media.reveal = doc
                            .project
                            .asset(id)
                            .map(|asset| doc.dir().join(&asset.path));
                        format!("Added {name} from Higgsfield to Files.")
                    } else {
                        format!("Added {name} to Files.")
                    }
                }
                _ if placed => format!("Added {} files to the video.", added.len()),
                _ => format!("Added {} files to Files.", added.len()),
            }),
            _ => None,
        };
        let Some(message) = message else { return };
        if !placed {
            self.browse.tab = Tab::Media;
            self.browse.media.part = media::Part::Files;
        }
        self.post_status(StatusKind::Success, message);
    }
}

/// True while the operating system drags files over the window.
pub(super) fn files_hovering(ui: &egui::Ui) -> bool {
    ui.input(|input| !input.raw.hovered_files.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_files_by_name_and_folders_by_what_they_hold() {
        let temp = tempfile::tempdir().unwrap();
        let file = |name: &str| {
            let path = temp.path().join(name);
            std::fs::write(&path, b"").unwrap();
            path
        };
        let folder = |name: &str, holds: Option<&str>| {
            let path = temp.path().join(name);
            std::fs::create_dir(&path).unwrap();
            if let Some(holds) = holds {
                std::fs::write(path.join(holds), b"").unwrap();
            }
            path
        };
        for (path, kind) in [
            (file("take.MOV"), Kind::Video),
            (file("song.mp3"), Kind::Audio),
            (file("photo.jpeg"), Kind::Picture),
            (file("look.zip"), Kind::Skill),
            (file("look.tgz"), Kind::Skill),
            (file("look.TAR.GZ"), Kind::Skill),
            (file("README"), Kind::Other),
            (file("notes.txt"), Kind::Other),
            (file("talk.SRT"), Kind::Subtitles),
            (file(PROJECT_FILE), Kind::Project),
            (folder("my-edit", Some(PROJECT_FILE)), Kind::Project),
            (folder("my-look", Some("SKILL.md")), Kind::Skill),
            (folder("trip", None), Kind::Folder),
            (file("Warm.CUBE"), Kind::Color),
            (temp.path().join("gone.mp4"), Kind::Other),
        ] {
            assert_eq!(classify(&path), kind, "{}", path.display());
        }
    }

    #[test]
    fn one_plan_decides_the_hover_text_and_the_drop() {
        let file = |name: &str, kind| (PathBuf::from("/in").join(name), kind);
        let video = || vec![file("take.mp4", Kind::Video)];
        let on = |zone| Target { zone, spot: None };
        let timeline = |track, kind| Target {
            zone: Zone::Timeline,
            spot: Some(Spot {
                track,
                kind,
                at: 12.4,
                main_at: 15.0,
                row: "B-roll".into(),
                main: "Main".into(),
                row_moves: false,
                main_moves: true,
            }),
        };
        let import = |files, place, skipped| Plan::Import {
            files,
            place,
            skipped,
        };

        // The start screen: anywhere in the window, with folders and texts, less what cannot be
        // used.
        let given = |names: &[&str]| {
            let paths = names.iter().map(|name| PathBuf::from("/in").join(name));
            Plan::Give(paths.collect())
        };
        let plan = resolve(video(), Screen::Start, on(Zone::Window));
        assert_eq!(plan, given(&["take.mp4"]));
        assert_eq!(plan.hover(), ("Drop take.mp4 here".into(), false));
        assert_eq!(plan.border(Zone::Window), Some(Zone::Window));
        let audio = vec![file("voice.wav", Kind::Audio)];
        let mixed = vec![
            file("take.mp4", Kind::Video),
            file("script.txt", Kind::Other),
            file("notes.pdf", Kind::Other),
        ];
        let plan = resolve(mixed, Screen::Start, on(Zone::Window));
        assert_eq!(plan, given(&["take.mp4", "script.txt"]));
        assert_eq!(plan.hover().0, "Drop 2 files here");
        let other = vec![file("notes.pdf", Kind::Other)];
        let plan = resolve(other.clone(), Screen::Start, on(Zone::Window));
        assert_eq!(plan, Plan::Refuse(other));

        // Subtitles are for an edit. Among other files they are left out.
        let words = || file("talk.srt", Kind::Subtitles);
        let plan = resolve(vec![words()], Screen::Start, on(Zone::Window));
        assert_eq!(plan, Plan::Refuse(vec![words()]));
        let plan = resolve(vec![words()], Screen::Editor, on(Zone::Picture));
        assert_eq!(plan, Plan::Captions(words().0));
        let mut both = video();
        both.push(words());
        let plan = resolve(both, Screen::Editor, on(Zone::Files));
        assert_eq!(plan, import(video(), None, vec![words()]));

        // Editor: the picture, or anywhere when the pointer is unknown, places at the playhead.
        for zone in [Zone::Window, Zone::Picture] {
            let plan = resolve(video(), Screen::Editor, on(zone));
            assert_eq!(plan, import(video(), Some(Place::Playhead), vec![]));
            assert!(plan.hover().0.contains("playhead"));
            assert_eq!(plan.border(zone), Some(zone));
        }
        // The timeline places at the time under the pointer, on that track when a Files card
        // could go there, otherwise where the engine puts it. Music always goes on the engine's
        // pick.
        let plan = resolve(video(), Screen::Editor, timeline(1, TrackKind::Overlay));
        let on_row = Some(Place::At {
            track: Some(1),
            at: 12.4,
            name: Some("B-roll".into()),
            moves: false,
        });
        assert_eq!(plan, import(video(), on_row, vec![]));
        assert_eq!(plan.hover().0, "Insert take.mp4 on B-roll at 0:12");
        assert_eq!(plan.border(Zone::Timeline), Some(Zone::Timeline));
        // A video over a row that cannot take it goes on the main track, at its next cut.
        let plan = resolve(video(), Screen::Editor, timeline(2, TrackKind::Text));
        let on_main = Some(Place::At {
            track: None,
            at: 15.0,
            name: Some("Main".into()),
            moves: true,
        });
        assert_eq!(plan, import(video(), on_main, vec![]));
        assert_eq!(
            plan.hover().0,
            "Insert take.mp4 on Main at 0:15 · later clips move"
        );
        let engine_pick = Some(Place::At {
            track: None,
            at: 12.4,
            name: None,
            moves: false,
        });
        let picture = vec![file("photo.png", Kind::Picture)];
        let plan = resolve(
            picture.clone(),
            Screen::Editor,
            timeline(4, TrackKind::Audio),
        );
        assert_eq!(plan, import(picture, engine_pick.clone(), vec![]));
        assert_eq!(plan.hover().0, "Add photo.png as a picture at 0:12");
        let plan = resolve(audio.clone(), Screen::Editor, timeline(4, TrackKind::Audio));
        assert_eq!(plan, import(audio.clone(), engine_pick, vec![]));
        assert_eq!(plan.hover().0, "Add voice.wav as music at 0:12");
        // Without a track under the pointer the timeline acts like the picture.
        let plan = resolve(audio.clone(), Screen::Editor, on(Zone::Timeline));
        assert_eq!(plan, import(audio, Some(Place::Playhead), vec![]));
        // The left panel imports without placing.
        let plan = resolve(video(), Screen::Editor, on(Zone::Files));
        assert_eq!(plan, import(video(), None, vec![]));
        assert_eq!(plan.border(Zone::Picture), Some(Zone::Files));

        // Several files: all imported, none placed, the count in the text; what cannot be used
        // is skipped and named.
        let batch = vec![
            file("a.mp4", Kind::Video),
            file("b.wav", Kind::Audio),
            file("c.png", Kind::Picture),
        ];
        let plan = resolve(batch.clone(), Screen::Editor, timeline(0, TrackKind::Main));
        assert_eq!(plan, import(batch.clone(), None, vec![]));
        assert!(plan.hover().0.contains("3 files"), "{plan:?}");
        let notes = file("notes.txt", Kind::Other);
        let mixed = vec![file("a.mp4", Kind::Video), notes.clone()];
        let plan = resolve(mixed, Screen::Editor, on(Zone::Picture));
        let only = vec![file("a.mp4", Kind::Video)];
        assert_eq!(plan, import(only, None, vec![notes.clone()]));
        assert!(plan.hover().0.contains("1 of 2"), "{plan:?}");

        // Projects and skills, on either screen, use the whole window.
        let project = file("my-edit", Kind::Project);
        let skill = file("look.zip", Kind::Skill);
        for screen in [Screen::Start, Screen::Editor] {
            let plan = resolve(vec![project.clone()], screen, on(Zone::Picture));
            assert_eq!(plan, Plan::Open(project.0.clone()));
            assert_eq!(plan.border(Zone::Picture), Some(Zone::Window));
            let plan = resolve(vec![skill.clone()], screen, on(Zone::Files));
            assert_eq!(plan, Plan::AddSkill(skill.0.clone()));
        }

        // A folder brings its files and a color file colors the video. Only the first screen's
        // box takes a folder too.
        let trip = file("trip", Kind::Folder);
        let warm = file("Warm.cube", Kind::Color);
        let plan = resolve(vec![trip.clone()], Screen::Editor, on(Zone::Timeline));
        assert_eq!(plan, Plan::AddFolder(trip.0.clone()));
        assert_eq!(
            plan.hover(),
            ("Drop to add the files in trip".into(), false)
        );
        assert_eq!(plan.border(Zone::Timeline), Some(Zone::Files));
        let plan = resolve(vec![warm.clone()], Screen::Editor, on(Zone::Window));
        assert_eq!(plan, Plan::Color(warm.0.clone()));
        assert_eq!(plan.border(Zone::Window), Some(Zone::Picture));
        let both = vec![trip.clone(), warm.clone()];
        let plan = resolve(both.clone(), Screen::Start, on(Zone::Window));
        assert_eq!(plan, given(&["trip"]));
        let plan = resolve(both.clone(), Screen::Editor, on(Zone::Window));
        assert_eq!(plan, Plan::Refuse(both.clone()));
        assert_eq!(refusal(&both), "Drop trip and Warm.cube one at a time.");
        let plan = resolve(vec![warm.clone()], Screen::Start, on(Zone::Window));
        assert_eq!(plan, Plan::Refuse(vec![warm.clone()]));
        assert!(refusal(&[warm]).starts_with("VeeCut cannot use Warm.cube."));

        // Nothing usable: a warning, no outline, and a banner naming the file.
        let plan = resolve(vec![notes.clone()], Screen::Editor, on(Zone::Timeline));
        assert_eq!(plan, Plan::Refuse(vec![notes.clone()]));
        assert_eq!(plan.hover(), ("VeeCut cannot use this file".into(), true));
        assert_eq!(plan.border(Zone::Timeline), None);
        assert!(refusal(std::slice::from_ref(&notes)).contains("notes.txt"));
        let plan = resolve(
            vec![project.clone(), skill.clone()],
            Screen::Start,
            on(Zone::Window),
        );
        assert_eq!(plan, Plan::Refuse(vec![project, skill]));
        assert!(plan.hover().1);
    }

    #[test]
    fn a_drop_at_the_end_of_the_main_track_says_nothing_moves() {
        let video = vec![(PathBuf::from("/in/clip.mp4"), Kind::Video)];
        let at_end = Target {
            zone: Zone::Timeline,
            spot: Some(Spot {
                track: 0,
                kind: TrackKind::Main,
                at: 17.6,
                main_at: 17.6,
                row: "Main".into(),
                main: "Main".into(),
                row_moves: false,
                main_moves: false,
            }),
        };
        let plan = resolve(video, Screen::Editor, at_end);
        assert_eq!(plan.hover().0, "Insert clip.mp4 on Main at 0:18");
    }
}
