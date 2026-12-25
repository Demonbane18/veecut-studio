//! Free footage browser: search the licence-tracked providers and show thumbnails.
//!
//! Everything slow runs off the UI thread: one `footage::search` worker at a time and at most
//! [`MAX_THUMBS`] `ureq` thumbnail downloads. Workers answer over one channel; `show` (or `poll`)
//! drains it. Answers carry the search generation, so a slow old search can never overwrite a
//! newer one. The panel only returns the action the user asked for; the app does the work.

use std::collections::{HashSet, VecDeque};
use std::io::Cursor;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::LazyLock;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use eframe::egui::{self, TextureHandle, TextureOptions, Ui, vec2};
use veecut_engine::footage::{self, Candidate, MediaKind, Provider, SearchOptions, SearchResult};

use super::short_duration;
use crate::{icons::Icon, kit, theme};

/// Thumbnail downloads running at the same time.
const MAX_THUMBS: usize = 3;
/// Results asked of each provider. Worst case, 5 providers x 4 thumbnails / 3 workers x
/// [`THUMB_SECS`] stays under the capture hook's 90 s wait, even when every download times out.
const PER_PROVIDER: usize = 4;
/// Deadline for one thumbnail download.
const THUMB_SECS: u64 = 6;
/// Largest thumbnail file read.
const THUMB_BYTES: u64 = 4 * 1024 * 1024;
/// Largest thumbnail width or height the decoder accepts, and its memory budget.
const MAX_DIM: u32 = 6000;
const MAX_ALLOC: u64 = 192 * 1024 * 1024;
/// Longest edge kept after decoding.
const THUMB_EDGE: u32 = 320;

#[derive(Clone, Copy, PartialEq)]
enum KindFilter {
    Any,
    Videos,
    Images,
}

enum Phase {
    Idle,
    Searching,
    Done,
    Failed(String),
}

enum Thumb {
    Queued,
    Loading,
    Ready(TextureHandle),
    Failed(String),
    /// The provider gave no thumbnail.
    Missing,
}

impl Thumb {
    fn settled(&self) -> bool {
        !matches!(self, Thumb::Queued | Thumb::Loading)
    }
}

struct Item {
    cand: Candidate,
    thumb: Thumb,
}

enum Msg {
    Search {
        generation: u64,
        result: Result<SearchResult, String>,
    },
    Thumb {
        generation: u64,
        idx: usize,
        result: Result<egui::ColorImage, String>,
    },
}

/// What the person asked the app for.
pub(crate) enum Ask {
    /// This candidate, placed at the playhead when true, else only added to the files.
    Fetch(String, bool),
    /// Pexels, which needs its key in Connections.
    ConnectPexels,
}

pub(crate) struct FootagePanel {
    query: String,
    kind: KindFilter,
    /// Checked providers, in `Provider::ALL` order. Pexels also needs its key.
    providers: [bool; 5],
    /// Bumped by every search; answers from older ones are dropped.
    generation: u64,
    phase: Phase,
    /// The query the shown results belong to.
    searched: String,
    /// How many sources that search asked.
    asked: usize,
    warnings: Vec<String>,
    /// The sources to ask are shown.
    choosing: bool,
    /// The candidate being downloaded, whose card shows that it is busy.
    fetching: Option<String>,
    items: Vec<Item>,
    /// Indices into `items` still waiting for a download slot.
    queue: VecDeque<usize>,
    /// Running thumbnail workers, stale ones included.
    in_flight: usize,
    search_busy: bool,
    /// The newest search, waiting for the running worker to end.
    queued: Option<(String, SearchOptions)>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

impl Default for FootagePanel {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        FootagePanel {
            query: String::new(),
            kind: KindFilter::Any,
            providers: [true; 5],
            generation: 0,
            phase: Phase::Idle,
            searched: String::new(),
            asked: 0,
            warnings: Vec::new(),
            choosing: false,
            fetching: None,
            items: Vec::new(),
            queue: VecDeque::new(),
            in_flight: 0,
            search_busy: false,
            queued: None,
            tx,
            rx,
        }
    }
}

