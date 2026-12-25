//! What is said in the edit as text to edit by: a click goes there, a selection can be cut,
//! fixed, played or asked about, and the pauses between the words can go one by one.
//!
//! Only the lines in sight are drawn, so an hour of talk is as quick as a minute.
use std::ops::Range;

use super::*;
use veecut_engine::{actions::Spoken, generate::Stop, transcript::Transcript};

pub(in crate::app) const SEARCH: &str = "speech_search";
/// The edit has just changed, and a cut would be in the wrong place.
const STALE: &str = "Reading the words again. Cut once more in a moment.";

/// The room for the times at the left, the height of a line, and the gap between paragraphs.
const GUTTER: f32 = 42.0;
const LINE: f32 = 25.0;
const GAP: f32 = 8.0;
const FONT: f32 = 14.0;
/// The space between two words.
const SPACE: f32 = 4.0;
/// A pause this long begins a new paragraph.
const BREAK: f64 = 1.0;

#[derive(Default)]
pub(in crate::app) struct Words {
    query: String,
    /// What is said, once it was read, and for which state of the project.
    said: Option<Said>,
    of: Option<Of>,
    reading: Option<Reading>,
    /// When the transcripts were last looked at, and what they were then.
    looked: Option<(Instant, u64)>,
    page: Option<Page>,
    /// The first and the last word that were pressed.
    selected: Option<(usize, usize)>,
    found: Vec<Range<usize>>,
    /// Nobody says what was typed; this comes closest.
    near: bool,
    current: Option<usize>,
    /// The word to bring into view.
    reveal: Option<usize>,
    /// The right spelling of what is selected, while it is typed.
    fixing: Option<String>,
}

/// A state of the project: which one, which edit of it, and its transcripts.
type Of = (u64, u64, u64);

/// The words of one state on their way: at once, and again with the pauses measured.
struct Reading {
    of: Of,
    rx: mpsc::Receiver<Option<Said>>,
    stop: Stop,
}

/// Listening for pauses in an edit that has changed since is of no use.
impl Drop for Reading {
    fn drop(&mut self) {
        self.stop.stop();
    }
}

struct Said {
    spoken: Spoken,
    /// The width of each word on screen, and of nothing else, so that a new width of the panel
    /// needs no measuring.
    generation: u64,
}

/// The words laid out for a width.
struct Page {
    generation: u64,
    width: f32,
    scale: f32,
    parts: Vec<Placed>,
    lines: Vec<Row>,
    height: f32,
}

#[derive(Clone, Copy, PartialEq)]
enum What {
    Word(usize),
    Pause(usize),
}

struct Placed {
    what: What,
    x: f32,
    width: f32,
}

struct Row {
    top: f32,
    parts: Range<usize>,
    /// The time a paragraph begins at.
    time: Option<f64>,
}

impl Words {
    pub fn ready(&self) -> bool {
        self.of.is_some() && self.reading.is_none()
    }

    pub(super) fn words(&self) -> &[veecut_engine::transcript::TranscriptWord] {
        self.said.as_ref().map_or(&[], |said| said.spoken.words())
    }

    fn range(&self) -> Option<Range<usize>> {
        let (a, b) = self.selected?;
        let range = a.min(b)..a.max(b) + 1;
        (range.end <= self.words().len()).then_some(range)
    }

    pub fn marked(&self) -> Option<(f64, f64)> {
        let words = &self.words()[self.range()?];
        let end = words.iter().map(|word| word.end).fold(0.0, f64::max);
        Some((words[0].start, end))
    }

    /// The selected words as they are written.
    fn text(&self) -> String {
        let words = self.range().map_or(&[][..], |range| &self.words()[range]);
        let words: Vec<_> = words.iter().map(|word| word.text.trim()).collect();
        words.join(" ")
    }

    pub fn clear(&mut self) {
        (self.selected, self.fixing) = (None, None);
    }

    pub fn find(&mut self, typed: String) {
        self.query = typed;
        self.search();
    }

