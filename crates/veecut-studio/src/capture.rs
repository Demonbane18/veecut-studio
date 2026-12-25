//! Pictures of this app's own window for documentation and for whoever builds a part of it,
//! without desktop automation. docs/studio.md lists the `VEECUT_STUDIO_*` switches.

use std::{collections::VecDeque, fs::OpenOptions, io::Write, sync::Arc};

use anyhow::{bail, ensure};
use egui::{Role, accesskit};
use veecut_engine::generate::Media;

use super::{drops::Zone, *};

const ASSET_WAIT: Duration = Duration::from_secs(15);

fn switch(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// Generate captures use real readiness and price checks. Finished resumes an existing job;
/// the hook never creates a job or starts sign-in.
pub(crate) enum GenerateShot {
    Connection,
    Quote,
    Finished { requested: bool, done: bool },
}

impl GenerateShot {
    pub fn from_env() -> Result<Self> {
        match std::env::var("VEECUT_STUDIO_HIGGSFIELD").as_deref() {
            Err(std::env::VarError::NotPresent) | Ok("connection") => Ok(Self::Connection),
            Ok("quote") => Ok(Self::Quote),
            Ok("finished") => Ok(Self::Finished {
                requested: false,
                done: false,
            }),
            _ => bail!("VEECUT_STUDIO_HIGGSFIELD must be connection, quote or finished"),
        }
    }
}

pub(crate) fn window_size() -> Result<[f32; 2]> {
    match std::env::var("VEECUT_STUDIO_SIZE") {
        Ok(value) => parse_window_size(&value),
        Err(std::env::VarError::NotPresent) => Ok([1440.0, 960.0]),
        Err(error) => Err(error).context("reading VEECUT_STUDIO_SIZE"),
    }
}

fn parse_window_size(value: &str) -> Result<[f32; 2]> {
    let (width, height) = value
        .split_once('x')
        .context("VEECUT_STUDIO_SIZE must be WxH")?;
    let dimension = |part: &str| -> Result<f32> {
        let size: u32 = part.parse().context("VEECUT_STUDIO_SIZE must be WxH")?;
        ensure!(size > 0, "VEECUT_STUDIO_SIZE dimensions must be positive");
        Ok(size as f32)
    };
    Ok([dimension(width)?, dimension(height)?])
}

pub(crate) enum Action {
    None,
    Play,
    /// Open the prompt box.
    Ask,
    Close,
}
enum Stage {
    Preview,
    /// The pointer presses and rests on what it was told.
    Hand,
    AwaitPaused,
    First,
    AwaitFirst(f64),
    Second(f64),
    AwaitLast,
    Agent,
    AwaitAgent,
    /// A drop capture: the files hover until `00-hover.png` is saved.
    Hover,
    AwaitHover,
    /// The next frame drops them.
    Drop,
    /// The frame that took the drop; the next one shows what it did.
    Dropped,
    /// Waits for what the drop started, then saves `01-dropped.png`.
    Settle,
    AwaitDropped,
    Done,
}

/// Files a drop capture hovers over `zone`, then drops there.
struct DropShot {
    paths: Vec<PathBuf>,
    zone: Zone,
}

pub(crate) struct Capture {
    dir: PathBuf,
    stage: Stage,
    started: Instant,
    tx: mpsc::Sender<Result<()>>,
    rx: mpsc::Receiver<Result<()>>,
    single: bool,
    drop_shot: Option<DropShot>,
    hand: Hand,
}

/// What the pointer does before the picture: it presses the controls named in
/// `VEECUT_STUDIO_CLICK`, or the places given there as `x,y`, then rests on the one in
/// `VEECUT_STUDIO_HOVER`. `VEECUT_STUDIO_RIGHT=x,y` right-clicks at a place. `VEECUT_STUDIO_DRAG`
/// presses and holds: `x,y>x,y` from the first point to the last, or a card by its name where the
/// word after it says.
struct Hand {
    /// A name or a place, and what to do with it.
    steps: VecDeque<(String, Touch)>,
    places: Vec<egui::Event>,
    /// What is left of the step under way, one event a frame.
    events: VecDeque<egui::Event>,
    since: Instant,
    /// When the control of the next step was there to press. A person needs a moment too.
    seen: Option<Instant>,
}

#[derive(Clone, Copy, PartialEq)]
enum Touch {
    Press,
    Rest,
    Carry,
}

impl Hand {
    /// Long enough for a menu to open or a card to show its plus.
    const PAUSE: Duration = Duration::from_millis(600);

    fn from_env() -> Self {
        let names = |switch_name| {
            let names = switch(switch_name).unwrap_or_default();
            let names: Vec<_> = names
                .split('|')
                .map(|name| name.trim().to_owned())
                .collect();
            names.into_iter().filter(|name| !name.is_empty())
        };
        let presses = names("VEECUT_STUDIO_CLICK").map(|name| (name, Touch::Press));
        let rests = names("VEECUT_STUDIO_HOVER").map(|name| (name, Touch::Rest));
        let by_place = switch("VEECUT_STUDIO_DRAG").is_some_and(|drag| drag.contains('>'));
        let carried = names("VEECUT_STUDIO_DRAG").take(usize::from(!by_place));
        let carried = carried.map(|name| (name, Touch::Carry));
        let points = |switch_name| -> Vec<egui::Pos2> {
            let points = switch(switch_name).unwrap_or_default();
            points.split('>').filter_map(point).collect()
        };
        let button = |pos, button, pressed| egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let mut places = Vec::new();
        for pos in points("VEECUT_STUDIO_RIGHT") {
            let right = egui::PointerButton::Secondary;
            places.push(egui::Event::PointerMoved(pos));
            places.extend([true, false].map(|pressed| button(pos, right, pressed)));
        }
        for (index, pos) in points("VEECUT_STUDIO_DRAG").into_iter().enumerate() {
            places.push(egui::Event::PointerMoved(pos));
            if index == 0 {
                places.push(button(pos, egui::PointerButton::Primary, true));
            }
        }
        Self {
            steps: presses.chain(rests).chain(carried).collect(),
            places,
            events: VecDeque::new(),
            since: Instant::now(),
            seen: None,
        }
    }

    fn act(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput, aim: Option<egui::Pos2>) {
        if self.events.is_empty()
            && let Some((name, touch)) = self.steps.front()
            && let Some(pos) = point(name).or_else(|| {
                let drawn = ctx.plugin::<Drawn>();
                let drawn = drawn.lock();
                let part = find(&drawn.0, name).filter(|part| part.enabled)?;
                Some(part.rect.center())
            })
            && self.seen.get_or_insert_with(Instant::now).elapsed() >= Self::PAUSE
        {
            self.seen = None;
            self.events.push_back(egui::Event::PointerMoved(pos));
            let touch = *touch;
            let clicks: &[bool] = match touch {
                Touch::Press => &[true, false],
                Touch::Rest => &[],
                Touch::Carry => &[true],
            };
            for &pressed in clicks {
                self.events.push_back(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            if let Some(aim) = aim.filter(|_| touch == Touch::Carry) {
                for part in [0.3, 1.0, 1.0] {
                    let way = egui::Event::PointerMoved(pos.lerp(aim, part));
                    self.events.push_back(way);
                }
            }
            self.steps.pop_front();
        } else if self.events.is_empty() && self.steps.is_empty() {
            self.events.extend(self.places.drain(..));
        }
        if let Some(event) = self.events.pop_front() {
            raw.events.push(event);
            self.since = Instant::now();
        }
        ctx.request_repaint();
    }

    fn done(&self) -> Result<bool> {
        let waited = self.since.elapsed();
        if let Some((name, _)) = self.steps.front() {
            ensure!(waited < ASSET_WAIT, "nothing to press is called {name:?}");
        }
        let left = self.steps.is_empty() && self.events.is_empty() && self.places.is_empty();
        Ok(left && waited >= Self::PAUSE)
    }
}

/// A place in the window, written `x,y`.
fn point(text: &str) -> Option<egui::Pos2> {
    let (x, y) = text.split_once(',')?;
    Some(egui::pos2(x.trim().parse().ok()?, y.trim().parse().ok()?))
}

/// Something on screen: what it is called, what it is, and where.
#[derive(Clone, Debug)]
pub(crate) struct Part {
    pub name: String,
    #[cfg(test)]
    pub role: Role,
    /// What a number box or a field holds.
    #[cfg(test)]
    pub value: String,
    pub rect: egui::Rect,
    pub enabled: bool,
    pub focusable: bool,
}

/// Everything named or pressable in a frame drawn after `ctx.enable_accesskit()`.
pub(crate) fn parts(output: &egui::FullOutput) -> Vec<Part> {
    let Some(tree) = &output.platform_output.accesskit_update else {
        return vec![];
    };
    let words = |node: &accesskit::Node| {
        let own = node
            .label()
            .or((node.role() == Role::Label).then(|| node.value()).flatten());
        own.map(str::to_owned)
    };
    let named = |id: &accesskit::NodeId| {
        let (_, node) = tree.nodes.iter().find(|(other, _)| other == id)?;
        words(node)
    };
    tree.nodes
        .iter()
        .filter_map(|(_, node)| {
            let bounds = node.bounds()?;
            let name = words(node).or_else(|| node.labelled_by().iter().find_map(named));
            Some(Part {
                name: name.unwrap_or_default(),
                #[cfg(test)]
                role: node.role(),
                #[cfg(test)]
                value: node.value().unwrap_or_default().to_owned(),
                rect: egui::Rect::from_min_max(
                    egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                    egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
                ),
                enabled: !node.is_disabled(),
                focusable: node.supports_action(accesskit::Action::Focus),
            })
        })
        .collect()
}

/// The last part called `name`: what a click there would reach. A part that acts comes before
/// words that only say the same.
pub(crate) fn find<'a>(parts: &'a [Part], name: &str) -> Option<&'a Part> {
    let mut called = parts.iter().rev().filter(|part| part.name == name);
    let last = called.clone().next();
    called.find(|part| part.focusable).or(last)
}

/// The parts of the last frame, for [`Hand`].
#[derive(Default)]
struct Drawn(Vec<Part>);

impl egui::Plugin for Drawn {
    fn debug_name(&self) -> &'static str {
        "drawn parts"
    }

    fn output_hook(&mut self, _: &egui::Context, output: &mut egui::FullOutput) {
        self.0 = parts(output);
    }
}