impl FootagePanel {
    /// Draws the panel and returns what the person asked for; it changes nothing else. `pexels` is
    /// whether Pexels has its key, `added` the source pages of what the project already holds.
    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        pexels: bool,
        can_add: bool,
        added: &HashSet<&str>,
    ) -> Option<Ask> {
        self.poll(ui.ctx());
        if can_add {
            self.fetching = None;
        }
        let mut action = self.controls(ui, pexels).then_some(Ask::ConnectPexels);
        self.status(ui);
        let (items, fetching) = (&self.items, &self.fetching);
        kit::card_grid_from(ui, 128.0, items.len(), 1.4, None, |ui, i| {
            let item = &items[i];
            let held = added.contains(item.cand.page_url.as_str());
            let busy = fetching.as_deref() == Some(item.cand.id.as_str());
            if let Some(ask) = card(ui, item, held, busy, can_add) {
                action = Some(ask);
            }
        });
        if let Some(Ask::Fetch(id, _)) = &action {
            self.fetching = Some(id.clone());
        }
        action
    }

    /// Starts a search with the current kind and provider choices. Results replace the old ones.
    pub(crate) fn search(&mut self, query: String) {
        self.query = query;
        self.start();
    }

    /// True when no search is running or every search has finished (results or an error) with
    /// every thumbnail settled (shown, failed or missing), so a capture shows the final picture.
    pub(crate) fn ready(&self) -> bool {
        !matches!(self.phase, Phase::Searching) && self.items.iter().all(|i| i.thumb.settled())
    }

    /// Takes finished worker answers and starts queued downloads. `show` calls this.
    pub(crate) fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Search { generation, result } => self.search_done(generation, result),
                Msg::Thumb {
                    generation,
                    idx,
                    result,
                } => {
                    self.in_flight = self.in_flight.saturating_sub(1);
                    if generation == self.generation
                        && let Some(item) = self.items.get_mut(idx)
                    {
                        item.thumb = match result {
                            Ok(img) => Thumb::Ready(ctx.load_texture(
                                format!("footage-thumb:{}", item.cand.id),
                                img,
                                TextureOptions::LINEAR,
                            )),
                            Err(e) => Thumb::Failed(e),
                        };
                    }
                }
            }
        }
        self.pump();
        if self.busy() {
            ctx.request_repaint_after(Duration::from_millis(50));
        }
    }

    fn busy(&self) -> bool {
        matches!(self.phase, Phase::Searching) || self.in_flight > 0 || !self.queue.is_empty()
    }

    /// The search row, with the sources behind its filter. True when the person wants to connect
    /// Pexels.
    fn controls(&mut self, ui: &mut Ui, pexels: bool) -> bool {
        let mut submit = false;
        let mut connect = false;
        ui.horizontal(|ui| {
            let right = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(right, |ui| {
                let some = self.providers.contains(&false);
                let filter = kit::icon_button(Icon::FUNNEL_SIMPLE, "Sources").on(some);
                let filter = ui.add(filter);
                self.choosing ^= filter.clicked();
                let mut open = self.choosing;
                kit::popover(&filter, &mut open, 250.0, |ui| {
                    connect = self.sources(ui, pexels);
                });
                self.choosing = open && !connect;
                submit |= ui.button("Search").clicked();
                let id = egui::Id::unique("footage_search");
                let field = kit::search(ui, id, &mut self.query, "Search free stock");
                submit |= field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            });
        });
        ui.add_space(4.0);
        let kinds = [
            (KindFilter::Any, "All"),
            (KindFilter::Videos, "Videos"),
            (KindFilter::Images, "Pictures"),
        ];
        kit::segments(ui, &mut self.kind, &kinds);
        if submit {
            self.start();
        }
        connect
    }

    /// Where to search, and who did not answer the last time. True to connect Pexels.
    fn sources(&mut self, ui: &mut Ui, pexels: bool) -> bool {
        let mut connect = false;
        ui.heading("Sources");
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
            for (i, provider) in Provider::ALL.into_iter().enumerate() {
                let name = match provider {
                    Provider::Nasa => "NASA",
                    Provider::Commons => "Commons",
                    Provider::Archive => "Archive",
                    Provider::Openverse => "Openverse",
                    Provider::Pexels => "Pexels",
                };
                if provider == Provider::Pexels && !pexels {
                    connect = ui
                        .add(kit::chip((Icon::PLUS, "Pexels")))
                        .on_hover_text("Connect Pexels. Free photos and videos, with a free key.")
                        .clicked();
                } else {
                    let chip = kit::chip(name).selected(self.providers[i]);
                    if ui.add(chip).clicked() {
                        self.providers[i] = !self.providers[i];
                    }
                }
            }
        });
        if !self.warnings.is_empty() {
            ui.add_space(4.0);
            ui.weak(provider_miss_line(&self.warnings))
                .on_hover_text(self.warnings.join("\n"));
        }
        connect
    }

    fn status(&mut self, ui: &mut Ui) {
        ui.add_space(4.0);
        match &self.phase {
            Phase::Idle => {
                let words = "Every result shows its licence";
                kit::empty(ui, Icon::FILM_STRIP, words, None);
            }
            Phase::Searching => {
                ui.horizontal(|ui| {
                    theme::busy(ui);
                    ui.label("Searching");
                });
            }
            Phase::Failed(e) => {
                ui.colored_label(theme::BAD, e);
            }
            Phase::Done if self.items.is_empty() => {
                ui.label(if nothing_answered(&self.warnings, self.asked) {
                    "No source answered. Check your internet, then search again."
                } else {
                    "Nothing found. Try other words."
                });
            }
            Phase::Done => {}
        }
        // While there is something to look at, only the filter says who did not answer.
        let empty = matches!(self.phase, Phase::Done) && self.items.is_empty();
        let some = !self.warnings.is_empty() && !nothing_answered(&self.warnings, self.asked);
        if empty && some {
            ui.colored_label(theme::WARN, provider_miss_line(&self.warnings))
                .on_hover_text(self.warnings.join("\n"));
        }
    }

    fn start(&mut self) {
        // A new search always retires the old one, even when it cannot start.
        self.generation += 1;
        self.items.clear();
        self.queue.clear();
        self.warnings.clear();
        self.queued = None;
        let query = self.query.trim().to_string();
        if query.is_empty() {
            self.phase =
                Phase::Failed("Enter something to search for, such as \"rocket launch\".".into());
            return;
        }
        let available = Provider::available();
        let providers: Vec<Provider> = Provider::ALL
            .into_iter()
            .zip(self.providers)
            .filter(|(provider, on)| *on && available.contains(provider))
            .map(|(provider, _)| provider)
            .collect();
        if providers.is_empty() {
            self.phase = Phase::Failed("Turn on a source under the filter.".into());
            return;
        }
        self.asked = providers.len();
        let opts = SearchOptions {
            kind: match self.kind {
                KindFilter::Any => None,
                KindFilter::Videos => Some(MediaKind::Video),
                KindFilter::Images => Some(MediaKind::Image),
            },
            providers,
            per_provider: PER_PROVIDER,
        };
        self.searched = query.clone();
        self.phase = Phase::Searching;
        // ponytail: one search worker at a time, so spamming Search cannot pile up threads;
        // a newer search waits for the running one (it ends within the engine's HTTP timeouts).
        if self.search_busy {
            self.queued = Some((query, opts));
        } else {
            self.spawn_search(query, opts);
        }
    }

    fn spawn_search(&mut self, query: String, opts: SearchOptions) {
        let (tx, generation) = (self.tx.clone(), self.generation);
        let spawned = std::thread::Builder::new()
            .name("footage-search".into())
            .spawn(move || {
                let result = catch_unwind(AssertUnwindSafe(|| footage::search(&query, &opts)))
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("the search crashed")))
                    .map_err(|e| format!("{e:#}"));
                let _ = tx.send(Msg::Search { generation, result });
            });
        match spawned {
            Ok(_) => self.search_busy = true,
            Err(e) => self.phase = Phase::Failed(format!("Could not start the search: {e}")),
        }
    }

    fn search_done(&mut self, generation: u64, result: Result<SearchResult, String>) {
        self.search_busy = false;
        if generation == self.generation {
            match result {
                Ok(res) => {
                    self.warnings = res.warnings;
                    for (i, cand) in res.candidates.into_iter().enumerate() {
                        let thumb = if cand.thumb_url.is_empty() {
                            Thumb::Missing
                        } else if !is_http(&cand.thumb_url) {
                            Thumb::Failed("the thumbnail link is not an http(s) address".into())
                        } else {
                            self.queue.push_back(i);
                            Thumb::Queued
                        };
                        self.items.push(Item { cand, thumb });
                    }
                    self.phase = Phase::Done;
                }
                Err(e) => self.phase = Phase::Failed(e),
            }
        }
        if let Some((query, opts)) = self.queued.take() {
            self.spawn_search(query, opts);
        }
    }

    /// Starts downloads until [`MAX_THUMBS`] workers run.
    fn pump(&mut self) {
        while self.in_flight < MAX_THUMBS {
            let Some(idx) = self.queue.pop_front() else {
                break;
            };
            let Some(item) = self.items.get_mut(idx) else {
                continue;
            };
            let (url, generation, tx) = (
                item.cand.thumb_url.clone(),
                self.generation,
                self.tx.clone(),
            );
            let spawned = std::thread::Builder::new()
                .name("footage-thumb".into())
                .spawn(move || {
                    let result = catch_unwind(AssertUnwindSafe(|| {
                        fetch_thumb(&url).and_then(|b| decode(&b))
                    }))
                    .unwrap_or_else(|_| Err("the thumbnail worker crashed".into()));
                    let _ = tx.send(Msg::Thumb {
                        generation,
                        idx,
                        result,
                    });
                });
            match spawned {
                Ok(_) => {
                    item.thumb = Thumb::Loading;
                    self.in_flight += 1;
                }
                Err(e) => item.thumb = Thumb::Failed(format!("could not start a download: {e}")),
            }
        }
    }
}

