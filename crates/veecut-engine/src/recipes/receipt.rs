//! The auto-edit receipt, saved with the draft so Studio, the CLI and agents show the same notes.
//! Studio reads `Auto-edit summary: ` and `Auto-edit review: ` markers at -1. Those strings match
//! `veecut-studio`'s constants.

use std::path::Path;

use anyhow::Result;

use crate::fix;
use crate::ops::{self, Op};
use crate::project::{HeardWord, Marker, Project};
use crate::voices;
use crate::workspace::Workspace;

pub const SUMMARY_PREFIX: &str = "Auto-edit summary: ";
pub const REVIEW_PREFIX: &str = "Auto-edit review: ";
pub const AT: f64 = -1.0;

/// The notes a first cut left that nobody ticked off and nothing in the edit settled since, each
/// with its place among the markers and its words.
pub fn open_notes(project: &Project) -> impl Iterator<Item = (usize, &str)> {
    let open = |marker: &Marker| marker.at == AT && !marker.done;
    let markers = project.markers.iter().enumerate();
    markers.filter_map(move |(index, marker)| {
        let words = marker.note.strip_prefix(REVIEW_PREFIX)?;
        (open(marker) && !fix::settled(words, project)).then_some((index, words))
    })
}

/// What a person is told about `words` that may have been cut into: where to listen, by the times
/// they play at now. None when none of them plays.
pub(crate) fn cut_off(project: &Project, words: &[HeardWord]) -> Option<String> {
    let mut places: Vec<(f64, &str)> = (words.iter())
        .filter_map(|word| Some((plays(project, word)?, word.text.as_str())))
        .collect();
    places.sort_by(|a, b| a.0.total_cmp(&b.0));
    let place = |&(at, words): &(f64, &str)| {
        format!("\"{words}\" at {}:{:02}", at as u64 / 60, at as u64 % 60)
    };
    Some(match places.as_slice() {
        [] => return None,
        [one] if one.1.contains(' ') => format!("Words may be cut off: {}.", place(one)),
        [one] => format!("A word may be cut off: {}.", place(one)),
        [a, b] => format!("Words may be cut off: {} and {}.", place(a), place(b)),
        [a, b, ..] => format!(
            "Words may be cut off in {} places, such as {} and {}.",
            places.len(),
            place(a),
            place(b)
        ),
    })
}

/// When `word` is heard in the edit.
fn plays(project: &Project, word: &HeardWord) -> Option<f64> {
    let voices = voices::of(project, &word.asset);
    let voice = (voices.iter()).find(|voice| (voice.src_in..voice.src_out).contains(&word.at))?;
    Some(voice.start + (word.at - voice.src_in) / voice.speed)
}

/// Puts the times right in the notes that name words, after an edit moved them. A note goes when
/// none of its words plays any more.
pub(crate) fn retime(project: &mut Project) {
    if project.markers.iter().all(|marker| marker.words.is_empty()) {
        return;
    }
    let mut markers = std::mem::take(&mut project.markers);
    markers.retain_mut(|marker| {
        if marker.words.is_empty() {
            return true;
        }
        let says = cut_off(project, &marker.words);
        marker.note = format!("{REVIEW_PREFIX}{}", says.as_deref().unwrap_or_default());
        says.is_some()
    });
    project.markers = markers;
}

/// Writes summary and review lines into the project as unpinned markers. Lines already stored are
/// left as they are. The line about `words` that may be cut off keeps them.
pub fn save_edit_receipt(
    ws: &Workspace,
    dir: &Path,
    summary: &[String],
    review: &[String],
    words: &[HeardWord],
) -> Result<()> {
    let notes: Vec<String> = summary
        .iter()
        .map(|text| format!("{SUMMARY_PREFIX}{text}"))
        .chain(review.iter().map(|text| format!("{REVIEW_PREFIX}{text}")))
        .collect();
    if notes.is_empty() {
        return Ok(());
    }
    ws.edit_project(dir, |project| {
        let ops: Vec<Op> = notes
            .iter()
            .filter(|note| project.markers.iter().all(|marker| marker.note != **note))
            .map(|note| Op::AddMarker {
                at: AT,
                note: note.clone(),
            })
            .collect();
        if ops.is_empty() {
            return Ok(());
        }
        ops::apply_all(project, &ops)?;
        let about = cut_off(project, words).map(|says| format!("{REVIEW_PREFIX}{says}"));
        let mut markers = project.markers.iter_mut();
        if let Some(marker) = about.and_then(|note| markers.find(|marker| marker.note == note)) {
            marker.words = words.to_vec();
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Asset, AssetKind, AssetRole, Canvas, PROJECT_FILE, VideoKind};

    #[test]
    fn a_word_to_listen_to_keeps_its_time_and_goes_with_its_moment() {
        let folder = tempfile::tempdir().unwrap();
        let ws = Workspace {
            root: folder.path().into(),
        };
        let made = ws.create_project("Talk", VideoKind::default(), Canvas::vertical());
        let (dir, mut project) = made.unwrap();
        project.assets.push(Asset {
            id: "talk".into(),
            path: "talk.mp4".into(),
            kind: AssetKind::Video,
            role: AssetRole::Source,
            duration: 200.0,
            width: 1920,
            height: 1080,
            fps: 30.0,
            has_audio: true,
        });
        let op = |json: serde_json::Value| serde_json::from_value::<Op>(json).unwrap();
        let clip = op(serde_json::json!({ "op": "add_clip", "asset": "talk" }));
        ops::apply(&mut project, &clip).unwrap();
        ws.save_project(&dir, &project).unwrap();

        let word = |at: f64, text: &str| HeardWord {
            asset: "talk".into(),
            at,
            text: text.into(),
        };
        let words = [word(137.4, "akong"), word(29.6, "died")];
        let says = cut_off(&project, &words).unwrap();
        assert_eq!(
            says,
            "Words may be cut off: \"died\" at 0:29 and \"akong\" at 2:17."
        );
        let other = "No opening title yet".to_owned();
        save_edit_receipt(&ws, &dir, &[], &[says, other.clone()], &words).unwrap();

        let mut project = Project::load(&dir.join(PROJECT_FILE)).unwrap();
        let notes = |project: &Project| -> Vec<String> {
            open_notes(project).map(|(_, note)| note.into()).collect()
        };
        let cut = |from: f64, to: f64| {
            op(serde_json::json!({ "op": "cut_range", "from": from, "to": to }))
        };
        ops::apply(&mut project, &cut(20.0, 40.0)).unwrap();
        let left = "A word may be cut off: \"akong\" at 1:57.";
        assert_eq!(notes(&project), [left, other.as_str()]);
        ops::apply(&mut project, &cut(100.0, 150.0)).unwrap();
        assert_eq!(notes(&project), [other]);
    }
}
