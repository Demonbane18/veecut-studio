//! Short sounds: the kit that comes with VeeCut, and free ones from the web. One goes in at the
//! playhead.
use super::{find::Finder, *};
use crate::timeline::Dragged;
use veecut_engine::{
    footage::{self, MediaKind},
    generate::Media,
    sfx::{self, KitSound, Sound},
};

/// The kit in the order people reach for it: what each sound is called, and other words for it.
const NAMES: [(Sound, &str, &str); 19] = [
    (Sound::Swish, "Whoosh", "swish swoosh transition fast"),
    (Sound::TonalPop, "Pop", "bubble appear text"),
    (Sound::Click, "Click", "mouse button tap"),
    (Sound::Impact, "Impact", "boom slam drop cinematic"),
    (Sound::Hit, "Big hit", "boom slam drum cinematic"),
    (Sound::Riser, "Riser", "build up tension suspense"),
    (Sound::Shimmer, "Sparkle", "shine magic glitter ding"),
    (Sound::Coin, "Coin", "game money kaching reward"),
    (Sound::SubBoom, "Boom", "deep bass drop low"),
    (Sound::Glitch, "Glitch", "error digital broken"),
    (Sound::Blip, "Blip", "game beep text"),
    (Sound::Tick, "Tick", "clock small click"),
    (Sound::Outro, "Ending", "outro end card finish"),
    (Sound::HeartThud, "Heartbeat", "scary horror suspense"),
    (Sound::SubTone, "Low hum", "bass drone dark"),
    (Sound::BreathIn, "Breath in", "scary horror monster"),
    (Sound::BreathOut, "Breath out", "scary horror monster"),
    (Sound::TwigSnap, "Twig snap", "scary horror forest step"),
    (Sound::PaneClick, "Soft click", "tile small tap"),
];

pub(super) fn name(sound: Sound) -> &'static str {
    let known = NAMES.iter().find(|(known, ..)| *known == sound);
    known.map_or("Sound", |(_, name, _)| name)
}

/// Whether what was typed means this sound.
fn means(typed: &str, name: &str, words: &str) -> bool {
    let all = format!("{} {words}", name.to_lowercase());
    typed
        .to_lowercase()
        .split_whitespace()
        .all(|typed| all.split(' ').any(|word| word.starts_with(typed)))
}

/// The sounds of the kit, with how loud each is over time.
type Kit = Vec<(KitSound, Vec<f32>)>;

pub(in crate::app) struct Sounds {
    pub(super) finder: Finder,
    /// Made on first use.
    kit: Option<Job<Kit>>,
}

impl Default for Sounds {
    fn default() -> Self {
        Self {
            finder: Finder::new(MediaKind::Sound),
            kit: None,
        }
    }
}

impl Sounds {
    pub(super) fn poll(&mut self) {
        self.finder.poll();
        if let Some(kit) = &mut self.kit {
            kit.poll();
        }
    }

    pub(super) fn ready(&self) -> bool {
        self.finder.ready() && self.kit.as_ref().is_some_and(|kit| kit.result.is_some())
    }
}

impl Studio {
    pub(super) fn sounds_ui(&mut self, ui: &mut egui::Ui) {
        if self.maker_ui(ui, Media::Sound) {
            return;
        }
        let finder = &mut self.browse.audio.sounds.finder;
        finder.field(ui, "sound_search", "Search sounds");
        ui.add_space(4.0);
        let (typed, found) = (finder.query.trim().to_owned(), finder.open());
        scroll(ui, ("sounds", typed.is_empty()), |ui| {
            let shown = self.kit_ui(ui, &typed);
            if typed.is_empty() {
                self.maker_row(ui, Media::Sound, "");
                return;
            }
            if shown {
                ui.add_space(8.0);
            }
            if !found {
                let words = format!("Find “{typed}” online");
                if ui.button((Icon::GLOBE, words)).clicked() {
                    self.browse.audio.sounds.finder.start();
                }
            } else if let Some(sound) = self.found_ui(ui, Part::Sounds) {
                self.add_found_sound(sound);
            } else if !shown && self.browse.audio.sounds.finder.empty_handed() {
                // What needs no internet stays.
                ui.add_space(8.0);
                self.kit_ui(ui, "");
            }
            self.maker_row(ui, Media::Sound, &typed);
        });
    }

