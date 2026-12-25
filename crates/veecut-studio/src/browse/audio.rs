//! Audio: music under the edit, short sounds, a voice that reads what is typed, and a microphone.
//! Whatever has to be fetched or made for the edit goes through [`Studio::make`].
use super::*;
use std::sync::Arc;
use veecut_engine::{
    actions::NothingToDo,
    generate::{Media, Stop},
};

mod find;
mod maker;
mod mic;
pub(in crate::app) mod music;
mod own;
pub(in crate::app) mod player;
mod record;
mod sounds;
mod voice;

use player::Heard;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app) enum Part {
    #[default]
    Music,
    Sounds,
    Voice,
    Record,
}

const PARTS: [(Part, &str); 4] = [
    (Part::Music, "Music"),
    (Part::Sounds, "Sounds"),
    (Part::Voice, "AI voice"),
    (Part::Record, "Record"),
];

#[derive(Default)]
pub(in crate::app) struct Audio {
    pub part: Part,
    pub player: player::Player,
    pub music: music::Music,
    pub sounds: sounds::Sounds,
    pub voice: voice::Voice,
    pub record: record::Record,
    maker: maker::Maker,
    making: Option<Making>,
}

impl Audio {
    /// For another project. A recording that still runs is saved with its own project first.
    pub fn reopen(&mut self) {
        self.player.stop();
        self.making = None;
        self.voice.reopen();
        self.maker.reopen();
        self.record = record::Record::default();
    }

    /// A part by its word with something typed in it, for a screenshot.
    pub fn go_to(&mut self, place: &str, typed: String) {
        self.part = match place {
            "sounds" => Part::Sounds,
            "voice" => Part::Voice,
            "record" => Part::Record,
            _ => Part::Music,
        };
        if typed.is_empty() {
            return;
        }
        match self.part {
            Part::Voice => self.voice.type_in(typed),
            Part::Record => {}
            Part::Sounds | Part::Music => {
                let finder = match self.part {
                    Part::Sounds => &mut self.sounds.finder,
                    _ => &mut self.music.finder,
                };
                finder.query = typed;
                // Sounds that come with VeeCut are there without asking the web.
                if self.part == Part::Music || find::saved() {
                    finder.start();
                }
            }
        }
    }

    /// How loud the sound file is over time, for its picture. Empty until it was read, which the
    /// ones in sight are, one at a time.
    pub fn levels(&mut self, file: &Path) -> &[f32] {
        self.music.levels(file)
    }

    /// The levels asked for have arrived, for a screenshot.
    pub fn levels_ready(&self) -> bool {
        self.music.shelf_ready()
    }

    /// Whether a song, a sound or a voice is on its way into the edit.
    pub fn making(&self) -> bool {
        self.making.is_some()
    }

    /// Every list it shows has arrived, for a screenshot.
    pub fn ready(&self) -> bool {
        let shown = match self.part {
            // A form stands in place of the list.
            Part::Music => self.maker.is_open(Media::Song) || self.music.ready(),
            Part::Sounds => self.maker.is_open(Media::Sound) || self.sounds.ready(),
            Part::Voice => self.voice.ready(),
            Part::Record => true,
        };
        shown && self.maker.ready() && self.making.is_none()
    }
}

/// Something on its way into the open project: a song that is downloaded, a voice that reads.
struct Making {
    /// The row it was asked for from.
    id: String,
    doing: String,
    since: Instant,
    /// Which one it is for of the projects opened so far, and that one as it was.
    epoch: u64,
    base: Project,
    work: Arc<Work>,
    job: Job<(Project, Made)>,
}

type Work = dyn Fn(&mut Bench) -> Result<Made> + Send + Sync;

/// What work on a project has at hand.
pub(super) struct Bench<'a> {
    pub ws: &'a Workspace,
    /// A copy to change.
    pub project: Project,
    pub dir: &'a Path,
    pub tell: &'a mut dyn FnMut(&str),
    pub stop: &'a Stop,
}

