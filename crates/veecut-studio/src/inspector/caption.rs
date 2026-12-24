//! Captions: the look all of them share, and the words and their times of one.
use super::*;
use veecut_engine::actions::caption_looks;

/// The look of every caption, in the browser, which shows the ready looks itself.
pub(crate) fn captions(ui: &mut Ui, state: &mut Inspector, scene: &Scene) -> Vec<Op> {
    let mut ops = Vec::new();
    ui.push_id("inspector_captions", |ui| {
        style(ui, state, scene, None, &mut ops)
    });
    finish_form(ui, ops)
}

/// The look of every caption, with the ready ones shown in the words of `item` if there is one.
pub(super) fn style(
    ui: &mut Ui,
    state: &mut Inspector,
    scene: &Scene,
    item: Option<&Caption>,
    ops: &mut Vec<Op>,
) {
    let mut s = scene.project.captions.clone();
    // One caption is selected, and what is chosen here goes to every one.
    let mut ch = false;
    if item.is_some() && state.looks_open {
        ui.heading("All captions");
    } else if let Some(item) = item {
        ch = section(ui, "All captions", true, |ui| {
            cards(ui, state, scene, item, &mut s)
        });
    }
    // Hiding them is what the eye on their track is for.
    let now = s.mode;
    let modes = CaptionMode::ALL.iter().copied();
    let modes = modes.filter(|mode| *mode != CaptionMode::Off || now == CaptionMode::Off);
    ch |= pick(ui, "Animation", &mut s.mode, modes, |mode| match mode {
        CaptionMode::Off => "Hidden",
        mode => mode.label(),
    });
    if s.mode != CaptionMode::Off {
        ch |= look(ui, state, scene, &mut s, item.is_none());
    }
    if ch {
        ops.push(set("/captions", json!(s)));
    }
}

/// The ready looks. Choosing one keeps where the captions stand.
fn cards(
    ui: &mut Ui,
    state: &mut Inspector,
    scene: &Scene,
    item: &Caption,
    style: &mut CaptionStyle,
) -> bool {
    let said = item.words.iter().take(2);
    let mut words: Vec<String> = said.map(|word| word.text.clone()).collect();
    if words.is_empty() {
        words = vec!["Your".into(), "words".into()];
    }
    let looks = caption_looks();
    let same = |a: &CaptionStyle, b: &CaptionStyle| {
        a.mode == b.mode && a.font == b.font && a.size == b.size && a.color == b.color
    };
    let mut chosen = None;
    // Two in a row, so that their words can be read and their names fit.
    let shape = CARD.0 as f32 / CARD.1 as f32;
    kit::card_grid_from(ui, 100.0, looks.len(), shape, None, |ui, index| {
        let (name, look) = &looks[index];
        let strip = card(state, scene, name, look, &words);
        let card = kit::Card::new(name)
            .selected(same(look, style))
            .without_plus();
        let card = card.show(ui, |ui, rect| {
            if let Some(strip) = strip {
                strip.paint(ui, rect, false);
            }
        });
        if card.card.clicked() {
            chosen = Some(look.clone());
        }
    });
    let Some(look) = chosen else { return false };
    // Only subtitles belong at the bottom; no other look moves the captions.
    let position = if look.mode == CaptionMode::Subtitle {
        look.position
    } else if style.mode == CaptionMode::Subtitle {
        CaptionStyle::default().position
    } else {
        style.position
    };
    *style = CaptionStyle {
        position,
        fixed: style.fixed && position == style.position,
        ..look
    };
    true
}

/// The size of a card's picture, twice what is on screen.
const CARD: (u32, u32) = (256, 144);

fn card(
    state: &mut Inspector,
    scene: &Scene,
    name: &str,
    look: &CaptionStyle,
    words: &[String],
) -> Option<pictures::Strip> {
    let mut project = text::blank(CARD);
    // As large as the card allows, but still small, middling or large beside each other.
    project.captions = CaptionStyle {
        size: 0.17 + look.size * 1.6,
        position: 0.5,
        ..look.clone()
    };
    let words: Vec<String> = words.to_vec();
    let about = ("captions", name, &words);
    let page = Caption {
        words: words
            .iter()
            .enumerate()
            .map(|(index, word)| Word {
                text: word.clone(),
                start: index as f64,
                end: index as f64 + 1.0,
                emphasis: false,
            })
            .collect(),
    };
    let track = project
        .tracks
        .iter_mut()
        .find(|track| track.kind == TrackKind::Captions)?;
    let item = Item::new("page", 0.0, words.len() as f64, ItemBody::Caption(page));
    track.items.push(item);
    state.pictures.letters(
        scene.project,
        scene.dir,
        about,
        CARD,
        move |graphics, picture| {
            let (w, h) = picture.dimensions();
            if let Some(mut target) = tiny_skia::PixmapMut::from_bytes(picture, w, h) {
                graphics.draw(&project, 0.5, &mut target);
            }
        },
    )
}

