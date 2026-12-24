//! Which kind of video suits some files, and which part each plays in it. The engine gets this
//! function for `veecut edit`, under the same name and with the same arguments, and it looks at
//! the pictures too: once `veecut_engine::recipes::choose` is here, `give.rs` calls that and this
//! file goes.

use std::path::PathBuf;

use anyhow::Result;
use veecut_engine::{
    analyze, media,
    project::{AssetKind, VideoKind},
    recipes::{EditRequest, sample},
    workspace::Workspace,
};

/// Seconds of a file that are listened to, and the rate.
const LISTEN: f64 = 60.0;
const RATE: u32 = 16_000;
/// A talk in a wide picture that runs longer than this is no short.
const SHORT: f64 = 180.0;

struct Given {
    path: PathBuf,
    kind: AssetKind,
    duration: f64,
    tall: bool,
    talks: bool,
}

/// Gives each of `files` its part in `req`, and chooses the kind of video from them when `kind`
/// is `None`.
pub(super) fn choose(
    _ws: &Workspace,
    files: &[PathBuf],
    kind: Option<VideoKind>,
    req: &mut EditRequest,
    progress: &mut dyn FnMut(&str),
) -> Result<Vec<String>> {
    progress("Looking at the files");
    let mut given = Vec::new();
    for path in files {
        let info = media::probe(path)?;
        // One recording for a kind somebody chose has nothing to compare.
        let talks = if kind.is_some() && files.len() == 1 || sample::is_sample(path) {
            info.has_audio
        } else {
            info.has_audio && talks(&media::pcm_mono(path, RATE, Some((0.0, LISTEN)))?)
        };
        given.push(Given {
            path: path.clone(),
            kind: info.kind,
            duration: info.duration,
            tall: info.height > info.width,
            talks,
        });
    }
    req.kind = kind.unwrap_or_else(|| decide(&given));
    assign(req, given);
    Ok(Vec::new())
}

/// Speech pauses again and again, music hardly does.
fn talks(pcm: &[f32]) -> bool {
    let quiet = analyze::quiet_threshold(pcm, RATE);
    let pauses = analyze::silences(pcm, RATE, quiet, 0.12);
    let silent: f64 = pauses.iter().map(|(from, to)| to - from).sum();
    let seconds = pcm.len() as f64 / f64::from(RATE);
    let share = silent / seconds.max(1.0);
    (0.08..0.95).contains(&share)
}

fn decide(given: &[Given]) -> VideoKind {
    let videos = || given.iter().filter(|g| g.kind == AssetKind::Video);
    let sound = |talks| {
        let mut sounds = given.iter().filter(|g| g.kind == AssetKind::Audio);
        sounds.any(|g| g.talks == talks)
    };
    let talking = videos().filter(|g| g.talks).count();
    let shown = given.iter().filter(|g| g.kind != AssetKind::Audio).count();
    if sound(true) {
        return if talking > 0 {
            VideoKind::Podcast
        } else {
            VideoKind::Explainer
        };
    }
    // The sound of a clip from a trip can pass for speech, so a song decides over it.
    if talking == 0 || shown > 1 && sound(false) || talking * 2 < videos().count() {
        return VideoKind::Vlog;
    }
    let tall = videos().filter(|g| g.talks && g.tall).count() * 2 >= talking;
    let length: f64 = videos().filter(|g| g.talks).map(|g| g.duration).sum();
    if tall || length <= SHORT {
        VideoKind::TalkingHeadShort
    } else {
        VideoKind::TalkingHeadLong
    }
}

