//! The way out of something VeeCut could not finish by itself. The sentence beside it is for a
//! person and stays plain. How to do it differs by where they are, so each front end says that
//! itself: the command line adds a command, and Studio has a place for it.
//!
//! The lines a first cut leaves are saved with the project as words only, also by older versions.
//! [`of_line`] knows their way out again, and [`settled`] when somebody already took it.

use std::fmt;

use crate::project::{AssetKind, AssetRole, Fit, ItemBody, Project, TrackKind};

#[derive(Clone, Debug, PartialEq)]
pub enum Fix {
    /// Big words at the start.
    OpeningTitle,
    /// More pictures or clips to show.
    Pictures,
    Music,
    /// The words of a song, with their times.
    Lyrics,
    /// Another picture in place of a found one.
    SwapFound,
    /// Nothing to do; why the search for pictures came up short.
    SearchFailed {
        why: Vec<String>,
    },
    /// A large word behind the head of the speaker.
    BigWord {
        at: f64,
        seconds: f64,
        word: String,
    },
    /// A picture that is paid for and still has to arrive.
    FetchPicture {
        job: String,
        project: String,
        at: f64,
    },
    /// The whole picture, with its sides filled.
    ShowWhole,
    /// The same edit, once for each recording.
    OneByOne {
        files: Vec<String>,
    },
    Podcast,
    PickVoice,
    RecordMyVoice,
    /// A key of the person's own, by its name.
    Key {
        name: &'static str,
    },
    Relink,
}

/// An error in words for a person, with the way out.
#[derive(Clone, Debug)]
pub struct Stuck {
    pub says: String,
    pub fix: Fix,
}

impl Stuck {
    pub fn new(says: impl Into<String>, fix: Fix) -> Self {
        let says = says.into();
        Self { says, fix }
    }
}

impl fmt::Display for Stuck {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.says)
    }
}

impl std::error::Error for Stuck {}

/// Words of the lines a first cut leaves, and what helps with each.
const LINES: [(&str, Fix); 10] = [
    ("No opening title yet", Fix::OpeningTitle),
    // As 0.3 and the first builds of 0.4 said it.
    ("There is no opening title", Fix::OpeningTitle),
    ("No complete short sentence fit", Fix::OpeningTitle),
    ("There are no pictures", Fix::Pictures),
    ("an earlier picture again", Fix::Pictures),
    ("Some pictures show more than once", Fix::Pictures),
    ("There is no music yet", Fix::Music),
    ("A lot is cut off", Fix::ShowWhole),
    // What changing the shape says.
    ("A lot of the picture is cut off", Fix::ShowWhole),
    ("VeeCut found the free pictures", Fix::SwapFound),
];

/// The way out of a line that was saved with a project.
pub fn of_line(line: &str) -> Option<Fix> {
    let mut lines = LINES.iter();
    let found = lines.find(|(words, _)| line.contains(words))?;
    Some(found.1.clone())
}

/// Whether `project` has by now what `line` missed, so that nobody has to tick it off.
pub fn settled(line: &str, project: &Project) -> bool {
    /// A title that starts later than this opens nothing.
    const OPENS: f64 = 1.0;
    let shown = || {
        let tracks = project.tracks.iter().filter(|track| !track.hidden);
        tracks.flat_map(|track| track.items.iter().map(move |item| (track.kind, item)))
    };
    let clips = || {
        shown().filter_map(|(kind, item)| {
            let clip = item.clip()?;
            Some((kind, clip, project.asset(&clip.asset)?))
        })
    };
    let title = |words: Option<&str>| {
        shown().any(|(_, item)| match &item.body {
            ItemBody::Text(text) => {
                item.start < OPENS && words.is_none_or(|words| text.text.replace('*', "") == words)
            }
            _ => false,
        })
    };
    if let Some(rest) = line.split_once("VeeCut chose \"").map(|(_, rest)| rest)
        && let Some((words, _)) = rest.rsplit_once("\" as the opening title")
    {
        return !title(Some(words));
    }
    if line.starts_with("This may be ") {
        return is_cut(line, project);
    }
    match of_line(line) {
        Some(Fix::OpeningTitle) => title(None),
        Some(Fix::Music) => clips()
            .any(|(kind, _, asset)| kind == TrackKind::Audio && asset.role == AssetRole::Music),
        // The lines about too few pictures stay: nobody can count what is enough.
        Some(Fix::Pictures) if line.contains("There are no pictures") => {
            clips().any(|(kind, _, asset)| {
                kind == TrackKind::Overlay && asset.role != AssetRole::Logo
                    || kind == TrackKind::Main && asset.kind == AssetKind::Image
            })
        }
        Some(Fix::ShowWhole) => {
            let mut main = clips()
                .filter(|(kind, ..)| *kind == TrackKind::Main)
                .peekable();
            main.peek().is_some() && main.all(|(_, clip, _)| clip.fit == Fit::Contain)
        }
        _ => false,
    }
}