    fn search(&mut self) {
        (self.found, self.near) = match &self.said {
            Some(said) if !self.query.trim().is_empty() => said.spoken.search(&self.query),
            _ => (Vec::new(), false),
        };
        self.current = None;
        self.reveal = self.found.first().map(|found| found.start);
    }

    /// Shows what was read of the project as it was in `state`, with the selection and the search
    /// where they were.
    fn take(&mut self, said: Option<Said>, state: Of) {
        self.said = said;
        self.of = Some(state);
        self.page = None;
        let count = self.words().len();
        if self.selected.is_some_and(|(a, b)| a.max(b) >= count) {
            self.clear();
        }
        let (current, reveal) = (self.current, self.reveal);
        self.search();
        self.current = current.filter(|now| *now < self.found.len());
        self.reveal = reveal;
    }

    /// Selects the next place that was found.
    fn step(&mut self, back: bool) -> bool {
        let count = self.found.len();
        if count == 0 {
            return false;
        }
        let next = match (self.current, back) {
            (None, false) => 0,
            (None, true) => count - 1,
            (Some(now), false) => (now + 1) % count,
            (Some(now), true) => (now + count - 1) % count,
        };
        let found = &self.found[next];
        self.selected = Some((found.start, found.end - 1));
        self.reveal = Some(found.start);
        self.current = Some(next);
        true
    }

    /// The word that is said at `at`, or the last one before it.
    fn at(&self, at: f64) -> Option<usize> {
        let next = self.words().partition_point(|word| word.start <= at + 1e-6);
        next.checked_sub(1)
    }

    /// Lays the words out for `width`, when that changed.
    fn lay_out(&mut self, ui: &egui::Ui, width: f32) {
        let scale = ui.ctx().pixels_per_point();
        let Some(said) = &self.said else {
            self.page = None;
            return;
        };
        let same = |page: &Page| {
            page.generation == said.generation && page.width == width && page.scale == scale
        };
        if self.page.as_ref().is_some_and(same) {
            return;
        }
        let font = egui::FontId::proportional(FONT);
        let small = egui::FontId::proportional(11.0);
        let (words, pauses) = (said.spoken.words(), &said.spoken.pauses);
        let (mut parts, mut lines) = (Vec::with_capacity(words.len()), Vec::<Row>::new());
        let (mut x, mut top, mut pause, mut sentence) = (0.0, 0.0, 0, 0);
        ui.ctx().fonts_mut(|fonts| {
            let mut wide = |text: &str, font: &egui::FontId| -> f32 {
                text.chars().map(|c| fonts.glyph_width(font, c)).sum()
            };
            let mut place = |what, width_of: f32, new: Option<f64>| {
                let first = lines.is_empty();
                if first || new.is_some() || x + width_of > width {
                    if !first {
                        top += LINE + if new.is_some() { GAP } else { 0.0 };
                    }
                    x = 0.0;
                    lines.push(Row {
                        top,
                        parts: parts.len()..parts.len(),
                        time: new,
                    });
                }
                parts.push(Placed {
                    what,
                    x,
                    width: width_of,
                });
                if let Some(line) = lines.last_mut() {
                    line.parts.end = parts.len();
                }
                x += width_of + SPACE;
            };
            for (index, word) in words.iter().enumerate() {
                let mut quiet = false;
                while let Some((from, to)) = pauses.get(pause)
                    && (from + to) / 2.0 < word.start
                {
                    let label = pause_label(to - from);
                    place(What::Pause(pause), wide(&label, &small) + 12.0, None);
                    quiet |= to - from >= BREAK;
                    pause += 1;
                }
                let before = index.checked_sub(1).map(|before| &words[before]);
                let ended = before.is_none_or(|before| before.text.ends_with(['.', '?', '!', '…']));
                let gap = before.map_or(0.0, |before| word.start - before.end);
                let new = index == 0 || quiet || gap >= BREAK || ended && sentence >= 14;
                if new {
                    sentence = 0;
                }
                sentence += 1;
                let new = new.then_some(word.start);
                place(What::Word(index), wide(word.text.trim(), &font), new);
            }
            for (index, (from, to)) in pauses.iter().enumerate().skip(pause) {
                let label = pause_label(to - from);
                place(What::Pause(index), wide(&label, &small) + 12.0, None);
            }
        });
        self.page = Some(Page {
            generation: said.generation,
            width,
            scale,
            parts,
            height: if lines.is_empty() { 0.0 } else { top + LINE },
            lines,
        });
    }
}