pub(super) struct Made {
    /// "Added Whoosh at 0:04."
    said: String,
    /// The new clip, to select and go to.
    clip: Option<String>,
    /// Sentences somebody should listen to.
    review: Vec<String>,
}

impl Made {
    pub fn new(said: impl Into<String>) -> Self {
        Self {
            said: said.into(),
            clip: None,
            review: Vec::new(),
        }
    }
}

impl Making {
    fn begin(
        id: String,
        doing: String,
        ws: &Workspace,
        (doc, epoch): (&Document, u64),
        work: Arc<Work>,
    ) -> Self {
        let base = doc.project.clone();
        let (ws, dir, project) = (ws.clone(), doc.dir().to_owned(), base.clone());
        let theirs = Arc::clone(&work);
        Self {
            id,
            doing,
            since: Instant::now(),
            epoch,
            base,
            work,
            job: Job::spawn_cancellable(move |tell, stop| {
                let mut bench = Bench {
                    ws: &ws,
                    project,
                    dir: &dir,
                    tell,
                    stop,
                };
                let same = bench.project.clone();
                let made = match theirs(&mut bench) {
                    // That it is like that already is an answer.
                    Err(error) if error.is::<NothingToDo>() => {
                        return Ok((same, Made::new(error.to_string())));
                    }
                    made => made?,
                };
                bench.project.normalize();
                Ok((bench.project, made))
            }),
        }
    }
}

impl Studio {
    /// Applies what `change` does to a copy of the open project, as one undo step.
    fn change(
        &mut self,
        change: impl FnOnce(&Workspace, &mut Project, &Path) -> Result<()>,
    ) -> bool {
        let Some(doc) = &self.document else {
            return false;
        };
        let mut next = doc.project.clone();
        match change(&self.workspace, &mut next, doc.dir()) {
            Ok(()) => self.apply(vec![Op::Set {
                path: "/".into(),
                value: json!(next),
            }]),
            Err(error) => {
                self.notice(format!("{error:#}"));
                false
            }
        }
    }

    pub(super) fn audio(&mut self, ui: &mut egui::Ui) {
        let mut room = parts(ui, &mut self.browse.audio.part, &PARTS);
        self.making_strip_audio(&mut room);
        match self.browse.audio.part {
            Part::Music => self.music_ui(&mut room),
            Part::Sounds => self.sounds_ui(&mut room),
            Part::Voice => self.voice_ui(&mut room),
            Part::Record => self.record_ui(&mut room),
        }
    }

