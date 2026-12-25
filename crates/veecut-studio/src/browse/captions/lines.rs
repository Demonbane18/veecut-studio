//! The captions one below the other, to read and to correct as they show: a click opens one,
//! Enter splits it at the cursor, Backspace at its start joins it to the one before.
use super::*;

/// The room for the times at the left, and the height of a line at rest.
const GUTTER: f32 = 50.0;
const LINE: f32 = 32.0;
const FONT: f32 = 14.0;
/// No caption gets shorter than this by splitting.
const SHORTEST: f64 = 0.1;

#[derive(Default)]
pub(in crate::app) struct Lines {
    /// The words of the open line as they are typed, and which line that is.
    draft: Option<(String, String)>,
    /// The height the open line took in the last frame.
    open: f32,
    /// The line that was shown to be at the playhead or open, to follow only when that changes.
    followed: Option<usize>,
    /// The line to open with the cursor in it, and the letter before which that is.
    focus: Option<(String, usize)>,
}

fn field() -> egui::Id {
    egui::Id::unique("caption line")
}

fn words(page: &Item) -> &[Word] {
    match &page.body {
        ItemBody::Caption(page) => &page.words,
        _ => &[],
    }
}

fn text(words: &[Word]) -> String {
    let words: Vec<_> = words.iter().map(|word| word.text.as_str()).collect();
    words.join(" ")
}

/// Shares the time from `from` to `to` between `words` by their letters. A word that was marked
/// before stays marked.
fn spread(words: &[&str], from: f64, to: f64, old: &[Word]) -> Vec<Word> {
    let weigh = |word: &&str| word.chars().count() as f64 + 2.0;
    let each = (to - from).max(0.01) / words.iter().map(weigh).sum::<f64>().max(1.0);
    let mut at = from;
    let place = |word: &&str| {
        let start = at;
        at += weigh(word) * each;
        Word {
            text: (*word).to_owned(),
            start,
            end: at,
            emphasis: old.iter().any(|old| old.emphasis && old.text == *word),
        }
    };
    words.iter().map(place).collect()
}

/// The words of a caption after its text was typed over. Words that stay keep their times; new
/// ones share the time of those they replace, or of the word they were put beside.
fn retype(old: &[Word], text: &str, duration: f64) -> Vec<Word> {
    let new: Vec<&str> = text.split_whitespace().collect();
    if new.len() == old.len() {
        let typed = |(old, new): (&Word, &str)| Word {
            text: new.to_owned(),
            ..old.clone()
        };
        return old.iter().zip(new).map(typed).collect();
    }
    let most = old.len().min(new.len());
    let same = |(old, new): &(&Word, &&str)| old.text == **new;
    let head = old.iter().zip(&new).take_while(same).count();
    let back = old.iter().rev().zip(new.iter().rev());
    let tail = back.take(most - head).take_while(same).count();
    let (mut from, mut to) = (head, old.len() - tail);
    let (mut first, mut last) = (head, new.len() - tail);
    if from == to && first < last {
        if from > 0 {
            (from, first) = (from - 1, first - 1);
        } else if to < old.len() {
            (to, last) = (to + 1, last + 1);
        }
    }
    let start = old.get(from).map_or(0.0, |word| word.start);
    let end = to.checked_sub(1).and_then(|last| old.get(last));
    let end = end.map_or(duration, |word| word.end);
    let mut words = old[..from].to_vec();
    words.extend(spread(&new[first..last], start, end, old));
    words.extend_from_slice(&old[to..]);
    words
}

/// Two captions out of one, the second from its word `at` on.
fn split(page: &Item, at: usize, id: String) -> Option<(Item, Item)> {
    let words = words(page);
    let cut = words.get(at)?.start;
    if at == 0 || cut < SHORTEST || page.duration - cut < SHORTEST {
        return None;
    }
    let caption = |words: &[Word], by: f64| {
        let moved = |word: &Word| Word {
            start: (word.start - by).max(0.0),
            end: (word.end - by).max(0.0),
            ..word.clone()
        };
        ItemBody::Caption(Caption {
            words: words.iter().map(moved).collect(),
        })
    };
    let mut first = page.clone();
    first.duration = cut;
    first.body = caption(&words[..at], 0.0);
    let second = Item::new(
        id,
        page.start + cut,
        page.duration - cut,
        caption(&words[at..], cut),
    );
    Some((first, second))
}