/// A documentation window must never split a clip or accept a real file drop
/// because someone was typing or dragging in another app while it opened.
pub(crate) fn isolate_input(raw: &mut egui::RawInput) {
    raw.events.clear();
    raw.dropped_files.clear();
    raw.hovered_files.clear();
}

impl Capture {
    pub fn from_env(duration: Option<f64>) -> Result<Option<Self>> {
        let Some(dir) = std::env::var_os("VEECUT_STUDIO_SHOTS") else {
            return Ok(None);
        };
        let welcome = std::env::var_os("VEECUT_STUDIO_NEW_KIND").is_some();
        // With a tab there is one picture and nothing is played.
        let still = std::env::var_os("VEECUT_STUDIO_TAB").is_some();
        let long = duration.is_some_and(|duration| still || duration >= 3.0);
        ensure!(
            welcome || long,
            "VEECUT_STUDIO_SHOTS needs a project at least 3 seconds long, VEECUT_STUDIO_TAB, or VEECUT_STUDIO_NEW_KIND for the new-edit form"
        );
        ensure!(
            !dir.is_empty(),
            "VEECUT_STUDIO_SHOTS must name an output directory"
        );
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("creating screenshot directory {}", dir.display()))?;
        let drop_shot = match std::env::var_os("VEECUT_STUDIO_DROP") {
            None => None,
            Some(list) => {
                let paths = std::env::split_paths(&list)
                    .filter(|path| !path.as_os_str().is_empty())
                    .map(std::path::absolute)
                    .collect::<std::io::Result<Vec<_>>>()
                    .context("reading VEECUT_STUDIO_DROP")?;
                ensure!(
                    !paths.is_empty(),
                    "VEECUT_STUDIO_DROP must name at least one path"
                );
                let zone = match std::env::var("VEECUT_STUDIO_DROP_ZONE").as_deref() {
                    Ok("timeline") => Zone::Timeline,
                    Ok("picture") => Zone::Picture,
                    Ok("files") => Zone::Files,
                    Ok("window") | Err(std::env::VarError::NotPresent) => Zone::Window,
                    _ => {
                        bail!("VEECUT_STUDIO_DROP_ZONE must be timeline, picture, files or window")
                    }
                };
                Some(DropShot { paths, zone })
            }
        };
        let (tx, rx) = mpsc::channel();
        Ok(Some(Self {
            dir,
            stage: Stage::Preview,
            started: Instant::now(),
            tx,
            rx,
            single: welcome
                || std::env::var_os("VEECUT_STUDIO_TAB").is_some()
                || std::env::var_os("VEECUT_STUDIO_DIALOG").is_some()
                || std::env::var_os("VEECUT_STUDIO_ERROR").is_some(),
            drop_shot,
            hand: Hand::from_env(),
        }))
    }

    /// Where the card in `VEECUT_STUDIO_DRAG` is held: `picture`, or seconds on the main track.
    pub fn carry_to(&self) -> Option<String> {
        let wish = switch("VEECUT_STUDIO_DRAG")?;
        Some(wish.split_once('|')?.1.trim().to_owned())
    }

    /// The zone a drop capture aims at.
    pub fn drop_zone(&self) -> Option<Zone> {
        self.drop_shot.as_ref().map(|shot| shot.zone)
    }

    /// Plays the person's part, through the input a real pointer and a real drop arrive in. A
    /// drop capture's files hover with the pointer at `aim` (none, as in a real drag, for the
    /// whole window), then drop there.
    pub fn feed(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput, aim: Option<egui::Pos2>) {
        if matches!(self.stage, Stage::Hand) {
            self.hand.act(ctx, raw, aim);
        }
        let Some(shot) = &self.drop_shot else { return };
        let hovering = matches!(self.stage, Stage::Hover | Stage::AwaitHover);
        if !hovering && !matches!(self.stage, Stage::Drop) {
            return;
        }
        if hovering {
            raw.events
                .push(aim.map_or(egui::Event::PointerGone, egui::Event::PointerMoved));
            raw.hovered_files = shot
                .paths
                .iter()
                .map(|path| egui::HoveredFile {
                    path: Some(path.clone()),
                    ..Default::default()
                })
                .collect();
        } else {
            raw.hovered_files.clear();
            raw.dropped_files = shot
                .paths
                .iter()
                .map(|path| Arc::new(Dropped(path.clone())) as egui::DroppedFileHandle)
                .collect();
            self.stage = Stage::Dropped;
        }
    }

    /// `settled`: nothing a drop started is still running. A drop capture's last screenshot
    /// waits for it.
    pub fn advance(
        &mut self,
        ctx: &egui::Context,
        preview_ready: bool,
        assets_ready: bool,
        position: Option<f64>,
        agent_ready: bool,
        settled: bool,
    ) -> Result<Action> {
        if matches!(self.stage, Stage::Done) {
            return Ok(Action::None);
        }
        let elapsed = self.started.elapsed();
        ensure!(
            elapsed < Duration::from_secs(90),
            "documentation capture timed out; check preview rendering and the audio output device"
        );
        if let Ok(saved) = self.rx.try_recv() {
            saved?;
            match self.stage {
                Stage::AwaitPaused if self.single => {
                    self.stage = Stage::Done;
                    return Ok(Action::Close);
                }
                Stage::AwaitPaused => {
                    self.stage = Stage::First;
                    return Ok(Action::Play);
                }
                Stage::AwaitFirst(at) => self.stage = Stage::Second(at + 1.0),
                Stage::AwaitLast => {
                    self.stage = Stage::Agent;
                    return Ok(Action::Ask);
                }
                Stage::AwaitAgent | Stage::AwaitDropped => {
                    self.stage = Stage::Done;
                    return Ok(Action::Close);
                }
                Stage::AwaitHover => {
                    self.stage = Stage::Drop;
                    ctx.request_repaint();
                    return Ok(Action::None);
                }
                _ => bail!("received an unexpected documentation screenshot"),
            }
        }
        match self.stage {
            Stage::Preview if preview_ready && (assets_ready || elapsed >= ASSET_WAIT) => {
                if !assets_ready {
                    eprintln!("Studio screenshot: some assets were not ready after 15 seconds");
                }
                if self.drop_shot.is_some() {
                    // `feed` hovers the files from the next frame on.
                    self.stage = Stage::Hover;
                    ctx.request_repaint();
                } else if !self.hand.steps.is_empty() || !self.hand.places.is_empty() {
                    ctx.enable_accesskit();
                    ctx.add_plugin(Drawn::default());
                    self.hand.since = Instant::now();
                    self.stage = Stage::Hand;
                    ctx.request_repaint();
                } else {
                    self.request(ctx, "00-paused.png", position.unwrap_or_default());
                    self.stage = Stage::AwaitPaused;
                }
            }
            Stage::Hand if self.hand.done()? => {
                self.stage = Stage::Preview;
                ctx.request_repaint();
            }
            Stage::Hover => {
                self.request(ctx, "00-hover.png", position.unwrap_or_default());
                self.stage = Stage::AwaitHover;
            }
            Stage::Dropped => {
                self.stage = Stage::Settle;
                ctx.request_repaint();
            }
            Stage::Settle if settled && preview_ready && assets_ready => {
                self.request(ctx, "01-dropped.png", position.unwrap_or_default());
                self.stage = Stage::AwaitDropped;
            }
            Stage::First if position.is_some_and(|at| at >= 1.0) => {
                let at = position.unwrap_or(1.0);
                self.request(ctx, "01-playback.png", at);
                self.stage = Stage::AwaitFirst(at);
            }
            Stage::Second(at) if position.is_some_and(|position| position >= at) => {
                self.request(ctx, "02-playback.png", position.unwrap_or(at));
                self.stage = Stage::AwaitLast;
            }
            Stage::Agent if agent_ready => {
                self.request(ctx, "03-agent.png", position.unwrap_or_default());
                self.stage = Stage::AwaitAgent;
            }
            _ => {}
        }
        Ok(Action::None)
    }

    fn request(&self, ctx: &egui::Context, name: &str, at: f64) {
        shoot(ctx, self.dir.join(name), at, self.tx.clone());
    }
}

