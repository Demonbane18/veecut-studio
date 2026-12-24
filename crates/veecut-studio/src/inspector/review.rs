//! What a first cut left for a person: what it did, and what it was unsure about. Both are
//! markers without a time, which `recipes::save_edit_receipt` writes.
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

/// Auto-edit review notes nobody has dismissed yet, with their marker index.
pub(crate) fn pending_reviews(project: &Project) -> impl Iterator<Item = (usize, &Marker)> {
    project.markers.iter().enumerate().filter(|(_, marker)| {
        marker.at == AUTO_REVIEW_AT && !marker.done && marker.note.starts_with(AUTO_REVIEW_PREFIX)
    })
}

pub(crate) fn needs_review(ui: &mut Ui, project: &Project, ops: &mut Vec<Op>) {
    let mut pending = pending_reviews(project).peekable();
    if pending.peek().is_none() {
        return;
    }
    let duration = project.duration();
    for (index, marker) in pending {
        ui.push_id(("auto_review", index), |ui| {
            let note = marker.note.trim_start_matches(AUTO_REVIEW_PREFIX);
            ui.add(egui::Label::new(crate::timeline::strip_emphasis(note)).wrap());
            ui.horizontal(|ui| {
                let at = review_play_at(note).filter(|&at| at < duration);
                let play = at.map_or("Play".into(), crate::timeline::fine_clock);
                if duration > 0.0 && ui.button((Icon::PLAY, play)).clicked() {
                    request_play(ui.ctx(), at.unwrap_or(0.0));
                }
                if ui.button((Icon::CHECK, "Fine")).clicked() {
                    ops.push(set(&format!("/markers/{index}/done"), json!(true)));
                }
            });
            ui.add_space(6.0);
        });
    }
}

/// The time on the timeline a note is about, if it names one.
fn review_play_at(note: &str) -> Option<f64> {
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
            review_play_at("Caption hidden at 2.00-2.50 s. Zoom out."),
            Some(2.0)
        );
        assert_eq!(
            review_play_at("The face was not found, first at timeline 4.2 s."),
            Some(4.2)
        );
        assert_eq!(
            review_play_at("Possible repeat kept at 1.20-2.30s of the source: \"hi\"."),
            None
        );
        assert_eq!(
            review_play_at("The caption at 1:04 is hidden: it has no free place."),
            Some(64.0)
        );
        assert_eq!(
            review_play_at("2 of 90 words may be missing from the edit: \"it\" at 0:07.4."),
            Some(7.4)
        );
        assert_eq!(
            review_play_at("This may be a mistake, at 0:12 of the recording: \"it\"."),
            None
        );
        assert_eq!(
            review_play_at("Automatic hook: \"Hi\". Check that it works as the opener."),
            None
        );
    }
}