/// One caption out of two that follow each other.
fn join(first: &Item, second: &Item) -> Item {
    let by = second.start - first.start;
    let mut all = words(first).to_vec();
    all.extend(words(second).iter().map(|word| Word {
        start: word.start + by,
        end: word.end + by,
        ..word.clone()
    }));
    let mut page = first.clone();
    page.duration = second.end() - first.start;
    page.body = ItemBody::Caption(Caption { words: all });
    page
}

/// "0:04.2": two lines often begin within a second.
fn clock(seconds: f64) -> String {
    let tenths = (seconds.max(0.0) * 10.0).round() as u64;
    format!("{}:{:02}.{}", tenths / 600, tenths / 10 % 60, tenths % 10)
}

/// How many words of `text` are before its letter `at`. A word with the cursor in it counts as
/// after it.
fn words_before(text: &str, at: usize) -> usize {
    let before: String = text.chars().take(at).collect();
    let whole = text.chars().nth(at).is_none_or(char::is_whitespace);
    let count = before.split_whitespace().count();
    if whole || before.ends_with(char::is_whitespace) || before.is_empty() {
        count
    } else {
        count - 1
    }
}

/// What a key or a button asks for on the open line.
enum Change {
    /// From this word on it is a caption of its own.
    Split(usize),
    /// With the one before it.
    Join,
    Delete,
    Mark(usize),
    /// Goes this many lines down.
    Go(isize),
}

impl Studio {
    pub(super) fn lines_ui(&mut self, ui: &mut egui::Ui) {
        if !self.has_captions() {
            scroll(ui, "no lines", |ui| self.add_captions_ui(ui));
            return;
        }
        let mut add = false;
        ui.horizontal(|ui| {
            ui.set_min_height(28.0);
            ui.heading("Lines");
            let right = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(right, |ui| {
                self.captions_menu(ui);
                add = ui
                    .add(kit::icon_button(Icon::PLUS, "Add a caption here"))
                    .clicked();
            });
        });
        if add {
            self.add_line();
        }
        let Some(doc) = &self.document else { return };
        let style = &doc.project.captions;
        if matches!(style.mode, CaptionMode::Highlight | CaptionMode::Pills) {
            let changes = inspector::marked_word(ui, &doc.project);
            self.apply(changes);
        }
        ui.add_space(2.0);
        self.line_rows(ui);
    }

    /// The caption that is open: the one that is selected.
    fn open_line(&self) -> Option<usize> {
        let doc = self.document.as_ref()?;
        if self.selection.len() != 1 {
            return None;
        }
        let id = self.selection.iter().next()?;
        let mut all = pages::current(&doc.project).iter();
        all.position(|page| page.id == *id)
    }

