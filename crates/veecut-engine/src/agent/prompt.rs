//! The prompt for a note typed in Studio.

use std::fmt::Write as _;
use std::path::Path;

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

/// Optional evidence attached to a Studio note. Frame paths are relative to the project folder.
pub struct NoteAnnotation<'a> {
    pub region: Option<crate::project::Rect>,
    pub frame_path: Option<&'a Path>,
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
    let region = annotation.and_then(|annotation| annotation.region);
    let mut prompt = format!(
        "This note comes from VeeCut Studio. The editor is open on this project and previews every change as soon as you apply it.\n\
         Apply the note with veecut commands. To remove spoken words, run veecut cut-phrase \"exact words\" (add --occurrence N when the words repeat; veecut transcript-search \"exact words\" lists the matches; the MCP tools are cut_phrase and transcript_search). Use veecut ops for every other edit. To check the result you may run veecut frame, which saves a PNG in the project's .cache folder.\n\
         Do not run veecut render and do not open any file unless the note asks for a video.\n\
         Answer in one or two lines, then stop.\n\
         Project: {}\n",
        project.display()
    );
    if let Some((seconds, fps)) = playhead {
        let tc = format_timecode(seconds, fps);
        let _ = writeln!(prompt, "Playhead: {tc} ({seconds:.3} seconds).");
    } else if selected.is_empty() && region.is_none() && frame.is_none() {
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
    prompt.push_str("\nNote: ");
    prompt.push_str(note);
    prompt
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_prompt_sends_spoken_phrase_cuts_to_the_phrase_tools() {
        let prompt = studio_prompt(
            Path::new("/work/projects/talk"),
            "cut the part about pricing",
            None,
            &[],
            None,
        );
        for needle in [
            "veecut cut-phrase \"exact words\"",
            "--occurrence N",
            "veecut transcript-search",
            "cut_phrase and transcript_search",
            "Use veecut ops for every other edit",
            "Do not run veecut render",
            "Project: /work/projects/talk\nScope: Whole project.\n\nNote: cut the part about pricing",
        ] {
            assert!(prompt.contains(needle), "missing {needle:?} in {prompt}");
        }
        // The old blanket instruction sent phrase cuts through manual ops.
        assert!(!prompt.contains("Apply the note with veecut ops"));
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
            Some(NoteAnnotation {
                region: None,
                frame_path: None,
            }),
        );
        assert!(wide.contains("Scope: Whole project."));
    }
}