impl Page {
    fn line_of(&self, word: usize) -> Option<usize> {
        let part = self
            .parts
            .iter()
            .position(|part| part.what == What::Word(word))?;
        Some(self.lines.partition_point(|line| line.parts.end <= part))
    }

    /// The word nearest to a place on the page.
    fn word_at(&self, at: egui::Pos2) -> Option<usize> {
        let line = self.lines.partition_point(|line| line.top <= at.y);
        let line = &self.lines[line.saturating_sub(1).min(self.lines.len().checked_sub(1)?)];
        let away = |part: &&Placed| {
            let end = part.x + part.width;
            ((part.x - at.x).max(at.x - end).max(0.0) * 16.0) as i64
        };
        let words = self.parts[line.parts.clone()].iter();
        let words = words.filter(|part| matches!(part.what, What::Word(_)));
        match words.min_by_key(away)?.what {
            What::Word(word) => Some(word),
            What::Pause(_) => None,
        }
    }
}

/// "1.2 s"
fn pause_label(seconds: f64) -> String {
    format!("{:.1} s", seconds.max(0.1))
}

/// At most `most` letters of a text, whole words of it.
fn short(text: &str, most: usize) -> String {
    if text.chars().count() <= most {
        return text.to_owned();
    }
    let mut out = String::new();
    for word in text.split(' ') {
        if out.chars().count() + word.chars().count() > most {
            break;
        }
        out.push_str(word);
        out.push(' ');
    }
    format!("{}…", out.trim_end())
}

/// What the transcripts of a project are, as one number: a new one, or a changed one, is another.
fn transcripts(dir: &Path) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    for path in Transcript::paths(dir).unwrap_or_default() {
        mtime(&path).hash(&mut hash);
        path.hash(&mut hash);
    }
    hash.finish()
}

impl Studio {
    /// Opens the words and puts the cursor in their search field.
    pub(in crate::app) fn find_speech(&mut self, ctx: &egui::Context) {
        self.expanded_preview = false;
        self.browse.tab = Tab::Captions;
        self.browse.captions.part = Part::Words;
        ctx.memory_mut(|m| m.request_focus(egui::Id::unique(SEARCH)));
    }

    pub(super) fn poll_words(&mut self, ctx: &egui::Context) {
        let shown = self.browse.tab == Tab::Captions && self.browse.captions.part == Part::Words;
        let words = &mut self.browse.captions.words;
        if !shown {
            words.clear();
            return;
        }
        // Whatever was selected last is what the keys mean.
        if !self.selection.is_empty() {
            words.clear();
        }
        self.read_words();
        let words = &mut self.browse.captions.words;
        if words.selected.is_none() || ctx.egui_wants_keyboard_input() {
            return;
        }
        let pressed = |key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
        if pressed(egui::Key::Delete) || pressed(egui::Key::Backspace) {
            self.cut_words();
        } else if pressed(egui::Key::Escape) {
            words.clear();
        }
    }

