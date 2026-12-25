//! A song or a sound that Higgsfield makes for the person's credits: what it should be, its price
//! once they ask for it, and then the work, while they go on editing.
use std::sync::Mutex;

use super::*;
use crate::{
    generate_panel::{limit_reason, price_words},
    services::Card,
};
use veecut_engine::{
    config::Config,
    generate::{self, Generated, Higgsfield, JobRecord, Limits, Media, Outcome},
};

/// The row in the list of what is being made.
const MAKING: &str = "higgsfield";

/// What should be made. Another one has another price.
#[derive(Clone, PartialEq)]
struct Wish {
    media: Media,
    words: String,
    seconds: f64,
    singing: bool,
}

struct Price {
    job: generate::Job,
    credits: f64,
    spent: f64,
    limits: Limits,
}

pub(in crate::app) struct Maker {
    /// What the open form is for.
    open: Option<Media>,
    song: Wish,
    sound: Wish,
    price: Option<(Wish, Job<Price>)>,
    /// What this workspace had made, as of then.
    made: Option<(Instant, Vec<JobRecord>)>,
}

impl Default for Maker {
    fn default() -> Self {
        let wish = |media, seconds| Wish {
            media,
            words: String::new(),
            seconds,
            singing: false,
        };
        Self {
            open: None,
            song: wish(Media::Song, 30.0),
            sound: wish(Media::Sound, 3.0),
            price: None,
            made: None,
        }
    }
}

impl Maker {
    fn wish(&mut self, media: Media) -> &mut Wish {
        match media {
            Media::Song => &mut self.song,
            _ => &mut self.sound,
        }
    }

    pub(super) fn poll(&mut self) {
        if let Some((_, job)) = &mut self.price {
            job.poll();
        }
    }

    /// A price that was asked for is there, for a screenshot.
    pub(super) fn ready(&self) -> bool {
        self.price
            .as_ref()
            .is_none_or(|(_, job)| job.result.is_some())
    }

    pub(super) fn is_open(&self, media: Media) -> bool {
        self.open == Some(media)
    }

    /// For another project: its songs are its own, and the words stay.
    pub(super) fn reopen(&mut self) {
        (self.open, self.price, self.made) = (None, None, None);
    }

    /// What was made for the project in `dir` and is not in it: VeeCut was closed or stopped
    /// before it was done.
    fn left(&mut self, ws: &Workspace, dir: &Path, project: &Project, media: Media) -> Vec<Left> {
        const AGAIN: Duration = Duration::from_secs(3);
        let fresh = |(at, _): &(Instant, Vec<JobRecord>)| at.elapsed() < AGAIN;
        if !self.made.as_ref().is_some_and(fresh) {
            // A history that cannot be read is named where something is made.
            self.made = Some((Instant::now(), generate::jobs(ws).unwrap_or_default()));
        }
        let (_, made) = self.made.as_ref().expect("read");
        let of_this = |job: &&JobRecord| {
            let gone = ["failed", "cancelled", "canceled", "error"];
            job.media == media
                && !gone.contains(&job.status.as_str())
                // The folder's name says which one of this workspace it is, however it was given.
                && (job.project.as_deref().map(Path::new)).is_some_and(|of| of.file_name() == dir.file_name())
        };
        let name = |path: &Path| path.file_name().map(ToOwned::to_owned);
        let there = |path: &PathBuf| {
            let mut assets = project.assets.iter();
            assets.any(|asset| name(&asset.path) == name(path))
        };
        made.iter()
            .filter(of_this)
            .filter(|job| !job.path.as_ref().is_some_and(there))
            .map(|job| Left {
                id: job.job_id.clone(),
                words: job.prompt.clone(),
                done: job.path.is_some(),
            })
            .collect()
    }
}

struct Left {
    id: String,
    words: String,
    done: bool,
}

/// What it is called on a button.
fn name(media: Media) -> &'static str {
    match media {
        Media::Song => "Make a song",
        _ => "Make a sound",
    }
}

fn ask(wish: &Wish, dir: &Path) -> Result<Price> {
    let hf = higgsfield()?;
    let mut params = std::collections::BTreeMap::from([(
        "duration".to_string(),
        // The model reads 30 and 2.5, not 30.0.
        wish.seconds.to_string(),
    )]);
    if wish.media == Media::Song {
        params.insert("force_instrumental".into(), (!wish.singing).to_string());
    }
    let words = wish.words.trim();
    let mut job = generate::prepare_job(&hf, wish.media, None, words, None, params, None)?;
    job.project = Some(dir.to_string_lossy().into_owned());
    Ok(Price {
        credits: hf.quote(&job)?,
        job,
        spent: generate::spent_today(&veecut_engine::config::home()),
        limits: Config::load()?.higgsfield_limits(),
    })
}

