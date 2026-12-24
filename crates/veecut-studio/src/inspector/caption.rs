//! Captions: the look all of them share, and the words and their times of one.
use super::*;

/// The look of every caption.
pub(crate) fn captions(ui: &mut Ui, project: &Project, dir: &Path) -> Vec<Op> {
    let mut ops = Vec::new();
    ui.push_id("inspector_captions", |ui| {
        let mut s = project.captions.clone();
        let modes = CaptionMode::ALL.iter().copied();
        let mut ch = pick(ui, "Mode", &mut s.mode, modes, CaptionMode::label);
        if s.mode != CaptionMode::Off {
            ch |= look(ui, project, dir, &mut s);
        }
        if ch {
            ops.push(set("/captions", json!(s)));
        }
    });
    finish_form(ui, ops)
}

fn look(ui: &mut Ui, project: &Project, dir: &Path, s: &mut CaptionStyle) -> bool {
    let height = project.canvas.height as f32;
    let mut ch = false;
    text::with_typography(project, dir, |fonts| {
        ch |= kit::row(ui, "Font", |ui| {
            text::font_menu(ui, &mut s.font, &fonts.families)
        });
        let places = fonts.graphics.caption_placements_iter(project);
        ch |= place(ui, &mut s.position);
        place_status(ui, &project.captions, places);
    });
    ch |= size_slider(ui, "Size", &mut s.size, 0.01..=0.2, height);
    ch |= color(ui, "Color", &mut s.color);
    ch |= color(ui, "Highlight", &mut s.highlight);
    ch |= toggle(ui, "Shadow", &mut s.shadow);
    ch |= toggle(ui, "Capitals", &mut s.uppercase);
    ch |= toggle(ui, "Dark text on light pictures", &mut s.ink_on_light);
    ch |= section(ui, "More", false, |ui| {
        let percent = Unit::PERCENT;
        let mut ch = slider(ui, "Height", &mut s.position, 0.0..=1.0, percent, 0.7);
        ch |= slider(ui, "Outline", &mut s.stroke, 0.0..=0.5, percent, 0.0);
        ch
    });
    ch |= section(ui, "For the next rebuild", false, |ui| {
        let count = Unit::new(1.0, 0, "");
        let mut ch = drag(ui, "Words a page", &mut s.max_words, 1..=12, 0.1, count);
        ch |= drag(ui, "Letters a line", &mut s.max_chars, 6..=60, 0.2, count);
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

/// One caption: its words in a line, and the times of each.
pub(super) fn form(ui: &mut Ui, dur: f64, c: &mut Caption) -> bool {
    let mut line = caption_line(&c.words);
    let mut ch = draft_widget(ui, &mut line, |ui, line| {
        ui.add(
            TextEdit::singleline(line)
                .desired_width(f32::INFINITY)
                .hint_text("The words in this caption"),
        )
    });
    if ch {
        apply_caption_line(&mut c.words, &line, dur);
    }
    ch |= section(ui, "Words", false, |ui| {
        let mut ch = false;
        for (i, w) in c.words.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                ch |= draft_widget(ui, &mut w.text, |ui, text| {
                    ui.add(TextEdit::singleline(text).desired_width(f32::INFINITY))
                });
                ch |= toggle(ui, "Highlight", &mut w.emphasis);
                ch |= drag(ui, "Starts at", &mut w.start, 0.0..=dur, 0.01, TIME);
                ch |= drag(ui, "Ends at", &mut w.end, 0.0..=dur, 0.01, TIME);
                ui.add_space(8.0);
            });
        }
        ch
    });
    ch
}

fn caption_line(words: &[Word]) -> String {
    words
        .iter()
        .map(|word| word.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Words typed over the old ones keep their times; another number of words shares the caption's
/// time evenly.
fn apply_caption_line(words: &mut Vec<Word>, line: &str, duration: f64) {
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
        apply_caption_line(&mut words, "Hello world", 0.9);
        assert_eq!(words[0].text, "Hello");
        assert_eq!(
            (words[0].start, words[0].end, words[0].emphasis),
            (0.0, 0.4, false)
        );
        assert_eq!(words[1].text, "world");
        assert!(words[1].emphasis);
        apply_caption_line(&mut words, "   ", 0.9);
        assert_eq!(words.len(), 2);
    }

    #[test]
    fn caption_line_spreads_new_words_across_the_caption() {
        let mut words = vec![word("Hello", 0.0, 1.0, true)];
        apply_caption_line(&mut words, "Hello there", 1.0);
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].text, "Hello");
        assert!(words[0].emphasis);
        assert_eq!(words[1].text, "there");
        assert!(!words[1].emphasis);
        assert!((words[1].start - 0.5).abs() < 1e-9);
    }
}