    /// Reads what is said in the edit again, away from the window, when either changed.
    fn read_words(&mut self) {
        let Some(doc) = &self.document else { return };
        let words = &mut self.browse.captions.words;
        let stale = |looked: &(Instant, u64)| looked.0.elapsed() >= Duration::from_secs(1);
        if words.looked.as_ref().is_none_or(stale) {
            words.looked = Some((Instant::now(), transcripts(doc.dir())));
        }
        let transcripts = words.looked.map_or(0, |looked| looked.1);
        let of = (self.epoch, doc.revision, transcripts);
        while let Some(reading) = words.reading.take() {
            match reading.rx.try_recv() {
                Ok(said) => {
                    words.take(said, reading.of);
                    words.reading = Some(reading);
                }
                // A long talk takes a while to measure. Nobody waits for that of an older edit.
                Err(mpsc::TryRecvError::Empty) if reading.of == of => {
                    words.reading = Some(reading);
                    return;
                }
                Err(_) => {}
            }
        }
        if words.of == Some(of) {
            return;
        }
        let (ws, project) = (self.workspace.clone(), doc.project.clone());
        let file = doc.path.clone();
        let (tx, rx) = mpsc::channel();
        let stop = Stop::default();
        words.reading = Some(Reading {
            of,
            rx,
            stop: stop.clone(),
        });
        thread::spawn(move || {
            static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let scene = actions::Scene {
                ws: &ws,
                project: &project,
                file: &file,
                at: 0.0,
                selection: &[],
            };
            let read = || {
                actions::spoken(&scene).map(|spoken| Said {
                    spoken,
                    generation: GENERATION.fetch_add(1, Ordering::Relaxed),
                })
            };
            let said = read();
            let any = said.is_some();
            if tx.send(said).is_ok() && any {
                crate::wake();
                // The real pauses, which take listening to the sound once.
                if actions::measure(&scene, &stop).is_ok() {
                    let _ = tx.send(read());
                }
            }
            drop(tx);
            crate::wake();
        });
    }

    pub(super) fn spoken_ui(&mut self, ui: &mut egui::Ui) {
        let words = &self.browse.captions.words;
        if words.said.is_none() {
            if words.of.is_none() {
                theme::busy(ui);
                return;
            }
            scroll(ui, "no words", |ui| self.add_captions_ui(ui));
            return;
        }
        self.words_search(ui);
        self.words_bar(ui);
        self.words_page(ui);
    }

    /// The search field, the menu, and what was found.
    fn words_search(&mut self, ui: &mut egui::Ui) {
        let mut go = None;
        ui.horizontal(|ui| {
            let right = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(right, |ui| {
                self.captions_menu(ui);
                let words = &mut self.browse.captions.words;
                let id = egui::Id::unique(SEARCH);
                let mut back = false;
                // From the key event, not the state of the keys when the frame ends.
                let enter = ui.memory(|memory| memory.has_focus(id))
                    && ui.input_mut(|input| {
                        back = input.consume_key(egui::Modifiers::SHIFT, egui::Key::Enter);
                        back || input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                    });
                if kit::search(ui, id, &mut words.query, "Search what is said").changed() {
                    words.search();
                }
                if enter && words.step(back) {
                    go = words.marked();
                }
            });
        });
        let words = &self.browse.captions.words;
        if !words.query.trim().is_empty() {
            let said = match (words.found.len(), words.near) {
                (0, _) => "Nobody says that".to_owned(),
                (_, true) => "Nobody says exactly that. This is closest.".to_owned(),
                (count, _) => match words.current {
                    Some(now) => format!("{} of {count}", now + 1),
                    None => format!("{count} found"),
                },
            };
            ui.label(egui::RichText::new(said).small().color(theme::TEXT_MUTED));
        }
        if let Some((from, _)) = go {
            self.selection.clear();
            self.seek(from);
        }
    }