/// Whether one of the places a line names, as in "at 1:14 of the recording", is out of the edit.
fn is_cut(line: &str, project: &Project) -> bool {
    let clips = project.main().items.iter().filter_map(|item| item.clip());
    let mut recordings: Vec<&str> = clips.map(|clip| clip.asset.as_str()).collect();
    recordings.dedup();
    let [recording] = recordings[..] else {
        return false;
    };
    let mut places: Vec<&str> = line.split(" of the recording").collect();
    places.pop();
    let times = places.iter().filter_map(|place| {
        let (minutes, seconds) = place.rsplit(' ').next()?.split_once(':')?;
        Some(minutes.parse::<f64>().ok()? * 60.0 + seconds.parse::<f64>().ok()?)
    });
    // The times are whole seconds, and a breath inside the line can be cut.
    let plays = |at: f64| project.source_to_timeline(recording, at).is_some();
    let mut times = times;
    times.any(|at| ![0.5, 1.0, 1.5].iter().any(|later| plays(at + later)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::{Op, apply};
    use crate::project::{Asset, Canvas, TextPreset, VideoKind};

    #[test]
    fn a_line_said_twice_is_no_question_once_one_of_them_is_cut() {
        let mut project = Project::new("Talk", VideoKind::default(), Canvas::vertical());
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
        let clip = serde_json::json!({ "op": "add_clip", "asset": "talk" });
        apply(&mut project, &serde_json::from_value(clip).unwrap()).unwrap();
        let line = "This may be said twice, at 1:14 of the recording and at 2:25 of the \
                    recording: \"We found rocks\". Listen to both, and cut the one you like less.";
        assert!(!settled(line, &project));
        let cut =
            |from: f64, to: f64| serde_json::json!({ "op": "cut_range", "from": from, "to": to });
        // A breath inside the line is not the line.
        let mut breath = project.clone();
        apply(
            &mut breath,
            &serde_json::from_value(cut(74.9, 75.2)).unwrap(),
        )
        .unwrap();
        assert!(!settled(line, &breath));
        for (from, to) in [(74.0, 130.0), (145.0, 190.0)] {
            let mut project = project.clone();
            apply(
                &mut project,
                &serde_json::from_value(cut(from, to)).unwrap(),
            )
            .unwrap();
            assert!(settled(line, &project));
        }
    }

    #[test]
    fn a_line_about_the_opening_title_goes_once_there_is_one() {
        let mut project = Project::new("Talk", VideoKind::default(), Canvas::vertical());
        let missing = [
            "No opening title yet",
            "There is no opening title: no sentence was short enough. Add your own.",
            "No complete short sentence fit an automatic hook, so the hook was left out. Add your own hook.",
        ];
        let chosen = "VeeCut chose \"Wait for it\" as the opening title. Check that it works.";
        let title = |text: &str, start| Op::AddText {
            text: text.into(),
            start,
            duration: 3.0,
            preset: TextPreset::Hook,
            position: None,
            style: None,
            anim_in: None,
            anim_out: None,
            track: None,
        };
        apply(&mut project, &title("Later", 5.0)).unwrap();
        for line in missing {
            assert_eq!(of_line(line), Some(Fix::OpeningTitle));
            assert!(!settled(line, &project), "one at 0:05 opens nothing");
        }
        let added = apply(&mut project, &title("Wait *for it*", 0.0)).unwrap();
        assert!(missing.iter().all(|line| settled(line, &project)));
        assert!(!settled(chosen, &project), "it still has to be looked at");
        let change = Op::Patch {
            item: added.items[0].clone(),
            patch: serde_json::json!({ "text": "My own words" }),
        };
        apply(&mut project, &change).unwrap();
        assert!(settled(chosen, &project));
        for track in &mut project.tracks {
            track.hidden = track.kind == TrackKind::Text;
        }
        assert!(!settled(missing[0], &project), "nobody sees a hidden one");
    }
}
