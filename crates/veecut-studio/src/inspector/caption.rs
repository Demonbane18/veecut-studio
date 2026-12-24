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
    let mut ch = item.is_some_and(|item| {
        section(ui, "Styles", true, |ui| {
            cards(ui, state, scene, item, &mut s)
        })
    });
    let modes = CaptionMode::ALL.iter().copied();
    ch |= pick(ui, "Mode", &mut s.mode, modes, CaptionMode::label);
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
    kit::tiles(ui, looks.len(), |ui, index| {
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
    *style = CaptionStyle { position, ..look };
    true
}

/// The size of a card's picture, twice what is on screen.
const CARD: (u32, u32) = (132, 108);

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
        size: 0.14 + look.size * 1.6,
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
    ch |= place(ui, &mut s.position);
    text::with_typography(project, scene.dir, |fonts| {
        let places = fonts.graphics.caption_placements_iter(project);
        place_status(ui, &project.captions, places);
    });
    ch |= size_slider(ui, "Size", &mut s.size, 0.01..=0.2, height);
    ch |= color(ui, "Color", &mut s.color);
    if s.boxed || matches!(s.mode, CaptionMode::Highlight | CaptionMode::Pills) {
        ch |= color(ui, "Highlight", &mut s.highlight);
    }
    // Words that come one by one have a soft shadow of their own and no outline.
    if s.mode != CaptionMode::Reveal {
        ch |= slider(ui, "Outline", &mut s.stroke, 0.0..=0.5, Unit::PERCENT, 0.12);
        ch |= toggle(ui, "Shadow", &mut s.shadow);
    }
    ch |= toggle(ui, "Capitals", &mut s.uppercase);
    ch |= section(ui, "More", false, |ui| {
        let percent = Unit::PERCENT;
        let mut ch = slider(ui, "Height", &mut s.position, 0.0..=1.0, percent, 0.7);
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

fn spot_label(spot: Spot) -> &'static str {
    match spot {
        Spot::Upper => "Upper",
        Spot::Middle => "Middle",
        Spot::Lower => "Lower",
    }
}

/// The named place at `y`, if it is one.
fn spot_at(y: f32) -> Option<Spot> {
    [Spot::Upper, Spot::Middle, Spot::Lower]
        .into_iter()
        .find(|spot| (Placement::Named(*spot).fraction() - y).abs() < 0.001)
}

fn place(ui: &mut Ui, y: &mut f32) -> bool {
    kit::row(ui, "Place", |ui| {
        let mut spot = spot_at(*y);
        let spots = [Spot::Upper, Spot::Middle, Spot::Lower];
        let spots = spots.map(|spot| (Some(spot), spot_label(spot)));
        let changed = kit::segments(ui, &mut spot, &spots);
        if let Some(spot) = spot.filter(|_| changed) {
            *y = Placement::Named(spot).fraction();
        }
        changed
    })
}

/// Says how many pages are smaller so that they fit, and how many stand elsewhere or are gone so as
/// not to cover a face or other text.
fn place_status<'a>(
    ui: &mut Ui,
    style: &CaptionStyle,
    placements: impl Iterator<Item = &'a CaptionPlacement>,
) {
    let name = |y: f32| spot_at(y).map_or("Custom", spot_label);
    let mut drawn = None;
    let (mut pages, mut smaller, mut moved, mut hidden) = (0, 0, 0, 0);
    for page in placements {
        pages += 1;
        smaller += usize::from(page.smaller(style));
        if page.face == FaceFit::Hidden {
            hidden += 1;
            continue;
        }
        moved += usize::from(page.slot != Slot::Requested);
        drawn.get_or_insert(match page.slot {
            Slot::Upper => "Upper",
            Slot::Lower => "Lower",
            Slot::Requested if page.clamped && page.requested < 0.5 => "Upper",
            Slot::Requested if page.clamped => "Lower",
            Slot::Requested if style.mode == CaptionMode::Subtitle && style.position == 0.70 => {
                "Lower"
            }
            Slot::Requested => name(page.requested),
        });
    }
    let note = |ui: &mut Ui, words: String, color| {
        ui.add(egui::Label::new(egui::RichText::new(words).small().color(color)).wrap());
    };
    if smaller > 0 {
        let words = format!("Smaller on {smaller} of {pages} pages so the words fit");
        note(ui, words, theme::TEXT_MUTED);
    }
    if moved > 0
        && let Some(drawn) = drawn
    {
        let words = format!("{drawn} on {moved} of {pages} pages, away from faces and text");
        note(ui, words, theme::TEXT_MUTED);
    }
    if hidden > 0 {
        let pages = if hidden == 1 { "page" } else { "pages" };
        let words = format!("{hidden} {pages} hidden to keep faces and text clear");
        note(ui, words, WARN);
    }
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

    #[test]
    fn caption_places_report_moved_and_hidden_pages_separately() {
        let moved = CaptionPlacement {
            item: "moved".into(),
            start: 0.0,
            end: 1.0,
            requested: 0.25,
            bounds: Rect {
                x: 0.1,
                y: 0.75,
                w: 0.8,
                h: 0.1,
            },
            size: 0.045,
            slot: Slot::Lower,
            clamped: false,
            face: FaceFit::Moved,
            face_gaps: false,
        };
        let hidden = CaptionPlacement {
            item: "hidden".into(),
            start: 1.0,
            end: 2.0,
            face: FaceFit::Hidden,
            ..moved.clone()
        };
        let style = CaptionStyle {
            position: 0.25,
            ..CaptionStyle::default()
        };
        let mut stage = crate::testing::Stage::new([300.0, 200.0]);
        stage.frame(vec![], |ui| {
            place_status(ui, &style, [&moved, &hidden].into_iter());
        });
        stage.part("Lower on 1 of 2 pages, away from faces and text");
        stage.part("1 page hidden to keep faces and text clear");
    }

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
