//! Which kind of video suits the files somebody hands over, which part each file plays in it, and
//! what is still missing before the edit can start.

use std::fmt;

use super::*;
use crate::analyze::Shows;
use crate::fix::{Fix, Stuck};
use crate::speak::Speak;

/// Seconds of a file that are listened to when it is not clear who talks in it.
const LISTEN: f64 = 90.0;
/// Most videos somebody looks at. In a big folder they are picked evenly.
const LOOKS: usize = 8;
/// A talk in a wide picture that runs longer than this is no short.
const SHORT: f64 = 180.0;

/// One of the files handed over.
#[derive(Clone, Debug)]
struct Given {
    path: PathBuf,
    kind: AssetKind,
    duration: f64,
    tall: bool,
    /// Someone talks in it, as far as its sound tells.
    talks: bool,
    /// What a video shows. `None` when nobody looked.
    shows: Option<Shows>,
}

impl Given {
    fn name(&self) -> String {
        file_name(&self.path)
    }
}

pub(super) fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// The videos, pictures, sounds and texts in a folder, by name. With `deeper` also those in the
/// folders right inside it, where people keep the pictures of a story.
pub fn folder(dir: &Path, deeper: bool) -> Result<Vec<PathBuf>> {
    let (mut files, mut folders) = (Vec::new(), Vec::new());
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if file_name(&path).starts_with('.') {
            continue;
        }
        if path.is_dir() {
            folders.push(path);
        } else if is_text(&path) || media::kind_by_name(&path).is_some() {
            files.push(path);
        }
    }
    files.sort();
    if deeper {
        folders.sort();
        for inside in folders {
            // One without anything in it, or that is closed, says nothing about the others.
            files.extend(folder(&inside, false).unwrap_or_default());
        }
    }
    if files.is_empty() {
        bail!(
            "{} has no videos, pictures or sounds in it.",
            file_name(dir)
        );
    }
    Ok(files)
}

/// The files right in the inbox, with those of the one folder in it that has the footage when they
/// are only a song or a text. Of several folders with footage nobody knows which one is meant.
fn in_inbox(inbox: &Path) -> Result<Vec<PathBuf>> {
    let here = folder(inbox, false);
    let shows = |file: &&PathBuf| {
        let kind = media::kind_by_name(file);
        matches!(kind, Some(AssetKind::Video | AssetKind::Image))
    };
    if here
        .as_ref()
        .is_ok_and(|here| here.iter().any(|file| shows(&file)))
    {
        return here;
    }
    let deeper = folder(inbox, true)?;
    let mut folders: Vec<_> = deeper
        .iter()
        .filter(shows)
        .map(|file| file.parent())
        .collect();
    folders.dedup();
    if folders.len() == 1 { Ok(deeper) } else { here }
}

fn is_text(path: &Path) -> bool {
    let extension = path.extension().unwrap_or_default();
    extension.eq_ignore_ascii_case("txt") || is_lyrics(path)
}

fn is_lyrics(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("lrc"))
}

/// The text a voice is to read, when nobody talks yet: the only thing there is, or one that is
/// called a script. Other texts beside footage are its lines.
fn script(given: &[Given], texts: &[PathBuf]) -> Option<usize> {
    let called = |text: &Path| {
        let name = file_name(text).to_lowercase();
        ["script", "iskrip", "narration", "voiceover", "voice-over"]
            .iter()
            .any(|word| name.contains(word))
    };
    if given.iter().any(|file| file.talks) {
        return None;
    }
    let alone = given.is_empty() && texts.len() == 1;
    let words = |text: &PathBuf| !is_lyrics(text) && (alone || called(text));
    texts.iter().position(words)
}