pub(crate) fn is_http(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

static HTTP: LazyLock<ureq::Agent> = LazyLock::new(|| {
    ureq::Agent::config_builder()
        .user_agent("VeeCutStudio/0.1 (https://github.com/Demonbane18/veecut-studio)")
        .timeout_connect(Some(Duration::from_secs(4)))
        .timeout_global(Some(Duration::from_secs(THUMB_SECS)))
        .max_redirects(3)
        .build()
        .into()
});

/// Downloads one thumbnail: http(s) only, redirects capped, [`THUMB_SECS`] deadline, at most
/// [`THUMB_BYTES`] read.
fn fetch_thumb(url: &str) -> Result<Vec<u8>, String> {
    let mut resp = HTTP.get(url).call().map_err(|e| match e {
        ureq::Error::StatusCode(code) => format!("the server answered HTTP {code}"),
        ureq::Error::Timeout(_) => "the server did not answer in time".into(),
        e => format!("download failed: {e}"),
    })?;
    let bytes = resp
        .body_mut()
        .with_config()
        .limit(THUMB_BYTES)
        .read_to_vec()
        .map_err(|e| match e {
            ureq::Error::BodyExceedsLimit(_) => {
                format!("thumbnail is over {} MB", THUMB_BYTES / (1024 * 1024))
            }
            e => format!("download failed: {e}"),
        })?;
    if bytes.is_empty() {
        return Err("the server sent an empty file".into());
    }
    Ok(bytes)
}

/// Decodes PNG, JPEG or WebP within [`MAX_DIM`] and [`MAX_ALLOC`], then shrinks it.
fn decode(bytes: &[u8]) -> Result<egui::ColorImage, String> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DIM);
    limits.max_image_height = Some(MAX_DIM);
    limits.max_alloc = Some(MAX_ALLOC);
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| format!("could not read the file: {e}"))?;
    reader.limits(limits);
    let img = reader
        .decode()
        .map_err(|e| format!("could not decode the picture: {e}"))?
        .thumbnail(THUMB_EDGE, THUMB_EDGE)
        .to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    Ok(egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()))
}

