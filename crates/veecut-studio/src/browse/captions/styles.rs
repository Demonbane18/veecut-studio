//! The looks captions can have, each as a card where the person's own words move over their own
//! picture, drawn by the engine as the video will show them.
use std::sync::Arc;

use super::*;
use veecut_engine::graphics::Graphics;

/// The size of a card's picture, twice what is on screen, and its shape.
const SIZE: (u32, u32) = (300, 214);
const SHAPE: f32 = 1.4;
/// The seconds a word is up on a card.
const WORD: f64 = 0.42;
/// The cards move this long after they are opened, and while the pointer is on them.
const MOVE: f64 = 7.0;

#[derive(Default)]
pub(in crate::app) struct Styles {
    /// The cards that are drawn, and what for.
    of: Option<Subject>,
    cards: HashMap<usize, Moving>,
    work: Option<mpsc::Receiver<(usize, Vec<f64>, egui::ColorImage)>>,
    /// A look that none of VeeCut's cards has, as captions of this project had it last: from a
    /// style, a recipe or the person's own settings. It keeps a card, for a way back to it.
    own: Option<(u64, CaptionStyle)>,
    /// When the cards were opened, on the window's clock, and the last frame they were seen in.
    opened: f64,
    seen: u64,
}

/// What the cards show: a page of the captions and the picture behind it.
#[derive(Clone, PartialEq)]
struct Subject {
    epoch: u64,
    words: Vec<String>,
    own: Option<CaptionStyle>,
}

/// The states of a card below each other in one picture, and when each begins.
struct Moving {
    sheet: egui::TextureHandle,
    from: Vec<f64>,
}

/// The words cards show without captions to take them from.
const SAMPLE: [&str; 4] = ["Your", "words", "right", "here"];

impl Styles {
    pub fn ready(&self) -> bool {
        self.of.is_some() && self.work.is_none()
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        let Some(work) = &self.work else { return };
        loop {
            match work.try_recv() {
                Ok((look, from, sheet)) => {
                    let name = format!("caption look {look}");
                    let sheet = ctx.load_texture(name, sheet, egui::TextureOptions::LINEAR);
                    self.cards.insert(look, Moving { sheet, from });
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => break,
            }
        }
        self.work = None;
    }
}

impl Moving {
    /// The part of the sheet to show `at` seconds into the card's round, or at rest.
    fn part(&self, at: Option<f64>) -> egui::Rect {
        let count = self.from.len();
        let state = match at {
            // At rest the second word is being said, so that the colour of the word shows.
            None => self.from.partition_point(|from| *from < WORD * 1.9),
            Some(at) => self.from.partition_point(|from| *from <= at),
        };
        let state = state.clamp(1, count) - 1;
        let tall = 1.0 / count as f32;
        let top = state as f32 * tall;
        egui::Rect::from_min_max(egui::pos2(0.0, top), egui::pos2(1.0, top + tall))
    }
}

/// The next words of the captions from the page at `at` on, and the middle of that page.
fn subject(project: &Project, at: f64) -> (Vec<String>, f64) {
    let all = pages::current(project);
    let first = all.iter().position(|page| page.end() > at).unwrap_or(0);
    let mut words = Vec::new();
    for page in all.iter().skip(first) {
        if let ItemBody::Caption(caption) = &page.body {
            words.extend(caption.words.iter().map(|word| word.text.clone()));
        }
        if words.len() >= 6 {
            break;
        }
    }
    let middle = all.get(first).map_or(at, |p| p.start + p.duration / 2.0);
    if words.len() < 2 {
        words = SAMPLE.map(str::to_owned).to_vec();
    }
    words.truncate(6);
    (words, middle)
}

/// Whether captions with the settings `now` have the look `look`. Size and place are the person's.
fn wears(now: &CaptionStyle, look: &CaptionStyle) -> bool {
    now.mode == look.mode
        && now.font == look.font
        && now.color == look.color
        && now.highlight == look.highlight
        && now.uppercase == look.uppercase
}

impl Studio {
    pub(super) fn caption_styles(&mut self, ui: &mut egui::Ui) {
        let has = self.has_captions();
        ui.horizontal(|ui| {
            ui.set_min_height(28.0);
            ui.heading("Styles");
            let right = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(right, |ui| self.captions_menu(ui));
        });
        scroll(ui, "caption styles", |ui| {
            if !has {
                self.add_captions_ui(ui);
                ui.add_space(8.0);
            }
            self.look_cards(ui);
            ui.add_space(8.0);
            let Some(doc) = &self.document else { return };
            let changes = kit::section(
                ui,
                "Adjust",
                false,
                |_| {},
                |ui| {
                    let keyed = Default::default();
                    let scene = inspector::Scene {
                        project: &doc.project,
                        dir: doc.dir(),
                        playhead: self.playhead,
                        size: self.still_size,
                        keyed: &keyed,
                    };
                    inspector::captions(ui, &mut self.inspector, &scene)
                },
            );
            self.adjust_captions(changes.unwrap_or_default());
        });
    }

