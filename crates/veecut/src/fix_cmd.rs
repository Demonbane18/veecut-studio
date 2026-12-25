//! What the command line and the MCP tools add to a sentence that has a way out: the command.

use anyhow::Error;
use veecut_engine::fix::{Fix, Stuck};
use veecut_engine::recipes::quoted;

/// An error as it is printed, with the command that helps.
pub fn printed(error: &Error) -> String {
    let said = without_codes(&format!("{error:#}"));
    match error.downcast_ref::<Stuck>() {
        Some(stuck) => format!("{said}\n{}", how(&stuck.fix)),
        None => said,
    }
}

/// `text` without the "(os error 2)" that Rust puts behind what the system says.
fn without_codes(text: &str) -> String {
    let mut parts = text.split(" (os error ");
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let rest = part.trim_start_matches(|c: char| c.is_ascii_digit() || c == '-');
        out.push_str(rest.strip_prefix(')').unwrap_or(rest));
    }
    out
}

pub fn how(fix: &Fix) -> String {
    match fix {
        Fix::OpeningTitle => "`veecut do add_hook text=\"Your words\"` adds one.".into(),
        Fix::Pictures => {
            "`veecut do find_pictures` asks free picture sites for words of the script. Or give your own with --broll FILES.".into()
        }
        Fix::Music => "`veecut do add_music` plays calm music that VeeCut makes itself. For a song of your own add `file=SONG`.".into(),
        Fix::Lyrics => "Give them as an LRC file with --copy FILE.".into(),
        Fix::SwapFound => "`veecut sources` lists each source and licence. `veecut find` and `veecut fetch` get another one.".into(),
        Fix::SearchFailed { why } => why.join("\n"),
        Fix::BigWord { at, seconds, word } => {
            format!("Run `veecut cutout --at {at:.2} --dur {seconds:.2} --mega {}`.", quoted(word))
        }
        Fix::FetchPicture { job, project, at } => format!(
            "Run `veecut generate wait {job} -p {} --add --at {at:.2}`. It costs nothing.",
            quoted(project)
        ),
        Fix::ShowWhole => "`veecut do fill_sides` shows whole pictures.".into(),
        Fix::OneByOne { files } => {
            let each = |file| format!("veecut edit {} --kind clips", quoted(file));
            let each: Vec<String> = files.iter().map(|file| each(file)).collect();
            format!("Run it for each:\n{}", each.join("\n"))
        }
        Fix::Podcast => "Use --kind podcast for that.".into(),
        Fix::PickVoice => "`veecut voices` lists them.".into(),
        Fix::RecordMyVoice => "Add one with `veecut voices --my-voice FILE --consent`.".into(),
        Fix::Key { name } => format!("Put {name}=... in the .env file of your workspace."),
        Fix::Relink => "`veecut relink` finds a file that moved.".into(),
    }
}
