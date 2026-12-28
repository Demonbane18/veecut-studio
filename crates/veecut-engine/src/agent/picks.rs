//! Styles and skills are add-ons: a run knows of one only when the person picked it, by naming it
//! in the request or by putting it on the edit. The rest stay out of the agent's sight, so what
//! happens to be installed never decides how a video looks.

use std::collections::BTreeSet;
use std::path::Path;

use crate::skills;
use crate::workspace::Workspace;

/// The skill that explains VeeCut itself. Every run has it.
const CORE: &str = "veecut";

/// The workspace's styles and skills in one run, by folder name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Picks {
    /// Named in the request.
    pub(super) asked: Vec<String>,
    /// Already on the edit.
    pub(super) applied: Vec<String>,
    /// The others.
    pub(super) hidden: Vec<String>,
}

impl Picks {
    /// `words` are what the person typed, without what VeeCut puts around them, and `extra` the
    /// names given beside them, as with `veecut agent --skill`.
    pub(super) fn of(
        ws: &Workspace,
        words: &str,
        project: Option<&Path>,
        extra: &[String],
    ) -> Self {
        let mut names = BTreeSet::new();
        for dir in ws.skill_dirs() {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name != CORE && entry.path().join("SKILL.md").is_file() {
                    names.insert(name);
                }
            }
        }
        // By its whole id: another pack that took the name of the one on the edit is not picked.
        let project = project.and_then(|dir| ws.load_project(dir).ok());
        let parts = project
            .iter()
            .flat_map(|open| open.project.style_parts.values());
        let ids: BTreeSet<&str> = parts.map(|source| source.id.as_str()).collect();
        let on_it: BTreeSet<String> = if ids.is_empty() {
            BTreeSet::new()
        } else {
            let mine = skills::installed_skills(ws).unwrap_or_default();
            let same = mine
                .into_iter()
                .filter(|skill| ids.contains(skill.id().as_str()));
            same.map(|skill| skill.name).collect()
        };
        let words = words.to_lowercase();
        let mut picks = Self::default();
        for name in names {
            let given = extra.iter().any(|extra| extra.eq_ignore_ascii_case(&name));
            if given || names_it(&words, &name) {
                picks.asked.push(name);
            } else if on_it.contains(&name) {
                picks.applied.push(name);
            } else {
                picks.hidden.push(name);
            }
        }
        picks
    }

    /// What the agent may see besides VeeCut's own skill.
    pub(super) fn seen(&self) -> impl Iterator<Item = &String> {
        self.asked.iter().chain(&self.applied)
    }

    /// The words before the request, empty when nothing was picked.
    pub(super) fn briefing(&self, ws: &Workspace, free_hand: bool) -> String {
        // One made for Claude alone is only in its folder.
        let place = |name: &String| {
            let dirs = ws.skill_dirs();
            let file = |dir: &Path| dir.join(name).join("SKILL.md");
            let found = dirs.iter().map(|dir| file(dir)).find(|file| file.is_file());
            let file = found.unwrap_or_else(|| file(&dirs[0]));
            let file = file.strip_prefix(&ws.root).unwrap_or(&file);
            // Agents read a path with "/" on every system.
            let file = file
                .to_string_lossy()
                .replace(std::path::MAIN_SEPARATOR, "/");
            format!("{name} ({file})")
        };
        let list = |names: &[String]| names.iter().map(place).collect::<Vec<_>>().join(", ");
        let mut words = String::new();
        if !self.asked.is_empty() {
            words = format!(
                "The person picked this for the request: {}. Read it first and let it guide how the video looks and moves. No other added style or skill applies.\n",
                list(&self.asked)
            );
        }
        // Otherwise a small note on a styled edit would have the agent read the whole style.
        if free_hand && !self.applied.is_empty() {
            words.push_str(&format!(
                "The edit already has this style: {}. What you make should belong with it.\n",
                list(&self.applied)
            ));
        }
        words
    }
}

