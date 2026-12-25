//! Words for an edit made by hand: a transcript of every recording people hear in it.

use super::*;
use crate::derive;
use crate::transcribe::NoSpeech;
use crate::transcript::TranscriptWord;
use crate::voices;

/// The recordings that carry the speech of `project`: those people hear, whichever track they are
/// on, the main track first. Music, ducked beds and sound effects do not count.
pub(crate) fn speakers(project: &Project) -> Vec<&Asset> {
    let mut found: Vec<&Asset> = Vec::new();
    for voice in voices::all(project) {
        if !found.iter().any(|known| known.id == voice.asset) {
            found.extend(project.asset(&voice.asset));
        }
    }
    found
}

/// [`listen`] heard no one speak in the whole edit.
#[derive(Debug)]
pub struct NobodySpeaks;

impl std::fmt::Display for NobodySpeaks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "VeeCut heard no speech in this edit. Captions need a clip with someone talking.",
        )
    }
}

impl std::error::Error for NobodySpeaks {}

/// The saved words of a recording, none when nobody speaks in it, or `None` when VeeCut has not
/// listened to it. A file that a clip tool made from a recording has the words of its part.
fn words_of(
    dir: &Path,
    project: &Project,
    asset: &Asset,
    saved: &[Transcript],
) -> Option<Transcript> {
    if let Some(own) = saved.iter().find(|t| t.asset == asset.id) {
        return match plays_more(project, own) {
            true => whole(dir, own),
            false => Some(own.clone()),
        };
    }
    let made = derive::made_from(project, dir, &asset.id).filter(|made| made.tool.keeps_time())?;
    let mut words = match project.asset(&made.asset) {
        Some(source) => words_of(dir, project, source, saved)?,
        None => saved.iter().find(|t| t.asset == made.asset)?.clone(),
    };
    words.words.retain(|w| {
        let middle = (w.start + w.end) / 2.0;
        middle >= made.from && middle < made.to
    });
    for word in &mut words.words {
        word.start = word.start.max(made.from) - made.from;
        word.end = word.end.min(made.to) - made.from;
    }
    words.asset.clone_from(&asset.id);
    words.duration = made.to - made.from;
    Some(words)
}

/// Whether a clip of a long recording by now plays a part outside the stretch it came with, whose
/// words are the only ones it has.
fn plays_more(project: &Project, own: &Transcript) -> bool {
    /// Nobody starts or ends a clip right on a word.
    const BESIDE: f64 = 1.0;
    let (Some(first), Some(last)) = (own.words.first(), own.words.last()) else {
        return false;
    };
    project.kind == VideoKind::Clips
        && voices::of(project, &own.asset)
            .iter()
            .any(|part| part.src_in < first.start - BESIDE || part.src_out > last.end + BESIDE)
}

/// All the words of the recording that `own` has a stretch of, as the workspace keeps them (see
/// [`hear`]). A clip of a long recording comes with its own stretch only. Words that were corrected
/// in the clip stay corrected. None when the workspace has no more than `own`.
pub fn whole(dir: &Path, own: &Transcript) -> Option<Transcript> {
    /// The same moment, written by the same program.
    const SAME: f64 = 1e-3;
    let (first, last) = (own.words.first()?, own.words.last()?);
    let is_whole = |all: &Transcript| {
        let has = |word: &TranscriptWord| {
            let at = (all.words).partition_point(|other| other.start < word.start - SAME);
            (all.words.get(at)).is_some_and(|other| other.start < word.start + SAME)
        };
        // A correction can join or split words, so a few may be gone.
        (all.duration - own.duration).abs() < SAME
            && all.words.len() > own.words.len()
            && own.words.iter().filter(|word| has(word)).count() * 2 > own.words.len()
    };
    let kept = std::fs::read_dir(dir.parent()?.join(".sources")).ok()?;
    let mut all = kept
        .flatten()
        .filter_map(|entry| Transcript::load(&entry.path().join("transcript.json")).ok())
        .find(is_whole)?;
    let after = all
        .words
        .partition_point(|word| word.start <= last.start + SAME);
    let before = all
        .words
        .partition_point(|word| word.start < first.start - SAME);
    all.words.splice(before..after, own.words.iter().cloned());
    all.asset.clone_from(&own.asset);
    all.provider.clone_from(&own.provider);
    Some(all)
}