    /// What is being added, how far it is, and a way to stop it.
    fn making_strip_audio(&self, room: &mut egui::Ui) {
        // Most of it is there before anybody could read the words.
        const SOON: Duration = Duration::from_millis(400);
        let Some(making) = &self.browse.audio.making else {
            return;
        };
        if making.since.elapsed() < SOON {
            room.ctx().request_repaint_after(SOON);
            return;
        }
        egui::Panel::bottom("audio making")
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 8)))
            .show_separator_line(false)
            .show(room, |ui| making.job.show(ui, &making.doing));
    }

    /// Does `work` on a copy of the open project, away from the window, and makes what comes out
    /// one step to undo. `id` is the row that shows it is busy.
    pub(super) fn make(
        &mut self,
        id: &str,
        doing: &str,
        work: impl Fn(&mut Bench) -> Result<Made> + Send + Sync + 'static,
    ) {
        if self.browse.audio.making.is_some() {
            self.post_status(
                StatusKind::Warning,
                "One at a time. The last one is not in yet.",
            );
            return;
        }
        self.finish_typing();
        let Some(doc) = &self.document else { return };
        if let Some(field) = &doc.locked {
            self.notice(document::locked_message(field));
            return;
        }
        let of = (doc, self.epoch);
        let making = Making::begin(id.into(), doing.into(), &self.workspace, of, Arc::new(work));
        self.browse.audio.making = Some(making);
    }

    /// Whether the row `id` is being added.
    fn adding(&self, id: &str) -> bool {
        let making = self.browse.audio.making.as_ref();
        making.is_some_and(|making| making.id == id)
    }

    /// Plays what a row stands for, or stops it. The video is silent meanwhile.
    pub(in crate::app) fn hear(&mut self, id: &str, what: Heard, ctx: &egui::Context) {
        if self.playback.playing {
            self.toggle_play(ctx);
        }
        self.browse.audio.player.toggle(id, what);
    }

    pub(super) fn poll_audio(&mut self, ctx: &egui::Context) {
        if self.playback.playing {
            self.browse.audio.player.stop();
        }
        if let Some(error) = self.browse.audio.player.poll() {
            self.notice(format!("Could not play it: {error}"));
        }
        if self.browse.audio.player.active() {
            // The bars fill twenty times a second.
            ctx.request_repaint_after(Duration::from_millis(50));
        }
        self.browse.audio.music.poll();
        self.browse.audio.sounds.poll();
        self.browse.audio.maker.poll();
        self.browse.audio.voice.poll();
        self.poll_own_voice();
        self.poll_record(ctx);
        self.poll_making();
    }

    fn poll_making(&mut self) {
        let Some(making) = &mut self.browse.audio.making else {
            return;
        };
        if making.epoch != self.epoch {
            self.browse.audio.making = None;
            return;
        }
        let Some(result) = making.job.finished() else {
            return;
        };
        let stopped = making.job.cancelling();
        let Some(making) = self.browse.audio.making.take() else {
            return;
        };
        let (next, made) = match result {
            Ok(done) if !stopped => done,
            Err(error) if !stopped => {
                self.notice(error);
                return;
            }
            _ => {
                self.post_status(StatusKind::Status, "Stopped. Nothing changed.");
                return;
            }
        };
        let Some(doc) = &self.document else { return };
        if doc.project != making.base {
            // Somebody went on editing. What took long is saved by now, so once more is quick.
            let of = (doc, self.epoch);
            let ws = &self.workspace;
            let again = Making::begin(making.id, making.doing, ws, of, making.work);
            self.browse.audio.making = Some(again);
            return;
        }
        if next == making.base {
            self.post_status(StatusKind::Status, made.said);
            return;
        }
        let changed = self.apply(vec![Op::Set {
            path: "/".into(),
            value: json!(next),
        }]);
        if !changed {
            return;
        }
        if let Some(clip) = made.clip
            && let Some(item) = next.item(&clip)
        {
            self.selection = [clip].into();
            self.seek(item.start);
        }
        self.browse.audio.voice.review = made.review;
        self.post_status(StatusKind::Success, made.said);
    }
}

/// The name in Audio of a sound that comes with VeeCut, for its file in a project. `None` for the
/// person's own.
pub(in crate::app) fn own_sound(path: &Path) -> Option<&'static str> {
    use veecut_engine::sfx::{Bed, Sound};
    if let Some(bed) = veecut_engine::sfx::made_bed(path) {
        return Some(bed.label());
    }
    let kit = Path::new(".veecut/sfx");
    path.ancestors().find(|folder| folder.ends_with(kit))?;
    // "click-2" is one of the four clicks.
    let sound = path.with_extension("");
    let sound = filename(&sound).replace('-', "_");
    let sound = sound.trim_end_matches(|c: char| c.is_ascii_digit() || c == '_');
    let sound: Sound = serde_json::from_value(json!(sound)).ok()?;
    Some(match sound {
        // It plays the same chords.
        Sound::Calm => Bed::Pads.label(),
        // As earlier versions laid them.
        Sound::Chiptune => Bed::Arcade.label(),
        Sound::ForestNight => Bed::Forest.label(),
        cue => sounds::name(cue),
    })
}