impl Studio {
    /// Opens what the other switches name.
    pub(super) fn set_scene(&mut self) -> Result<()> {
        self.safe_guide = switch("VEECUT_STUDIO_SAFE_AREA").as_deref() == Some("1");
        if let Some(kind) = switch("VEECUT_STUDIO_NEW_KIND") {
            ensure!(
                self.document.is_none(),
                "VEECUT_STUDIO_NEW_KIND needs Studio without a project"
            );
            if kind != "auto" {
                let kind = VideoKind::from_slug(&kind);
                let kind = kind.context(
                    "VEECUT_STUDIO_NEW_KIND must be auto or a video kind such as explainer",
                )?;
                self.start.choose(Some(kind));
            }
            self.start
                .say(switch("VEECUT_STUDIO_QUERY").unwrap_or_default());
        }
        if let Some(place) = switch("VEECUT_STUDIO_TAB") {
            self.go_to(&place)?;
        }
        if let Some(items) = switch("VEECUT_STUDIO_SELECT") {
            self.selection.extend(items.split(',').map(str::to_owned));
        }
        match switch("VEECUT_STUDIO_PICTURE").as_deref() {
            Some("point") => self.picture.point = true,
            Some("drag") => self.picture.demo = true,
            Some("type") => {
                if let (Some(doc), Some(id)) = (&self.document, self.selection.iter().next()) {
                    self.picture.type_in(&doc.project, id);
                }
            }
            _ => {}
        }
        if let Some(at) = switch("VEECUT_STUDIO_AT") {
            let at: f64 = at.parse().context("VEECUT_STUDIO_AT must be seconds")?;
            ensure!(
                at.is_finite() && at >= 0.0,
                "VEECUT_STUDIO_AT must be finite and nonnegative"
            );
            self.seek(at);
        }
        if let Some(name) = switch("VEECUT_STUDIO_DIALOG") {
            self.open_dialog(&name)?;
        }
        if let Some(message) = switch("VEECUT_STUDIO_ERROR") {
            self.notice(message);
        }
        if let Some(folder) = std::env::var_os("VEECUT_STUDIO_RELINK") {
            self.relink_from(folder.into());
        }
        Ok(())
    }

