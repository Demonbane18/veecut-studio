//! A voice-over without a voice model: the booth here is a script of its own.

use std::cell::RefCell;
use std::rc::Rc;

use super::*;
use crate::project::{Canvas, Clip, ItemBody, VideoKind};

const RATE: u32 = 16_000;

/// Sound of `seconds`, loud enough to be speech.
fn tone(seconds: f64) -> Sound {
    let count = (seconds * f64::from(RATE)) as usize;
    Sound {
        samples: (0..count).map(|i| (i as f32 * 0.2).sin() * 0.3).collect(),
        rate: RATE,
    }
}

/// A tenth of a second for every letter, which is a calm pace.
fn read(line: &Line) -> Sound {
    tone(line.spoken().len() as f64 / 10.0)
}

/// Says every line well and hears exactly what `mishears` makes of it.
#[derive(Default)]
struct Fake {
    /// Every line said, with its seed.
    said: Rc<RefCell<Vec<(String, u32)>>>,
    /// The sound of a reading instead of a good one.
    sound: Option<fn(&Line, u32) -> Option<Sound>>,
    /// What the listener writes for a reading, `None` for no listener.
    hears: Option<fn(&str, u32) -> String>,
    /// The readings the listener has not heard yet.
    waiting: Vec<(String, u32)>,
}

impl Booth for Fake {
    fn say(&mut self, line: &Line, seed: u32) -> Result<record::Answer> {
        self.said.borrow_mut().push((line.typed(), seed));
        let sound = self
            .sound
            .and_then(|sound| sound(line, seed))
            .unwrap_or_else(|| read(line));
        // A reading that is said again right away never gets to the listener.
        self.waiting.retain(|(waiting, _)| *waiting != line.typed());
        self.waiting.push((line.typed(), seed));
        Ok((sound, None))
    }

    fn hear(
        &mut self,
        sound: &Sound,
        _: &mut dyn FnMut(&str),
    ) -> Result<Option<Vec<TranscriptWord>>> {
        let Some(hears) = self.hears else {
            return Ok(None);
        };
        // The lines come one after the other with a gap; their words fill them evenly.
        let quiet = analyze::silences(&sound.samples, RATE, -40.0, 0.5);
        let mut from = 0.0;
        let mut words = Vec::new();
        for ((line, seed), gap) in self.waiting.drain(..).zip(quiet) {
            let text = hears(&line, seed);
            let count = text.split_whitespace().count() as f64;
            let each = (gap.0 - from) / count;
            for (i, word) in text.split_whitespace().enumerate() {
                words.push(TranscriptWord {
                    text: word.into(),
                    start: from + i as f64 * each,
                    end: from + (i + 1) as f64 * each,
                    confidence: None,
                });
            }
            from = gap.1;
        }
        Ok(Some(words))
    }
}

fn voice(name: &str) -> Voice {
    Voice {
        id: format!("zonos/{}", slug(name)),
        name: name.into(),
        about: "",
        engine: Engine::Zonos,
        languages: vec!["Filipino", "English"],
        state: State::Ready,
        credit: None,
    }
}

fn cache(dir: &Path, name: &str) -> Cache {
    let chosen = Chosen {
        voice: voice(name),
        inner: "",
        sample: None,
        theirs: None,
    };
    Cache::open(dir, &chosen).unwrap()
}

/// [`speak`] with the voice `name` in a fake booth and with its cache in `dir`.
fn say(dir: &Path, name: &str, request: &Speak, fake: Fake) -> Result<Spoken> {
    let mut fake = Some(fake);
    make(
        request,
        text::language(&request.text),
        &voice(name),
        &cache(dir, name),
        &mut |_, _| Ok(Box::new(fake.take().expect("one booth is enough"))),
        &mut |_| {},
    )
}

#[test]
fn a_changed_sentence_is_the_only_one_said_again() {
    let dir = tempfile::tempdir().unwrap();
    let said = Rc::new(RefCell::new(Vec::new()));
    let lines = |name: &str, text: &str, speed: f64| {
        said.borrow_mut().clear();
        let request = Speak {
            speed,
            ..Speak::new(text)
        };
        let fake = Fake {
            said: said.clone(),
            ..Fake::default()
        };
        let spoken = say(dir.path(), name, &request, fake).unwrap();
        let said: Vec<String> = said.borrow().iter().map(|s| s.0.clone()).collect();
        (spoken, said)
    };
    let script = "This is the first sentence. This is the second one. And here is the third.";
    let (whole, said) = lines("Ximena", script, 1.0);
    assert_eq!(said.len(), 3);
    // The same request finds the same file.
    let (again, said) = lines("Ximena", script, 1.0);
    assert_eq!((again.wav, said.len()), (whole.wav.clone(), 0));
    assert_eq!(again.transcript, whole.transcript);

    let (changed, said) = lines("Ximena", &script.replace("second", "other"), 1.0);
    assert_eq!(said, ["This is the other one."]);
    assert_ne!(changed.wav, whole.wav);
    // Another pace is the same recording, faster.
    let (fast, said) = lines("Ximena", script, 2.0);
    assert!(said.is_empty());
    assert_ne!(fast.wav, whole.wav);
    let length = media::probe(&fast.wav).unwrap().duration;
    assert!((length - whole.seconds / 2.0).abs() < 0.1, "{length}");
    let last = |spoken: &Spoken| spoken.transcript.words.last().unwrap().end;
    assert!((last(&fast) - last(&whole) / 2.0).abs() < 1e-6);
    // Another voice says it all.
    let (_, said) = lines("Rodrigo", script, 1.0);
    assert_eq!(said.len(), 3);
}

