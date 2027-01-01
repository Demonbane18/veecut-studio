//! What typed requests are read as.

use super::*;
use crate::project::{ItemBody, TextPreset};

fn written(found: &[Match]) -> String {
    if found.is_empty() {
        return "-".into();
    }
    found
        .iter()
        .map(|m| {
            let inputs: Vec<String> = m.inputs.iter().map(|(k, v)| format!("{k}={v}")).collect();
            [m.action.to_string(), inputs.join(" ")]
                .join(" ")
                .trim()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join(" ; ")
}

/// `expected` with its inputs in the order [`written`] puts them.
fn sorted(expected: &str) -> String {
    expected
        .split(" ; ")
        .map(|step| {
            // Values may hold spaces, so an input starts at each `name=`.
            let mut inputs: Vec<String> = Vec::new();
            let mut words = step.split(' ');
            let action = words.next().unwrap_or_default().to_string();
            for word in words {
                match inputs.last_mut() {
                    Some(last) if !word.contains('=') => *last = format!("{last} {word}"),
                    _ => inputs.push(word.to_string()),
                }
            }
            inputs.sort();
            [vec![action], inputs].concat().join(" ")
        })
        .collect::<Vec<_>>()
        .join(" ; ")
}

/// How well the table in `file` is read: every wrong line, then precision and recall. Without
/// `inputs` only the actions count.
fn score(file: &str, inputs: bool, scene: &Scene) -> (Vec<String>, f64, f64) {
    let (mut wrong, mut acted, mut right, mut wanted) = (Vec::new(), 0, 0, 0);
    for line in file
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let (request, expected) = line.rsplit_once(" | ").unwrap();
        let expected = sorted(expected.trim());
        let mut found = written(&understand(request.trim(), scene));
        if !inputs {
            let ids: Vec<&str> = found
                .split(" ; ")
                .map(|step| step.split(' ').next().unwrap_or_default())
                .collect();
            found = ids.join(" ; ");
        }
        acted += usize::from(found != "-");
        wanted += usize::from(expected != "-");
        if means(&found, &expected) {
            right += usize::from(expected != "-");
        } else {
            wrong.push(format!(
                "{request}\n    wanted {expected}\n    found  {found}"
            ));
        }
    }
    (
        wrong,
        right as f64 / f64::from(acted.max(1) as u32),
        right as f64 / f64::from(wanted.max(1) as u32),
    )
}

/// Whether two readings are the same. Times count from the length of the sample recording, which
/// some versions of ffmpeg make two frames longer.
fn means(found: &str, expected: &str) -> bool {
    let near = |(found, expected): (&str, &str)| {
        let number = |word: &str| word.rsplit('=').next()?.parse::<f64>().ok();
        let name = |word: &str| word.split('=').next().map(str::to_owned);
        found == expected
            || name(found) == name(expected)
                && matches!((number(found), number(expected)), (Some(a), Some(b)) if (a - b).abs() < 0.1)
    };
    let (found, expected) = (found.split(' '), expected.split(' '));
    found.clone().count() == expected.clone().count() && found.zip(expected).all(near)
}

#[test]
fn requests_mean_what_people_say() {
    let plain = desk();
    let mut three = desk();
    for t in [9.0, 18.0] {
        apply(&mut three.p, json!({ "op": "split", "at": t }));
    }
    let picked = [three.p.main().items[1].id.clone()];
    for (file, scene) in [
        (include_str!("requests.txt"), plain.scene(4.0, &[])),
        (include_str!("picked.txt"), three.scene(4.0, &picked)),
    ] {
        let (wrong, precision, recall) = score(file, true, &scene);
        println!("precision {precision:.3}, recall {recall:.3}");
        assert!(
            wrong.is_empty(),
            "{} wrong:\n{}",
            wrong.len(),
            wrong.join("\n")
        );
    }
}

#[test]
fn a_presenters_name_can_be_an_added_title_or_name_tag() {
    for add in ["add_title text=Maria Santos", "name_tag name=Maria Santos"] {
        let mut desk = desk();
        desk.keep(add);
        let scene = desk.scene(0.0, &[]);
        let steps = understand("blur the presenter's name", &scene);
        assert!(!steps.iter().any(|step| step.action == "hide_text"));
        assert_eq!(
            written(&understand("blur all names on the screen", &scene)),
            "hide_text what=names"
        );
    }
}

#[test]
fn text_color_needs_one_kind_of_text() {
    let mut desk = desk();
    // The label a first cut puts on a fast stretch is not what "the text" means.
    desk.keep("add_title text=Welcome");
    let title = |p: &mut Project, preset: TextPreset, says: &str| {
        for item in p.tracks.iter_mut().flat_map(|track| &mut track.items) {
            if let ItemBody::Text(text) = &mut item.body {
                (text.preset, text.text) = (preset, says.into());
            }
        }
    };
    title(&mut desk.p, TextPreset::Label, "7× SPEED");
    assert_eq!(
        written(&understand("gawing dilaw yung text", &desk.scene(0.0, &[]))),
        "caption_style color=#FFE100"
    );
    title(&mut desk.p, TextPreset::Title, "Welcome");
    let scene = desk.scene(0.0, &[]);
    for request in ["gawing puti at dilaw yung text", "gawing dilaw yung text"] {
        assert!(understand(request, &scene).is_empty(), "{request}");
        assert_eq!(
            closest(request, &scene, 3).why.as_deref(),
            Some("There are captions and a title. Say which.")
        );
    }
    assert_eq!(
        written(&understand("gawing dilaw yung captions", &scene)),
        "caption_style color=#FFE100"
    );
}

#[test]
fn another_voice_is_asked_for_where_a_voice_reads_a_script() {
    let mut script = desk();
    let talk = script.p.clone();
    script.p.main_mut().items.clear();
    let names = crate::speak::voices();
    let named = names.iter().find(|voice| voice.name != "My voice");
    let name = &named.expect("there are voices").name;
    let named = format!("change_voice voice={name}");
    let asked = format!("change the voice to {}", name.to_lowercase());
    for (request, expected) in [
        ("another voice", "change_voice"),
        ("ibang boses naman", "change_voice"),
        ("change the voice to a man", "change_voice voice=man"),
        ("gawing babae yung boses", "change_voice voice=woman"),
        ("use a male voice pls", "change_voice voice=man"),
        ("change the voice to Miles", "change_voice voice=Miles"),
        (asked.as_str(), named.as_str()),
    ] {
        let found = written(&understand(request, &script.scene(0.0, &[])));
        assert_eq!(found, expected, "{request}");
    }
    // These are about how it sounds.
    for request in [
        "make the voice louder",
        "make the voice deeper",
        "robot voice",
    ] {
        let found = written(&understand(request, &script.scene(0.0, &[])));
        assert!(!found.starts_with("change_voice"), "{request}: {found}");
    }
    // Nobody swaps the voice of somebody on camera.
    script.p = talk;
    let found = understand("change the voice to a man", &script.scene(0.0, &[]));
    assert_eq!(written(&found), "-");
}

/// Requests the dictionary was not written from. A miss costs an agent run; a wrong reading costs
/// trust, so precision may not slip.
#[test]
fn requests_other_people_wrote_are_read_or_left_alone() {
    for (name, text, right, understood) in [
        ("others", include_str!("others.txt"), 0.995, 0.85),
        ("newer", include_str!("newer.txt"), 0.985, 0.5),
    ] {
        let (wrong, precision, recall) = score(text, false, &desk().scene(4.0, &[]));
        let missed = wrong.join("\n");
        println!("{name}: precision {precision:.3}, recall {recall:.3}\n{missed}");
        assert!(
            precision > right && recall > understood,
            "{name}: precision {precision:.3}, recall {recall:.3}:\n{missed}"
        );
    }
}

#[test]
fn what_only_higgsfield_makes_is_got_ready_with_the_words_and_nothing_else_is() {
    let desk = desk();
    let scene = desk.scene(4.0, &[]);
    let song = |words: &str| Some(Paid::Song(words.into()));
    let sound = |words: &str| Some(Paid::Sound(words.into()));
    let voice = |text: &str| {
        Some(Paid::Voice {
            text: text.into(),
            voice: None,
        })
    };
    for (request, wanted) in [
        ("make a song about my cat", song("song about my cat")),
        (
            "Make me a happy song for Lola's birthday!",
            song("happy song for Lola's birthday!"),
        ),
        (
            "gawa ka ng kanta tungkol sa pusa ko",
            song("kanta tungkol sa pusa ko"),
        ),
        (
            "pwede bang gumawa ka ng jingle para sa tindahan ko?",
            song("jingle para sa tindahan ko"),
        ),
        (
            "write a sad song, slow and only piano",
            song("sad song, slow and only piano"),
        ),
        (
            "make music about the sea with Higgsfield",
            song("music about the sea"),
        ),
        ("use Higgsfield to make a song", song("")),
        (
            "make a sound of a dog barking twice",
            sound("dog barking twice"),
        ),
        ("gawa ka ng tunog ng tahol ng aso", sound("tahol ng aso")),
        (
            "generate sound effects of rain on a tin roof",
            sound("rain on a tin roof"),
        ),
        ("make a creaky door sound", sound("creaky door sound")),
        ("use a Higgsfield voice", voice("")),
        ("gamitin mo ang boses ng Higgsfield", voice("")),
        (
            "read \"Hello po\" in a voice from higgsfield",
            voice("Hello po"),
        ),
        // About what is there, or free.
        ("make the song louder", None),
        ("make my video a song", None),
        ("make me sound like Morgan Freeman", None),
        ("make it sound more confident", None),
        ("add music", None),
        ("make a whoosh sound", None),
        ("cut the pauses", None),
    ] {
        assert_eq!(paid(request, &scene), wanted, "{request}");
    }
    // Whatever people asked for before still means what it meant.
    let tables = [
        include_str!("requests.txt"),
        include_str!("others.txt"),
        include_str!("newer.txt"),
    ];
    let requests = tables.iter().flat_map(|table| table.lines());
    let requests = requests.filter_map(|line| Some(line.rsplit_once(" | ")?.0.trim()));
    let new: Vec<&str> = requests.filter(|r| paid(r, &scene).is_some()).collect();
    assert_eq!(
        new,
        [
            "gumawa ng bagong kanta para sa background",
            "gawan mo ko ng sariling kanta tungkol sa tindahan ko",
            "gawan mo ako ng kanta tungkol sa tindahan ko",
        ]
    );
}