    /// The sounds that come with VeeCut and mean what was typed. True when there are any.
    fn kit_ui(&mut self, ui: &mut egui::Ui, typed: &str) -> bool {
        let ws = self.workspace.clone();
        let kit = &mut self.browse.audio.sounds.kit;
        kit.get_or_insert_with(|| {
            Job::spawn(move |_| {
                let mut seen = HashSet::new();
                let kit = sfx::kit(&ws)?.into_iter();
                // One of the four clicks stands for all.
                let kit = kit.filter(|sound| !sound.sound.is_bed() && seen.insert(sound.sound));
                kit.map(|sound| {
                    let (levels, _) = levels(&sound.path)?;
                    Ok((sound, levels))
                })
                .collect()
            })
        });
        let kit = self.browse.audio.sounds.kit.as_ref();
        let kit = match kit.and_then(|kit| kit.result.as_ref()) {
            None => {
                theme::busy(ui);
                return true;
            }
            Some(Err(error)) => {
                ui.colored_label(theme::BAD, error);
                return true;
            }
            Some(Ok(kit)) => kit,
        };
        let shown: Vec<_> = NAMES
            .iter()
            .filter(|(_, name, words)| means(typed, name, words))
            .filter_map(|(sound, name, _)| {
                let (file, levels) = kit.iter().find(|(file, _)| file.sound == *sound)?;
                Some((*name, file, levels))
            })
            .collect();
        let (mut hear, mut add, mut carry) = (None, None, None);
        let gap = egui::vec2(8.0, 6.0);
        let columns = if ui.available_width() < 260.0 { 1 } else { 2 };
        kit::cells(
            ui,
            shown.len(),
            columns,
            kit::SOUND_ROW,
            gap,
            None,
            |ui, i| {
                let (name, file, levels) = shown[i];
                let row = kit::SoundRow::new(name)
                    .wave(levels)
                    .heard(heard(&self.browse.audio.player, name, file.duration))
                    .busy(self.adding(name))
                    .show(ui);
                if row.add {
                    add = Some(file.sound);
                } else if row.card.clicked() {
                    hear = Some((name, file.path.clone()));
                } else if row.card.drag_started() {
                    carry = Some((file.sound, file.duration));
                }
            },
        );
        let any = !shown.is_empty();
        if let Some((name, file)) = hear {
            self.hear(name, Heard::File(file), ui.ctx());
        }
        if let Some(sound) = add {
            self.add_sound(sound);
        }
        if let Some((sound, seconds)) = carry {
            self.carry_sound(ui.ctx(), sound, seconds);
        }
        any
    }

    /// A sound of the kit on its way to a moment on the timeline.
    fn carry_sound(&mut self, ctx: &egui::Context, sound: Sound, seconds: f64) {
        let Some(doc) = &self.document else { return };
        let (ws, project) = (self.workspace.clone(), doc.project.clone());
        let dir = doc.dir().to_owned();
        self.browse.carried = None;
        egui::DragAndDrop::set_payload(
            ctx,
            Dragged {
                name: name(sound).to_owned(),
                onto: TrackKind::Audio,
                seconds,
                ops: Box::new(move |at, _| {
                    let mut next = project.clone();
                    let cue = sfx::Cue { at, sound };
                    match sfx::place(&ws, &mut next, &dir, &[cue], None) {
                        Ok(placed) if placed > 0 => vec![Op::Set {
                            path: "/".into(),
                            value: json!(next),
                        }],
                        _ => Vec::new(),
                    }
                }),
            },
        );
    }

    pub(super) fn add_sound(&mut self, sound: Sound) {
        let at = self.playhead;
        self.make(name(sound), "Adding the sound", move |bench| {
            let cue = sfx::Cue { at, sound };
            let placed = sfx::place(bench.ws, &mut bench.project, bench.dir, &[cue], None)?;
            anyhow::ensure!(
                placed > 0,
                "The sound does not fit here. Move the playhead into the edit."
            );
            let at = crate::timeline::fine_clock(at);
            Ok(Made::new(format!("Added {} at {at}.", name(sound))))
        });
    }

    fn add_found_sound(&mut self, sound: footage::Candidate) {
        let at = self.playhead;
        let id = sound.id.clone();
        self.make(&id, "Downloading the sound", move |bench| {
            let file = footage::fetch(bench.ws, &sound.id)?;
            let project = &mut bench.project;
            let role = AssetRole::Sfx;
            let asset = footage::add_to_project(bench.ws, project, bench.dir, &file, role)?;
            ops::apply(project, &add_clip(asset, at))?;
            let at = crate::timeline::fine_clock(at);
            Ok(Made::new(format!("Added {} at {at}.", sound.title)))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sound_is_found_by_the_words_people_use() {
        let shown = |typed: &str| -> Vec<&str> {
            let found = NAMES
                .iter()
                .filter(|(_, name, words)| means(typed, name, words));
            found.map(|(_, name, _)| *name).collect()
        };
        assert_eq!(shown("swoosh"), ["Whoosh"]);
        assert_eq!(shown("BOOM"), ["Impact", "Big hit", "Boom"]);
        assert_eq!(shown("big h"), ["Big hit"]);
        assert_eq!(shown("").len(), NAMES.len());
        assert!(shown("ocean").is_empty());
        // Every sound that is no loop has a name of its own.
        let names: HashSet<_> = NAMES.iter().map(|(_, name, _)| name).collect();
        assert_eq!(names.len(), NAMES.len());
    }
}
