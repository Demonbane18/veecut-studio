//! The prompt for a note typed in Studio.

use std::fmt::Write as _;
use std::path::Path;

use crate::project::PROJECT_FILE;

/// A selected timeline item's stable IDs and short, human-readable names.
pub struct SelectedItem<'a> {
    pub id: &'a str,
    pub track_id: &'a str,
    pub track: &'a str,
    pub label: &'a str,
}

/// Frame timecode using nominal frames per second, without drop-frame numbering.
pub fn format_timecode(seconds: f64, fps: f64) -> String {
    let nominal = fps.round().max(1.0) as u64;
    let frames = (seconds.max(0.0) * fps).round() as u64;
    let seconds = frames / nominal;
    format!(
        "{:02}:{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60,
        frames % nominal
    )
}

/// A marked interval starts at the note's playhead. The end is exclusive, like render ranges.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NoteSection {
    pub until: f64,
    pub preview: [u32; 2],
}

/// Optional evidence attached to a Studio note. Frame paths are relative to the project folder.
#[derive(Default)]
pub struct NoteAnnotation<'a> {
    pub section: Option<NoteSection>,
    pub region: Option<crate::project::Rect>,
    pub frame_path: Option<&'a Path>,
    /// What the note calls "clip 1" or "area 2", one line each.
    pub things: &'a [String],
    /// The request before this one and what it changed, for a note such as "a bit bigger".
    pub before: Option<(&'a str, &'a str)>,
    /// The agent may design outside VeeCut's commands; [`super::run`] adds how.
    pub free_hand: bool,
}

