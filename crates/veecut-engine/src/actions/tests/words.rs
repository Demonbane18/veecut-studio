//! Editing by the words: what a person reads, searches, cuts and groups in the Captions tab.

use super::*;
use crate::captions;
use crate::project::{CaptionMode, ItemBody};

#[test]
fn words_and_pauses_are_cut_by_hand_as_the_actions_cut_them() {
    let desk = desk();
    let scene = desk.scene(0.0, &[]);
    measure(&scene, &Stop::default()).unwrap();
    let said = spoken(&scene).unwrap();
    let words = said.words();
    assert_eq!(words.len(), desk.words().words.len());
    assert!(words.windows(2).all(|w| w[0].start <= w[1].start));

    // The marks between the words are the pauses the button takes out, all of them.
    let all = cut(&desk.p, said.pauses.clone()).unwrap();
    assert_eq!(all.tracks, desk.run("cut_pauses").project.tracks);
    // One of them alone takes only its own time.
    let (from, to) = said.pauses[0];
    let one = cut(&desk.p, vec![(from, to)]).unwrap();
    assert!((desk.p.duration() - one.duration() - (to - from)).abs() < 0.05);

    // A few words go with the quiet around them, as a phrase does.
    let phrase: Vec<&str> = words[3..6].iter().map(|w| w.text.as_str()).collect();
    let phrase = phrase.join(" ");
    let by_hand = cut(&desk.p, vec![said.stretch(&(3..6))]).unwrap();
    let by_name = desk.run(&format!("cut_phrase phrase={phrase}")).project;
    assert_eq!(by_hand.tracks, by_name.tracks);
    let everything = said.stretch(&(0..words.len()));
    assert!(cut(&desk.p, vec![everything]).is_err());
    assert!(cut(&desk.p, Vec::new()).unwrap_err().is::<NothingToDo>());
}

#[test]
fn a_search_finds_words_while_they_are_typed() {
    let desk = desk();
    let said = spoken(&desk.scene(0.0, &[])).unwrap();
    let words = said.words();
    let text = |i: usize| {
        let letters = words[i].text.chars().filter(|c| c.is_alphanumeric());
        letters.collect::<String>().to_lowercase()
    };
    // The longest word, half typed after the one before it.
    let long = (1..words.len()).max_by_key(|&i| text(i).len()).unwrap();
    let typed = format!("{} {}", text(long - 1), &text(long)[..4]);
    let (found, near) = said.search(&typed);
    assert!(
        !near && found.contains(&(long - 1..long + 1)),
        "{typed}: {found:?}"
    );
    // A slip of the finger still finds it, and nonsense does not.
    let slip = format!("{}q", text(long));
    let (found, near) = said.search(&slip);
    let same = |range: &std::ops::Range<usize>| range.clone().any(|i| text(i) == text(long));
    assert!(near && found.len() == 1 && same(&found[0]), "{slip}");
    assert!(said.search("xylophone quartz").0.is_empty());
    assert!(said.search("  ").0.is_empty());
}

#[test]
fn a_look_can_be_chosen_for_captions_without_a_video() {
    let desk = desk();
    let looks = caption_looks();
    assert_eq!(looks.len(), 6);
    assert_eq!(looks[0].0, "Big yellow");
    // Only a voice so far: the captions are there and nothing is on the main track.
    let mut p = desk.p.clone();
    p.main_mut().items.clear();
    let shown = |p: &Project| -> Vec<String> {
        let words = captions::current(p)
            .iter()
            .flat_map(|page| match &page.body {
                ItemBody::Caption(page) => page.words.iter().map(|w| w.text.clone()),
                _ => unreachable!(),
            });
        words.collect()
    };
    for (name, look) in &looks {
        let styled = restyle_captions(&p, look).unwrap();
        assert_eq!(styled.captions.mode, look.mode, "{name}");
        assert_eq!(shown(&styled), shown(&p), "{name}");
        p = styled;
    }
    // With a video, by its name and by its look are the same.
    let by_name = desk.run("caption_style style=karaoke").project;
    let karaoke = &looks.iter().find(|look| look.0 == "Karaoke").unwrap().1;
    assert_eq!(restyle_captions(&desk.p, karaoke).unwrap(), by_name);

    // Fewer words a page take effect at once, and hidden captions show again.
    let mut few = desk.p.clone();
    few.captions.max_words = 1;
    few.captions.mode = CaptionMode::Off;
    let single = regroup_captions(&few).unwrap();
    assert_ne!(single.captions.mode, CaptionMode::Off);
    let pages = captions::current(&single).len();
    assert!(pages > captions::current(&desk.p).len());
    assert_eq!(shown(&single), shown(&desk.p));
}