#[test]
fn captions_get_the_words_of_the_script_with_the_times_that_were_heard() {
    let dir = tempfile::tempdir().unwrap();
    let request = Speak::new("So guys, don't worry, ₱1,500 lang 'to! Kayang-kaya mo 'yan, 'di ba?");
    let fake = Fake {
        // As a speech model writes it.
        hears: Some(|line, _| {
            line.replace("₱1,500", "1,500 pesos")
                .replace("'to!", "to.")
                .replace("don't", "don’t")
                .replace("Kayang-kaya", "Kayang kaya")
                .replace("'yan, 'di ba?", "yan diba?")
        }),
        ..Fake::default()
    };
    let spoken = say(dir.path(), "Ximena", &request, fake).unwrap();
    let words = &spoken.transcript.words;
    let shown: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
    assert_eq!(shown.join(" "), request.text);
    assert!(spoken.review.is_empty(), "{:?}", spoken.review);
    assert!(words.windows(2).all(|w| w[0].end <= w[1].start + 1e-6));
    assert!(words.iter().all(|w| w.end > w.start));
    // The listener's seven words of the first sentence are equally long; the price is two of them.
    let price = &words[4];
    let each = words[0].end - words[0].start;
    assert_eq!(price.text, "₱1,500");
    assert!((price.end - price.start - 2.0 * each).abs() < 0.05);
    // The second sentence starts after the first and its pause.
    assert!(words[7].start - words[6].end > 0.3);
    assert_eq!(spoken.transcript.language.as_deref(), Some("tl"));
}

#[test]
fn a_silent_endless_or_misread_sentence_is_said_again_with_another_seed() {
    let dir = tempfile::tempdir().unwrap();
    let request = Speak::new(
        "The first one is silent. The second one never ends. The third one loses words.",
    );
    let said = Rc::new(RefCell::new(Vec::new()));
    let fake = Fake {
        said: said.clone(),
        sound: Some(|line, seed| match (line.typed().as_str(), seed) {
            ("The first one is silent.", 0 | 1) => Some(Sound {
                samples: vec![0.0001; RATE as usize * 2],
                rate: RATE,
            }),
            ("The second one never ends.", 0) => Some(tone(30.0)),
            _ => None,
        }),
        hears: Some(|line, seed| match (line, seed) {
            ("The third one loses words.", 0 | 1) => "The third one.".into(),
            _ => line.into(),
        }),
        ..Fake::default()
    };
    let spoken = say(dir.path(), "Ximena", &request, fake).unwrap();
    let seeds = |start: &str| -> Vec<u32> {
        let said = said.borrow();
        said.iter()
            .filter(|s| s.0.starts_with(start))
            .map(|s| s.1)
            .collect()
    };
    assert_eq!(seeds("The first"), [0, 1, 2]);
    assert_eq!(seeds("The second"), [0, 1]);
    assert_eq!(seeds("The third"), [0, 1, 2]);
    assert!(spoken.review.is_empty(), "{:?}", spoken.review);
    assert!(spoken.seconds < 12.0, "{}", spoken.seconds);
}

#[test]
fn a_sentence_that_never_comes_out_right_is_named() {
    let dir = tempfile::tempdir().unwrap();
    let request = Speak::new("This one is fine as it is. This one always loses its end.");
    let said = Rc::new(RefCell::new(Vec::new()));
    let fake = Fake {
        said: said.clone(),
        hears: Some(|line, _| line.replace("always loses its end", "always")),
        ..Fake::default()
    };
    let spoken = say(dir.path(), "Ximena", &request, fake).unwrap();
    assert_eq!(spoken.review, ["This one always loses its end."]);
    // Once, and three more times.
    assert_eq!(said.borrow().len(), 1 + 4);

    // A voice that says nothing at all is an error that names the sentence.
    let mute = Fake {
        sound: Some(|_, _| {
            Some(Sound {
                samples: vec![0.0; 8_000],
                rate: RATE,
            })
        }),
        ..Fake::default()
    };
    let error = say(dir.path(), "Rodrigo", &request, mute).unwrap_err();
    assert!(
        error.to_string().contains("This one is fine as it is."),
        "{error}"
    );
}