    /// A tab of the browser by its word, a part of one, or another place in the window.
    fn go_to(&mut self, place: &str) -> Result<()> {
        let query = switch("VEECUT_STUDIO_QUERY");
        let words = query.clone().unwrap_or_default();
        match place {
            "media" => self.browse.media.filter.query = words,
            "footage" => {
                self.browse.media.part = media::Part::Stock;
                self.footage.search(query.unwrap_or("moon".into()));
            }
            "sources" => self.browse.media.part = media::Part::Credits,
            "generate" => {
                self.browse.media.part = media::Part::Generate;
                self.services.generate.capture = Some(GenerateShot::from_env()?);
                self.services.generate.prompt = query
                    .unwrap_or("A quiet forest at sunrise, soft mist between the trees".into());
            }
            "music" | "sounds" | "voice" | "record" => {
                self.browse.tab = Tab::Audio;
                self.browse.audio.go_to(place, words);
            }
            "song" | "sound" => {
                self.browse.tab = Tab::Audio;
                let (part, media) = match place {
                    "song" => ("music", Media::Song),
                    _ => ("sounds", Media::Sound),
                };
                self.browse.audio.go_to(part, String::new());
                self.open_maker(media, &words);
            }
            "words" | "lines" => {
                self.browse.tab = Tab::Captions;
                self.browse.captions.go_to(place, words);
            }
            "filters" | "look" => {
                self.browse.tab = Tab::Looks;
                self.browse.looks.part = match place {
                    "filters" => looks::Part::Filters,
                    _ => looks::Part::Adjust,
                };
            }
            "styles" => {
                self.browse.tab = Tab::Looks;
                self.browse.looks.part = looks::Part::Styles;
                if let Some(part) = switch("VEECUT_STUDIO_PART") {
                    let mut sections = look::SECTION_NAMES.into_iter();
                    let section = sections.find(|&name| name == part).context(
                        "VEECUT_STUDIO_PART must be a style section, such as captions or music",
                    )?;
                    self.services.browse_part(Some(section), words);
                } else if !words.is_empty() {
                    self.services.set_style_search(words);
                }
            }
            "ask" | "agent" => {
                self.services.prompt = words;
                self.ask.show();
            }
            "guide" => self.menus.steps = true,
            "preview" => self.expanded_preview = true,
            // It is always there.
            "inspector" => {}
            tab => {
                self.browse.tab = Tab::named(tab)
                    .with_context(|| format!("VEECUT_STUDIO_TAB names no place: {tab}"))?;
            }
        }
        Ok(())
    }