fn higgsfield() -> Result<Higgsfield> {
    Higgsfield::find().context("Higgsfield's program is not here. Connect it again in Connections.")
}

/// What is to be done about a song or a sound.
#[derive(Clone)]
enum Order {
    New(generate::Job, f64),
    /// One that is paid for.
    Again(String),
}

impl Studio {
    /// The row at the end of a list that opens the form, and what is paid for and not here yet.
    /// `words` go into the form.
    pub(super) fn maker_row(&mut self, ui: &mut egui::Ui, media: Media, words: &str) {
        ui.add_space(8.0);
        let left = match &self.document {
            Some(doc) if !self.adding(MAKING) => {
                let maker = &mut self.browse.audio.maker;
                maker.left(&self.workspace, doc.dir(), &doc.project, media)
            }
            _ => Vec::new(),
        };
        let mut again = None;
        for job in &left {
            let words = clipped(&job.words);
            let (tone, says, button) = match job.done {
                true => (kit::Tone::Good, format!("“{words}” is made."), "Add it"),
                false => (
                    kit::Tone::Plain,
                    format!("“{words}” is not here yet."),
                    "Look again",
                ),
            };
            kit::finding(ui, tone, &says, |ui| {
                if ui.button(button).clicked() {
                    again = Some(job.id.clone());
                }
            });
        }
        if let Some(id) = again {
            self.make_paid(media, Order::Again(id));
        }
        let size = egui::vec2(ui.available_width(), 32.0);
        let label = (Icon::MAGIC_WAND.tint(theme::ACCENT), name(media));
        let row = egui::Button::new(label).right_text(
            egui::RichText::new("with Higgsfield")
                .small()
                .color(theme::TEXT_MUTED),
        );
        let row = ui.add_sized(size, row);
        row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name(media)));
        if row.clicked() {
            self.open_maker(media, words);
        }
    }

    /// Opens the form for a song or a sound, with `words` in it unless there are none.
    pub(in crate::app) fn open_maker(&mut self, media: Media, words: &str) {
        self.browse.audio.player.stop();
        let maker = &mut self.browse.audio.maker;
        if !words.is_empty() {
            maker.wish(media).words = words.to_owned();
        }
        if media == Media::Song
            && let Some(doc) = &self.document
        {
            maker.song.seconds = generate::song_seconds(&doc.project);
        }
        maker.open = Some(media);
    }

    /// The form in place of the list. False while it is closed.
    pub(super) fn maker_ui(&mut self, ui: &mut egui::Ui, media: Media) -> bool {
        if !self.browse.audio.maker.is_open(media) {
            return false;
        }
        let connected = self.services.higgsfield_connected();
        if connected {
            self.maker_footer(ui, media);
        }
        scroll(ui, ("maker", media == Media::Song), |ui| {
            let maker = &mut self.browse.audio.maker;
            ui.horizontal(|ui| {
                if ui.add(kit::icon_button(Icon::ARROW_LEFT, "Back")).clicked() {
                    maker.open = None;
                }
                ui.heading(name(media));
            });
            ui.add_space(4.0);
            let song = media == Media::Song;
            let example = match song {
                true => "A calm guitar song for a rainy morning",
                false => "A heavy wooden door creaks open",
            };
            let wish = maker.wish(media);
            let words = egui::TextEdit::multiline(&mut wish.words)
                .id(egui::Id::unique(("maker words", song)))
                .hint_text(example)
                .desired_rows(4)
                .desired_width(f32::INFINITY)
                .margin(egui::Margin::symmetric(10, 8));
            ui.add(words).accessible_name("What it should be");
            ui.add_space(4.0);
            let (range, unit, usual) = match song {
                true => {
                    let long = self.document.as_ref().map(|doc| &doc.project);
                    let usual = long.map_or(30.0, generate::song_seconds);
                    let longest = usual.max(180.0);
                    let unit = kit::Unit::new(1.0, 0, " s");
                    (generate::SONG_SECONDS.0..=longest, unit, usual)
                }
                false => (0.5..=10.0, kit::Unit::SECONDS, 3.0),
            };
            kit::slider_row(ui, "Length", &mut wish.seconds, range, unit, usual);
            if song {
                let mut silent = !wish.singing;
                kit::toggle_row(ui, "No singing", &mut silent);
                wish.singing = !silent;
            }
            ui.add_space(4.0);
            let words = match connected {
                true => "Higgsfield gets these words, also to say the price.",
                false => {
                    "Higgsfield makes it for credits of your account. You see the price first."
                }
            };
            let words = egui::RichText::new(words).small().color(theme::TEXT_MUTED);
            ui.add(egui::Label::new(words).wrap());
            if !connected {
                ui.add_space(6.0);
                if ui.add(kit::filled("Connect Higgsfield")).clicked() {
                    self.services.open_connections(Some(Card::Higgsfield));
                }
            }
        });
        true
    }

    /// One button: first it asks for the price, then it says it.
    fn maker_footer(&mut self, ui: &mut egui::Ui, media: Media) {
        if self.browse.audio.making.is_some() {
            // The strip below says how far that is.
            return;
        }
        let Some(doc) = &self.document else { return };
        let dir = doc.dir().to_owned();
        let maker = &mut self.browse.audio.maker;
        let wish = maker.wish(media).clone();
        maker.price.take_if(|(of, _)| *of != wish);
        let mut order = None;
        let mut limits = false;
        let frame = egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 8));
        egui::Panel::bottom("maker footer")
            .frame(frame)
            .show_separator_line(false)
            .show(ui, |ui| {
                let wide = egui::vec2(ui.available_width(), 32.0);
                let answer = maker.price.as_ref().map(|(_, job)| job.result.as_ref());
                match answer {
                    Some(None) => {
                        ui.horizontal(|ui| {
                            theme::busy(ui);
                            ui.label("Asking for the price");
                        });
                        return;
                    }
                    Some(Some(Ok(price))) => {
                        // Higgsfield knows what is left in the account, and says so.
                        let left = f64::INFINITY;
                        let over = limit_reason(price.credits, price.spent, &price.limits, left);
                        if let Some(over) = &over {
                            kit::finding(ui, kit::Tone::Warn, over, |ui| {
                                limits = ui.button("Change").clicked();
                            });
                        }
                        let make = format!("Make it, {}", price_words(price.credits));
                        ui.add_enabled_ui(over.is_none(), |ui| {
                            if ui.add_sized(wide, kit::filled(make)).clicked() {
                                order = Some(Order::New(price.job.clone(), price.credits));
                            }
                        });
                        return;
                    }
                    Some(Some(Err(error))) => {
                        kit::finding(ui, kit::Tone::Bad, error, |_| {});
                    }
                    None => {}
                }
                let some = !wish.words.trim().is_empty();
                let ask_price =
                    ui.add_enabled_ui(some, |ui| ui.add_sized(wide, kit::filled("See the price")));
                let ask_price = ask_price
                    .inner
                    .on_disabled_hover_text("Say what it should be first");
                if ask_price.clicked() {
                    let (of, dir) = (wish.clone(), dir.clone());
                    maker.price = Some((wish.clone(), Job::spawn(move |_| ask(&of, &dir))));
                }
            });
        if limits {
            self.browse.tab = Tab::Media;
            self.browse.media.part = media::Part::Generate;
        }
        if let Some(order) = order {
            self.browse.audio.maker.reopen();
            self.make_paid(media, order);
        }
    }

    /// Has it made, or looks for one that is paid for, and puts it into the edit.
    fn make_paid(&mut self, media: Media, order: Order) {
        const PATIENCE: Duration = Duration::from_secs(300);
        // The next look at the list reads what became of it.
        self.browse.audio.maker.made = None;
        let at = self.playhead;
        let doing = match media {
            Media::Song => "Making the song",
            _ => "Making the sound",
        };
        // The work runs once more when somebody edited meanwhile. It must not pay once more.
        let made: Mutex<Option<Generated>> = Mutex::new(None);
        self.make(MAKING, doing, move |bench| {
            let mut made = made.lock().unwrap_or_else(|broken| broken.into_inner());
            if made.is_none() {
                let (ws, hf) = (bench.ws, higgsfield()?);
                let outcome = match &order {
                    Order::New(job, credits) => {
                        let limits = Config::load()?.higgsfield_limits();
                        let (tell, stop) = (&mut *bench.tell, bench.stop);
                        generate::generate(ws, &hf, job, *credits, &limits, PATIENCE, stop, tell)?
                    }
                    Order::Again(id) => {
                        generate::resume(ws, &hf, id, PATIENCE, bench.stop, bench.tell)?
                    }
                };
                match outcome {
                    Outcome::Done(file) => *made = Some(file),
                    Outcome::Running { .. } => anyhow::bail!(
                        "Higgsfield is still making it. Look again in a minute, at the end of the list."
                    ),
                }
            }
            let file = made.as_ref().expect("made above");
            let project = &mut bench.project;
            let asset = generate::import(bench.ws, project, bench.dir, file, Some(at))?;
            let asset = project.asset(&asset).context("it is not in the project")?;
            let name = sound_name(project, asset);
            Ok(Made::new(match file.media {
                Media::Song => music::under_the_edit(&name),
                _ => format!("Added {name} at {}.", crate::timeline::fine_clock(at)),
            }))
        });
    }
}

/// The first words of a long description.
fn clipped(words: &str) -> String {
    const LONG: usize = 36;
    match words.char_indices().nth(LONG) {
        Some((end, _)) => format!("{}…", words[..end].trim_end()),
        None => words.to_owned(),
    }
}
