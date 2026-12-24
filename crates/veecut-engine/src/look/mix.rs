//! A reusable subset of a project's style. Only built-in kit rules can travel with the mix.
use super::*;
use crate::skills::{self, PartState};

pub struct MixCapture {
    pack: LookPack,
    /// Why a part with a recorded source cannot go into this mix.
    pub unavailable: BTreeMap<&'static str, String>,
}

impl MixCapture {
    /// Read the edit and its verified audio recipes once, not on every checkbox change.
    pub fn new(ws: &Workspace, project: &Project, dir: &Path) -> Self {
        let mut pack = capture_visual(project, dir, true);
        let mut unavailable = BTreeMap::new();
        let sources = project
            .style_parts
            .iter()
            .filter(|(part, _)| matches!(part.as_str(), "music" | "sfx"))
            .map(|(part, source)| (part.clone(), source.clone()))
            .collect();
        let states = skills::part_states(ws, &sources);
        let mut loaded = BTreeMap::new();
        for part in ["music", "sfx"] {
            let Some(state) = states.get(part) else {
                continue;
            };
            let name = sources[part].name();
            // part_states checks the registry id, safe folder name and on-disk digest.
            if *state != PartState::Current {
                unavailable.insert(
                    part,
                    format!(
                        "{name}: {}. Restore the original pack or reapply this part.",
                        state.label()
                    ),
                );
                continue;
            }
            if !project
                .tracks
                .iter()
                .filter(|t| t.kind == TrackKind::Audio && !t.hidden && !t.muted)
                .flat_map(|t| &t.items)
                .any(|i| {
                    generated_section(project, i) == Some(part)
                        && i.clip().is_some_and(|c| !c.muted && c.volume > 0.0)
                })
            {
                unavailable.insert(part, "No audible style clips remain for this part.".into());
                continue;
            }
            let source = loaded
                .entry(name)
                .or_insert_with(|| load(&ws.skill_dirs()[0].join(name)));
            let Some(sound) = source.as_ref().ok().and_then(|p| p.sound.as_ref()) else {
                unavailable.insert(
                    part,
                    format!("Cannot read the sound rules in {name}. Check the pack."),
                );
                continue;
            };
            let kit = |s: &String| s.starts_with("kit:");
            if part == "music" && sound.music.as_ref().is_some_and(kit) {
                let target = pack.sound.get_or_insert_default();
                target.music.clone_from(&sound.music);
                target.music_db = sound.music_db;
            } else if part == "sfx"
                && (sound.text.is_some() || sound.cut.is_some())
                && sound.text.as_ref().is_none_or(kit)
                && sound.cut.as_ref().is_none_or(kit)
            {
                let target = pack.sound.get_or_insert_default();
                target.text.clone_from(&sound.text);
                target.cut.clone_from(&sound.cut);
            } else {
                unavailable.insert(
                    part,
                    format!("{name} uses sound files. Only built-in kit rules can be saved."),
                );
            }
        }
        Self { pack, unavailable }
    }

    pub fn sections(&self) -> Vec<&'static str> {
        self.pack.sections()
    }

    /// Everything that could be saved, before a choice is made.
    pub fn pack(&self) -> &LookPack {
        &self.pack
    }

    /// Refuse a partial success: a requested part must be reproducible before either copy is written.
    pub fn select(mut self, only: &[String]) -> Result<LookPack> {
        ensure!(!only.is_empty(), "Choose at least one style part to save.");
        let available = self.sections();
        for (i, part) in only.iter().enumerate() {
            ensure!(
                !only[..i].contains(part),
                "Style part {part:?} was selected twice."
            );
            if let Some(why) = self.unavailable.get(part.as_str()) {
                anyhow::bail!("Cannot save {part}: {why}");
            }
            ensure!(
                available.contains(&part.as_str()),
                "Cannot save {part:?} from this edit. Available parts: {}.",
                available.join(", ")
            );
        }
        let keep = |section: &str| only.iter().any(|part| part == section);
        let pack = &mut self.pack;
        if !keep("canvas") {
            pack.background = None;
        }
        if !keep("captions") {
            pack.captions = None;
        }
        if !keep("look") {
            pack.look = None;
        }
        if !keep("text") {
            pack.text.clear();
        }
        if !keep("clips") {
            pack.clips = None;
        }
        if !keep("transitions") {
            pack.transitions = None;
        }
        if !keep("overlays") {
            pack.overlays.clear();
        }
        if !keep("music") && !keep("sfx") {
            pack.sound = None;
        } else if let Some(sound) = &mut pack.sound {
            if !keep("music") {
                sound.music = None;
                sound.music_db = None;
            }
            if !keep("sfx") {
                sound.text = None;
                sound.cut = None;
            }
        }
        pack.declare_capabilities();
        Ok(self.pack)
    }
}