    fn open_dialog(&mut self, name: &str) -> Result<()> {
        ensure!(
            self.document.is_some() || name == "connections",
            "A dialog capture needs an open project"
        );
        match name {
            "connections" => {
                let card = switch("VEECUT_STUDIO_CONNECT").map(|name| {
                    Card::from_name(&name).with_context(|| {
                        format!("VEECUT_STUDIO_CONNECT names no agent or service: {name}")
                    })
                });
                self.services.open_connections(card.transpose()?);
            }
            "rebuild" => {
                self.browse.tab = Tab::Captions;
                self.review_captions()?;
            }
            "exports" => self.open_export_history(),
            "handoff" => {
                self.open_export();
                let out = self.workspace.outbox().join("handoff.fcpxml");
                self.save_hand_off(&out);
            }
            "versions" => self.open_versions(),
            "shortcuts" => self.shortcuts_open = true,
            "quit" => {
                self.export.running = true;
                self.closing = Some(closing::Closing::Working(closing::Work::Export));
            }
            "export" | "section" | "section-note" => {
                self.open_export();
                if let Some(aspect) = switch("VEECUT_STUDIO_EXPORT_ASPECT") {
                    let size = Canvas::from_aspect(&aspect)
                        .context("VEECUT_STUDIO_EXPORT_ASPECT must be 9:16, 16:9, 4:5 or 1:1")?;
                    self.export.preset = Some([size.width, size.height]);
                }
                if name != "export" {
                    ensure!(
                        self.open_section(),
                        "Testing a section needs at least two frames"
                    );
                }
                if name == "section-note" {
                    self.ask_section().map_err(anyhow::Error::msg)?;
                }
            }
            "mix" => {
                self.browse.tab = Tab::Looks;
                let doc = self
                    .document
                    .as_ref()
                    .context("Save this style needs a project")?;
                let shot = doc.style_shot(self.epoch, self.playhead);
                self.services.open_save_look(&self.workspace, &shot);
            }
            "review" => {
                self.open_export();
                self.review_export();
            }
            "failed" => {
                let mut notes = self.notes.unfinished_edits();
                let note = notes.next_back().context("No request failed")?;
                self.ask.says = Some(ask::Says::Failed(note.id));
            }
            "compare" => {
                let mut notes = self.notes.rows.iter().rev();
                let note = notes.find(|note| note.can_compare());
                let id = note.context("Compare needs a note with saved edits")?.id;
                self.note_action(notes::Action::Compare(id));
            }
            _ => bail!(
                "VEECUT_STUDIO_DIALOG must be connections, export, section, section-note, exports, handoff, versions, shortcuts, quit, rebuild, review, failed, mix or compare"
            ),
        }
        Ok(())
    }
}