fn assign(req: &mut EditRequest, given: Vec<Given>) {
    let (mut sounds, seen): (Vec<_>, Vec<_>) =
        given.into_iter().partition(|g| g.kind == AssetKind::Audio);
    let mut take = |talks: bool| {
        let at = sounds.iter().position(|sound| sound.talks == talks)?;
        Some(sounds.remove(at).path)
    };
    match req.kind {
        VideoKind::Vlog | VideoKind::Promo | VideoKind::MusicVideo => {
            // An old recording of a song has pauses too.
            let song = req.music.take().or_else(|| take(false));
            req.music = song.or_else(|| take(true));
            req.sources.extend(seen.into_iter().map(|g| g.path));
        }
        VideoKind::Explainer => {
            if req.script.is_none() {
                let voice = req.voice.take().or_else(|| take(true));
                req.voice = voice.or_else(|| take(false));
            }
            req.music = req.music.take().or_else(|| take(false));
            req.sources.extend(seen.into_iter().map(|g| g.path));
        }
        kind => {
            if kind == VideoKind::Podcast {
                req.voice = req.voice.take().or_else(|| take(true));
            }
            req.music = req.music.take().or_else(|| take(false));
            // Videos in which nobody talks, and pictures, are cutaways.
            let video = |g: &Given| g.kind == AssetKind::Video;
            let anyone = seen.iter().any(|g| video(g) && g.talks);
            for file in seen {
                let talks = video(&file) && (file.talks || !anyone);
                let one = kind == VideoKind::Documentary && !req.sources.is_empty();
                if talks && !one && req.script.is_none() {
                    req.sources.push(file.path);
                } else {
                    req.broll.push(file.path);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn given(name: &str, kind: AssetKind, talks: bool, duration: f64) -> Given {
        Given {
            path: name.into(),
            kind,
            duration,
            tall: name.starts_with("tall"),
            talks,
        }
    }

    #[test]
    fn files_get_a_kind_and_each_its_part() {
        use AssetKind::{Audio, Image, Video};
        let talk = |name, seconds| given(name, Video, true, seconds);
        let song = || given("song.mp3", Audio, false, 90.0);
        let voice = || given("voice.m4a", Audio, true, 40.0);
        let clip = |name| given(name, Video, false, 8.0);
        for (files, kind) in [
            (vec![talk("a.mp4", 60.0)], VideoKind::TalkingHeadShort),
            (vec![talk("a.mp4", 600.0)], VideoKind::TalkingHeadLong),
            (vec![talk("tall.mp4", 600.0)], VideoKind::TalkingHeadShort),
            (vec![talk("a.mp4", 60.0), voice()], VideoKind::Podcast),
            (vec![clip("a.mp4"), voice()], VideoKind::Explainer),
            (vec![voice()], VideoKind::Explainer),
            (
                vec![clip("a.mp4"), talk("sea.mp4", 9.0), song()],
                VideoKind::Vlog,
            ),
            (
                vec![given("a.jpg", Image, false, 0.0), song()],
                VideoKind::Vlog,
            ),
        ] {
            assert_eq!(decide(&files), kind, "{:?}", files[0].path);
        }

        let files = || {
            let picture = given("cat.jpg", Image, false, 0.0);
            vec![
                talk("intro.mp4", 60.0),
                clip("walk.mp4"),
                picture,
                song(),
                voice(),
            ]
        };
        let part = |kind, script: Option<&str>| {
            let mut req = EditRequest::new(kind);
            req.script = script.map(veecut_engine::speak::Speak::new);
            assign(&mut req, files());
            req
        };
        let short = part(VideoKind::TalkingHeadShort, None);
        assert_eq!(short.sources, [PathBuf::from("intro.mp4")]);
        assert_eq!(short.broll.len(), 2);
        assert_eq!(short.music, Some("song.mp3".into()));
        assert_eq!(part(VideoKind::Vlog, None).sources.len(), 3);
        assert_eq!(
            part(VideoKind::Explainer, None).voice,
            Some("voice.m4a".into())
        );
        // VeeCut speaks a script itself, over what was given as pictures.
        let film = part(VideoKind::Documentary, Some("Once upon a time."));
        assert!(film.sources.is_empty() && film.voice.is_none());
        assert_eq!(film.broll.len(), 3);
        assert_eq!(part(VideoKind::Explainer, Some("Hello.")).voice, None);
    }
}
