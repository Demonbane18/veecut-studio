//! Words for an edit made by hand: a transcript of every recording people hear in it.

use super::*;
use crate::project::Item;
use crate::transcribe::NoSpeech;

/// The recordings that carry the speech of `project`, in timeline order: clips with sound on the
/// main track or, when none is heard there, voices on the audio tracks (narration over
/// pictures). Music, ducked beds and sound effects do not count.
pub(crate) fn speakers(project: &Project) -> Vec<&Asset> {
    let main = voices_on(project, TrackKind::Main);
    if main.is_empty() {
        voices_on(project, TrackKind::Audio)
    } else {
        main
    }
}

/// The recordings heard on the tracks of one kind, without music and sound effects.
fn voices_on(project: &Project, kind: TrackKind) -> Vec<&Asset> {
    let mut found: Vec<&Asset> = Vec::new();
    let clips = project
        .tracks
        .iter()
        .filter(|track| track.kind == kind && !track.muted)
        .flat_map(|track| track.items.iter().filter_map(Item::clip))
        .filter(|clip| ops::speaks(project, clip));
    for asset in clips.filter_map(|clip| project.asset(&clip.asset)) {
        if !found.iter().any(|known| known.id == asset.id) {
            found.push(asset);
        }
    }
    found
}

/// Words VeeCut spoke itself. They count next to the people on the main track, whose sound would
/// otherwise be the only one with captions.
fn is_voice_over(words: &Transcript) -> bool {
    words.provider.starts_with(speak::PROVIDER)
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
    let mut heard = Vec::new();
    for asset in speakers(project) {
        let path = transcript_path(dir, &asset.id);
        if let Ok(saved) = Transcript::load(&path)
            && saved.asset == asset.id
        {
            heard.push(saved);
            continue;
        }
        gate(cancel)?;
        let recording = Recording {
            file: &project.asset_path(dir, asset),
            duration: asset.duration,
            samples: &pcm(project, dir, &asset.id)?,
        };
        match hear(ws, &recording, &asset.id, &opts, cancel, progress) {
            Ok(transcript) => {
                transcript.save(&path)?;
                heard.push(transcript);
            }
            Err(error) if error.is::<NoSpeech>() => {}
            Err(error) => return Err(error),
        }
    }
    let known = |heard: &[Transcript], asset: &Asset| heard.iter().any(|t| t.asset == asset.id);
    for asset in voices_on(project, TrackKind::Audio) {
        if !known(&heard, asset)
            && let Ok(words) = Transcript::load(&transcript_path(dir, &asset.id))
            && is_voice_over(&words)
        {
            heard.push(words);
        }
    }
    if heard.is_empty() {
        bail!("VeeCut heard no speech in this edit. Captions need a clip with someone talking.");
    }
    Ok(heard)
}

/// Bytes [`listen`] would download first: the speech model, unless it is here, Groq listens, or
/// the recordings bring their own words.
pub(crate) fn listen_downloads(dir: &Path, project: &Project) -> Option<u64> {
    let unknown = |asset: &&Asset| {
        !transcript_path(dir, &asset.id).is_file()
            && sample::transcript(&project.asset_path(dir, asset), &asset.id).is_none()
    };
    speakers(project).iter().find(|asset| unknown(asset))?;
    crate::transcribe::download_size(&transcribe_options(None).ok()?)
}

/// The saved words the captions of an edit come from: those of the recording that was
/// transcribed first, then those of the others heard on the timeline. Empty when VeeCut has not
/// listened to this edit yet; see [`unheard`].
pub fn heard(dir: &Path, project: &Project) -> Result<Vec<Transcript>> {
    let speakers = speakers(project);
    let under = voices_on(project, TrackKind::Audio);
    let main = dir.join("transcript.json");
    let mut words = Vec::new();
    for path in Transcript::paths(dir)? {
        let transcript = Transcript::load(&path)?;
        if (path == main && project.asset(&transcript.asset).is_some())
            || speakers.iter().any(|asset| asset.id == transcript.asset)
            || (is_voice_over(&transcript)
                && under.iter().any(|asset| asset.id == transcript.asset))
        {
            words.push(transcript);
        }
    }
    Ok(words)
}

/// Whether VeeCut has to [`listen`] before it can caption an edit: it has no words yet, or only
/// those of its own voice-overs while other people speak.
pub fn unheard(dir: &Path, project: &Project) -> Result<bool> {
    let saved = Transcript::paths(dir)?
        .iter()
        .map(|path| Transcript::load(path))
        .collect::<Result<Vec<_>>>()?;
    let missing = |asset: &&Asset| !saved.iter().any(|words| words.asset == asset.id);
    Ok(saved.is_empty()
        || (saved.iter().all(is_voice_over) && speakers(project).iter().any(missing)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::TranscriptWord;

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