    fn look_cards(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.document else { return };
        let mut looks = actions::caption_looks();
        let now = &doc.project.captions;
        let styles = &mut self.browse.captions.styles;
        styles.own = styles.own.take().filter(|(epoch, _)| *epoch == self.epoch);
        let hidden = now.mode == CaptionMode::Off || pages::current(&doc.project).is_empty();
        if !hidden && !looks.iter().any(|(_, look)| wears(now, look)) {
            // A slider that is dragged would draw the card anew with every step.
            let same = |(_, own): &(u64, CaptionStyle)| wears(now, own);
            if !styles.own.as_ref().is_some_and(same) {
                styles.own = Some((self.epoch, now.clone()));
            }
        }
        if let Some((_, own)) = &styles.own {
            looks.insert(0, ("Yours", own.clone()));
        }
        let own = styles.own.as_ref().map(|(_, own)| own.clone());
        let (time, frame) = (ui.input(|i| i.time), ui.ctx().cumulative_frame_nr());
        let styles = &mut self.browse.captions.styles;
        // Opened now, or the words on the cards changed: they are drawn for the page that shows.
        let (opened, epoch) = (frame > styles.seen + 1, self.epoch);
        styles.seen = frame;
        if opened {
            styles.opened = time;
        }
        let stale = |of: &Subject| {
            let said = |word: &String| {
                pages::current(&doc.project)
                    .iter()
                    .any(|page| match &page.body {
                        ItemBody::Caption(page) => page.words.iter().any(|w| w.text == *word),
                        _ => false,
                    })
            };
            // Without captions the cards show words of their own.
            let has = !pages::current(&doc.project).is_empty();
            of.epoch != epoch
                || of.own != own
                || has != (of.words != SAMPLE)
                || has && !of.words.iter().all(said)
        };
        if opened || styles.of.as_ref().is_none_or(stale) {
            let (words, at) = subject(&doc.project, self.playhead);
            let of = Subject { epoch, words, own };
            if styles.of.as_ref() != Some(&of) {
                styles.cards.clear();
                let (tx, rx) = mpsc::channel();
                styles.work = Some(rx);
                let project = doc.project.clone();
                let dir = doc.dir().to_owned();
                let (words, looks) = (of.words.clone(), looks.clone());
                thread::spawn(move || {
                    for card in draw(&project, &dir, at, &words, &looks) {
                        if tx.send(card).is_err() {
                            return;
                        }
                        crate::wake();
                    }
                });
                styles.of = Some(of);
            }
        }
        let styles = &self.browse.captions.styles;
        let mut chosen = None;
        let top = ui.cursor().top();
        let still = theme::still(ui.ctx());
        let near = ui
            .input(|input| input.pointer.hover_pos())
            .is_some_and(|pointer| {
                let mut cards = ui.available_rect_before_wrap();
                cards.min.y = top;
                cards.intersect(ui.clip_rect()).contains(pointer)
            });
        let since = time - styles.opened;
        let moving = !still && (near || since < MOVE);
        kit::card_grid_from(ui, 128.0, looks.len(), SHAPE, None, |ui, index| {
            let (name, look) = &looks[index];
            let card = kit::Card::new(name)
                .selected(wears(&doc.project.captions, look))
                .without_plus();
            let picked = card.show(ui, |ui, area| {
                let Some(card) = styles.cards.get(&index) else {
                    ui.place(area, |ui: &mut egui::Ui| theme::busy(ui));
                    return;
                };
                let round = card.from.last().copied().unwrap_or_default() + WORD * 2.0;
                let at = moving.then(|| since.rem_euclid(round));
                kit::cover_part(ui, area, &card.sheet, card.part(at));
            });
            if picked.card.clicked() {
                chosen = Some(index);
            }
        });
        if moving {
            // The shortest state of a card lasts this long.
            ui.ctx().request_repaint_after(Duration::from_millis(40));
        }
        if let Some(index) = chosen {
            self.wear_look(&looks[index].1);
        }
    }