/// The prompt for a note typed in Studio. The editor previews every change as it lands, so the
/// agent has no reason to render or open a video unless the note asks for one.
pub fn studio_prompt(
    project: &Path,
    note: &str,
    playhead: Option<(f64, f64)>,
    selected: &[SelectedItem<'_>],
    annotation: Option<NoteAnnotation<'_>>,
) -> String {
    let frame = annotation
        .as_ref()
        .and_then(|annotation| annotation.frame_path)
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
                && path
                    .components()
                    .all(|part| matches!(part, std::path::Component::Normal(_)))
        });
    let section = annotation.as_ref().and_then(|a| a.section);
    let region = annotation.as_ref().and_then(|a| a.region);
    let things = annotation.as_ref().map_or(&[][..], |a| a.things);
    let before = annotation.as_ref().and_then(|a| a.before);
    let limits = if annotation.as_ref().is_some_and(|a| a.free_hand) {
        "When the note asks for a design these cannot make, or a better one, use your free hand and bring the result in with veecut add and add_clip."
    } else {
        "Run each veecut command by itself, without cd, echo or python: nothing else is allowed."
    };
    // Without a name a command changes the project that was changed last, which can be another one.
    let folder = match project.file_name() {
        Some(name) if name == PROJECT_FILE => project.parent().unwrap_or(project),
        _ => project,
    };
    let name = match (
        folder.parent().and_then(Path::file_name),
        folder.file_name(),
    ) {
        (Some(projects), Some(slug)) if projects == "projects" => slug.to_string_lossy(),
        _ => format!("\"{}\"", folder.display()).into(),
    };
    let mut prompt = format!(
        "This note comes from VeeCut Studio. The editor is open on this project and previews every change as soon as you apply it.\n\
         Apply the note with veecut commands, or with the MCP tools of the same names. Name the project in each of them, or another one may change: -p {name}, or project over MCP.\n\
         1. Try veecut do \"THE NOTE\" -p {name} first. It makes the common changes from plain words, without ids or times, and changes nothing when it does not understand. Leave out what only says to keep the rest. veecut do --list has every action with its inputs.\n\
         2. To remove spoken words, run veecut cut-phrase \"exact words\" -p {name} (add --occurrence N when the words repeat; veecut transcript-search \"exact words\" lists the matches).\n\
         3. New clips of a long recording are projects of their own: veecut edit inbox/FILE --kind clips --about \"words said in them\" --clips N --no-render makes them.\n\
         4. For anything else use veecut ops. veecut status --json has the ids and values, veecut schema every op with its fields on one page.\n\
         {limits}\n\
         To check the result you may run veecut frame, which saves a PNG in the project's .cache folder.\n\
         Do not run veecut render and do not open any file unless the note asks for a video.\n\
         Answer in one or two lines, then stop.\n\
         Project: {}\n",
        project.display()
    );
    if let Some((seconds, fps)) = playhead {
        let tc = format_timecode(seconds, fps);
        let _ = writeln!(prompt, "Playhead: {tc} ({seconds:.3} seconds).");
        if let Some(NoteSection {
            until,
            preview: [width, height],
        }) = section
        {
            let first = (seconds * fps).round() as u64;
            let last = ((until * fps).round() as u64).saturating_sub(1);
            let _ = writeln!(
                prompt,
                "Scope: only timeline frames {first} through {last} inclusive (zero-based, {fps} fps). Start {seconds} s, end {until} s exclusive. Ask before changing anything outside this section.\n\
                 Export preview: {width} × {height}. Keep the project canvas unchanged unless asked."
            );
        }
    } else if selected.is_empty() && region.is_none() && frame.is_none() && things.is_empty() {
        prompt.push_str("Scope: Whole project.\n");
    }
    if !selected.is_empty() {
        prompt.push_str("Selected items:\n");
        for item in selected {
            let _ = writeln!(
                prompt,
                "- Item {:?} on track {:?} ({:?}), label {:?}",
                item.id, item.track_id, item.track, item.label
            );
        }
    }
    if let Some(region) = region {
        let _ = writeln!(
            prompt,
            "Circled region (fractions of the canvas from its top-left): x={:.4}, y={:.4}, width={:.4}, height={:.4}.",
            region.x, region.y, region.w, region.h,
        );
    }
    if let Some(frame) = frame {
        let _ = writeln!(
            prompt,
            "The note includes a check frame at {frame:?}, relative to the project folder. You may open this PNG to see the marked area.",
        );
    }
    if !things.is_empty() {
        prompt.push_str("The note calls these by name:\n");
        for thing in things {
            let _ = writeln!(prompt, "- {thing}");
        }
    }
    if let Some((words, changes)) = before {
        let _ = writeln!(
            prompt,
            "The request before this one was {words:?}. It is done: {changes}."
        );
    }
    prompt.push_str("\nNote: ");
    prompt.push_str(note);
    prompt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_prompt_names_the_simplest_way_first() {
        let prompt = studio_prompt(
            Path::new("/work/projects/talk"),
            "cut the part about pricing",
            None,
            &[],
            None,
        );
        let ways = ["veecut do \"", "veecut cut-phrase \"", "veecut ops"];
        let places = ways.map(|way| prompt.find(way).expect(way));
        assert!(places.is_sorted(), "{prompt}");
        // Of three clips the open one changes, whichever was changed last.
        assert!(
            prompt.contains("veecut do \"THE NOTE\" -p talk "),
            "{prompt}"
        );
        let elsewhere = studio_prompt(Path::new("/a b/talk/project.json"), "", None, &[], None);
        assert!(elsewhere.contains("-p \"/a b/talk\" "), "{elsewhere}");
        for needle in [
            "--occurrence N",
            "veecut transcript-search",
            "Do not run veecut render",
            "Project: /work/projects/talk\nScope: Whole project.\n\nNote: cut the part about pricing",
        ] {
            assert!(prompt.contains(needle), "missing {needle:?} in {prompt}");
        }
    }

    #[test]
    fn studio_prompt_names_time_and_selected_items() {
        let prompt = studio_prompt(
            Path::new("/work/projects/talk"),
            "Make this bigger",
            Some((5.1, 30.0)),
            &[
                SelectedItem {
                    id: "text-12",
                    track_id: "text",
                    track: "Titles",
                    label: "Opening",
                },
                SelectedItem {
                    id: "caption-3",
                    track_id: "captions",
                    track: "Captions",
                    label: "Welcome",
                },
            ],
            None,
        );
        for needle in [
            "00:00:05:03 (5.100 seconds)",
            "text-12",
            "Titles",
            "Opening",
            "caption-3",
            "Captions",
            "Welcome",
            "Make this bigger",
        ] {
            assert!(prompt.contains(needle), "missing {needle:?} in {prompt}");
        }
        let wide = studio_prompt(
            Path::new("/work/projects/talk"),
            "Tighten this",
            None,
            &[],
            None,
        );
        assert!(wide.contains("Scope: Whole project."));
        assert!(!wide.contains("Playhead:"));
    }

    #[test]
    fn a_section_note_names_one_exact_frame_without_offering_a_file() {
        let fps = 30000.0 / 1001.0;
        let until = 61.0 / fps;
        let prompt = studio_prompt(
            Path::new("/work/projects/talk"),
            "Move the caption down",
            Some((60.0 / fps, fps)),
            &[],
            Some(NoteAnnotation {
                section: Some(NoteSection {
                    until,
                    preview: [1920, 1080],
                }),
                ..Default::default()
            }),
        );
        assert!(prompt.contains("only timeline frames 60 through 60 inclusive"));
        assert!(prompt.contains(&format!("end {until} s exclusive")));
        assert!(prompt.contains("Export preview: 1920 × 1080"));
        assert!(prompt.contains("Do not run veecut render"));
        assert!(!prompt.contains("Whole project") && !prompt.contains("check frame at"));
        assert!(prompt.ends_with("Note: Move the caption down"));
    }

    #[test]
    fn a_note_that_points_says_what_its_words_stand_for() {
        let things = [
            "clip 1: item \"clip-4\"".to_string(),
            "area 2: at 3 s".into(),
        ];
        let prompt = studio_prompt(
            Path::new("/work/projects/talk"),
            "Slow down clip 1 and put an arrow on area 2",
            None,
            &[],
            Some(NoteAnnotation {
                things: &things,
                before: Some(("bigger captions", "Captions bigger")),
                ..Default::default()
            }),
        );
        assert!(prompt.contains("- clip 1: item \"clip-4\"\n- area 2: at 3 s\n"));
        assert!(prompt.contains("was \"bigger captions\". It is done: Captions bigger."));
        assert!(!prompt.contains("Whole project"));
    }

    #[test]
    fn studio_note_prompt_names_the_region_and_only_includes_a_project_relative_frame() {
        let prompt = |frame_path| {
            studio_prompt(
                Path::new("/work/projects/talk"),
                "Make this bigger",
                Some((6.0, 30.0)),
                &[],
                Some(NoteAnnotation {
                    region: Some(crate::project::Rect {
                        x: 0.125,
                        y: 0.5,
                        w: 0.25,
                        h: 0.25,
                    }),
                    frame_path: Some(Path::new(frame_path)),
                    ..Default::default()
                }),
            )
        };
        let anchored = prompt(".cache/notes/frame.png");
        assert!(anchored.contains("00:00:06:00 (6.000 seconds)"));
        assert!(anchored.contains("x=0.1250, y=0.5000, width=0.2500, height=0.2500"));
        assert!(anchored.contains(r#"check frame at ".cache/notes/frame.png""#));
        assert!(!prompt("../secret.png").contains("secret.png"));
        assert!(!prompt("/tmp/secret.png").contains("secret.png"));
        assert!(!prompt("notes.txt").contains("notes.txt"));
        let wide = studio_prompt(
            Path::new("/work/projects/talk"),
            "Tighten this",
            None,
            &[],
            Some(NoteAnnotation::default()),
        );
        assert!(wide.contains("Scope: Whole project."));
    }
}
