//! Runs every action on an edit of the bundled sample recording and looks at what a viewer would
//! notice. Its words are bundled, so nothing here needs a speech model or the network.

use std::path::PathBuf;
use std::process::Command;
use std::sync::LazyLock;

use serde_json::json;

use super::*;
use crate::ops::{self, Op};
use crate::project::{AssetRole, Canvas, PROJECT_FILE, Project};
use crate::recipes::sample;
use crate::{media, transcript::Transcript};

/// An edit of the sample recording, vertical, with captions on it. In Files, unused: `earth.jpg`,
/// `drone.mp4` and `sunday-drive.mp3`.
struct Desk {
    _temp: tempfile::TempDir,
    ws: Workspace,
    file: PathBuf,
    p: Project,
}

/// The media every desk uses, made once.
static MEDIA: LazyLock<tempfile::TempDir> = LazyLock::new(|| {
    let temp = tempfile::tempdir().unwrap();
    let ws = Workspace::init(temp.path()).unwrap();
    sample::install(&ws, &mut |_| {}).unwrap();
    for (input, name, more) in [
        ("testsrc2=s=1200x900:d=1", "earth.jpg", ["-frames:v", "1"]),
        (
            "testsrc2=s=640x360:r=30:d=8",
            "drone.mp4",
            ["-pix_fmt", "yuv420p"],
        ),
        ("sine=f=330:r=48000:d=12", "sunday-drive.mp3", ["-f", "wav"]),
    ] {
        media::run(
            Command::new(media::ffmpeg().unwrap())
                .args(["-v", "error", "-f", "lavfi", "-i", input])
                .args(more)
                .arg(ws.inbox().join(name)),
        )
        .unwrap();
    }
    temp
});

fn desk() -> Desk {
    let temp = tempfile::tempdir().unwrap();
    let ws = Workspace::init(temp.path()).unwrap();
    let dir = ws.projects().join("talk");
    std::fs::create_dir_all(&dir).unwrap();
    let mut p = Project::new("Talk", VideoKind::TalkingHeadShort, Canvas::vertical());
    for (name, role) in [
        (sample::SAMPLE_NAME, AssetRole::Source),
        ("earth.jpg", AssetRole::Image),
        ("drone.mp4", AssetRole::Broll),
        ("sunday-drive.mp3", AssetRole::Music),
    ] {
        let file = ws.inbox().join(name);
        std::fs::hard_link(MEDIA.path().join("inbox").join(name), &file).unwrap();
        ws.add_asset(&mut p, &dir, &file, role).unwrap();
    }
    apply(&mut p, json!({ "op": "add_clip", "asset": "asset-1" }));
    let source = p.asset_path(&dir, &p.assets[0]);
    let faces = sample::face_track(&source, (0.0, 28.0)).unwrap();
    p.faces.insert("asset-1".into(), faces);
    let words = sample::transcript(&source, "asset-1").unwrap();
    crate::captions::apply(&mut p, std::slice::from_ref(&words)).unwrap();
    words.save(&dir.join("transcript.json")).unwrap();
    let file = dir.join(PROJECT_FILE);
    p.save(&file).unwrap();
    Desk {
        _temp: temp,
        ws,
        file,
        p,
    }
}

fn apply(p: &mut Project, op: serde_json::Value) {
    ops::apply(p, &serde_json::from_value::<Op>(op).unwrap()).unwrap();
}

impl Desk {
    fn scene<'a>(&'a self, at: f64, selection: &'a [String]) -> Scene<'a> {
        Scene {
            ws: &self.ws,
            project: &self.p,
            file: &self.file,
            at,
            selection,
        }
    }

    /// Runs `ask`, written as on the command line, with the playhead at `at`.
    fn try_at(&self, at: f64, ask: &str) -> Result<Done> {
        let mut words = ask.split(' ');
        let id = words.next().unwrap();
        let mut inputs: Vec<(String, String)> = Vec::new();
        for word in words {
            match (word.split_once('='), inputs.last_mut()) {
                (Some((id, value)), _) => inputs.push((id.into(), value.into())),
                (None, Some(last)) => last.1 = format!("{} {word}", last.1),
                (None, None) => panic!("{ask}"),
            }
        }
        run(
            id,
            &inputs.into_iter().collect(),
            &self.scene(at, &[]),
            &mut |_| {},
            &Stop::default(),
        )
    }

    fn run(&self, ask: &str) -> Done {
        let done = self
            .try_at(0.0, ask)
            .unwrap_or_else(|e| panic!("{ask}: {e:#}"));
        done.project.validate().unwrap();
        done
    }

    /// Runs `ask` and keeps the result.
    fn keep(&mut self, ask: &str) -> Done {
        let done = self.run(ask);
        self.p = done.project.clone();
        done
    }

    fn refuses(&self, ask: &str) -> String {
        match self.try_at(0.0, ask) {
            Ok(done) => panic!("{ask} did {}", done.title),
            Err(error) => format!("{error:#}"),
        }
    }

    fn words(&self) -> Transcript {
        Transcript::load(&self.file.with_file_name("transcript.json")).unwrap()
    }
}

mod added;
mod more;
mod requests;
mod results;
mod talks;
mod times;
mod words;