    /// Gives the captions a look, in pages of as many words as it shows at once.
    pub(in crate::app) fn wear_look(&mut self, look: &CaptionStyle) {
        if let Some(doc) = &self.document {
            let next = actions::restyle_captions(&doc.project, look);
            self.replace_edit(next);
        }
    }

    /// Takes over changed settings. Other words a page or letters a line group the words anew.
    fn adjust_captions(&mut self, changes: Vec<Op>) {
        let Some(doc) = &self.document else { return };
        if changes.is_empty() {
            return;
        }
        let room = |project: &Project| (project.captions.max_words, project.captions.max_chars);
        let mut next = doc.project.clone();
        let applied = ops::apply_all(&mut next, &changes);
        if applied.is_ok() && room(&next) != room(&doc.project) && self.has_captions() {
            self.replace_edit(actions::regroup_captions(&next));
        } else {
            self.apply(changes);
        }
    }
}

type Card = (usize, Vec<f64>, egui::ColorImage);

/// Draws every look with `words`, over the picture at `at`.
fn draw<'a>(
    project: &'a Project,
    dir: &'a Path,
    at: f64,
    words: &'a [String],
    looks: &'a [(&'static str, CaptionStyle)],
) -> impl Iterator<Item = Card> + 'a {
    let mut graphics = Graphics::new();
    graphics.load_project_fonts(project, dir);
    let behind = Arc::new(behind(project, dir, at));
    looks.iter().enumerate().map(move |(index, (_, look))| {
        let shown = words.len().min(usize::from(look.max_words).max(2));
        let small = on_card(look, &words[..shown]);
        let mut from = Vec::new();
        for word in 0..shown {
            let start = word as f64 * WORD;
            // A word that pops needs the frames of its pop.
            let steps: &[f64] = match look.mode {
                CaptionMode::WordPop => &[0.0, 0.035, 0.07, 0.105, 0.14],
                _ => &[0.0],
            };
            from.extend(steps.iter().map(|step| start + step));
        }
        let (w, h) = SIZE;
        let mut sheet = vec![0; (w * h * 4) as usize * from.len()];
        for (state, picture) in sheet.chunks_exact_mut((w * h * 4) as usize).enumerate() {
            picture.copy_from_slice(behind.data());
            if let Some(mut target) = tiny_skia::PixmapMut::from_bytes(picture, w, h) {
                graphics.draw(&small, from[state] + 0.01, &mut target);
            }
        }
        let size = [w as usize, h as usize * from.len()];
        (
            index,
            from,
            egui::ColorImage::from_rgba_premultiplied(size, &sheet),
        )
    })
}

