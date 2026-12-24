//! What typed requests are read as.

use super::*;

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
        if found == expected {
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

/// SCRATCH, not for the release: how each line of $VEECUT_SENTENCES is read, plainly, with music in
/// the edit, and with the second of three clips selected.
#[test]
#[ignore]
fn scratch() {
    let sentences = std::fs::read_to_string(std::env::var("VEECUT_SENTENCES").unwrap()).unwrap();
    let plain = desk();
    let mut song = desk();
    song.keep("add_music file=sunday-drive.mp3");
    let mut three = desk();
    for t in [9.0, 18.0] {
        apply(&mut three.p, json!({ "op": "split", "at": t }));
    }
    let picked = vec![three.p.main().items[1].id.clone()];
    for line in sentences.lines() {
        let Some((request, expected)) = line.rsplit_once(" | ") else {
            println!("{line}");
            continue;
        };
        let expected = sorted(expected.trim());
        let read = |desk: &Desk, picked: &[String]| {
            written(&understand(request.trim(), &desk.scene(4.0, picked)))
        };
        let (a, b, c) = (read(&plain, &[]), read(&song, &[]), read(&three, &picked));
        let ok = if a == expected { "ok " } else { "BAD" };
        println!(
            "{ok} {request} | {a} | song: {} | picked: {}{}",
            if b == a { "same" } else { &b },
            if c == a { "same" } else { &c },
            if a == expected {
                String::new()
            } else {
                format!(" | wanted {expected}")
            }
        );
    }
}