/// What people call the sound `asset`: the title it was found by, its name in Audio, or its file's.
pub(crate) fn sound_name(project: &Project, asset: &Asset) -> String {
    let title = project
        .sources
        .get(&asset.id)
        .map(|source| source.title.trim());
    if let Some(title) = title.filter(|title| !title.is_empty()) {
        return title.to_owned();
    }
    own_sound(&asset.path).map_or_else(|| stem(&asset.path), str::to_owned)
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// "0:32", or nothing when nobody knows.
fn length(seconds: f64) -> String {
    if seconds <= 0.0 {
        return String::new();
    }
    let seconds = seconds.round().max(1.0) as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// How much of `seconds` was heard, while the row `id` plays.
pub(in crate::app) fn heard(player: &player::Player, id: &str, seconds: f64) -> Option<f32> {
    let at = player.at(id)?;
    Some(if seconds > 0.0 {
        (at / seconds).min(1.0) as f32
    } else {
        0.0
    })
}

/// Rows below each other, closer than cards.
fn list<R>(ui: &mut egui::Ui, rows: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        rows(ui)
    })
    .inner
}

/// The name of a group of rows.
fn title(ui: &mut egui::Ui, words: &str) {
    ui.add_space(6.0);
    ui.heading(words);
}

/// How loud a sound file is over time, and how long it is.
fn levels(file: &Path) -> Result<(Vec<f32>, f64)> {
    const RATE: u32 = 8_000;
    const BARS: usize = 96;
    let sound = veecut_engine::media::pcm_mono(file, RATE, None)?;
    let each = sound.len().div_ceil(BARS).max(1);
    let loud = |part: &[f32]| {
        part.iter()
            .fold(0.0_f32, |loud, sample| loud.max(sample.abs()))
    };
    let levels = sound.chunks(each).map(loud).collect();
    Ok((levels, sound.len() as f64 / f64::from(RATE)))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::app::tests::Rig;
    use crate::testing;

    /// Twelve seconds of a picture that changes, with a hum, in a project of its own.
    fn studio() -> Rig {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let ws = Workspace::init(&home.join("videos")).unwrap();
        let (dir, mut project) = ws
            .create_project("Sound", VideoKind::default(), Canvas::square())
            .unwrap();
        let clip = ws.inbox().join("clip.mp4");
        let made = std::process::Command::new(veecut_engine::media::ffmpeg().unwrap())
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=128x128:r=30:d=12",
            ])
            .args(["-f", "lavfi", "-i", "sine=f=220:d=12"])
            .args(["-pix_fmt", "yuv420p"])
            .arg(&clip)
            .status()
            .unwrap();
        assert!(made.success());
        let role = AssetRole::Source;
        let asset = ws.add_asset(&mut project, &dir, &clip, role).unwrap();
        ops::apply(&mut project, &add_clip(asset, 0.0)).unwrap();
        ws.save_project(&dir, &project).unwrap();
        let mut rig = Rig::on(dir.join(PROJECT_FILE));
        rig.studio.browse.tab = Tab::Audio;
        rig
    }

    fn until(rig: &mut Rig, what: &str, done: impl Fn(&Studio) -> bool) {
        let start = Instant::now();
        while !done(&rig.studio) {
            assert!(start.elapsed() < Duration::from_secs(40), "{what}");
            rig.frame(vec![]);
        }
    }

    /// What is on the audio tracks: where it starts and what it is.
    fn sounds(rig: &Rig) -> Vec<(f64, AssetRole)> {
        let project = rig.project();
        let audio = |track: &&Track| track.kind == TrackKind::Audio;
        let items = project.tracks.iter().filter(audio).flat_map(|t| &t.items);
        items
            .map(|item| {
                let asset = project.asset(&item.clip().unwrap().asset).unwrap();
                (item.start, asset.role)
            })
            .collect()
    }

    #[test]
    fn a_sound_goes_in_at_the_playhead_while_somebody_goes_on_editing() {
        let name = "a_sound_goes_in_at_the_playhead_while_somebody_goes_on_editing";
        if !testing::with_ffmpeg(module_path!(), name, &[]) {
            return;
        }
        let mut rig = studio();
        rig.studio.browse.audio.part = Part::Sounds;
        until(&mut rig, "the kit", |s| s.browse.audio.ready());
        rig.studio.seek(1.0);
        rig.click("Add Whoosh", false);
        // An edit made before the sound is in stays, and the sound comes in once.
        rig.studio.apply(vec![Op::Set {
            path: "/captions/size".into(),
            value: json!(0.08),
        }]);
        until(&mut rig, "the sound", |s| !s.browse.audio.making());
        assert_eq!(rig.studio.notices.first_error(), None);
        let [(start, AssetRole::Sfx)] = sounds(&rig)[..] else {
            panic!("{:?}", sounds(&rig));
        };
        // Its hit is on the playhead, so it starts a little before.
        assert!((0.5..=1.1).contains(&start), "{start}");
        assert_eq!(rig.project().captions.size, 0.08);
        rig.studio.undo(false);
        assert!(sounds(&rig).is_empty());
        assert_eq!(rig.project().captions.size, 0.08);

        // The music comes from the same list, and another song takes its place.
        rig.studio.browse.audio.part = Part::Music;
        until(&mut rig, "the loops", |s| s.browse.audio.ready());
        for (song, name) in [("Add Calm", "Calm"), ("Add Upbeat", "Upbeat")] {
            rig.click(song, false);
            until(&mut rig, song, |s| !s.browse.audio.making());
            assert_eq!(sounds(&rig), [(0.0, AssetRole::Music)], "{song}");
            rig.frame(vec![]);
            assert!(rig.sees("In this edit") && rig.sees(name));
        }
        // The kit is VeeCut's own: its files are not among those of the person, and nobody reads
        // what they are called.
        let project = rig.project();
        let (own, theirs): (Vec<_>, Vec<_>) =
            (project.assets.iter()).partition(|asset| own_business(asset));
        assert_eq!(theirs.len(), 1, "{theirs:?}");
        let mut names: Vec<_> = own.iter().map(|asset| sound_name(project, asset)).collect();
        names.sort();
        assert_eq!(names, ["Calm", "Upbeat"]);
        rig.click("Remove", false);
        assert!(sounds(&rig).is_empty());
        rig.studio.undo(false);
        assert_eq!(sounds(&rig).len(), 1);

        // A search that found nothing leaves what is there without the web.
        rig.studio.browse.audio.music.finder.found_nothing("zzz");
        rig.frame(vec![]);
        rig.frame(vec![]);
        assert!(rig.sees("Search again") && rig.sees("Add Gentle"));
    }

    #[test]
    fn a_mood_searches_the_free_music_and_a_second_press_brings_the_lists_back() {
        let name = "a_mood_searches_the_free_music_and_a_second_press_brings_the_lists_back";
        let found = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(&found, r#"{"candidates":[],"warnings":[]}"#).unwrap();
        let found = found.path().to_str().unwrap();
        if !testing::with_ffmpeg(module_path!(), name, &[("VEECUT_STUDIO_FOUND", found)]) {
            return;
        }
        let mut rig = studio();
        rig.frame(vec![]);
        rig.click("Chill", false);
        until(&mut rig, "the search", |s| {
            s.browse.audio.music.finder.empty_handed()
        });
        assert_eq!(rig.studio.browse.audio.music.finder.query, "Chill");
        rig.frame(vec![]);
        assert!(rig.sees("Nothing found. Try other words."));
        rig.click("Chill", false);
        assert!(!rig.studio.browse.audio.music.finder.open());
    }

    // GitHub's Linux has no sound card, and playback waits for one.
    #[cfg_attr(target_os = "linux", ignore = "needs a sound card")]
    #[test]
    fn a_take_is_heard_kept_and_never_lost() {
        let name = "a_take_is_heard_kept_and_never_lost";
        let mic = tempfile::tempdir().unwrap();
        let mic = mic.path().join("mic.wav");
        // Somebody says "aaa" for a long time.
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut wav = hound::WavWriter::create(&mic, spec).unwrap();
        for i in 0..48_000 * 30 {
            let sample = (i as f32 * 0.03).sin() * 9_000.0;
            wav.write_sample(sample as i16).unwrap();
        }
        wav.finalize().unwrap();
        let mic = mic.to_str().unwrap();
        if !testing::with_ffmpeg(module_path!(), name, &[("VEECUT_STUDIO_MIC", mic)]) {
            return;
        }
        let mut rig = studio();
        let media = rig.studio.document.as_ref().unwrap().dir().join("media");
        rig.studio.browse.audio.part = Part::Record;
        rig.studio.seek(2.0);
        rig.frame(vec![]);
        rig.click("Record a voice-over", false);
        until(&mut rig, "the count", |s| s.browse.audio.record.counting());
        // It is seen to hear before it records.
        until(&mut rig, "a level", |s| {
            s.browse.audio.record.loudness() > 0.2
        });
        until(&mut rig, "the start", |s| {
            s.browse.audio.record.seconds() > 0.7
        });
        assert!(rig.studio.playback.playing, "the picture plays along");
        rig.key(egui::Key::Space);
        until(&mut rig, "the take", |s| !s.browse.audio.record.running());
        assert_eq!(rig.studio.notices.first_error(), None);
        assert!(sounds(&rig).is_empty(), "nothing is in the edit yet");
        assert!(rig.studio.document.as_ref().unwrap().undo.is_empty());
        // It plays over the picture by itself, and then the picture is back where it began.
        until(&mut rig, "to hear it", |s| s.playback.playing);
        until(&mut rig, "its end", |s| !s.playback.playing);
        rig.frame(vec![]);
        rig.click("Keep", false);
        until(&mut rig, "the voice", |s| !s.browse.audio.making());
        let [(start, AssetRole::Voice)] = sounds(&rig)[..] else {
            panic!("{:?}", sounds(&rig));
        };
        assert!((2.0..2.3).contains(&start), "{start}");
        rig.frame(vec![]);
        assert!(!rig.sees("Take 1"), "it is in the edit now");
        rig.studio.undo(false);
        rig.frame(vec![]);
        assert!(rig.sees("Take 1"), "and a take again");

        // The window closes in the middle of the next one.
        rig.click("Again", false);
        until(&mut rig, "the start", |s| {
            s.browse.audio.record.seconds() > 0.6
        });
        let file = rig.studio.document.as_ref().unwrap().path.clone();
        rig.studio.save().unwrap();
        drop(rig);
        assert!(media.join("voice-over-2.wav").is_file());
        let mut rig = Rig::on(file);
        rig.studio.browse.tab = Tab::Audio;
        rig.studio.browse.audio.part = Part::Record;
        rig.frame(vec![]);
        until(&mut rig, "the takes", |s| s.browse.audio.record.searched());
        rig.frame(vec![]);
        assert!(rig.sees("Take 1") && rig.sees("Take 2"));
    }

    /// Answers like Higgsfield's program. What it was asked for is never ready.
    const HIGGSFIELD: &str = r#"#!/bin/sh
echo "$1 $2" >> "$HOME/asked"
case "$1 $2" in
"voices list") echo '{"items":[{"id":"v-1","name":"Grady","voice_type":"preset"}]}' ;;
"model list") echo '[{"job_type":"elevenlabs_music_v2_5","display_name":"Music"}]' ;;
"model get")
  case "$3" in
    *music*) echo '{"display_name":"Music","type":"audio","params":[{"name":"prompt","type":"string"},{"name":"duration","type":"number"},{"name":"force_instrumental","type":"boolean"}]}' ;;
    *) echo '{"display_name":"Speech","type":"audio","params":[{"name":"prompt","type":"string"},{"name":"variant","type":"string"},{"name":"voice_id","type":"string"},{"name":"voice_type","type":"string"}]}' ;;
  esac ;;
