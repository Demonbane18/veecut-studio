//! What a video is called when nobody gave it a name.

use std::path::Path;

use super::sample;
use crate::media;
use crate::project::{AssetKind, VideoKind};

/// The longest name taken from a file.
const LONGEST: usize = 48;

/// What a video made from `files` is called: the name somebody gave the first of them, or the kind
/// and the day, such as "Short video, Dec 25". One of several clips does not give the whole its name.
pub fn video_name<'a>(files: impl IntoIterator<Item = &'a Path>, kind: VideoKind) -> String {
    let mut files = files.into_iter().peekable();
    let first = files.peek().copied();
    let shows = |file: &&Path| {
        let kind = media::kind_by_name(file);
        matches!(kind, Some(AssetKind::Video | AssetKind::Image))
    };
    let several = files.filter(shows).nth(1).is_some();
    let first = first.filter(|_| !several);
    first.and_then(chosen_name).unwrap_or_else(|| {
        let kind = match kind {
            VideoKind::TalkingHeadShort => "Short video",
            VideoKind::TalkingHeadLong => "Long video",
            VideoKind::Tutorial => "Tutorial",
            VideoKind::Podcast => "Podcast",
            VideoKind::Clips => "Best moments",
            VideoKind::Vlog => "Vlog",
            VideoKind::Explainer => "Faceless video",
            VideoKind::Promo => "Promo",
            VideoKind::MusicVideo => "Music video",
            VideoKind::Documentary => "Documentary",
        };
        format!("{kind}, {}", chrono::Local::now().format("%b %-d"))
    })
}

/// The name somebody gave a file or folder, in words: "first_take-2.mp4" is "first take 2". None
/// for one that a camera, a phone or an archive made up.
pub fn chosen_name(path: &Path) -> Option<String> {
    if path.ends_with(sample::SAMPLE_NAME) {
        return Some(sample::SAMPLE_TITLE.into());
    }
    let name = match path.is_dir() {
        true => path.file_name(),
        false => path.file_stem(),
    };
    let name = name?.to_string_lossy();
    // Archives say after a ~ how large the copy is.
    let name = name.split('~').next().unwrap_or_default();
    let words: Vec<&str> = name
        .split(['_', '-', '.', ' '])
        .filter(|word| !word.is_empty())
        .collect();
    if words.is_empty() || made_up(&words) {
        return None;
    }
    Some(short(words))
}

/// The name of a video that shows this line first: "Built piece by piece." is "Built piece by
/// piece".
pub(super) fn from_line(line: &str) -> String {
    let end = |c: char| c.is_ascii_punctuation() && !matches!(c, '!' | '?' | ')');
    let name = short(line.split_whitespace());
    let name = name.trim_matches(end);
    if name.is_empty() { line } else { name }.to_owned()
}

/// As many of `words` as fit a name.
fn short<'a>(words: impl IntoIterator<Item = &'a str>) -> String {
    let mut short = String::new();
    for word in words {
        if !short.is_empty() && short.chars().count() + 1 + word.chars().count() > LONGEST {
            break;
        }
        if !short.is_empty() {
            short.push(' ');
        }
        short.push_str(word);
    }
    short
}

fn made_up(words: &[&str]) -> bool {
    /// What cameras and phones begin a name with, before its number.
    const CAMERAS: [&str; 20] = [
        "img", "vid", "mov", "mvi", "dsc", "dscn", "dscf", "cimg", "gopr", "gp", "gh", "gx", "gl",
        "dji", "pxl", "sam", "p", "c", "aud", "rec",
    ];
    /// What apps call a recording.
    const APPS: [&str; 7] = [
        "screen recording",
        "screenrecording",
        "screen shot",
        "screenshot",
        "whatsapp",
        "new recording",
        "untitled",
    ];
    let digits = |word: &str| word.chars().filter(char::is_ascii_digit).count();
    let number = |word: &str| digits(word) == word.len();
    let long_number = |word: &&str| {
        let runs = word.split(|c: char| !c.is_ascii_digit());
        runs.map(str::len).max().unwrap_or(0) >= 5
    };
    // Letters and figures in no order, as in a download.
    let code =
        |word: &&str| word.len() >= 10 && digits(word) >= 3 && word.len() - digits(word) >= 3;
    let first = words[0].to_lowercase();
    let letters = first.trim_end_matches(|c: char| c.is_ascii_digit());
    let after = &first[letters.len()..];
    let counted = after.len() >= 3
        || after.is_empty()
            && words
                .get(1)
                .is_some_and(|word| word.len() >= 3 && number(word));
    let all = words.join(" ").to_lowercase();
    words.iter().all(|word| number(word))
        || words.iter().any(long_number)
        || words.iter().any(code)
        || CAMERAS.contains(&letters) && counted
        || APPS.iter().any(|app| all.starts_with(app))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_somebody_chose_stays_and_a_camera_name_becomes_kind_and_day() {
        let name = |file: &str| chosen_name(Path::new(file));
        for (file, chosen) in [
            ("first_take-2.mp4", "first take 2"),
            ("Trip to Baguio 2025.mov", "Trip to Baguio 2025"),
            ("beach.party.mp4", "beach party"),
            ("Gopro tips.mp4", "Gopro tips"),
            ("part 3.mp4", "part 3"),
            (
                "Why I stopped editing on my phone and what I do instead now.mp4",
                "Why I stopped editing on my phone and what I do",
            ),
        ] {
            assert_eq!(name(file).as_deref(), Some(chosen), "{file}");
        }
        for file in [
            "GSFC_20180124_m12825_Katelynn_Greer~medium.mp4",
            "0130_MSFC_SLS_XP02_Bruce_Tiller_SLS_Booster_Arrival_SB_06122020~medium.mp4",
            "IMG_0130.MOV",
            "DSC01234.mp4",
            "DSC_0042.MP4",
            "GOPR0034.MP4",
            "GX010034.MP4",
            "C0001.MP4",
            "VID_20251225_101112.mp4",
            "Screen Recording 2025-12-25 at 10.11.12.mov",
            "2025-12-25.mp4",
            "v09044g40000cq7f.mp4",
        ] {
            assert_eq!(name(file), None, "{file}");
        }
        let today = chrono::Local::now().format("%b %-d").to_string();
        let file = Path::new("IMG_0130.MOV");
        let made = video_name([file], VideoKind::TalkingHeadShort);
        assert_eq!(made, format!("Short video, {today}"));
        let cameras = ["cam a left.mp4", "cam b right.mp4"].map(Path::new);
        let one = video_name([cameras[0], Path::new("lines.txt")], VideoKind::Podcast);
        assert_eq!(one, "cam a left");
        assert_eq!(
            video_name(cameras, VideoKind::Podcast),
            format!("Podcast, {today}")
        );
        assert_eq!(from_line("Built piece by piece."), "Built piece by piece");
        assert_eq!(from_line("Ready?"), "Ready?");
    }
}