    /// What can be done with the words that are selected, or with all the pauses.
    fn words_bar(&mut self, ui: &mut egui::Ui) {
        #[derive(PartialEq)]
        enum Press {
            Cut,
            Fix,
            Fixed,
            Play,
            Ask,
            Pauses,
            Close,
        }
        let captions = self.has_captions();
        let locked = self
            .document
            .as_ref()
            .is_none_or(|doc| doc.locked.is_some());
        let playing = self.playback.playing;
        // Large text in a small window: the words need the room more than the bar.
        let tight = ui.available_height() < 200.0;
        let words = &mut self.browse.captions.words;
        let mut press = None;
        egui::Panel::bottom("words bar")
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 8)))
            .show_separator_line(false)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                let Some(marked) = words.marked() else {
                    let Some(said) = &words.said else { return };
                    let pauses = &said.spoken.pauses;
                    if pauses.is_empty() {
                        ui.weak("Click or drag over words to select them");
                        return;
                    }
                    let saved: f64 = pauses.iter().map(|(from, to)| to - from).sum();
                    ui.horizontal(|ui| {
                        let count = match pauses.len() {
                            1 => "Cut 1 pause".to_owned(),
                            count => format!("Cut {count} pauses"),
                        };
                        let chip = kit::chip((Icon::SCISSORS.tint(theme::ACCENT), count));
                        if ui.add_enabled(!locked, chip).clicked() {
                            press = Some(Press::Pauses);
                        }
                        let saves = egui::RichText::new(format!("saves {saved:.1} s")).small();
                        ui.label(saves.color(theme::TEXT_MUTED));
                    });
                    return;
                };
                let text = words.text();
                if let Some(right) = &mut words.fixing {
                    ui.horizontal(|ui| {
                        let layout = egui::Layout::right_to_left(egui::Align::Center);
                        ui.with_layout(layout, |ui| {
                            if ui.add(kit::quiet("Cancel")).clicked() {
                                press = Some(Press::Close);
                            }
                            let ready = !right.trim().is_empty() && *right != text;
                            let button = ui.add_enabled(ready, kit::filled("Fix"));
                            let field = egui::TextEdit::singleline(right)
                                .id(egui::Id::unique("fix word"))
                                .desired_width(f32::INFINITY);
                            let field = ui.add(field).accessible_name("Right spelling");
                            let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
                            if ready && (button.clicked() || field.lost_focus() && enter) {
                                press = Some(Press::Fixed);
                            }
                        });
                    });
                    let words =
                        egui::RichText::new("Everywhere in the captions and titles").small();
                    ui.label(words.color(theme::TEXT_MUTED));
                    return;
                }
                if !tight {
                    ui.horizontal(|ui| {
                        let right = egui::Layout::right_to_left(egui::Align::Center);
                        ui.with_layout(right, |ui| {
                            let long = format!("{:.1} s", marked.1 - marked.0);
                            let long = egui::RichText::new(long).small();
                            ui.label(long.color(theme::TEXT_MUTED));
                            let left = egui::Layout::left_to_right(egui::Align::Center);
                            ui.with_layout(left, |ui| {
                                let title = format!("“{}”", short(&text, 60));
                                ui.add(egui::Label::new(title).truncate());
                            });
                        });
                    });
                }
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
                    let mut chip = |ui: &mut egui::Ui, now, icon: Icon, name, does| {
                        let button = if tight {
                            ui.add_enabled(now, kit::icon_button(icon, name))
                        } else {
                            ui.add_enabled(now, kit::chip((icon, name)))
                        };
                        if button.clicked() {
                            press = Some(does);
                        }
                    };
                    chip(
                        ui,
                        !locked,
                        Icon::SCISSORS.tint(theme::ACCENT),
                        "Cut",
                        Press::Cut,
                    );
                    if captions {
                        chip(ui, !locked, Icon::PENCIL_SIMPLE, "Fix", Press::Fix);
                    }
                    let (icon, name) = if playing {
                        (Icon::STOP, "Stop")
                    } else {
                        (Icon::PLAY, "Play")
                    };
                    chip(ui, true, icon, name, Press::Play);
                    chip(ui, true, Icon::CHAT_CIRCLE_DOTS, "Ask", Press::Ask);
                });
            });
        match press {
            None => {}
            Some(Press::Cut) => self.cut_words(),
            Some(Press::Pauses) => self.cut_pause(None),
            Some(Press::Close) => words.fixing = None,
            Some(Press::Fix) => {
                words.fixing = Some(words.text());
                let field = egui::Id::unique("fix word");
                ui.memory_mut(|memory| memory.request_focus(field));
            }
            Some(Press::Fixed) => self.fix_words(),
            Some(Press::Play) => self.play_words(ui.ctx()),
            Some(Press::Ask) => self.ask_about_words(ui.ctx()),
        }
    }

    /// The words themselves.
    fn words_page(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width() - GUTTER - 14.0;
        let words = &mut self.browse.captions.words;
        words.lay_out(ui, width);
        let now = words.at(self.playhead);
        let reveal = words.reveal.take();
        let Some(page) = &words.page else { return };
        let Some(said) = &words.said else { return };
        let spoken = said.spoken.words();
        let selected = words.range();
        let mut press = None;
        let mut pause = None;
        egui::ScrollArea::vertical()
            .id_salt("words")
            .auto_shrink([false, false])
            .min_scrolled_height(0.0)
            .show(ui, |ui| {
                let size = egui::vec2(ui.available_width(), page.height + 10.0);
                let (all, area) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
                area.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Paragraph, true, "What is said")
                });
                let origin = all.min + egui::vec2(GUTTER, 0.0);
                let spot = |line: &Row, part: &Placed| {
                    egui::Rect::from_min_size(
                        origin + egui::vec2(part.x, line.top),
                        egui::vec2(part.width, LINE),
                    )
                };
                let clip = ui.clip_rect();
                let seen = |y: f32| page.lines.partition_point(|line| line.top < y - origin.y);
                let shown = seen(clip.top()).saturating_sub(1)..seen(clip.bottom());
                let painter = ui.painter().clone();
                for (row, line) in page.lines[shown.clone()].iter().enumerate() {
                    let row = row + shown.start;
                    if let Some(time) = line.time {
                        let at = egui::Rect::from_min_size(
                            all.min + egui::vec2(0.0, line.top),
                            egui::vec2(GUTTER - 8.0, LINE),
                        );
                        let time = egui::RichText::new(clock(time)).small();
                        kit::line(ui, at, time, theme::TEXT_MUTED, egui::Align::Min);
                    }
                    for index in line.parts.clone() {
                        let part = &page.parts[index];
                        let rect = spot(line, part);
                        match part.what {
                            What::Word(word) => {
                                let word_text = spoken[word].text.trim();
                                let on = selected.as_ref().is_some_and(|s| s.contains(&word));
                                let hit = words.found.iter().position(|f| f.contains(&word));
                                let mut back = rect.expand2(egui::vec2(2.0, -2.0));
                                if on {
                                    // Without gaps between words that are selected together.
                                    let next = selected.as_ref().is_some_and(|s| word + 1 < s.end);
                                    let last = index + 1 == line.parts.end;
                                    if next && !last {
                                        back.max.x += SPACE;
                                    }
                                    painter.rect_filled(back, 4, theme::FILL);
                                } else if hit.is_some() {
                                    painter.rect_filled(back, 4, theme::WARN.gamma_multiply(0.3));
                                } else if now == Some(word) {
                                    painter.rect_filled(back, 4, theme::ACCENT.gamma_multiply(0.3));
                                }
                                let ink = if on {
                                    egui::Color32::WHITE
                                } else {
                                    theme::TEXT
                                };
                                painter.text(
                                    rect.left_center(),
                                    egui::Align2::LEFT_CENTER,
                                    word_text,
                                    egui::FontId::proportional(FONT),
                                    ink,
                                );
                                let named =
                                    ui.interact(rect, area.id.with(index), egui::Sense::hover());
                                named.widget_info(|| {
                                    egui::WidgetInfo::labeled(egui::Role::Label, true, word_text)
                                });
                            }
                            What::Pause(index) => {
                                let (from, to) = said.spoken.pauses[index];
                                let label = pause_label(to - from);
                                let pill = rect.shrink2(egui::vec2(0.0, 4.0));
                                let id = area.id.with(("pause", index));
                                let button = ui.interact(rect, id, egui::Sense::click());
                                button.widget_info(|| {
                                    let name = format!("Cut {label} pause");
                                    egui::WidgetInfo::labeled(egui::Role::Button, true, name)
                                });
                                let near = button.hovered() || button.has_focus();
                                let fill = if near { theme::BAD } else { theme::BG_HOVER };
                                let fill = if near {
                                    fill.gamma_multiply(0.35)
                                } else {
                                    fill
                                };
                                painter.rect_filled(pill, 8, fill);
                                let ink = if near { theme::TEXT } else { theme::TEXT_MUTED };
                                painter.text(
                                    pill.center(),
                                    egui::Align2::CENTER_CENTER,
                                    &label,
                                    egui::FontId::proportional(11.0),
                                    ink,
                                );
                                kit::ring(ui, &button, pill, 8);
                                if button.on_hover_text("Cut this pause").clicked() {
                                    pause = Some(index);
                                }
                            }
                        }
                    }
                    if reveal.is_none() && self.playback.playing {
                        // The line that is being said stays in view.
                        let says = |part: &Placed| Some(part.what) == now.map(What::Word);
                        if page.parts[line.parts.clone()].iter().any(says) && row + 1 >= shown.end {
                            let at = spot(line, &page.parts[line.parts.start]);
                            ui.scroll_to_rect(at, Some(egui::Align::Min));
                        }
                    }
                }
                if let Some(line) = reveal.and_then(|word| page.line_of(word)) {
                    let top = origin.y + page.lines[line].top;
                    let at = egui::Rect::from_min_size(
                        egui::pos2(origin.x, top),
                        egui::vec2(10.0, LINE),
                    );
                    if !clip.shrink2(egui::vec2(0.0, LINE)).contains_rect(at) {
                        ui.scroll_to_rect(at, Some(egui::Align::Center));
                    }
                }
                if let Some(pointer) = area.interact_pointer_pos() {
                    let word = page.word_at((pointer - origin).to_pos2());
                    let shift = ui.input(|input| input.modifiers.shift);
                    if area.is_pointer_button_down_on() && area.drag_started() {
                        let from = ui.input(|input| input.pointer.press_origin());
                        let from = from.and_then(|at| page.word_at((at - origin).to_pos2()));
                        press = from.zip(word).map(|(from, to)| (Some(from), to, false));
                    } else if area.dragged() {
                        press = word.map(|to| (None, to, false));
                        // A drag past the edge goes on.
                        let over = (pointer.y - clip.bottom()).max(0.0)
                            - (clip.top() - pointer.y).max(0.0);
                        if over != 0.0 {
                            ui.scroll_with_delta(egui::vec2(0.0, -over.clamp(-12.0, 12.0)));
                            ui.ctx().request_repaint();
                        }
                    } else if area.clicked() {
                        press = word.map(|to| ((!shift).then_some(to), to, true));
                    }
                }
                ui.add_space(4.0);
            });
        if let Some((from, to, seek)) = press {
            let words = &mut self.browse.captions.words;
            let from = from.or(words.selected.map(|(from, _)| from)).unwrap_or(to);
            words.selected = Some((from, to));
            words.fixing = None;
            let at = words.words()[from.min(to)].start;
            // The keys mean the words now, not what is on the timeline.
            self.selection.clear();
            if seek {
                self.seek(at);
            }
        }
        if let Some(pause) = pause {
            self.cut_pause(Some(pause));
        }
    }

    /// Takes the selected words out of the edit, with the quiet around them.
    fn cut_words(&mut self) {
        let words = &self.browse.captions.words;
        let (Some(range), Some(said), Some(doc)) = (words.range(), &words.said, &self.document)
        else {
            return;
        };
        if self.words_are_stale() {
            self.post_status(StatusKind::Status, STALE);
            return;
        }
        let text = short(&words.text(), 40);
        let (from, to) = said.spoken.stretch(&range);
        let next = actions::cut(&doc.project, vec![(from, to)]);
        if self.replace_edit(next) {
            self.browse.captions.words.clear();
            self.seek(from);
            let said = format!("Cut “{text}”, {:.1} s shorter.", to - from);
            self.post_status(StatusKind::Success, said);
        }
    }

    /// Takes out one pause, or all of them.
    fn cut_pause(&mut self, only: Option<usize>) {
        let words = &self.browse.captions.words;
        let (Some(said), Some(doc)) = (&words.said, &self.document) else {
            return;
        };
        if self.words_are_stale() {
            self.post_status(StatusKind::Status, STALE);
            return;
        }
        let pauses = &said.spoken.pauses;
        let gone: Vec<_> = match only {
            Some(index) => pauses.get(index).copied().into_iter().collect(),
            None => pauses.clone(),
        };
        let saved: f64 = gone.iter().map(|(from, to)| to - from).sum();
        let count = match gone.len() {
            1 => "a pause".to_owned(),
            count => format!("{count} pauses"),
        };
        let at = gone.first().map(|pause| pause.0);
        let next = actions::cut(&doc.project, gone);
        if self.replace_edit(next) {
            if let Some(at) = at.filter(|_| only.is_some()) {
                self.seek(at);
            }
            let said = format!("Cut {count}, {saved:.1} s shorter.");
            self.post_status(StatusKind::Success, said);
        }
    }

    /// The edit changed and the words on screen are not read again yet: a cut would be in the
    /// wrong place.
    pub(super) fn words_are_stale(&self) -> bool {
        let Some(doc) = &self.document else {
            return true;
        };
        let of = self.browse.captions.words.of;
        of.is_none_or(|(epoch, revision, _)| (epoch, revision) != (self.epoch, doc.revision))
    }

    /// Puts the right spelling in every caption and title that has the selected words.
    fn fix_words(&mut self) {
        let words = &mut self.browse.captions.words;
        let (wrong, Some(right)) = (words.text(), words.fixing.take()) else {
            return;
        };
        let Some(doc) = &self.document else { return };
        let selection: Vec<String> = Vec::new();
        let scene = actions::Scene {
            ws: &self.workspace,
            project: &doc.project,
            file: &doc.path,
            at: self.playhead,
            selection: &selection,
        };
        let inputs = [("wrong", wrong), ("right", right.trim().to_owned())];
        let inputs = inputs.map(|(id, value)| (id.to_owned(), value));
        let inputs = inputs.into_iter().collect();
        let stop = Stop::default();
        match actions::run("fix_word", &inputs, &scene, &mut |_| {}, &stop) {
            Ok(done) => {
                if self.replace_edit(Ok(done.project)) {
                    let said = format!("{}, {}.", done.title, done.detail);
                    self.post_status(StatusKind::Success, said);
                }
            }
            Err(error) => {
                self.replace_edit(Err(error));
            }
        }
    }

    /// Plays the selected words with a moment around them, or stops.
    fn play_words(&mut self, ctx: &egui::Context) {
        if self.playback.playing {
            self.toggle_play(ctx);
            return;
        }
        let (Some((from, to)), Some(doc)) = (self.browse.captions.words.marked(), &self.document)
        else {
            return;
        };
        self.browse.audio.player.stop();
        self.playhead = (from - 0.4).max(0.0);
        self.timeline.reveal(self.playhead);
        self.preview_due = None;
        self.playback.request(
            &doc.project,
            doc.dir(),
            self.playhead,
            self.preview_size,
            playback::Mode::Audition { until: to + 0.4 },
            ctx,
        );
    }

    /// Puts the selected words and their time in the prompt box, to say what should happen there.
    fn ask_about_words(&mut self, ctx: &egui::Context) {
        let Some((from, to)) = self.browse.captions.words.marked() else {
            return;
        };
        // The words say it, whatever else is selected.
        self.selection.clear();
        self.seek(from);
        self.attach(notes::What::Part { from, to }, ctx);
    }
}

/// "0:04"
fn clock(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}