/// Gives each of `files` its part in `req`, and chooses the kind of video from them when `kind`
/// is `None`. A folder stands for the videos, pictures, sounds and texts in it. Returns what a
/// person should know about that, a line each.
pub fn choose(
    ws: &Workspace,
    files: &[PathBuf],
    kind: Option<VideoKind>,
    req: &mut EditRequest,
    progress: &mut dyn FnMut(&str),
) -> Result<Vec<String>> {
    let mut all = Vec::new();
    for file in files {
        if file.is_dir() {
            // Each folder in the inbox is a video of its own.
            all.extend(match () {
                () if **file == *ws.inbox() => in_inbox(file)?,
                () => folder(file, **file != *ws.root)?,
            });
        } else {
            all.push(file.clone());
        }
    }
    if let [dir] = files
        && dir.is_dir()
        && **dir != *ws.inbox()
        && **dir != *ws.root
    {
        req.name = req.name.take().or_else(|| named::chosen_name(dir));
    }
    let (mut texts, mut media): (Vec<_>, Vec<_>) = all.into_iter().partition(|file| is_text(file));
    // Nobody named the ones in a folder, and one can be a link to anything.
    for text in &texts {
        ws.check_words(text)?;
    }
    if files.is_empty() && kind.is_none() {
        media.extend(ws.newest_inbox_video());
    }
    // One recording for a kind somebody chose has nothing to compare.
    let clear = kind.is_some() && media.len() == 1;
    if !clear && !media.is_empty() {
        progress("Looking at the files");
    }
    let mut given = Vec::new();
    for path in media {
        let info = media::probe(&path)?;
        let listen = info.has_audio && !clear;
        let heard = listen
            .then(|| media::pcm_mono(&path, SAMPLE_RATE, Some((0.0, LISTEN))))
            .transpose()?;
        given.push(Given {
            path,
            kind: info.kind,
            duration: info.duration,
            tall: info.height > info.width,
            talks: heard.map_or(info.has_audio, |pcm| {
                analyze::sounds_like_speech(&pcm, SAMPLE_RATE)
            }),
            shows: None,
        });
    }
    let mut lines = Vec::new();
    let speaks = |kind| matches!(kind, VideoKind::Explainer | VideoKind::Documentary);
    let mut kind = kind;
    if kind.is_none_or(speaks)
        && req.script.is_none()
        && req.voice.is_none()
        && let Some(at) = script(&given, &texts)
    {
        let text = texts.remove(at);
        req.script = Some(Speak::new(crate::workspace::read_words(&text)?));
        if kind.is_none() {
            kind = Some(VideoKind::Explainer);
            lines.push(format!(
                "Chose explainer: a voice reads {}. `veecut voices` has more of them, for --script FILE --voice NAME",
                file_name(&text)
            ));
        }
    }
    req.kind = match kind {
        Some(kind) => kind,
        // Nothing to go by. The check before the edit asks for a recording.
        None if given.is_empty() && texts.is_empty() => VideoKind::default(),
        None => {
            look(&mut given)?;
            let wide = Style::load(&ws.style_path())?.format == Format::Horizontal;
            let (kind, because) = decide(&given, &texts, wide, same_talk(&given)?);
            lines.push(format!(
                "Chose {}: {because}. For something else add --kind, for example `--kind {}`",
                kind.slug(),
                alternative(kind).slug()
            ));
            kind
        }
    };
    let unused = assign(req, given, texts)?;
    if !unused.is_empty() {
        lines.push(format!("Not used: {}", unused.join(", ")));
    }
    Ok(lines)
}

/// Looks at the videos, or at some of many.
fn look(given: &mut [Given]) -> Result<()> {
    let videos = given.iter().filter(|g| g.kind == AssetKind::Video).count();
    let every = videos.div_ceil(LOOKS).max(1);
    for video in (given.iter_mut().filter(|g| g.kind == AssetKind::Video)).step_by(every) {
        let sample = sample::is_sample(&video.path);
        video.shows = Some(if sample {
            Shows::Person
        } else {
            analyze::shows(&video.path, video.duration)?
        });
    }
    Ok(())
}