/// The licence in one word; all of it shows on hover. Anything that may stop a video from being
/// published, such as a flag or a no-commercial licence, says to check.
pub(super) fn license_word(license: &str, flag: bool) -> &'static str {
    let license = license.to_ascii_lowercase();
    let parts: Vec<&str> = license.split([' ', '-']).collect();
    let limited = parts
        .iter()
        .any(|part| matches!(*part, "nc" | "nd" | "unknown"));
    if flag || limited {
        "Check"
    } else if parts.contains(&"by") {
        "Credit"
    } else {
        "Free"
    }
}

fn card(ui: &mut Ui, item: &Item, held: bool, busy: bool, can_add: bool) -> Option<Ask> {
    let c = &item.cand;
    let title = if c.title.trim().is_empty() {
        "Untitled"
    } else {
        c.title.trim()
    };
    let length = if c.kind != MediaKind::Image && c.duration > 0.0 {
        short_duration(c.duration)
    } else if c.kind == MediaKind::Video {
        "Video".into()
    } else {
        String::new()
    };
    let mut detail = format!("{}, {}", c.provider.label(), c.license);
    if let Some(author) = c.author.as_deref().filter(|a| !a.trim().is_empty()) {
        detail.push_str(&format!(", {author}"));
    }
    if c.width > 0 && c.height > 0 {
        detail.push_str(&format!("\n{}x{}", c.width, c.height));
    }
    if c.flag {
        let reason = c.flag_reason.as_deref().unwrap_or("rights are unclear");
        detail.push_str(&format!("\nCheck rights: {reason}"));
    }
    if let Thumb::Failed(error) = &item.thumb {
        detail.push_str(&format!("\nNo preview: {error}"));
    }
    let word = license_word(&c.license, c.flag);
    let note = if held { "Added" } else { &length };
    let mut shown = kit::Card::new(title)
        .note(note)
        .detail(&detail)
        .selected(held)
        .busy(busy);
    if held || !can_add {
        shown = shown.without_plus();
    }
    let picked = shown.show(ui, |ui, area| match &item.thumb {
        Thumb::Ready(texture) => kit::cover(ui, area, texture),
        Thumb::Queued | Thumb::Loading => {
            ui.place(area, |ui: &mut Ui| theme::busy(ui));
        }
        Thumb::Missing | Thumb::Failed(_) => {
            let icon = Icon::FILM_STRIP.size(24.0);
            icon.paint(ui.painter(), area.center(), theme::TEXT_FAINT);
        }
    });
    let at = picked.card.rect.left_top() + vec2(5.0, 19.0);
    kit::badge_on(ui, at, word);
    if word == "Check" {
        let mark = at + vec2(50.0, -8.0);
        Icon::WARNING
            .size(14.0)
            .paint(ui.painter(), mark, theme::WARN);
    }
    let mut ask = None;
    if picked.add && can_add && !held {
        ask = Some(Ask::Fetch(c.id.clone(), true));
    }
    kit::card_menu(ui, &picked.card, title, |ui| {
        ui.add_enabled_ui(can_add, |ui| {
            if kit::menu_row(ui, Icon::PLUS, "Add at playhead", "").clicked() {
                ask = Some(Ask::Fetch(c.id.clone(), true));
            }
            if kit::menu_row(ui, Icon::FOLDER, "Add to files", "").clicked() {
                ask = Some(Ask::Fetch(c.id.clone(), false));
            }
        });
        if is_http(&c.page_url)
            && kit::menu_row(ui, Icon::ARROW_SQUARE_OUT, "Source page", "").clicked()
        {
            ui.ctx().open_url(egui::OpenUrl::new_tab(&c.page_url));
        }
    });
    ask
}

