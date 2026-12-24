//! Talks longer than the sample: answers given twice, and what a shorter version keeps.

use super::*;
use crate::transcript::{Transcript, TranscriptWord};

/// An edit of somebody who says `text` at a talking pace, with a breath after each sentence.
fn talk(kind: VideoKind, text: &str) -> Desk {
    let mut t = 0.5;
    let words = text.split_whitespace().map(|word| {
        let start = t;
        t += if word.ends_with(['.', '?']) {
            0.8
        } else {
            0.36
        };
        TranscriptWord {
            text: word.into(),
            start,
            end: start + 0.3,
            confidence: None,
        }
    });
    let words = words.collect();
    let temp = tempfile::tempdir().unwrap();
    let ws = Workspace::init(temp.path()).unwrap();
    let dir = ws.projects().join("talk");
    std::fs::create_dir_all(&dir).unwrap();
    let film = ws.inbox().join("talk.mp4");
    let picture = format!("color=gray:s=64x36:r=10:d={t}");
    let sound = format!("sine=f=200:r=16000:d={t}");
    let mut cmd = Command::new(media::ffmpeg().unwrap());
    cmd.args(["-v", "error", "-f", "lavfi", "-i", &picture]);
    cmd.args(["-f", "lavfi", "-i", &sound]).arg(&film);
    media::run(&mut cmd).unwrap();
    let mut p = Project::new("Talk", kind, Canvas::landscape());
    let asset = ws
        .add_asset(&mut p, &dir, &film, AssetRole::Source)
        .unwrap();
    apply(&mut p, json!({ "op": "add_clip", "asset": asset }));
    let heard = Transcript {
        asset,
        provider: "test".into(),
        language: Some("en".into()),
        duration: t,
        words,
    };
    heard.save(&dir.join("transcript.json")).unwrap();
    let file = dir.join(PROJECT_FILE);
    p.save(&file).unwrap();
    Desk {
        _temp: temp,
        ws,
        file,
        p,
    }
}

/// The sentences of `text` that `p` still says whole, and none that it says in part.
fn says<'t>(desk: &Desk, p: &Project, text: &'t str) -> Vec<&'t str> {
    let heard = desk.words();
    let plays = |word: &TranscriptWord| {
        let middle = (word.start + word.end) / 2.0;
        p.main().items.iter().any(|item| {
            let clip = item.clip().unwrap();
            (clip.src_in..clip.src_out(item.duration)).contains(&middle)
        })
    };
    let mut words = heard.words.iter();
    let sentences = text.split_inclusive(['.', '?']).map(str::trim);
    let kept = sentences.filter(|sentence| {
        let words = words.by_ref().take(sentence.split_whitespace().count());
        let heard: Vec<bool> = words.map(plays).collect();
        let whole = heard.iter().all(|heard| *heard);
        assert!(whole || !heard.contains(&true), "in part: {sentence}");
        whole && !heard.is_empty()
    });
    kept.collect()
}

const MISSION: &str = "OSIRIS-REx is a mission to collect a sample of asteroid Bennu and return it \
    to Earth. The spacecraft launched in September and arrived at Bennu two years later. Orbiting \
    Bennu has some challenges that we have not seen before around larger bodies. \
    So the service of Bennu was really unexpected. We had expected to find large areas of sand, \
    essentially a beach. We realized that we were dealing with a rocky surface that was boulders \
    everywhere. There are some large boulders around the site, but we have an onboard hazard map \
    capability. If the spacecraft looks to be coming down onto a hazard, it will wave off at five \
    meters and back safely away. So although there are risks we are confident. \
    The surface of Bennu was really unexpected. We had expected to find large areas of sand. In \
    fact, we had designed to go to a beach. However, we have an onboard hazard map capability on \
    the spacecraft. So as we are descending, if the spacecraft discovers that it is coming down on \
    a hazard, it will do a wave off at the five meter point and safely back away. \
    The most exciting part of the mission is hard to choose. The team here has been working on it \
    for a number of years. Having a piece of Bennu on Earth will be valuable to generations to come.";