/// Whether lowercase `words` name the style or skill `name`: "use the arcade-motiongraphics skill",
/// "in Graphite style". A name of one plain word needs "skill", "style" or "look" after it, because
/// "canvas" and "captions" are also just words.
pub fn names_it(words: &str, name: &str) -> bool {
    let name = name.to_lowercase();
    let short = name.strip_prefix("veecut-").unwrap_or(&name);
    let spaced = short.replace(['-', '_'], " ");
    [name.as_str(), short, &spaced].into_iter().any(|name| {
        words.match_indices(name).any(|(at, _)| {
            let part = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '/' | '.');
            let (before, after) = (&words[..at], &words[at + name.len()..]);
            if before.chars().next_back().is_some_and(part)
                || after.starts_with(|c: char| part(c) && c != '.')
            {
                return false;
            }
            let mut next = after
                .split(|c: char| !c.is_alphanumeric())
                .filter(|word| !word.is_empty());
            let kinds = ["skill", "skills", "style", "styles", "look"];
            name.contains('-') || next.next().is_some_and(|word| kinds.contains(&word))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Canvas, StyleSource, VideoKind};

    #[test]
    fn a_run_sees_only_what_was_named_or_is_on_the_edit() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::init(dir.path()).unwrap();
        let (edit, mut project) = ws
            .create_project("Talk", VideoKind::default(), Canvas::new(90, 160))
            .unwrap();
        let of = |prompt: &str, extra: &[String]| Picks::of(&ws, prompt, Some(&edit), extra);

        let none = of("Make the captions bigger and cut the pauses", &[]);
        assert!(none.seen().next().is_none(), "{none:?}");
        assert!(none.hidden.contains(&"veecut-arcade".into()));
        assert!(!none.hidden.contains(&CORE.into()));
        assert_eq!(none.briefing(&ws, true), "");

        let asked = of("Use the veecut-graphite skill: add a chart", &[]);
        assert_eq!(asked.asked, ["veecut-graphite"]);
        assert!(
            asked
                .briefing(&ws, false)
                .contains(".agents/skills/veecut-graphite/SKILL.md")
        );
        assert_eq!(
            of("add a chart", &["veecut-arcade".into()]).asked,
            ["veecut-arcade"]
        );

        let source = StyleSource {
            id: "builtin/veecut-editorial".into(),
            digest: None,
        };
        project.style_parts.insert("captions".into(), source);
        ws.save_project(&edit, &project).unwrap();
        let applied = of("add a chart", &[]);
        assert_eq!(applied.applied, ["veecut-editorial"]);
        assert_eq!(applied.briefing(&ws, false), "");
        assert!(
            applied
                .briefing(&ws, true)
                .contains("already has this style")
        );

        // Another pack under the same name is not the one on the edit.
        project.style_parts.get_mut("captions").unwrap().id =
            "somebody/pack/veecut-editorial".into();
        ws.save_project(&edit, &project).unwrap();
        assert!(of("add a chart", &[]).applied.is_empty());

        // One that only Claude's folder has is named where it is.
        let own = ws.skill_dirs()[1].join("claude-only");
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("SKILL.md"), "---\nname: claude-only\n---\n").unwrap();
        let briefing = of("use claude-only", &[]).briefing(&ws, false);
        assert!(
            briefing.contains(".claude/skills/claude-only/SKILL.md"),
            "{briefing}"
        );
    }

    #[test]
    fn plain_words_do_not_pick_a_skill() {
        for (words, name) in [
            ("in graphite style please", "veecut-graphite"),
            ("make it look like roblox shorts style", "roblox-shorts"),
            ("minecraft-animation, at the start", "minecraft-animation"),
            ("use the canvas skill", "canvas"),
        ] {
            assert!(names_it(words, name), "{words} / {name}");
        }
        for (words, name) in [
            ("make the canvas square", "canvas"),
            ("project: /videos/graphite-talk", "veecut-graphite"),
            ("the lightbox-2 skill", "lightbox"),
            ("add motion graphics here", "motion-graphics"),
            ("the canvas looks blurry", "canvas"),
        ] {
            assert!(!names_it(words, name), "{words} / {name}");
        }
    }
}