/// Whether the talking videos are cameras that recorded the same talk.
fn same_talk(given: &[Given]) -> Result<bool> {
    let talks: Vec<&Given> = given
        .iter()
        .filter(|g| g.kind == AssetKind::Video && g.talks)
        .collect();
    let [first, others @ ..] = &talks[..] else {
        return Ok(false);
    };
    if others.is_empty() || talks.len() > speech::CAMERAS {
        return Ok(false);
    }
    let sound = |g: &Given| media::pcm_mono(&g.path, SAMPLE_RATE, Some((0.0, 70.0)));
    let reference = sound(first)?;
    for other in others {
        if !speech::in_sync(&reference, &sound(other)?) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The kind of video these files are for, and why.
fn decide(given: &[Given], texts: &[PathBuf], wide: bool, same_talk: bool) -> (VideoKind, String) {
    let of = |kind| given.iter().filter(move |g| g.kind == kind);
    let videos = of(AssetKind::Video).count();
    let pictures = of(AssetKind::Image).count();
    let voice = of(AssetKind::Audio).find(|g| g.talks);
    let song = of(AssetKind::Audio).find(|g| !g.talks);
    let talks: Vec<&Given> = of(AssetKind::Video)
        .filter(|g| g.talks && (videos == 1 || g.shows != Some(Shows::Other)))
        .collect();
    let screens = of(AssetKind::Video)
        .filter(|g| g.shows == Some(Shows::Screen))
        .count();
    let footage = match (videos, pictures) {
        (0, 0) => "no pictures yet".to_owned(),
        (0, n) => count(n, "picture"),
        (n, 0) => count(n, "clip"),
        (n, m) => format!("{} and {}", count(n, "clip"), count(m, "picture")),
    };
    if texts.iter().any(|text| is_lyrics(text)) {
        return (
            VideoKind::MusicVideo,
            "there are lyrics with their times".into(),
        );
    }
    if let Some(voice) = voice {
        return if talks.is_empty() {
            let name = voice.name();
            (
                VideoKind::Explainer,
                format!("{name} is a narration, with {footage}"),
            )
        } else {
            let why = format!("{} has a microphone recording of its own", talks[0].name());
            (VideoKind::Podcast, why)
        };
    }
    if same_talk {
        let why = format!(
            "{} recorded the same talk",
            count(talks.len().max(2), "camera")
        );
        return (VideoKind::Podcast, why);
    }
    if !talks.is_empty() && talks.len() * 2 >= videos {
        let who = if let [one] = talks[..] {
            one.name()
        } else {
            count(talks.len(), "recording")
        };
        let show = if talks.len() == 1 { "shows" } else { "show" };
        if screens * 2 >= videos {
            return (VideoKind::Tutorial, format!("{who} {show} a screen"));
        }
        let tall = talks.iter().filter(|g| g.tall).count() * 2 >= talks.len();
        let long = talks.iter().map(|g| g.duration).sum::<f64>() > SHORT;
        let shape = match (tall, long) {
            (true, _) => "a tall picture",
            (false, true) => "a wide picture, for over three minutes",
            (false, false) => "a wide picture",
        };
        let kind = if tall || !(wide || long) {
            VideoKind::TalkingHeadShort
        } else {
            VideoKind::TalkingHeadLong
        };
        return (kind, format!("{who} {show} someone talking in {shape}"));
    }
    if videos > 0 && screens == videos {
        return (
            VideoKind::Explainer,
            "it shows a screen, and nobody talks".into(),
        );
    }
    match song {
        Some(song) if texts.is_empty() => (
            VideoKind::Vlog,
            format!("{footage} and the song {}", song.name()),
        ),
        Some(song) => (
            VideoKind::Promo,
            format!("{footage}, lines of text and the song {}", song.name()),
        ),
        None => (VideoKind::Vlog, format!("{footage} in which nobody talks")),
    }
}

/// Another kind that the same files could be for.
fn alternative(kind: VideoKind) -> VideoKind {
    match kind {
        VideoKind::TalkingHeadShort => VideoKind::TalkingHeadLong,
        VideoKind::Vlog => VideoKind::Promo,
        VideoKind::Promo | VideoKind::MusicVideo => VideoKind::Vlog,
        _ => VideoKind::TalkingHeadShort,
    }
}

/// Gives each file its part in an edit of `req.kind`. Returns the names of those without one.
fn assign(req: &mut EditRequest, given: Vec<Given>, texts: Vec<PathBuf>) -> Result<Vec<String>> {
    let (mut sounds, seen): (Vec<_>, Vec<_>) =
        given.into_iter().partition(|g| g.kind == AssetKind::Audio);
    let mut take = |talks: bool| {
        let at = sounds.iter().position(|sound| sound.talks == talks)?;
        Some(sounds.remove(at).path)
    };
    let mut texts = texts;
    match req.kind {
        VideoKind::Vlog | VideoKind::Promo | VideoKind::MusicVideo => {
            // An old recording of a song has pauses too.
            req.music = req
                .music
                .take()
                .or_else(|| take(false))
                .or_else(|| take(true));
            req.sources.extend(seen.into_iter().map(|g| g.path));
            if req.kind != VideoKind::Vlog && req.copy.is_none() {
                texts.sort_by_key(|text| !is_lyrics(text));
                if !texts.is_empty() {
                    let text = texts.remove(0);
                    req.copy = Some(crate::workspace::read_words(&text)?);
                }
            }
        }
        VideoKind::Explainer => {
            if req.script.is_none() {
                req.voice = req
                    .voice
                    .take()
                    .or_else(|| take(true))
                    .or_else(|| take(false));
            }
            req.music = req.music.take().or_else(|| take(false));
            req.sources.extend(seen.into_iter().map(|g| g.path));
        }
        VideoKind::Podcast => {
            req.voice = req.voice.take().or_else(|| take(true));
            req.music = req.music.take().or_else(|| take(false));
            let (cameras, pictures): (Vec<_>, Vec<_>) =
                seen.into_iter().partition(|g| g.kind == AssetKind::Video);
            req.sources.extend(cameras.into_iter().map(|g| g.path));
            req.broll.extend(pictures.into_iter().map(|g| g.path));
        }
        VideoKind::TalkingHeadShort
        | VideoKind::TalkingHeadLong
        | VideoKind::Tutorial
        | VideoKind::Clips
        | VideoKind::Documentary => {
            req.voice = req.voice.take().or_else(|| take(true));
            req.music = req.music.take().or_else(|| take(false));
            // Videos in which nobody talks, and pictures, are cutaways.
            let videos = || seen.iter().filter(|g| g.kind == AssetKind::Video);
            let anyone = videos().any(|g| g.talks);
            let tall = videos()
                .find(|g| g.talks || !anyone)
                .is_some_and(|g| g.tall);
            if req.kind == VideoKind::Tutorial && tall && req.canvas.is_none() {
                req.canvas = Some(Canvas::vertical());
            }
            for file in seen {
                let talks = file.kind == AssetKind::Video && (file.talks || !anyone);
                let one = req.kind == VideoKind::Documentary && !req.sources.is_empty();
                if talks && !one {
                    req.sources.push(file.path);
                } else {
                    req.broll.push(file.path);
                }
            }
        }
    }
    let unused = sounds.into_iter().map(|g| g.path).chain(texts);
    Ok(unused.map(|path| file_name(&path)).collect())
}

/// Something an edit cannot start without.
#[derive(Clone, Debug, PartialEq)]
pub struct Need {
    /// What it is, and the ways to give it.
    pub what: &'static str,
    /// Command line arguments that give it.
    pub give: Vec<String>,
    /// They name files that are there, not made-up ones.
    pub found: bool,
}

/// Everything an edit still needs before it can start.
#[derive(Debug)]
pub struct Missing {
    pub kind: VideoKind,
    pub needs: Vec<Need>,
}

impl fmt::Display for Missing {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "This video still needs:")?;
        for need in &self.needs {
            write!(f, "\n- {}", need.what)?;
        }
        Ok(())
    }
}