/// What [`listen`] has to hear: the recordings VeeCut has not listened to. When it has listened to
/// all of them and heard no one, they get another chance.
fn todo<'p>(dir: &Path, project: &'p Project, saved: &[Transcript]) -> Vec<&'p Asset> {
    let speakers = speakers(project);
    let known = |asset: &&Asset| words_of(dir, project, asset, saved);
    let new: Vec<&Asset> = (speakers.iter().copied())
        .filter(|asset| known(asset).is_none())
        .collect();
    let speaks = |asset: &&Asset| known(asset).is_some_and(|t| !t.words.is_empty());
    if new.is_empty() && !speakers.iter().any(speaks) {
        return speakers;
    }
    new
}

/// Transcribes every recording heard in the edit and saves the words in its folder `dir`, where
/// captions, phrase cuts and speech search read them. Words already there are used again.
/// Recordings without speech are left out; it is an error when no one speaks at all.
pub fn listen(
    ws: &Workspace,
    dir: &Path,
    project: &Project,
    cancel: &generate::Stop,
    progress: &mut dyn FnMut(&str),
) -> Result<Vec<Transcript>> {
    let opts = transcribe_options(style_language(&Style::load(&ws.style_path())?))?;
    let paths = Transcript::paths(dir)?;
    let mut saved: Vec<Transcript> = (paths.iter())
        .filter_map(|path| Transcript::load(path).ok())
        .collect();
    for asset in todo(dir, project, &saved) {
        gate(cancel)?;
        let recording = Recording {
            file: &project.asset_path(dir, asset),
            duration: asset.duration,
            samples: &pcm(project, dir, &asset.id)?,
        };
        let words = match hear(ws, &recording, &asset.id, &opts, cancel, progress) {
            Ok(words) => {
                words.save(&transcript_path(dir, &asset.id))?;
                words
            }
            Err(error) if error.is::<NoSpeech>() => no_words(dir, asset)?,
            Err(error) => return Err(error),
        };
        saved.retain(|known| known.asset != asset.id);
        saved.push(words);
    }
    let mut heard: Vec<Transcript> = (speakers(project).into_iter())
        .filter_map(|asset| words_of(dir, project, asset, &saved))
        .collect();
    heard.retain(|words| !words.words.is_empty());
    if heard.is_empty() {
        bail!(NobodySpeaks);
    }
    Ok(heard)
}

/// Notes that VeeCut listened to a recording and nobody speaks in it, so that it does not listen
/// again each time somebody asks for the words.
pub(crate) fn no_words(dir: &Path, asset: &Asset) -> Result<Transcript> {
    let words = Transcript {
        asset: asset.id.clone(),
        provider: String::new(),
        language: None,
        duration: asset.duration,
        words: Vec::new(),
    };
    // `transcript.json` is for a recording with words.
    words.save(&dir.join(format!("transcript-{}.json", asset.id)))?;
    Ok(words)
}

/// Bytes [`listen`] would download first: the speech model, unless it is here, Groq listens, or
/// the recordings bring their own words.
pub(crate) fn listen_downloads(dir: &Path, project: &Project) -> Option<u64> {
    let saved = saved(dir).unwrap_or_default();
    let unknown =
        |asset: &Asset| sample::transcript(&project.asset_path(dir, asset), &asset.id).is_none();
    let mut todo = todo(dir, project, &saved).into_iter();
    todo.find(|asset| unknown(asset))?;
    crate::transcribe::download_size(&transcribe_options(None).ok()?)
}

fn saved(dir: &Path) -> Result<Vec<Transcript>> {
    let paths = Transcript::paths(dir)?;
    paths.iter().map(|path| Transcript::load(path)).collect()
}

/// The saved words the captions of an edit come from: those of every recording people hear in it.
/// When VeeCut has the words of none of them, those of the recording that was transcribed first,
/// which may play without its sound. Empty when VeeCut has not listened to this edit yet; see
/// [`unheard`].
pub fn heard(dir: &Path, project: &Project) -> Result<Vec<Transcript>> {
    Ok(known(dir, project)?.0)
}

/// [`heard`], and the ids of the recordings people hear that VeeCut has not listened to.
pub(crate) fn known(dir: &Path, project: &Project) -> Result<(Vec<Transcript>, Vec<String>)> {
    let saved = saved(dir)?;
    let (mut words, mut unknown) = (Vec::new(), Vec::new());
    for asset in speakers(project) {
        match words_of(dir, project, asset, &saved) {
            Some(heard) if !heard.words.is_empty() => words.push(heard),
            Some(_) => {}
            None => unknown.push(asset.id.clone()),
        }
    }
    if words.is_empty() {
        let first = saved.into_iter().next();
        words.extend(first.filter(|t| !t.words.is_empty() && project.asset(&t.asset).is_some()));
    }
    Ok((words, unknown))
}

