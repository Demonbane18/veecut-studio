//! What a first cut left for a person: what it did, and what it was unsure about. Both are
//! markers without a time, which `recipes::save_edit_receipt` writes.
use veecut_engine::{fix::Fix, recipes};

use super::*;

/// The lines Auto-edit stored with the project about what it did, the cuts first.
pub(crate) fn summary(project: &Project) -> impl Iterator<Item = &str> {
    project
        .markers
        .iter()
        .filter(|marker| marker.at == AUTO_REVIEW_AT)
        .filter_map(|marker| marker.note.strip_prefix(AUTO_SUMMARY_PREFIX))
}

/// What the auto-edit did to the recording, under the first steps.
pub(crate) fn receipt(ui: &mut Ui, project: &Project) {
    let mut lines = summary(project).peekable();
    if lines.peek().is_none() {
        return;
    }
    kit::section(
        ui,
        "What VeeCut did",
        false,
        |_| {},
        |ui| {
            for line in lines {
                ui.add(egui::Label::new(line).wrap());
            }
        },
    );
}

/// Notes of the first cut that nobody ticked off and nothing in the edit settled since, with their
/// marker index.
pub(crate) fn pending_reviews(project: &Project) -> impl Iterator<Item = (usize, &str)> {
    recipes::open_notes(project)
}

/// What a person does about one thing to check.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Checked {
    Fine,
    /// Plays the spot it is about.
    Look,
}

/// The button that helps with a note. The other ways out are for the command line, or need more
/// than one press.
fn help_button(fix: &Fix) -> Option<&'static str> {
    match fix {
        Fix::OpeningTitle => Some("Add a title"),
        Fix::Pictures => Some("Find pictures"),
        Fix::Music => Some("Add music"),
        Fix::ShowWhole => Some("Show all of it"),
        _ => None,
    }
}

/// One thing to check: a tick to be done with it, its words, and the time it is about, to jump
/// there.
pub(crate) fn check_row(ui: &mut Ui, words: &str, at: Option<f64>) -> Option<Checked> {
    helped_row(ui, words, at, None).0
}

/// [`check_row`] for what a request found. Gives what helps with it when its button was pressed.
pub(crate) fn finding_row(
    ui: &mut Ui,
    words: &str,
    at: Option<f64>,
) -> (Option<Checked>, Option<Fix>) {
    let fix = veecut_engine::fix::of_line(words);
    let (checked, helped) = helped_row(ui, words, at, fix.as_ref().and_then(help_button));
    (checked, fix.filter(|_| helped))
}

/// [`check_row`] with a button that does something about it. Whether that was pressed comes second.
fn helped_row(
    ui: &mut Ui,
    words: &str,
    at: Option<f64>,
    help: Option<&str>,
) -> (Option<Checked>, bool) {
    let mut act = None;
    let mut helped = false;
    let mut below = None;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if ui.add(kit::icon_button(Icon::CIRCLE, "Fine")).clicked() {
            act = Some(Checked::Fine);
        }
        let mut room = ui.available_width() - if at.is_some() { 56.0 } else { 0.0 };
        if let Some(help) = help {
            let long = |words: &str, style: egui::TextStyle| {
                let font = style.resolve(ui.style());
                let words = ui.painter().layout_no_wrap(words.into(), font, theme::TEXT);
                words.size().x
            };
            let button = long(help, egui::TextStyle::Button) + 34.0;
            if long(words, egui::TextStyle::Body) + button < room {
                room -= button;
            } else {
                below = Some(help);
            }
        }
        ui.vertical(|ui| {
            ui.set_width(room);
            ui.add_space(5.0);
            ui.add(egui::Label::new(words).wrap());
            if let Some(help) = below {
                ui.add_space(4.0);
                helped = ui.add(kit::filled(help)).clicked();
            }
        });
        if let Some(help) = help.filter(|_| below.is_none()) {
            helped = ui.add(kit::filled(help)).clicked();
        }
        if let Some(at) = at {
            let clock = egui::RichText::new(crate::timeline::format_clock(at));
            let time = ui.add(kit::quiet(clock.color(theme::ACCENT)));
            if time.on_hover_text("Play it").clicked() {
                act = Some(Checked::Look);
            }
        }
    });
    (act, helped)
}

/// The moment in the edit that a note is about.
pub(crate) fn moment(note: &str, project: &Project) -> Option<f64> {
    let duration = project.duration();
    time_in(note)
        .or_else(|| time_heard(note, project))
        // A title that was chosen stands at the start.
        .or_else(|| note.contains("as the opening title").then_some(0.0))
        .filter(|&at| at < duration)
}