#[test]
fn an_answer_given_twice_is_heard_once() {
    let desk = talk(VideoKind::TalkingHeadLong, MISSION);
    let done = desk.run("cut_retakes");
    assert_eq!(done.title, "Cut 1 retake");
    let kept = says(&desk, &done.project, MISSION);
    let all: Vec<&str> = MISSION.split_inclusive(['.', '?']).map(str::trim).collect();
    assert_eq!(kept, [&all[..3], &all[9..]].concat());

    // Shorter still: it is told once, what it is about stays, and the time is kept.
    for target in [60.0, 45.0] {
        let done = desk.run(&format!("make_shorter length={target}"));
        let after = length(&done.project);
        assert!((target * 0.9..=target).contains(&after), "{after}");
        let kept = says(&desk, &done.project, MISSION);
        assert_eq!(kept[0], all[0]);
        assert!(
            kept.iter().all(|line| !all[3..9].contains(line)),
            "{kept:#?}"
        );
    }
}

#[test]
fn what_may_be_said_twice_is_offered_with_both_times() {
    let text = "Bees live together in a hive all year. The queen bee lays around two thousand eggs \
        every day. Worker bees collect nectar from the flowers outside. Now let me check my notes \
        for a moment. Every single day the queen lays about two thousand eggs. The workers bring \
        nectar home from flowers in the field. Honey is what they make of it for the winter.";
    let desk = talk(VideoKind::TalkingHeadLong, text);
    let why = desk.refuses("cut_retakes");
    let heard = desk.words();
    for line in ["The queen", "Every single"] {
        let mut pairs = heard.words.windows(2);
        let said = pairs.find(|w| format!("{} {}", w[0].text, w[1].text) == line);
        // The time given is that of the cut, which begins in the pause before.
        let start = said.unwrap()[0].start;
        let times = [start, start - 0.4].map(clock);
        assert!(times.iter().any(|at| why.contains(at)), "{times:?}: {why}");
    }
    let done = desk.run("cut_retakes which=all");
    let kept = says(&desk, &done.project, text).join(" ");
    assert_eq!(kept.matches("two thousand eggs").count(), 1, "{kept}");
}

#[test]
fn a_shorter_interview_keeps_the_question_with_its_answer() {
    let text = "Station, this is your studio in town. How do you hear me? We have you loud and \
        clear. So what does it feel like to finally live up there together? It is difficult to \
        describe. We trained in the same class for six years before the launch. To come through the \
        hatch and see my best friends made it even more special. Does it ever bother you that people \
        talk about your record all the time? That is something I have thought about a lot. In the \
        end the record is important because it shows what a crew can do. Many people find their own \
        way through stories of somebody who looks like them. What still needs to change to give \
        everybody the same chance? Any industry with long lead times has some old habits. We are \
        held to the same training standards as everybody else. The crew works together as one team. \
        What surprised you the most about being in space? The body forgets which way is down after a \
        few minutes. In the lab at home you always stand on the deck. Up here one minute later I \
        can work on the ceiling.";
    let desk = talk(VideoKind::Podcast, text);
    let all: Vec<&str> = text.split_inclusive(['.', '?']).map(str::trim).collect();
    for target in [60.0, 45.0, 30.0] {
        let done = desk.run(&format!("make_shorter length={target}"));
        let after = length(&done.project);
        assert!(
            (target * 0.85..=target).contains(&after),
            "{target}: {after}"
        );
        let kept = says(&desk, &done.project, text);
        for (at, line) in all.iter().enumerate() {
            // Its answer, or at least how that begins.
            if line.ends_with('?') && kept.contains(line) {
                assert!(kept.contains(&all[at + 1]), "{target}: no answer to {line}");
            }
        }
        let first = all.iter().position(|line| *line == kept[0]).unwrap();
        assert!(
            first == 0 || kept[0].ends_with('?'),
            "{target}: it opens on an answer: {}",
            kept[0]
        );
    }
}