/// A server on this computer that gives every request the same answer, and what it was asked.
fn answers(answer: String) -> (String, std::sync::mpsc::Receiver<String>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/", listener.local_addr().unwrap());
    let (asked, requests) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = String::new();
            let mut buf = [0; 4096];
            while !request.ends_with('}') {
                match stream.read(&mut buf).unwrap() {
                    0 => break,
                    n => request.push_str(&String::from_utf8_lossy(&buf[..n])),
                }
            }
            stream.write_all(answer.as_bytes()).unwrap();
            let _ = asked.send(request);
        }
    });
    (address, requests)
}

#[test]
fn a_key_goes_to_its_service_and_no_further() {
    let end = "Content-Length: 0\r\nConnection: close\r\n\r\n";
    let (elsewhere, stolen) = answers(format!("HTTP/1.1 200 OK\r\n{end}"));
    // 307 has the client send the same request again, with its body.
    let moved = format!("HTTP/1.1 307 Temporary Redirect\r\nLocation: {elsewhere}\r\n{end}");
    let (service, asked) = answers(moved);
    let key = [("xi-api-key", "1234".to_string())];
    let answer = post(&service, &key, &json!({"text": "Hi"}), &mut || Ok(()));
    assert_eq!(answer.unwrap().0, 307);
    assert!(asked.recv().unwrap().contains("xi-api-key: 1234"));
    assert!(stolen.try_recv().is_err());
}

#[test]
fn the_voice_on_this_computer_is_not_asked_through_a_proxy() {
    const CHILD: &str = "VEECUT_TEST_PROXY";
    if std::env::var_os(CHILD).is_some() {
        let end = "Content-Length: 0\r\nConnection: close\r\n\r\n";
        let (voice, _asked) = answers(format!("HTTP/1.1 200 OK\r\n{end}"));
        let answer = post(&voice, &[], &json!({}), &mut || Ok(()));
        assert_eq!(answer.unwrap().0, 200);
        return;
    }
    let name = "speak::tests::the_voice_on_this_computer_is_not_asked_through_a_proxy";
    let done = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name])
        .env(CHILD, "1")
        // Nobody listens there.
        .env("ALL_PROXY", "http://127.0.0.1:9")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&done.stdout);
    assert!(done.status.success() && said.contains("1 passed"), "{said}");
}