/// The notes to check. Gives what helps with one when its button was pressed.
pub(crate) fn needs_review(ui: &mut Ui, project: &Project, ops: &mut Vec<Op>) -> Option<Fix> {
    let mut way_out = None;
    for (index, note) in pending_reviews(project) {
        let at = moment(note, project);
        let words = crate::timeline::strip_emphasis(note);
        let fix = veecut_engine::fix::of_line(note);
        let help = fix.as_ref().and_then(help_button);
        let row = ui.push_id(("auto_review", index), |ui| {
            helped_row(ui, &words, at, help)
        });
        if row.inner.1 {
            way_out = fix;
        }
        match row.inner.0 {
            Some(Checked::Fine) => ops.push(set(&format!("/markers/{index}/done"), json!(true))),
            Some(Checked::Look) => request_play(ui.ctx(), at.unwrap_or(0.0)),
            None => {}
        }
    }
    way_out
}

/// Where the edit plays "0:12 of the recording", when it was made from one recording.
fn time_heard(note: &str, project: &Project) -> Option<f64> {
    let (before, _) = note.split_once(" of the recording")?;
    let (at, _) = clock(before.rsplit(' ').next()?)?;
    let clips = project.main().items.iter().filter_map(Item::clip);
    let mut recordings: Vec<&str> = clips.map(|clip| clip.asset.as_str()).collect();
    recordings.sort_unstable();
    recordings.dedup();
    match recordings.as_slice() {
        [one] => project.source_to_timeline(one, at),
        _ => None,
    }
}

/// The time on the timeline a note is about, if it names one.
pub(crate) fn time_in(note: &str) -> Option<f64> {
    let note = note.to_ascii_lowercase();
    let bytes = note.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            if let Some((at, length)) = clock(&note[i..]) {
                i += length;
                if !note[i..].starts_with(" of the recording") {
                    return Some(at);
                }
                continue;
            }
            let end = end_of_number(&note, i);
            if looks_like_time(&note, i)
                && !is_source_time(&note[i..])
                && let Ok(at) = note[i..end].parse::<f64>()
                && at.is_finite()
            {
                return Some(at);
            }
            i = end;
            continue;
        }
        i += 1;
    }
    None
}

/// "1:04" or "1:04.5" at the start of `text`, and how long it is.
fn clock(text: &str) -> Option<(f64, usize)> {
    let (minutes, rest) = text.split_once(':')?;
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let seconds = rest.get(..2).filter(|s| digits(s))?;
    let seconds = &rest[..seconds.len().max(end_of_number(rest, 0))];
    let at = minutes.parse::<u32>().ok().filter(|_| digits(minutes))?;
    let at = f64::from(at) * 60.0 + seconds.parse::<f64>().ok()?;
    Some((at, minutes.len() + 1 + seconds.len()))
}

fn end_of_number(text: &str, start: usize) -> usize {
    let bytes = text.as_bytes();
    let mut i = start;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        let frac = i + 1;
        if frac < bytes.len() && bytes[frac].is_ascii_digit() {
            i = frac + 1;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
    }
    i
}

fn looks_like_time(note: &str, start: usize) -> bool {
    let before = note[..start].trim_end();
    let after = note[end_of_number(note, start)..].trim_start();
    (before.ends_with("timeline") || before.ends_with("at"))
        && (after.starts_with('s') || after.starts_with('-'))
}

fn is_source_time(from_number: &str) -> bool {
    let rest = skip_number(from_number).trim_start();
    let rest = if let Some(rest) = rest.strip_prefix('-') {
        skip_number(rest.trim_start())
    } else {
        rest
    };
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('s').unwrap_or(rest);
    rest.trim_start().starts_with("of the source")
}

fn skip_number(text: &str) -> &str {
    &text[end_of_number(text, 0)..]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_play_uses_timeline_time_not_source_time() {
        assert_eq!(
            time_in("Caption hidden at 2.00-2.50 s. Zoom out."),
            Some(2.0)
        );
        assert_eq!(
            time_in("The face was not found, first at timeline 4.2 s."),
            Some(4.2)
        );
        assert_eq!(
            time_in("Possible repeat kept at 1.20-2.30s of the source: \"hi\"."),
            None
        );
        assert_eq!(
            time_in("The caption at 1:04 is hidden: it has no free place."),
            Some(64.0)
        );
        assert_eq!(
            time_in("2 of 90 words may be missing from the edit: \"it\" at 0:07.4."),
            Some(7.4)
        );
        assert_eq!(
            time_in("This may be a mistake, at 0:12 of the recording: \"it\"."),
            None
        );
        assert_eq!(
            time_in("Automatic hook: \"Hi\". Check that it works as the opener."),
            None
        );
    }
}