/// The picture of the edit at `at` without anything written on it, darker, in a card's shape.
fn behind(project: &Project, dir: &Path, at: f64) -> tiny_skia::Pixmap {
    let (w, h) = SIZE;
    let mut card = tiny_skia::Pixmap::new(w, h).expect("a card has a size");
    let fill = theme::BG_HOVER;
    card.fill(tiny_skia::Color::from_rgba8(
        fill.r(),
        fill.g(),
        fill.b(),
        255,
    ));
    let mut bare = project.clone();
    bare.tracks
        .retain(|track| !matches!(track.kind, TrackKind::Captions | TrackKind::Text));
    let canvas = &project.canvas;
    let scale = f64::from(w) / f64::from(canvas.width);
    let scale = scale.max(f64::from(h) / f64::from(canvas.height));
    let long = f64::from(canvas.width.max(canvas.height)) * scale;
    let [pw, ph] = playback::preview_size(canvas, long.ceil() as u32 + 8);
    if let Ok(picture) = render::render_frame(&bare, dir, at, pw, ph) {
        let scale = (w as f32 / pw as f32).max(h as f32 / ph as f32);
        let (tall, wide) = (ph as f32 * scale, pw as f32 * scale);
        // Of a tall picture the part where faces are.
        let x = (w as f32 - wide) / 2.0;
        let y = (h as f32 / 2.0 - tall * 0.36).clamp(h as f32 - tall, 0.0);
        let paint = tiny_skia::PixmapPaint {
            quality: tiny_skia::FilterQuality::Bilinear,
            ..Default::default()
        };
        let at = tiny_skia::Transform::from_scale(scale, scale).post_translate(x, y);
        card.draw_pixmap(0, 0, picture.as_ref(), &paint, at, None);
    }
    for byte in card.data_mut().as_chunks_mut::<4>().0 {
        for value in &mut byte[..3] {
            *value = (u16::from(*value) * 6 / 10) as u8;
        }
    }
    card
}

/// A video of the size of a card with one caption in the look, as large as it is on a phone.
fn on_card(look: &CaptionStyle, words: &[String]) -> Project {
    let (w, h) = SIZE;
    let mut card = Project::new("card", VideoKind::default(), Canvas::new(w, h));
    card.captions = CaptionStyle {
        // As wide on the card as on an upright video.
        size: look.size * (16.0 / 9.0) * (w as f32 / h as f32),
        position: 0.5,
        ink_on_light: false,
        ..look.clone()
    };
    let words: Vec<_> = words
        .iter()
        .enumerate()
        .map(|(index, text)| Word {
            text: text.clone(),
            start: index as f64 * WORD,
            end: (index + 1) as f64 * WORD,
            emphasis: false,
        })
        .collect();
    let long = words.len() as f64 * WORD + 5.0;
    let page = Item::new("page", 0.0, long, ItemBody::Caption(Caption { words }));
    if let Some(track) = card.track_of_kind(TrackKind::Captions) {
        card.tracks[track].items.push(page);
    }
    card
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_shows_the_words_of_the_edit_word_by_word() {
        let looks = actions::caption_looks();
        let words: Vec<String> = ["Kumusta", "po", "kayong", "lahat"]
            .map(String::from)
            .into();
        let project = Project::new("t", VideoKind::default(), Canvas::vertical());
        let cards: Vec<_> = draw(&project, Path::new("."), 0.0, &words, &looks).collect();
        assert_eq!(cards.len(), looks.len());
        for (index, from, sheet) in &cards {
            let name = looks[*index].0;
            let tall = SIZE.1 as usize;
            assert_eq!(sheet.size, [SIZE.0 as usize, tall * from.len()], "{name}");
            let state =
                |n: usize| &sheet.pixels[n * tall * sheet.size[0]..][..tall * sheet.size[0]];
            // Something is written on it, and it changes from the first word to the last.
            let paper = sheet.pixels[0];
            let ink = state(0).iter().filter(|pixel| **pixel != paper).count();
            assert!(ink > 200, "{name}: {ink}");
            if name != "Subtitle" {
                assert_ne!(state(0), state(from.len() - 1), "{name}");
            }
        }
    }

    #[test]
    fn a_card_is_marked_while_the_captions_have_its_look() {
        let mut project = Project::new("t", VideoKind::default(), Canvas::vertical());
        for (_, look) in actions::caption_looks() {
            project = actions::restyle_captions(&project, &look).unwrap();
            let worn = actions::caption_looks();
            let worn = worn.iter().filter(|(_, l)| wears(&project.captions, l));
            assert_eq!(worn.count(), 1);
            // A larger size or another place is still the same look.
            project.captions.size *= 1.3;
            assert!(wears(&project.captions, &look));
        }
    }
}