fn look(
    ui: &mut Ui,
    state: &mut Inspector,
    scene: &Scene,
    s: &mut CaptionStyle,
    browser: bool,
) -> bool {
    let project = scene.project;
    let height = project.canvas.height as f32;
    let mut ch = kit::row(ui, "Font", |ui| {
        text::font_menu(ui, state, scene, &mut s.font)
    });
    ch |= color(ui, "Color", &mut s.color);
    if s.boxed || matches!(s.mode, CaptionMode::Highlight | CaptionMode::Pills) {
        ch |= color(ui, "Highlight", &mut s.highlight);
    }
    ch |= size_slider(ui, "Size", &mut s.size, 0.01..=0.2, height);
    ch |= place(ui, &project.canvas, s);
    let hidden = text::with_typography(project, scene.dir, |fonts| {
        let pages = fonts.graphics.caption_placements_iter(project);
        pages.filter(|page| page.face == FaceFit::Hidden).count()
    });
    if hidden > 0 {
        let pages = if hidden == 1 { "page" } else { "pages" };
        let words = format!("{hidden} {pages} hidden to keep faces and text clear");
        let words = egui::RichText::new(words).small().color(WARN);
        ui.add(egui::Label::new(words).wrap());
    }
    // Words that come one by one have a soft shadow of their own and no outline.
    if s.mode != CaptionMode::Reveal {
        ch |= slider(ui, "Outline", &mut s.stroke, 0.0..=0.5, Unit::PERCENT, 0.12);
        ch |= toggle(ui, "Shadow", &mut s.shadow);
    }
    ch |= toggle(ui, "Capitals", &mut s.uppercase);
    ch |= section(ui, "More", false, |ui| {
        let mut at = caption_height(scene);
        let usual = usual_height(&project.canvas, s.mode);
        let mut ch = slider(ui, "Height", &mut at, 0.0..=1.0, Unit::PERCENT, usual);
        if ch {
            (s.position, s.fixed) = (at, true);
        }
        ch |= toggle(ui, "Dark box", &mut s.boxed);
        ch |= toggle(ui, "Dark text on light pictures", &mut s.ink_on_light);
        // How the words are split into pages concerns all of them, so it is with the browser.
        if browser {
            let count = Unit::new(1.0, 0, "");
            ch |= drag(ui, "Words a page", &mut s.max_words, 1..=12, 0.1, count);
            ch |= drag(ui, "Letters a line", &mut s.max_chars, 6..=60, 0.2, count);
        }
        ch
    });
    ch
}

/// Where captions go when nobody chose a place, before they make room for a face: clear of what
/// phone apps cover, and low on a wide video.
fn usual_height(canvas: &Canvas, mode: CaptionMode) -> f32 {
    if mode == CaptionMode::Subtitle {
        CaptionStyle::default().position
    } else if canvas.width > canvas.height {
        0.8
    } else {
        Placement::Named(Spot::Upper).fraction()
    }
}

/// The middle of the captions as they stand at the playhead, or else on their first page.
pub(crate) fn caption_height(scene: &Scene) -> f32 {
    let project = scene.project;
    if project.captions.fixed {
        return project.captions.position;
    }
    text::with_typography(project, scene.dir, |fonts| {
        let pages = fonts.graphics.caption_placements_iter(project);
        let away = |page: &CaptionPlacement| {
            let now = (page.start..page.end).contains(&scene.playhead);
            if now { -1.0 } else { page.start }
        };
        let page = pages.min_by(|a, b| away(a).total_cmp(&away(b)));
        page.map_or(project.captions.position, |page| {
            page.bounds.y + page.bounds.h / 2.0
        })
    })
}

/// A place by name, where every page then stands, or VeeCut's own choice, which keeps each page
/// clear of faces and titles.
fn place(ui: &mut Ui, canvas: &Canvas, s: &mut CaptionStyle) -> bool {
    let at = |spot| Some(Placement::Named(spot).fraction());
    let all = [
        (None, "Auto"),
        (at(Spot::Upper), "Upper"),
        (at(Spot::Middle), "Middle"),
        (at(Spot::Lower), "Lower"),
    ];
    let mut now = s.fixed.then_some(s.position);
    if let Some(y) = &mut now {
        // From a file or a drag it is a hair beside the name.
        let named = all.iter().filter_map(|(at, _)| *at);
        *y = (named.into_iter().find(|at| (at - *y).abs() < 0.001)).unwrap_or(*y);
    }
    if !choices(ui, "Place", &mut now, &all) {
        return false;
    }
    s.position = now.unwrap_or_else(|| usual_height(canvas, s.mode));
    s.fixed = now.is_some();
    true
}