"generate cost") echo '{"credits":2.9}' ;;
"generate create") echo "$*" > "$HOME/ordered"; echo '["job-1"]' ;;
"generate wait") echo '{"status":"running"}' ;;
*) echo 'Error: not now' >&2; exit 1 ;;
esac
"#;

    /// A finished job as Higgsfield's download leaves it.
    fn finish(ws: &Workspace, id: &str) {
        let file = ws.footage().join(format!("higgsfield-{id}.wav"));
        std::fs::create_dir_all(ws.footage()).unwrap();
        let tone = ["-v", "error", "-f", "lavfi", "-i", "sine=f=330:d=12"];
        let ffmpeg = veecut_engine::media::ffmpeg().unwrap();
        let mut made = std::process::Command::new(ffmpeg);
        assert!(made.args(tone).arg(&file).status().unwrap().success());
        let source = veecut_engine::project::Source {
            title: "kanta (AI-generated)".into(),
            provider: "higgsfield".into(),
            ..Default::default()
        };
        let beside = format!("{}.source.json", file.display());
        std::fs::write(beside, serde_json::to_vec(&source).unwrap()).unwrap();
        let history = ws.root.join(".veecut/higgsfield-jobs.json");
        let mut jobs = veecut_engine::generate::jobs(ws).unwrap();
        jobs[0].path = Some(file);
        jobs[0].status = "completed".into();
        std::fs::write(history, serde_json::to_vec(&jobs).unwrap()).unwrap();
    }

    #[test]
    fn a_request_for_a_song_opens_its_form_and_a_paid_one_is_not_lost() {
        use std::os::unix::fs::PermissionsExt as _;
        let name = "a_request_for_a_song_opens_its_form_and_a_paid_one_is_not_lost";
        let programs = tempfile::tempdir().unwrap();
        let program = programs.path().join("higgsfield");
        std::fs::write(&program, HIGGSFIELD).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let program = program.to_str().unwrap();
        if !testing::with_ffmpeg(module_path!(), name, &[("VEECUT_HIGGSFIELD", program)]) {
            return;
        }
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let config = "[skills]\nauto_sync_hours = 0\n[higgsfield]\nconnected = true\n";
        std::fs::write(home.join("config.toml"), config).unwrap();
        let asked = |what: &str| {
            let log = std::fs::read_to_string(home.join("asked")).unwrap_or_default();
            log.lines().filter(|line| *line == what).count()
        };
        let mut rig = studio();
        let ctx = rig.ctx.clone();
        rig.studio.browse.tab = Tab::Text;
        rig.studio.services.prompt = "gawa ka ng kanta tungkol sa pusa ko".into();
        rig.frame(vec![]);
        rig.studio.send(&ctx);
        until(&mut rig, "the form", |s| s.browse.tab == Tab::Audio);
        rig.frame(vec![]);
        assert!(rig.studio.services.prompt.is_empty() && rig.sees("No singing"));
        assert_eq!(
            asked("generate cost") + asked("model get"),
            0,
            "typing asks nothing"
        );

        rig.click("See the price", false);
        until(&mut rig, "the price", |s| s.browse.audio.ready());
        rig.frame(vec![]);
        assert!(rig.sees("Make it, 2.9 credits"));
        // Other words have another price.
        rig.click("What it should be", false);
        rig.frame(vec![egui::Event::Text(" masaya".into())]);
        rig.frame(vec![]);
        assert!(!rig.sees("Make it, 2.9 credits"));
        rig.click("See the price", false);
        until(&mut rig, "the price", |s| s.browse.audio.ready());
        rig.frame(vec![]);
        assert_eq!(asked("generate create"), 0);
        rig.click("Make it, 2.9 credits", false);
        until(&mut rig, "the wait", |s| !s.browse.audio.making());
        let error = rig.studio.notices.first_error().map(ToOwned::to_owned);
        assert!(error.is_some_and(|error| error.contains("still making it")));
        assert!(sounds(&rig).is_empty());
        let ordered = std::fs::read_to_string(home.join("ordered")).unwrap();
        for part in [
            "kanta tungkol sa pusa ko masaya",
            "--duration 12",
            "--force-instrumental true",
        ] {
            assert!(ordered.contains(part), "{ordered}");
        }

        // It waits at the end of the list, and is paid once.
        rig.frame(vec![]);
        rig.frame(vec![]);
        assert!(rig.sees("Look again"));
        finish(&rig.studio.workspace.clone(), "job-1");
        let start = Instant::now();
        while !rig.sees("Add it") {
            rig.frame(vec![]);
            assert!(start.elapsed() < Duration::from_secs(20), "it is made");
        }
        rig.click("Add it", false);
        until(&mut rig, "the song", |s| !s.browse.audio.making());
        assert_eq!(sounds(&rig), [(0.0, AssetRole::Music)]);
        rig.frame(vec![]);
        rig.frame(vec![]);
        assert!(!rig.sees("Add it") && rig.sees("kanta (AI-generated)"));
        assert_eq!(asked("generate create"), 1);
        rig.studio.undo(false);
        assert!(sounds(&rig).is_empty());

        // A voice says its price as well, once its name is known.
        rig.studio.browse.audio.part = Part::Voice;
        until(&mut rig, "the voices", |s| {
            s.browse.audio.voice.ready() && veecut_engine::speak::find_voice("Grady").is_some()
        });
        rig.studio.services.prompt = "read \"Kumusta kayong lahat\" in Grady's voice".into();
        rig.frame(vec![]);
        rig.studio.send(&ctx);
        until(&mut rig, "the words", |s| s.services.prompt.is_empty());
        rig.frame(vec![]);
        rig.frame(vec![]);
        rig.click("See the price", false);
        until(&mut rig, "the price", |s| s.browse.audio.ready());
        rig.frame(vec![]);
        assert!(rig.sees("Read it, 2.9 credits"));
        assert_eq!(asked("generate create"), 1, "a price is no yes");
    }

    #[test]
    fn a_voice_is_downloaded_only_after_a_yes_to_its_size() {
        let name = "a_voice_is_downloaded_only_after_a_yes_to_its_size";
        if !testing::with_ffmpeg(module_path!(), name, &[]) {
            return;
        }
        let mut rig = studio();
        rig.studio.browse.audio.part = Part::Voice;
        rig.studio
            .browse
            .audio
            .voice
            .type_in("Hello there, this is my new video.".into());
        rig.frame(vec![]);
        rig.frame(vec![]);
        assert!(rig.sees("Needs one download of 68 MB"));
        assert!(rig.sees("More voices with Higgsfield"));
        // Hearing a voice needs none.
        rig.click("Harper", false);
        let heard = |s: &Studio| s.browse.audio.player.at("phonon/harper") > Some(0.0);
        until(&mut rig, "the sample", heard);
        rig.click("Add voice", false);
        rig.frame(vec![]);
        rig.frame(vec![]);
        assert!(rig.sees("Download 68 MB"));
        assert!(!rig.studio.browse.audio.making());
        rig.click("Not now", false);
        rig.frame(vec![]);
        assert!(!rig.studio.browse.audio.making() && !rig.sees("Download 68 MB"));
        assert!(rig.studio.document.as_ref().unwrap().undo.is_empty());
    }
}