impl std::error::Error for Missing {}

/// Refuses an edit that cannot start, or that would leave out something it was given, before any
/// work is done.
pub(super) fn check(ws: &Workspace, req: &EditRequest) -> Result<()> {
    let kind_of = |path: &PathBuf| media::kind_by_name(path).unwrap_or(AssetKind::Video);
    let given = || req.sources.iter().chain(&req.broll);
    let sound = req
        .sources
        .iter()
        .any(|path| kind_of(path) == AssetKind::Audio);
    let footage = given().any(|path| kind_of(path) != AssetKind::Audio);
    let mut needs = Vec::new();
    match req.kind {
        VideoKind::Vlog | VideoKind::Promo | VideoKind::MusicVideo => {
            // VeeCut makes the music of a vlog and a promo itself. A music video is about a song.
            let own = || first_audio(&ws.root.join("my-sounds/music")).is_some();
            let song = req.music.is_some() || req.bed.is_some() || sound;
            if req.kind == VideoKind::MusicVideo && !song && !own() {
                needs.push(need(ws, req, Wants::Song));
            }
            let made = req.kind == VideoKind::MusicVideo && req.picture_style.is_some();
            if !footage && req.kind != VideoKind::Promo && !made {
                needs.push(need(ws, req, Wants::Footage));
            }
            let empty = req.copy.as_deref().unwrap_or("").trim().is_empty();
            if req.kind == VideoKind::Promo && empty {
                needs.push(need(ws, req, Wants::Copy));
            }
        }
        VideoKind::Explainer => {
            let spoken = req.sources.iter().any(|path| {
                kind_of(path) == AssetKind::Video && media::probe(path).is_ok_and(|i| i.has_audio)
            });
            if req.voice.is_none() && !sound && !spoken {
                needs.push(need(ws, req, Wants::Narration));
            }
        }
        VideoKind::Documentary
            if req.broll.is_empty() && !req.find && req.picture_style.is_none() =>
        {
            needs.push(need(ws, req, Wants::Pictures));
        }
        _ => {}
    }
    let talks = !matches!(
        req.kind,
        VideoKind::Vlog | VideoKind::Promo | VideoKind::MusicVideo | VideoKind::Explainer
    );
    if talks && req.sources.is_empty() && ws.newest_inbox_video().is_none() {
        needs.insert(0, need(ws, req, Wants::Recording));
    }
    if !needs.is_empty() {
        let kind = req.kind;
        return Err(Missing { kind, needs }.into());
    }
    if talks && req.kind != VideoKind::Podcast && req.voice.is_some() {
        bail!(Stuck::new(
            "This kind of video uses the sound of the recording itself. A podcast can take a separate microphone.",
            Fix::Podcast
        ));
    }
    if req.kind == VideoKind::Clips && req.sources.len() > 1 {
        let files = req.sources.iter();
        let files = files
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        bail!(Stuck::new(
            "Clips come from one recording at a time.",
            Fix::OneByOne { files }
        ));
    }
    if req.kind == VideoKind::Podcast && req.sources.len() > speech::CAMERAS {
        bail!(
            "A podcast takes up to {} cameras, and these are {}. Leave some out, or give them as pictures to show in between.",
            speech::CAMERAS,
            req.sources.len()
        );
    }
    Ok(())
}

/// An argument for the shell of this system, which takes it as it is: a file name or a spoken word
/// can come from somebody else, and nothing in it may run when a person pastes the command.
pub fn quoted(argument: &str) -> String {
    quoted_for(argument, cfg!(windows))
}

/// [`quoted`] for a path. One that starts with a dash is no option.
pub fn quoted_path(path: &Path) -> String {
    let path = path.to_string_lossy();
    match path.starts_with('-') {
        true => quoted(&format!("./{path}")),
        false => quoted(&path),
    }
}