/// One caption: its words in a line, and each of them to mark and to time.
pub(super) fn form(ui: &mut Ui, state: &mut Inspector, scene: &Scene, item: &mut Item) -> bool {
    let (start, dur) = (item.start, item.duration);
    let id = item.id.clone();
    let ItemBody::Caption(c) = &mut item.body else {
        return false;
    };
    let mut line = line(&c.words);
    let mut ch = draft_widget(ui, &mut line, |ui, line| {
        ui.add(
            TextEdit::multiline(line)
                .desired_rows(2)
                .desired_width(f32::INFINITY)
                .hint_text("The words in this caption"),
        )
        .accessible_name("Words")
    });
    if ch {
        apply_line(&mut c.words, &line, dur);
    }
    ui.add_space(4.0);
    let now = scene.playhead - start;
    // Only pills and slanted letters mark a word; the other looks follow the voice.
    let mode = scene.project.captions.mode;
    let marks = matches!(mode, CaptionMode::Pills | CaptionMode::Reveal);
    let mut chosen = state
        .word
        .as_ref()
        .filter(|(item, index)| *item == id && *index < c.words.len())
        .map(|(_, index)| *index);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        for (index, word) in c.words.iter().enumerate() {
            let said = (word.start..word.end).contains(&now);
            let mut ink = egui::RichText::new(&word.text);
            if marks && word.emphasis {
                ink = ink.color(content_color(scene.project.captions.highlight));
            } else if said {
                ink = ink.color(theme::ACCENT);
            }
            let chip = ui.add(kit::chip(ink).selected(chosen == Some(index)));
            if chip.clicked() {
                chosen = (chosen != Some(index)).then_some(index);
                request_seek(ui.ctx(), start + word.start);
            }
        }
    });
    state.word = chosen.map(|index| (id, index));
    if let Some(word) = chosen.and_then(|index| c.words.get_mut(index)) {
        ui.add_space(4.0);
        if marks {
            ch |= toggle(ui, "Highlight", &mut word.emphasis);
        }
        let (from, to) = (word.start, word.end);
        ch |= slider(
            ui,
            "Starts at",
            &mut word.start,
            0.0..=to.min(dur),
            TIME,
            from,
        );
        ch |= slider(ui, "Ends at", &mut word.end, from..=dur.max(from), TIME, to);
    }
    ch
}

pub(super) fn line(words: &[Word]) -> String {
    words
        .iter()
        .map(|word| word.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Words typed over the old ones keep their times; another number of words shares the caption's
/// time evenly.
pub(super) fn apply_line(words: &mut Vec<Word>, line: &str, duration: f64) {
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.is_empty() {
        return;
    }
    if parts.len() == words.len() {
        for (word, text) in words.iter_mut().zip(parts) {
            word.text = text.to_string();
        }
        return;
    }
    let step = (duration / parts.len() as f64).max(0.01);
    let old = std::mem::take(words);
    for (i, text) in parts.iter().enumerate() {
        let emphasis = old.iter().any(|word| word.text == *text && word.emphasis);
        let start = i as f64 * step;
        words.push(Word {
            text: (*text).to_string(),
            start,
            end: (start + step).min(duration.max(start + 0.01)),
            emphasis,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(text: &str, start: f64, end: f64, emphasis: bool) -> Word {
        Word {
            text: text.into(),
            start,
            end,
            emphasis,
        }
    }

    #[test]
    fn caption_line_keeps_timings_when_the_word_count_stays() {
        let mut words = vec![word("Helo", 0.0, 0.4, false), word("world", 0.4, 0.9, true)];
        apply_line(&mut words, "Hello world", 0.9);
        assert_eq!(words[0].text, "Hello");
        assert_eq!(
            (words[0].start, words[0].end, words[0].emphasis),
            (0.0, 0.4, false)
        );
        assert_eq!(words[1].text, "world");
        assert!(words[1].emphasis);
        apply_line(&mut words, "   ", 0.9);
        assert_eq!(words.len(), 2);
    }

    #[test]
    fn caption_line_spreads_new_words_across_the_caption() {
        let mut words = vec![word("Hello", 0.0, 1.0, true)];
        apply_line(&mut words, "Hello there", 1.0);
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].text, "Hello");
        assert!(words[0].emphasis);
        assert_eq!(words[1].text, "there");
        assert!(!words[1].emphasis);
        assert!((words[1].start - 0.5).abs() < 1e-9);
    }
}