/// Whether VeeCut has to [`listen`] before it can caption an edit: it has no words yet, or somebody
/// may speak in a recording it has not listened to.
pub fn unheard(dir: &Path, project: &Project) -> Result<bool> {
    let (words, unknown) = known(dir, project)?;
    Ok(words.is_empty() || !unknown.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(id: &str, role: AssetRole, has_audio: bool) -> Asset {
        Asset {
            id: id.into(),
            path: format!("{id}.mp4").into(),
            kind: AssetKind::Video,
            role,
            duration: 10.0,
            width: 1920,
            height: 1080,
            fps: 30.0,
            has_audio,
        }
    }

    fn clip(asset: &str, track: &str, src_in: f64) -> Op {
        serde_json::from_value(serde_json::json!({
            "op": "add_clip", "asset": asset, "track": track, "src_in": src_in,
            "duration": 2.0, "start": if track == "main" { None } else { Some(0.0) },
        }))
        .unwrap()
    }

    fn words(asset: &str, texts: &[&str]) -> Transcript {
        Transcript {
            asset: asset.into(),
            provider: "test".into(),
            language: None,
            duration: 10.0,
            words: texts
                .iter()
                .enumerate()
                .map(|(i, text)| TranscriptWord {
                    text: (*text).into(),
                    start: i as f64,
                    end: i as f64 + 0.9,
                    confidence: None,
                })
                .collect(),
        }
    }

    /// Two people and a silent cutaway on the main track, music under them.
    fn interview() -> Project {
        let mut project = Project::new("Interview", VideoKind::default(), Canvas::square());
        project.assets = vec![
            asset("ana", AssetRole::Source, true),
            asset("ben", AssetRole::Source, true),
            asset("view", AssetRole::Broll, false),
            asset("song", AssetRole::Music, true),
        ];
        let music = project.track_of_kind(TrackKind::Audio).unwrap();
        let music = project.tracks[music].id.clone();
        for op in [
            clip("ana", "main", 0.0),
            clip("ben", "main", 0.0),
            clip("view", "main", 0.0),
            clip("ana", "main", 2.0),
            clip("song", &music, 0.0),
        ] {
            ops::apply(&mut project, &op).unwrap();
        }
        project
    }

    #[test]
    fn people_on_the_main_track_come_before_a_voice_under_it() {
        let ids = |project: &Project| -> Vec<String> {
            speakers(project).iter().map(|a| a.id.clone()).collect()
        };
        let mut project = interview();
        assert_eq!(ids(&project), ["ana", "ben"]);
        // Nobody is heard on the main track, so the narration below it speaks.
        for item in &mut project.tracks[0].items {
            item.clip_mut().unwrap().muted = true;
        }
        assert!(ids(&project).is_empty(), "music is no voice");
        project
            .assets
            .push(asset("narrator", AssetRole::Voice, true));
        let audio = project.track_of_kind(TrackKind::Audio).unwrap();
        let track = project.tracks[audio].id.clone();
        ops::apply(&mut project, &clip("narrator", &track, 0.0)).unwrap();
        assert_eq!(ids(&project), ["narrator"]);
    }

    #[test]
    fn a_voice_over_keeps_its_captions_next_to_people_on_camera() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = interview();
        project.assets.push(asset("over", AssetRole::Voice, true));
        let audio = project.track_of_kind(TrackKind::Audio).unwrap();
        let track = project.tracks[audio].id.clone();
        ops::apply(&mut project, &clip("over", &track, 0.0)).unwrap();
        assert!(unheard(dir.path(), &project).unwrap());
        let spoken = Transcript {
            provider: format!("{}zonos/ximena", speak::PROVIDER),
            ..words("over", &["Typed"])
        };
        spoken
            .save(&dir.path().join("transcript-over.json"))
            .unwrap();
        // Its words are known, and those of the people are not.
        assert!(unheard(dir.path(), &project).unwrap());
        for person in ["ana", "ben"] {
            words(person, &["Said"])
                .save(&dir.path().join(format!("transcript-{person}.json")))
                .unwrap();
        }
        assert!(!unheard(dir.path(), &project).unwrap());
        let mut ids: Vec<String> = heard(dir.path(), &project)
            .unwrap()
            .into_iter()
            .map(|t| t.asset)
            .collect();
        ids.sort();
        assert_eq!(ids, ["ana", "ben", "over"]);
    }

    /// A clip of a recording has the words of its own stretch. The others are found again when it
    /// plays another part, and a correction stays.
    #[test]
    fn a_clip_that_plays_another_part_of_its_recording_has_the_words_of_it() {
        let folder = tempfile::tempdir().unwrap();
        let dir = folder.path().join("clip");
        let said = "one two three four five six seven eight nine ten";
        let said: Vec<&str> = said.split(' ').collect();
        let all = words("elsewhere", &said);
        let mut own = words("ana", &said);
        own.words = own.words[6..9].to_vec();
        own.words[1].text = "ATE".into();
        own.save(&dir.join("transcript.json")).unwrap();
        let mut project = Project::new("Clip", VideoKind::Clips, Canvas::vertical());
        project.assets = vec![asset("ana", AssetRole::Source, true)];
        ops::apply(&mut project, &clip("ana", "main", 6.5)).unwrap();
        let text = |project: &Project| -> Vec<String> {
            let heard = heard(&dir, project).unwrap();
            heard.iter().map(|t| t.text()).collect()
        };
        assert_eq!(text(&project), ["seven ATE nine"]);

        ops::apply(&mut project, &clip("ana", "main", 1.0)).unwrap();
        assert!(unheard(&dir, &project).unwrap(), "nobody kept those words");
        let kept = folder.path().join(".sources");
        all.save(&kept.join("abc/transcript.json")).unwrap();
        // Another recording, as long and with as many words.
        let mut other = all.clone();
        for word in &mut other.words {
            word.start += 0.3;
        }
        other.save(&kept.join("abd/transcript.json")).unwrap();
        assert!(!unheard(&dir, &project).unwrap());
        let found = "one two three four five six seven ATE nine ten";
        assert_eq!(text(&project), [found]);
        assert_eq!(whole(&dir, &own).unwrap().asset, "ana");
        // The whole recording has no more than itself.
        assert!(whole(&dir, &all).is_none());
        let pages = captions::build_all(&project, &heard(&dir, &project).unwrap());
        assert!(pages.iter().any(|page| page.start >= 2.0), "the new part");
    }

    #[test]
    fn captions_follow_everyone_who_speaks_in_timeline_order() {
        let project = interview();
        let pages = captions::build_all(
            &project,
            &[
                words("ana", &["One", "two", "three", "four"]),
                words("ben", &["Five", "six", "seven"]),
            ],
        );
        let said: Vec<&str> = pages
            .iter()
            .flat_map(|page| match &page.body {
                ItemBody::Caption(caption) => &caption.words[..],
                _ => &[],
            })
            .map(|word| word.text.as_str())
            .collect();
        assert_eq!(said, ["One", "two", "Five", "six", "three", "four"]);
        let mut ids: Vec<&str> = pages.iter().map(|page| page.id.as_str()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), pages.len());
        for pair in pages.windows(2) {
            assert!(pair[0].end() <= pair[1].start + 1e-9);
        }
        let mut project = project;
        let ops = captions::replacement_ops(&project, pages).unwrap();
        ops::apply_all(&mut project, &ops).unwrap();
        project.validate().unwrap();
    }

    #[test]
    fn saved_words_are_used_again_and_only_for_who_is_heard() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::init(dir.path()).unwrap();
        let project = interview();
        let (edit, _) = ws
            .create_project("interview", VideoKind::default(), Canvas::square())
            .unwrap();
        assert!(heard(&edit, &project).unwrap().is_empty());
        words("ana", &["One"])
            .save(&edit.join("transcript.json"))
            .unwrap();
        words("ben", &["Five"])
            .save(&edit.join("transcript-ben.json"))
            .unwrap();
        words("view", &["Unused"])
            .save(&edit.join("transcript-view.json"))
            .unwrap();
        // The media files do not exist, so listening again would fail.
        let mut said = Vec::new();
        let listened = listen(&ws, &edit, &project, &Default::default(), &mut |line| {
            said.push(line.to_owned());
        })
        .unwrap();
        assert!(said.is_empty(), "{said:?}");
        assert_eq!(listened, heard(&edit, &project).unwrap());
        assert_eq!(listened.len(), 2);

        let stop = generate::Stop::default();
        stop.stop();
        std::fs::write(edit.join("transcript-ben.json"), "{}").unwrap();
        let error = listen(&ws, &edit, &project, &stop, &mut |_| {}).unwrap_err();
        assert_eq!(error.to_string(), CANCELLED);
    }
}