fn quoted_for(argument: &str, windows: bool) -> String {
    let plain = |c: char| c.is_alphanumeric() || "-_./:=,+@%".contains(c);
    if !argument.is_empty() && argument.chars().all(plain) {
        return argument.into();
    }
    let quote = if windows { '"' } else { '\'' };
    let mut out = String::from(quote);
    let mut chars = argument.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            // PowerShell runs what follows `$` or a backquote inside quotes, and a curly quote
            // ends them; a backquote before stops that. From cmd such a file is not found.
            '"' if windows => out.push_str("\"\""),
            '$' | '`' | '“' | '”' | '„' if windows => out.extend(['`', c]),
            '\'' if !windows => out.push_str(r"'\''"),
            // Inside quotes this one would hide what follows from fish.
            '\\' if !windows && matches!(chars.peek(), None | Some('\'' | '\\')) => {
                out.push_str(r"'\\'");
            }
            _ => out.push(c),
        }
    }
    out.push(quote);
    out
}

#[derive(Clone, Copy, PartialEq)]
enum Wants {
    Recording,
    Song,
    Footage,
    Copy,
    Narration,
    Pictures,
}

/// The folder all of these files are in, when they are too many to name.
fn same_folder<'a>(files: &[&'a PathBuf]) -> Option<&'a Path> {
    let folder = files.first()?.parent()?;
    let same = files.iter().all(|file| file.parent() == Some(folder));
    (files.len() > 6 && same).then_some(folder)
}