#[test]
fn a_voice_is_copied_only_with_the_persons_word() {
    let home = tempfile::tempdir().unwrap();
    let recording = home.path().join("me.wav");
    write_wav(&recording, &tone(75.0)).unwrap();
    assert!(save_my_voice_in(home.path(), &recording, false).is_err());
    assert_eq!(my_voice_in(home.path()), None);
    save_my_voice_in(home.path(), &recording, true).unwrap();
    let kept = my_voice_in(home.path()).unwrap();
    let length = media::probe(&kept).unwrap().duration;
    assert!((length - 60.0).abs() < 0.2, "it keeps a minute: {length}");
    // A recording that lies there without that word is not used.
    let (_, record) = my_voice_files(home.path());
    std::fs::write(&record, r#"{"consent": false}"#).unwrap();
    assert_eq!(my_voice_in(home.path()), None);
    std::fs::remove_file(&record).unwrap();
    assert_eq!(my_voice_in(home.path()), None);
    // A few words are not enough to go by.
    write_wav(&recording, &tone(4.0)).unwrap();
    assert!(save_my_voice_in(home.path(), &recording, true).is_err());
    assert!(!record.exists());
}

/// `text` as a finished voice-over, for tests that go on from there.
pub(crate) fn spoken(dir: &Path, text: &str) -> Spoken {
    spoken_by(dir, "Ximena", text, 1.0)
}

/// [`spoken`] by somebody who talks at another speed.
pub(crate) fn spoken_by(dir: &Path, name: &str, text: &str, speed: f64) -> Spoken {
    let request = Speak {
        speed,
        ..Speak::new(text)
    };
    say(&dir.join("speech"), name, &request, Fake::default()).unwrap()
}

/// A project of ten seconds with music under it, and a voice-over for it.
fn project(dir: &Path) -> (Workspace, PathBuf, Spoken) {
    let ws = Workspace::init(&dir.join("ws")).unwrap();
    let (edit, mut project) = ws
        .create_project("draft", VideoKind::default(), Canvas::square())
        .unwrap();
    let song = ws.root.join("song.wav");
    write_wav(&song, &tone(10.0)).unwrap();
    let song = ws
        .add_asset(&mut project, &edit, &song, AssetRole::Music)
        .unwrap();
    let track = recipes::audio_track(&mut project, "music", "Music").unwrap();
    recipes::place_audio(&mut project, &track, &song, 0.0, 0.0, 10.0, 1.0, false).unwrap();
    ws.save_project(&edit, &project).unwrap();
    let spoken = spoken(
        dir,
        "These words go on the timeline. They have captions too.",
    );
    (ws, edit, spoken)
}

#[test]
fn a_voice_over_is_one_step_on_the_timeline_that_undo_takes_back() {
    let tmp = tempfile::tempdir().unwrap();
    let (ws, edit, spoken) = project(tmp.path());
    let load = || ws.load_project(&edit).unwrap().project;
    let before = load();
    let add = |at, captions| {
        ws.edit_project(&edit, |project| {
            add_voice_over(&ws, project, &edit, &spoken, at, captions)
        })
        .unwrap()
    };
    let id = add(Some(2.0), true);
    let after = load();
    let track = after
        .tracks
        .iter()
        .find(|t| t.name == "Voice")
        .expect("a track named Voice");
    assert_eq!(track.kind, TrackKind::Audio);
    let clip = &track.items[0];
    assert_eq!((clip.id.as_str(), clip.start), (id.as_str(), 2.0));
    let asset = after.asset(&clip.clip().unwrap().asset).unwrap();
    assert_eq!(asset.role, AssetRole::Voice);
    let name = asset.path.file_name().unwrap().to_str().unwrap();
    assert!(ws.footage().join(name).is_file());
    assert!(
        name.contains("-these-words-go-on-"),
        "{name} says what it is"
    );
    // The music under it dips.
    let music = |project: &Project| -> Vec<Clip> {
        let music = project.tracks.iter().find(|t| t.name == "Music").unwrap();
        music.items.iter().filter_map(Item::clip).cloned().collect()
    };
    assert!(!music(&before)[0].duck && music(&after)[0].duck);
    // The captions say the script, from where the voice starts.
    let pages = captions::current(&after);
    let shown: Vec<&str> = pages
        .iter()
        .flat_map(|page| match &page.body {
            ItemBody::Caption(caption) => &caption.words[..],
            _ => &[],
        })
        .map(|w| w.text.as_str())
        .collect();
    assert_eq!(
        shown.join(" "),
        "These words go on the timeline. They have captions too."
    );
    assert!(pages[0].start >= 2.0 - 1e-6 && pages.last().unwrap().end() <= clip.end() + 1e-6);

    ws.undo(&edit).unwrap();
    assert_eq!(load().tracks, before.tracks);

    // Without a time the next one follows the last, and its pages leave the others alone.
    add(Some(0.0), true);
    let first = captions::current(&load()).to_vec();
    add(None, true);
    let both = load();
    let voice = both.tracks.iter().find(|t| t.name == "Voice").unwrap();
    assert!((voice.items[1].start - spoken.seconds).abs() < 0.05);
    assert_eq!(both.assets.len(), 2, "the same file is one asset");
    let pages = captions::current(&both);
    assert_eq!(&pages[..first.len()], &first[..]);
    assert_eq!(pages.len(), 2 * first.len());
}

/// The person hears a voice before anything is downloaded.
#[test]
fn every_voice_on_this_computer_has_a_sample_to_choose_it_by() {
    let local = |voice: &Voice| voice.engine.is_free() && voice.name != "My voice";
    let voices = voices();
    assert!(voices.iter().any(local));
    for voice in voices.iter().filter(|voice| local(voice)) {
        let Some(Sample::Bundled(sound)) = voice.sample() else {
            panic!("{} has no sample", voice.name);
        };
        // An Ogg file of some seconds, small enough to come along.
        assert!(sound.starts_with(b"OggS"), "{}", voice.name);
        assert!((5_000..40_000).contains(&sound.len()), "{}", voice.name);
    }
    let cloud = voices.iter().find(|voice| voice.engine == Engine::Gemini);
    assert_eq!(cloud.and_then(Voice::sample), None);
}

#[test]
fn a_script_is_read_in_the_language_somebody_chose() {
    let mut request = Speak::new("Kumusta kayong lahat, ito ang bago kong video.");
    assert_eq!(request.language().unwrap(), "tl");
    request.language = Some("en".into());
    assert_eq!(request.language().unwrap(), "en");
    request.language = Some("xx".into());
    assert!(request.language().is_err());
    assert_eq!(voices_for(&request.text), voices_in("tl"));
    let english = voices_in("en");
    assert!(english.len() > voices_in("tl").len());
}