/// A file the drop capture drops, handed over as egui-winit hands over a real one.
#[derive(Debug)]
struct Dropped(PathBuf);

#[cfg(test)]
pub(super) fn dropped(path: PathBuf) -> egui::DroppedFileHandle {
    Arc::new(Dropped(path))
}

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|error| error.to_string())
    }
}

/// Saves the next frame of this app's own window to `path` and reports on `tx`.
pub(crate) fn shoot(ctx: &egui::Context, path: PathBuf, at: f64, tx: mpsc::Sender<Result<()>>) {
    let context = ctx.clone();
    ctx.request_screenshot(move |image| {
        let result = save_png(&image, &path);
        if result.is_ok() {
            eprintln!(
                "Studio screenshot saved: {} (playhead {at:.3}s)",
                path.display()
            );
        }
        let _ = tx.send(result);
        context.request_repaint();
    });
}

fn save_png(image: &Arc<egui::ColorImage>, path: &Path) -> Result<()> {
    let mut pixmap = tiny_skia::Pixmap::new(image.size[0] as u32, image.size[1] as u32)
        .context("invalid screenshot dimensions")?;
    for (rgba, pixel) in pixmap.data_mut().chunks_exact_mut(4).zip(&image.pixels) {
        rgba.copy_from_slice(&pixel.to_array());
    }
    let bytes = pixmap.encode_png()?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .with_context(|| {
            format!(
                "creating {} (choose an empty screenshot directory)",
                path.display()
            )
        })?;
    file.write_all(&bytes)
        .with_context(|| format!("saving screenshot {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_size_accepts_positive_whole_dimensions() {
        assert_eq!(parse_window_size("960x640").unwrap(), [960.0, 640.0]);
        for value in [
            "",
            "960",
            "960X640",
            "0x640",
            "960x-640",
            "960x640x1",
            "NaNx640",
        ] {
            assert!(parse_window_size(value).is_err(), "{value}");
        }
    }

    #[test]
    fn a_capture_discards_live_shortcuts_and_drops_but_delivers_its_own_drop() {
        let mut raw = egui::RawInput::default();
        raw.events.push(egui::Event::Key {
            key: egui::Key::S,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        });
        raw.dropped_files
            .push(Arc::new(Dropped("outside.mp4".into())));
        let (tx, rx) = mpsc::channel();
        let mut capture = Capture {
            dir: PathBuf::new(),
            stage: Stage::Drop,
            started: Instant::now(),
            tx,
            rx,
            single: false,
            drop_shot: Some(DropShot {
                paths: vec!["sample.mp4".into()],
                zone: Zone::Window,
            }),
            hand: Hand::from_env(),
        };
        isolate_input(&mut raw);
        capture.feed(&egui::Context::default(), &mut raw, None);
        assert!(
            !raw.events
                .iter()
                .any(|e| matches!(e, egui::Event::Key { .. }))
        );
        assert_eq!(raw.dropped_files.len(), 1);
        assert_eq!(raw.dropped_files[0].path(), Path::new("sample.mp4"));
    }

    #[test]
    fn paused_capture_waits_for_first_frame_assets_with_a_cap() {
        let (tx, rx) = mpsc::channel();
        let ctx = egui::Context::default();
        let mut capture = Capture {
            dir: PathBuf::new(),
            stage: Stage::Preview,
            started: Instant::now(),
            tx,
            rx,
            single: true,
            drop_shot: None,
            hand: Hand::from_env(),
        };
        let mut frame = |preview, assets| {
            let output = ctx.run_ui(egui::RawInput::default(), |_| {
                capture
                    .advance(&ctx, preview, assets, None, true, true)
                    .unwrap();
            });
            output.drop_without_applying_deltas();
            matches!(capture.stage, Stage::AwaitPaused)
        };
        assert!(!frame(false, true));
        assert!(!frame(true, false));
        assert!(frame(true, true));

        capture.stage = Stage::Preview;
        capture.started -= Duration::from_secs(16);
        let output = ctx.run_ui(egui::RawInput::default(), |_| {
            capture
                .advance(&ctx, true, false, None, true, true)
                .unwrap();
        });
        output.drop_without_applying_deltas();
        assert!(matches!(capture.stage, Stage::AwaitPaused));
    }
}