/// How to give what is missing: with files that wait in the inbox when there are some.
fn need(ws: &Workspace, req: &EditRequest, wants: Wants) -> Need {
    let used: Vec<&PathBuf> = (req.sources.iter().chain(&req.broll))
        .chain(&req.music)
        .chain(&req.voice)
        .collect();
    let waiting = ws.waiting().unwrap_or_default();
    let free = |kind: AssetKind| {
        let fits = move |path: &&PathBuf| media::kind_by_name(path) == Some(kind);
        waiting
            .iter()
            .filter(fits)
            .filter(|path| !used.contains(path))
    };
    let sound = |talks: bool| {
        let heard = |path: &&PathBuf| {
            media::pcm_mono(path, SAMPLE_RATE, Some((0.0, LISTEN)))
                .is_ok_and(|pcm| analyze::sounds_like_speech(&pcm, SAMPLE_RATE) == talks)
        };
        free(AssetKind::Audio).find(heard)
    };
    let shown = |path: &PathBuf| {
        let inside = path.strip_prefix(&ws.root).unwrap_or(path);
        inside.to_string_lossy().replace('\\', "/")
    };
    let seen = || free(AssetKind::Video).chain(free(AssetKind::Image));
    let (what, flag, files, made_up): (_, _, Vec<String>, &[&str]) = match wants {
        Wants::Recording => (
            "a recording of someone talking",
            None,
            Vec::new(),
            &["talk.mp4"],
        ),
        Wants::Song => (
            "music, which it is cut to",
            Some("--music"),
            sound(false).map(shown).into_iter().collect(),
            &["song.mp3"],
        ),
        Wants::Footage => (
            "videos or pictures",
            None,
            match same_folder(&seen().collect::<Vec<_>>()).filter(|folder| **folder != *ws.inbox())
            {
                Some(folder) => vec![shown(&folder.to_path_buf())],
                None => seen().map(shown).collect(),
            },
            &["clip1.mp4", "clip2.mp4"],
        ),
        Wants::Copy => (
            "the lines it shows",
            Some("--copy"),
            Vec::new(),
            &["Line one\\nLine two"],
        ),
        Wants::Narration => (
            "a narration, or a video in which someone talks",
            Some("--voice"),
            sound(true).map(shown).into_iter().collect(),
            &["narration.m4a"],
        ),
        Wants::Pictures => (
            "pictures for what is said, your own or free ones",
            Some("--broll"),
            seen().map(shown).collect(),
            &[],
        ),
    };
    let found = !files.is_empty();
    let mut give: Vec<String> = flag.map(str::to_owned).into_iter().collect();
    if found {
        give.extend(files);
    } else if wants == Wants::Pictures {
        // Works as it is.
        give = vec!["--find".into()];
    } else {
        give.extend(made_up.iter().map(|&name| name.to_owned()));
    }
    Need {
        what,
        give,
        found: found || wants == Wants::Pictures,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn given(name: &str, shows: Option<Shows>, talks: bool) -> Given {
        let path = PathBuf::from(name);
        Given {
            kind: media::kind_by_name(&path).unwrap(),
            path,
            duration: 60.0,
            tall: name.contains("tall"),
            talks,
            shows,
        }
    }

    #[test]
    fn the_files_say_what_kind_of_video_they_are_for() {
        use Shows::{Other, Person, Screen};
        let person = |name: &str| given(name, Some(Person), true);
        let screen = |name: &str| given(name, Some(Screen), true);
        let clip = |name: &str| given(name, Some(Other), false);
        let picture = |name: &str| given(name, None, false);
        let song = || given("song.mp3", None, false);
        let voice = || given("voice.m4a", None, true);
        let long = Given {
            duration: 600.0,
            ..person("talk.mp4")
        };
        let cases: Vec<(Vec<Given>, &[&str], VideoKind, &str)> = vec![
            (
                vec![screen("a.mp4")],
                &[],
                VideoKind::Tutorial,
                "a.mp4 shows a screen",
            ),
            (
                vec![person("tall.mp4")],
                &[],
                VideoKind::TalkingHeadShort,
                "a tall picture",
            ),
            (
                vec![person("a.mp4")],
                &[],
                VideoKind::TalkingHeadShort,
                "a wide picture",
            ),
            (
                vec![long.clone()],
                &[],
                VideoKind::TalkingHeadLong,
                "over three minutes",
            ),
            // Turned away from the camera, but talking.
            (
                vec![given("a.mp4", Some(Other), true)],
                &[],
                VideoKind::TalkingHeadShort,
                "talking",
            ),
            (
                vec![person("a.mp4"), person("b.mp4"), picture("p.jpg")],
                &[],
                VideoKind::TalkingHeadShort,
                "2 recordings show someone talking",
            ),
            (
                vec![person("a.mp4"), voice()],
                &[],
                VideoKind::Podcast,
                "microphone",
            ),
            (
                vec![picture("a.jpg"), picture("b.jpg"), voice()],
                &[],
                VideoKind::Explainer,
                "narration",
            ),
            (
                vec![clip("a.mp4"), voice(), song()],
                &[],
                VideoKind::Explainer,
                "voice.m4a",
            ),
            (
                vec![given("a.mp4", Some(Screen), false)],
                &[],
                VideoKind::Explainer,
                "nobody talks",
            ),
            (
                vec![clip("a.mp4"), clip("b.mp4"), person("c.mp4"), song()],
                &[],
                VideoKind::Vlog,
                "3 clips and the song song.mp3",
            ),
            (
                vec![clip("a.mp4"), song()],
                &["copy.txt"],
                VideoKind::Promo,
                "lines of text",
            ),
            (
                vec![clip("a.mp4"), song()],
                &["song.lrc"],
                VideoKind::MusicVideo,
                "lyrics",
            ),
            (
                vec![clip("a.mp4"), clip("b.mp4")],
                &[],
                VideoKind::Vlog,
                "2 clips in which nobody",
            ),
        ];
        for (files, texts, kind, because) in cases {
            let texts: Vec<PathBuf> = texts.iter().map(PathBuf::from).collect();
            let (chosen, why) = decide(&files, &texts, false, false);
            assert_eq!(chosen, kind, "{why}");
            assert!(why.contains(because), "{why:?} does not say {because:?}");
        }
        let cameras = [person("a.mp4"), person("b.mp4")];
        assert_eq!(decide(&cameras, &[], false, true).0, VideoKind::Podcast);
        // A style made for wide videos keeps a wide talk wide, not a tall one.
        assert_eq!(
            decide(&cameras[..1], &[], true, false).0,
            VideoKind::TalkingHeadLong
        );
        assert_eq!(
            decide(&[person("tall.mp4")], &[], true, false).0,
            VideoKind::TalkingHeadShort
        );
    }

    #[test]
    fn a_text_is_read_aloud_when_nobody_talks() {
        let text = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
        let (photo, walk) = (given("a.jpg", None, false), given("walk.mp4", None, false));
        assert_eq!(script(&[], &text(&["coffee.txt"])), Some(0));
        let story = [photo.clone(), walk.clone()];
        assert_eq!(script(&story, &text(&["a.txt", "my_Script.txt"])), Some(1));
        // Beside footage, words that are not called a script are its lines, and lyrics are sung.
        assert_eq!(script(&story, &text(&["notes.txt"])), None);
        assert_eq!(script(&[], &text(&["song.lrc"])), None);
        assert_eq!(script(&[], &text(&["one.txt", "two.txt"])), None);
        // Whoever recorded it said it already.
        let talk = [given("me.mp4", None, true)];
        assert_eq!(script(&talk, &text(&["script.txt"])), None);
    }

    #[test]
    fn a_script_has_a_voice_and_the_song_beside_it_is_its_music() {
        let mut req = EditRequest::new(VideoKind::Explainer);
        req.script = Some(Speak::new("Hello there."));
        let files = vec![given("song.mp3", None, false), given("a.jpg", None, false)];
        assert!(assign(&mut req, files, Vec::new()).unwrap().is_empty());
        assert_eq!((req.voice, req.music), (None, Some("song.mp3".into())));
    }

    #[test]
    fn every_file_gets_its_part() {
        let files = || {
            vec![
                given("intro.mp4", None, true),
                given("walk.mp4", None, false),
                given("more.mp4", None, true),
                given("cat.jpg", None, false),
                given("song.mp3", None, false),
                given("mic.wav", None, true),
            ]
        };
        let names = |paths: &[PathBuf]| paths.iter().map(|p| file_name(p)).collect::<Vec<_>>();
        let assigned = |kind| {
            let mut req = EditRequest::new(kind);
            let unused = assign(&mut req, files(), vec!["notes.txt".into()]).unwrap();
            assert_eq!(unused, ["notes.txt"]);
            assert_eq!(req.music, Some("song.mp3".into()));
            req
        };
        let talk = assigned(VideoKind::TalkingHeadShort);
        assert_eq!(names(&talk.sources), ["intro.mp4", "more.mp4"]);
        assert_eq!(names(&talk.broll), ["walk.mp4", "cat.jpg"]);
        let documentary = assigned(VideoKind::Documentary);
        assert_eq!(names(&documentary.sources), ["intro.mp4"]);
        assert_eq!(
            names(&documentary.broll),
            ["walk.mp4", "more.mp4", "cat.jpg"]
        );
        let podcast = assigned(VideoKind::Podcast);
        assert_eq!(
            names(&podcast.sources),
            ["intro.mp4", "walk.mp4", "more.mp4"]
        );
        assert_eq!(podcast.voice, Some("mic.wav".into()));
        let explainer = assigned(VideoKind::Explainer);
        assert_eq!(explainer.voice, Some("mic.wav".into()));
        assert_eq!(explainer.sources.len(), 4);
        // What somebody gave by name stays, and the file without a part is named.
        let mut vlog = EditRequest::new(VideoKind::Vlog);
        vlog.music = Some("mine.mp3".into());
        let unused = assign(&mut vlog, files(), Vec::new()).unwrap();
        assert_eq!(vlog.music, Some("mine.mp3".into()));
        assert_eq!((unused.len(), vlog.sources.len()), (2, 4));
        // The shape of the screen is the shape of the tutorial.
        for (name, tall) in [("tall-phone.mp4", true), ("desk.mp4", false)] {
            let mut tutorial = EditRequest::new(VideoKind::Tutorial);
            assign(&mut tutorial, vec![given(name, None, true)], Vec::new()).unwrap();
            assert_eq!(tutorial.canvas.is_some(), tall);
        }
    }

    #[test]
    fn nothing_in_a_file_name_runs_when_its_command_is_pasted() {
        let names = [
            "take $(echo ran).mp4",
            "take `echo ran`.mp4",
            "Mia's \"last\" take\\.mp4",
            "a;b&c|d>e!f\ng*?[~].mp4",
            r"a\' ; echo ran ; 'b\\c\",
            "",
        ];
        #[cfg(unix)]
        for name in names {
            let line = format!("printf %s {}", quoted(name));
            let shell = std::process::Command::new("sh")
                .args(["-c", &line])
                .output();
            assert_eq!(String::from_utf8_lossy(&shell.unwrap().stdout), name);
        }
        let windows = |name| quoted_for(name, true);
        assert_eq!(windows(names[0]), "\"take `$(echo ran).mp4\"");
        assert_eq!(windows(names[1]), "\"take ``echo ran``.mp4\"");
        assert_eq!(windows("a” & \"b"), "\"a`” & \"\"b\"");
        assert_eq!(windows(r"inbox\take 1.mp4"), r#""inbox\take 1.mp4""#);
        // In fish `\'` is a quote mark inside quotes.
        assert_eq!(quoted_for(r"a\'b\n", false), r"'a'\\''\''b\n'");
        assert_eq!(quoted("inbox/take-1.mp4"), "inbox/take-1.mp4");
        assert_eq!(quoted_path(Path::new("-rf.mp4")), "./-rf.mp4");
    }

    #[cfg(unix)]
    #[test]
    fn a_text_in_a_folder_is_no_way_to_a_hidden_file() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::init(dir.path()).unwrap();
        let shoot = ws.inbox().join("shoot");
        std::fs::create_dir(&shoot).unwrap();
        std::fs::write(ws.root.join(".env"), "KEY=1234").unwrap();
        std::os::unix::fs::symlink(ws.root.join(".env"), shoot.join("lines.txt")).unwrap();
        let mut req = EditRequest::new(VideoKind::Promo);
        let kind = Some(VideoKind::Promo);
        let error = choose(&ws, &[shoot], kind, &mut req, &mut |_| {}).unwrap_err();
        assert!(error.to_string().contains("lines.txt"), "{error}");
        assert_eq!(req.copy, None);
    }

    #[test]
    fn a_folder_is_all_that_is_in_it_and_a_bad_edit_starts_no_work() {
        if media::ffprobe().is_err() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::init(dir.path()).unwrap();
        let trip = ws.inbox().join("beach_trip");
        std::fs::create_dir_all(&trip).unwrap();
        for name in ["b.png", "a.png", ".hidden.png"] {
            image::RgbImage::new(64, 36).save(trip.join(name)).unwrap();
        }
        std::fs::write(trip.join("copy.txt"), "Sun\nSea\n").unwrap();
        std::fs::write(trip.join("notes.pdf"), "x").unwrap();
        let mut quiet = |_: &str| {};
        let mut choose = |kind, files: &[PathBuf]| {
            let mut req = EditRequest::new(VideoKind::default());
            choose(&ws, files, kind, &mut req, &mut quiet).map(|lines| (req, lines))
        };
        let (promo, lines) = choose(Some(VideoKind::Promo), std::slice::from_ref(&trip)).unwrap();
        assert_eq!(promo.sources, [trip.join("a.png"), trip.join("b.png")]);
        assert_eq!(promo.copy.as_deref(), Some("Sun\nSea\n"));
        assert_eq!(promo.name.as_deref(), Some("beach trip"));
        assert!(lines.is_empty(), "{lines:?}");
        // The inbox itself: a song beside the one folder with footage goes with it.
        std::fs::write(ws.inbox().join("words.txt"), "Sun\n").unwrap();
        let inbox = ws.inbox();
        let (all, _) = choose(Some(VideoKind::Promo), std::slice::from_ref(&inbox)).unwrap();
        assert_eq!(all.sources, promo.sources);
        let other = ws.inbox().join("other");
        std::fs::create_dir(&other).unwrap();
        std::fs::copy(trip.join("a.png"), other.join("a.png")).unwrap();
        let (none, _) = choose(Some(VideoKind::Promo), &[inbox]).unwrap();
        assert!(none.sources.is_empty(), "two videos are not one");
        std::fs::remove_file(ws.inbox().join("words.txt")).unwrap();
        std::fs::remove_dir_all(other).unwrap();
        let empty = ws.inbox().join("empty");
        std::fs::create_dir(&empty).unwrap();
        assert!(choose(None, &[empty]).is_err());

        // Everything that is missing at once, with files that are there to use.
        let song = ws.inbox().join("song.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut wav = hound::WavWriter::create(&song, spec).unwrap();
        for i in 0..64_000 {
            let level = (f64::from(i) * 0.05).sin() * 9_000.0;
            wav.write_sample(level as i16).unwrap();
        }
        wav.finalize().unwrap();
        let missing = |req: &EditRequest| {
            let error = check(&ws, req).unwrap_err();
            error.downcast::<Missing>().unwrap()
        };
        let bare = missing(&EditRequest::new(VideoKind::Promo));
        assert_eq!(bare.needs.len(), 1);
        assert!(!bare.needs[0].found);
        let clip = missing(&EditRequest::new(VideoKind::MusicVideo));
        assert_eq!(clip.needs[0].give, ["--music", "inbox/song.wav"]);
        assert_eq!(
            clip.needs[1].give,
            ["inbox/beach_trip/a.png", "inbox/beach_trip/b.png"]
        );
        assert!(clip.needs[0].found && clip.needs[1].found);
        // VeeCut makes the music of a vlog when nobody gave a song.
        let vlog = missing(&EditRequest::new(VideoKind::Vlog));
        assert_eq!(vlog.needs.len(), 1);
        assert_eq!(vlog.needs[0].give, clip.needs[1].give);
        let film = missing(&EditRequest::new(VideoKind::Documentary));
        assert_eq!(film.needs.len(), 2, "{film}");
        assert!(film.needs[0].what.starts_with("a recording"));
        let mut talk = EditRequest::new(VideoKind::TalkingHeadShort);
        talk.sources = vec!["a.mp4".into()];
        check(&ws, &talk).unwrap();
        talk.voice = Some("mic.wav".into());
        let way_out = |req| {
            check(&ws, req)
                .unwrap_err()
                .downcast::<Stuck>()
                .unwrap()
                .fix
        };
        assert_eq!(way_out(&talk), Fix::Podcast);
        let mut clips = EditRequest::new(VideoKind::Clips);
        clips.sources = vec!["a.mp4".into(), "my talk.mp4".into()];
        assert!(matches!(way_out(&clips), Fix::OneByOne { files } if files.len() == 2));
        let mut run = |req: &EditRequest| edit(&ws, req, &mut quiet, &mut |q| Ok(q.credits));
        assert!(run(&EditRequest::new(VideoKind::Vlog)).is_err());
        assert!(!ws.projects().exists() || ws.list_projects().unwrap().is_empty());

        // Too many to name are given with their folder, and none is left out.
        for n in 0..8 {
            let more = trip.join(format!("more {n}.png"));
            std::fs::copy(trip.join("a.png"), more).unwrap();
        }
        let vlog = missing(&EditRequest::new(VideoKind::Vlog));
        assert_eq!(vlog.needs.last().unwrap().give, ["inbox/beach_trip"]);
    }
}