/// Every asked source failed, so "no results" would blame the words instead of the network.
fn nothing_answered(warnings: &[String], asked: usize) -> bool {
    let failed: std::collections::HashSet<_> = warnings
        .iter()
        .map(|warning| warning.split(':').next().unwrap_or_default().trim())
        .collect();
    asked > 0 && failed.len() >= asked
}

/// One line for the sources that did not answer, however many there were.
fn provider_miss_line(warnings: &[String]) -> String {
    let names: Vec<&str> = warnings
        .iter()
        .map(|warning| warning.split(':').next().unwrap_or_default().trim())
        .map(|name| if name.is_empty() { "A source" } else { name })
        .collect();
    format!("{} did not answer.", names.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_licence_that_limits_use_never_reads_as_free() {
        for license in ["public domain", "CC0", "Pexels License"] {
            assert_eq!(license_word(license, false), "Free", "{license}");
        }
        for license in ["CC BY 4.0", "CC BY-SA 3.0"] {
            assert_eq!(license_word(license, false), "Credit", "{license}");
        }
        for license in ["CC BY-NC 2.0", "CC BY-ND 4.0", "unknown"] {
            assert_eq!(license_word(license, false), "Check", "{license}");
        }
        assert_eq!(license_word("CC0", true), "Check");
    }

    #[test]
    fn an_empty_search_blames_the_network_only_when_no_source_answered() {
        let warnings = |names: &[&str]| -> Vec<String> {
            names
                .iter()
                .map(|name| format!("{name}: timed out"))
                .collect()
        };
        assert!(nothing_answered(&warnings(&["NASA", "Openverse"]), 2));
        assert!(!nothing_answered(&warnings(&["NASA"]), 2));
        assert!(!nothing_answered(&warnings(&["NASA", "NASA"]), 2));
        assert!(!nothing_answered(&[], 0));
    }

    #[test]
    fn provider_failures_use_plain_words() {
        let warnings = [
            "Openverse: HTTP 504 from api.openverse.engineering".to_owned(),
            "NASA: timed out".to_owned(),
        ];
        let line = provider_miss_line(&warnings);
        assert_eq!(line, "Openverse, NASA did not answer.");
        assert!(!line.contains("504"));
        assert!(!line.contains("openverse.engineering"));
    }
}