    fn line_rows(&mut self, ui: &mut egui::Ui) {
        let open = self.open_line();
        let Some(doc) = &self.document else { return };
        let all = pages::current(&doc.project);
        let marks = matches!(
            doc.project.captions.mode,
            CaptionMode::Pills | CaptionMode::Reveal
        );
        let lines = &mut self.browse.captions.lines;
        // Another line was opened, or none: what was typed belongs to the one before.
        let opened = open.map(|open| all[open].id.as_str());
        let left = lines
            .draft
            .take_if(|draft| Some(draft.0.as_str()) != opened);
        if let (Some(open), None) = (open, &lines.draft) {
            lines.draft = Some((all[open].id.clone(), text(words(&all[open]))));
        }
        let now = all.partition_point(|page| page.start <= self.playhead + 1e-6);
        let now = now
            .checked_sub(1)
            .filter(|now| self.playhead < all[*now].end());
        let tall = if open.is_some() {
            lines.open.max(LINE)
        } else {
            LINE
        };
        let top = |index: usize| {
            let extra = open.is_some_and(|open| index > open);
            index as f32 * LINE + if extra { tall - LINE } else { 0.0 }
        };
        let follow = open.or(now);
        let reveal = follow.filter(|_| lines.followed != follow);
        lines.followed = follow;
        let (mut pick, mut change) = (None, None);
        egui::ScrollArea::vertical()
            .id_salt("caption lines")
            .auto_shrink([false, false])
            .min_scrolled_height(0.0)
            .show(ui, |ui| {
                let size = egui::vec2(ui.available_width(), top(all.len()) + 10.0);
                let (area, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                let clip = ui.clip_rect();
                let place = |index: usize| {
                    let height = if open == Some(index) { tall } else { LINE };
                    let min = area.min + egui::vec2(0.0, top(index));
                    egui::Rect::from_min_size(min, egui::vec2(area.width() - 8.0, height))
                };
                let first = ((clip.top() - area.top() - tall) / LINE).max(0.0) as usize;
                for (index, page) in all.iter().enumerate().skip(first) {
                    let rect = place(index);
                    if rect.top() > clip.bottom() {
                        break;
                    }
                    let times = rect
                        .with_max_x(rect.left() + GUTTER)
                        .with_max_y(rect.top() + LINE);
                    let times = times.translate(egui::vec2(8.0, 0.0));
                    let time = egui::RichText::new(clock(page.start)).small();
                    if open == Some(index) {
                        let back = rect.shrink2(egui::vec2(0.0, 1.0));
                        ui.painter().rect_filled(back, 7, theme::BG_RAISED);
                        let times = times.translate(egui::vec2(0.0, 4.0));
                        kit::line(ui, times, time, theme::TEXT_MUTED, egui::Align::Min);
                        let mut room = rect.shrink2(egui::vec2(8.0, 6.0));
                        room.min.x += GUTTER;
                        let mut inside = ui.new_child(egui::UiBuilder::new().max_rect(room));
                        let ends = (index == 0, index + 1 == all.len());
                        change = open_row(&mut inside, lines, page, marks, ends);
                        let height = inside.min_rect().bottom() - rect.top() + 6.0;
                        if (height - lines.open).abs() > 0.5 {
                            lines.open = height;
                            ui.ctx().request_repaint();
                        }
                        continue;
                    }
                    let id = ui.make_persistent_id(("line", &page.id));
                    let row = ui.interact(rect, id, egui::Sense::click());
                    let line = text(words(page));
                    row.widget_info(|| {
                        let on = now == Some(index);
                        egui::WidgetInfo::selected(egui::Role::Button, true, on, &line)
                    });
                    if row.hovered() || row.has_focus() {
                        ui.painter().rect_filled(rect, 7, theme::BG_HOVER);
                    } else if now == Some(index) {
                        let fill = theme::ACCENT.gamma_multiply(0.18);
                        ui.painter().rect_filled(rect, 7, fill);
                    }
                    kit::ring(ui, &row, rect, 7);
                    kit::line(ui, times, time, theme::TEXT_MUTED, egui::Align::Min);
                    let mut room = rect.shrink2(egui::vec2(8.0, 0.0));
                    room.min.x += GUTTER;
                    let line = egui::RichText::new(line).size(FONT);
                    kit::line(ui, room, line, theme::TEXT, egui::Align::Min);
                    if row.clicked() {
                        pick = Some(index);
                    }
                }
                if let Some(index) = reveal
                    && !clip.contains_rect(place(index))
                {
                    ui.scroll_to_rect(place(index), Some(egui::Align::Center));
                }
            });
        let pick = pick.map(|index| (all[index].id.clone(), all[index].start));
        if let Some((id, typed)) = left {
            self.type_line(&id, &typed);
        }
        if let (Some(change), Some(open)) = (change, open) {
            self.change_line(open, change);
        }
        if let Some((id, start)) = pick {
            self.browse.captions.lines.focus = Some((id.clone(), usize::MAX));
            self.selection = [id].into();
            self.seek(start);
        }
    }

    /// Puts the words of the open line into the edit.
    pub(in crate::app) fn finish_line(&mut self) {
        if let Some((id, typed)) = self.browse.captions.lines.draft.take() {
            self.type_line(&id, &typed);
        }
    }

    /// The same once the line is out of sight, so that what is typed over elsewhere is not put back.
    pub(in crate::app) fn finish_hidden_line(&mut self) {
        let shown = self.browse.tab == Tab::Captions
            && self.browse.captions.part == Part::Lines
            && !self.expanded_preview;
        if !shown {
            self.finish_line();
        }
    }

    /// Puts what was typed into the caption `id`.
    fn type_line(&mut self, id: &str, typed: &str) {
        let Some(doc) = &self.document else { return };
        let all = pages::current(&doc.project);
        let Some(page) = all.iter().find(|page| page.id == id) else {
            return;
        };
        if text(words(page)) == typed.split_whitespace().collect::<Vec<_>>().join(" ") {
            return;
        }
        let words = retype(words(page), typed, page.duration);
        if words.is_empty() {
            return;
        }
        self.apply(vec![Op::Patch {
            item: id.to_owned(),
            patch: json!({ "words": words }),
        }]);
    }

    fn change_line(&mut self, index: usize, change: Change) {
        // What was typed counts first, and both are one step.
        let typed = self.browse.captions.lines.draft.take();
        let Some(doc) = &self.document else { return };
        let mut all = pages::current(&doc.project).to_vec();
        if let Some((id, typed)) = &typed
            && let Some(page) = all.iter_mut().find(|page| page.id == *id)
        {
            let new = retype(words(page), typed, page.duration);
            if !new.is_empty() {
                page.body = ItemBody::Caption(Caption { words: new });
            }
        }
        // The line that is open afterwards, and where the cursor is in it.
        let mut next = Some((index, usize::MAX));
        match change {
            Change::Split(at) => {
                let id = doc.project.new_id("cap");
                let Some((first, second)) = split(&all[index], at, id) else {
                    self.browse.captions.lines.draft = typed;
                    let said = "Put the cursor between two words to split there.";
                    self.post_status(StatusKind::Status, said);
                    return;
                };
                all[index] = first;
                all.insert(index + 1, second);
                next = Some((index + 1, 0));
            }
            Change::Join if index > 0 => {
                let letters = text(words(&all[index - 1])).chars().count();
                let second = all.remove(index);
                all[index - 1] = join(&all[index - 1], &second);
                next = Some((index - 1, letters));
            }
            Change::Join => {}
            Change::Delete => {
                all.remove(index);
                next = None;
            }
            Change::Mark(word) => {
                if let ItemBody::Caption(page) = &mut all[index].body
                    && let Some(word) = page.words.get_mut(word)
                {
                    word.emphasis = !word.emphasis;
                }
            }
            Change::Go(by) => {
                let to = index.saturating_add_signed(by).min(all.len() - 1);
                next = Some((to, usize::MAX));
            }
        }
        let next = next.map(|(index, cursor)| (all[index].id.clone(), all[index].start, cursor));
        match pages::replacement_ops(&doc.project, all) {
            Ok(changes) => {
                self.apply(changes);
            }
            Err(error) => self.notice(format!("{error:#}")),
        }
        self.selection.clear();
        if let Some((id, start, cursor)) = next {
            self.browse.captions.lines.focus = Some((id.clone(), cursor));
            self.selection = [id].into();
            self.seek(start);
        }
    }

    /// A new caption at the playhead, or right after the one that shows there.
    fn add_line(&mut self) {
        let Some(doc) = &self.document else { return };
        let mut all = pages::current(&doc.project).to_vec();
        let mut at = self.playhead;
        let after = all.partition_point(|page| page.start <= at + 1e-6);
        if let Some(before) = after.checked_sub(1).map(|before| &all[before]) {
            at = at.max(before.end());
        }
        let end = all
            .get(after)
            .map_or(doc.project.duration(), |next| next.start);
        let long = (end - at).min(1.5);
        if long < 0.3 {
            let said = "There is no room for another caption here.";
            self.post_status(StatusKind::Warning, said);
            return;
        }
        let id = doc.project.new_id("cap");
        let words = spread(&["New", "caption"], 0.0, long, &[]);
        let page = ItemBody::Caption(Caption { words });
        all.insert(after, Item::new(id.clone(), at, long, page));
        match pages::replacement_ops(&doc.project, all) {
            Ok(changes) => {
                if self.apply(changes) {
                    self.browse.captions.lines.focus = Some((id.clone(), usize::MAX));
                    self.selection = [id].into();
                    self.seek(at);
                }
            }
            Err(error) => self.notice(format!("{error:#}")),
        }
    }
}

/// The open line: its words to type over, and what else can be done with it. `ends` is whether it
/// is the first and the last one.
fn open_row(
    ui: &mut egui::Ui,
    lines: &mut Lines,
    page: &Item,
    marks: bool,
    (first, last): (bool, bool),
) -> Option<Change> {
    let (_, typed) = lines.draft.as_mut()?;
    let id = field();
    let mut change = None;
    let focus = lines.focus.take_if(|focus| focus.0 == page.id);
    let cursor = egui::TextEdit::load_state(ui.ctx(), id)
        .and_then(|state| state.cursor.char_range())
        .map(|range| (range.primary.index.0, range.secondary.index.0));
    if focus.is_none() && ui.memory(|memory| memory.has_focus(id)) {
        let letters = typed.chars().count();
        let pressed = |key| {
            let plain = egui::Modifiers::NONE;
            ui.input_mut(|input| input.consume_key(plain, key))
        };
        if let Some((at, other)) = cursor
            && pressed(egui::Key::Enter)
        {
            let at = at.min(other);
            change = Some(if at == 0 || at >= letters {
                Change::Go(1)
            } else {
                Change::Split(words_before(typed, at))
            });
        } else if cursor == Some((0, 0)) && !first && pressed(egui::Key::Backspace) {
            change = Some(Change::Join);
        } else if pressed(egui::Key::ArrowUp) && !first {
            change = Some(Change::Go(-1));
        } else if pressed(egui::Key::ArrowDown) && !last {
            change = Some(Change::Go(1));
        }
    }
    // A long caption goes on in a second line. Enter never reaches the field.
    let edit = egui::TextEdit::multiline(typed)
        .id(id)
        .desired_rows(1)
        .font(egui::FontId::proportional(FONT))
        .desired_width(f32::INFINITY);
    ui.add(edit).accessible_name("Caption");
    if let Some((_, at)) = focus {
        let at = egui::text::CCursor::new(at.min(typed.chars().count()));
        let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        let range = egui::text::CCursorRange::one(at);
        state.cursor.set_char_range(Some(range));
        state.store(ui.ctx(), id);
        ui.memory_mut(|memory| memory.request_focus(id));
    }
    if marks {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
            for (index, word) in words(page).iter().enumerate() {
                let chip = kit::chip(word.text.as_str()).selected(word.emphasis);
                if ui.add(chip).on_hover_text("Mark this word").clicked() {
                    change = Some(Change::Mark(index));
                }
            }
        });
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let split = cursor.map(|(at, _)| words_before(typed, at));
        let count = typed.split_whitespace().count();
        let middle = split.filter(|at| *at > 0 && *at < count);
        let button = kit::quiet((Icon::SCISSORS, "Split"));
        if ui
            .add_enabled(count > 1, button)
            .on_hover_text("At the cursor, or in the middle. Enter does it too.")
            .clicked()
        {
            change = Some(Change::Split(middle.unwrap_or(count.div_ceil(2))));
        }
        let button = kit::quiet((Icon::LINK, "Join"));
        if ui
            .add_enabled(!first, button)
            .on_hover_text("With the caption before it")
            .clicked()
        {
            change = Some(Change::Join);
        }
        let right = egui::Layout::right_to_left(egui::Align::Center);
        ui.with_layout(right, |ui| {
            let button = kit::icon_button(Icon::TRASH, "Delete caption");
            if ui.add(button).clicked() {
                change = Some(Change::Delete);
            }
        });
    });
    change
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(id: &str, start: f64, said: &[(&str, f64, f64)]) -> Item {
        let words: Vec<_> = said
            .iter()
            .map(|(text, start, end)| Word {
                text: (*text).into(),
                start: *start,
                end: *end,
                emphasis: *text == "vlog",
            })
            .collect();
        let end = words.last().map_or(1.0, |word| word.end);
        Item::new(id, start, end, ItemBody::Caption(Caption { words }))
    }

    fn said(words: &[Word]) -> Vec<(&str, f64, f64)> {
        let round = |t: f64| (t * 1e6).round() / 1e6;
        let word = |w: &Word| (round(w.start), round(w.end));
        words
            .iter()
            .map(|w| (w.text.as_str(), word(w).0, word(w).1))
            .collect()
    }

    #[test]
    fn typing_over_a_caption_keeps_every_word_that_stays_in_its_place() {
        let old = [
            ("ito", 0.0, 0.2),
            ("ang", 0.2, 0.4),
            ("vlog", 0.5, 0.9),
            ("ko", 1.0, 1.2),
        ];
        let page = page("a", 0.0, &old);
        let type_in = |text: &str| retype(words(&page), text, page.duration);
        // A letter corrected.
        assert_eq!(said(&type_in("Ito ang vlog ko"))[3], ("ko", 1.0, 1.2));
        // One word more goes beside its neighbour, and the others stay.
        let more = type_in("ito ang bagong vlog ko");
        assert_eq!(said(&more)[0], old[0]);
        assert_eq!(said(&more)[3..], old[2..]);
        assert_eq!((more[1].start, more[2].end), (0.2, 0.4));
        assert!(more[3].emphasis, "it is still marked");
        // Words taken out leave their time empty.
        let less = type_in("ito ko");
        assert_eq!(said(&less), [old[0], old[3]]);
        // A word before the first one, and all of them new.
        let before = type_in("Kaya ito ang vlog ko");
        assert_eq!(said(&before)[2..], old[1..]);
        let new = type_in("wala");
        assert_eq!(said(&new), [("wala", 0.0, 1.2)]);
    }

    #[test]
    fn splitting_and_joining_leave_each_word_when_it_is_said() {
        let whole = page(
            "a",
            2.0,
            &[("ito", 0.0, 0.2), ("ang", 0.2, 0.4), ("vlog", 0.5, 0.9)],
        );
        let (first, second) = split(&whole, 2, "b".into()).unwrap();
        assert_eq!((first.start, first.end()), (2.0, 2.5));
        assert_eq!((second.start, second.end()), (2.5, 2.9));
        assert_eq!(said(words(&second)), [("vlog", 0.0, 0.4)]);
        let again = join(&first, &second);
        assert_eq!(said(words(&again)), said(words(&whole)));
        assert!((again.end() - whole.end()).abs() < 1e-9);
        // There is nothing before the first word or after the last.
        assert!(split(&whole, 0, "b".into()).is_none());
        assert!(split(&whole, 3, "b".into()).is_none());
    }

    #[test]
    fn a_line_splits_between_the_words_the_cursor_is_at() {
        let at = |cursor| words_before("ito ang vlog", cursor);
        assert_eq!([at(0), at(1), at(3), at(4), at(5)], [0, 0, 1, 1, 1]);
        assert_eq!([at(7), at(8), at(12)], [2, 2, 3]);
    }
}
