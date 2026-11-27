use std::{
    cmp::Reverse,
    path::PathBuf,
    time::{Duration, SystemTime},
};

use veecut_engine::project::{CaptionMode, Color, LookPreset};

use super::{LookPack, Project, Services, VideoKind, egui, look, skills};
use crate::theme::{ACCENT, BG_RAISED, CARD_RADIUS, LINE, OK, content_color, primary};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StyleFilter {
    ForThisVideo,
    All,
    TalkingHead,
    Faceless,
    ScreenRecording,
    Montage,
    AnyVideo,
}

impl StyleFilter {
    const CHIPS: [(Self, &'static str); 7] = [
        (Self::ForThisVideo, "For this video"),
        (Self::All, "All"),
        (Self::TalkingHead, "Talking head"),
        (Self::Faceless, "Faceless"),
        (Self::ScreenRecording, "Screen recording"),
        (Self::Montage, "Montage and music"),
        (Self::AnyVideo, "Any video"),
    ];

    fn includes(self, kinds: &[VideoKind], current: VideoKind) -> bool {
        use VideoKind::*;
        match self {
            Self::ForThisVideo => kinds.contains(&current),
            Self::All => true,
            Self::TalkingHead => kinds.iter().any(|kind| {
                matches!(
                    kind,
                    TalkingHeadShort | TalkingHeadLong | Podcast | Clips | Documentary
                )
            }),
            Self::Faceless => kinds.contains(&Explainer),
            Self::ScreenRecording => kinds.contains(&Tutorial),
            Self::Montage => kinds
                .iter()
                .any(|kind| matches!(kind, Vlog | Promo | MusicVideo)),
            Self::AnyVideo => kinds.is_empty(),
        }
    }
}

const NEW_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);

pub(crate) fn style_title(name: &str) -> String {
    let slug = name.strip_prefix("veecut-").unwrap_or(name);
    let mut title = String::with_capacity(slug.len());
    for word in slug.split(['-', '_']).flat_map(str::split_whitespace) {
        if !title.is_empty() {
            title.push(' ');
        }
        let mut chars = word.chars();
        title.extend(chars.next().unwrap().to_uppercase());
        title.extend(chars);
    }
    if title.is_empty() { name.into() } else { title }
}

pub(super) struct StyleCard {
    title: String,
    search: String,
    kinds: Vec<VideoKind>,
    colors: Vec<Color>,
    facts: String,
    installed: Option<SystemTime>,
}

impl StyleCard {
    pub(super) fn load(skill: &skills::InstalledSkill, lock: &skills::Lock) -> Option<Self> {
        let pack = look::load(&skill.dir).ok()?;
        let title = style_title(&skill.name);
        let facts = facts(&pack);
        let search = format!("{} {title} {facts} {}", skill.name, skill.description).to_lowercase();
        let colors = palette(&pack);
        let installed = lock
            .repos
            .iter()
            .find(|repo| repo.skills.contains(&skill.name))
            .and_then(|repo| u64::try_from(repo.installed_at.timestamp()).ok())
            .and_then(|seconds| SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(seconds)))
            // Skills created locally have no install receipt. Don't use modification time: editing isn't installing.
            .or_else(|| std::fs::metadata(&skill.dir).ok()?.created().ok());
        Some(Self {
            title,
            search,
            kinds: pack.kinds,
            colors,
            facts,
            installed,
        })
    }

    fn is_new(&self, now: SystemTime) -> bool {
        self.installed
            .and_then(|installed| now.duration_since(installed).ok())
            .is_some_and(|age| age < NEW_FOR)
    }
}

fn palette(pack: &LookPack) -> Vec<Color> {
    let mut colors = Vec::new();
    colors.extend(pack.background);
    if let Some(captions) = &pack.captions {
        colors.extend(captions.color);
        colors.extend(captions.highlight);
    }
    for accent in pack
        .text
        .values()
        .chain(pack.overlays.iter().map(|overlay| &overlay.style))
        .filter_map(|style| style.accent)
    {
        if !colors.contains(&accent) {
            colors.push(accent);
        }
    }
    colors
}

fn facts(pack: &LookPack) -> String {
    let mut facts = Vec::new();
    if let Some(grade) = pack.clips.as_ref().and_then(|clips| clips.grade.as_ref()) {
        facts.push(grade.look.label().to_string());
    } else if let Some(look) = &pack.look {
        facts.push(
            match look.preset {
                LookPreset::Natural => "Natural",
                LookPreset::Warm => "Warm",
                LookPreset::Cool => "Cool",
                LookPreset::BlackWhite => "Black and white",
                LookPreset::TealOrange => "Teal and orange",
                LookPreset::Vivid => "Vivid",
                LookPreset::Matte => "Matte",
            }
            .to_string(),
        );
    }
    if let Some(captions) = &pack.captions {
        facts.push(match captions.mode {
            Some(CaptionMode::Off) => "No captions".into(),
            Some(mode) => format!("{} captions", mode.label().to_lowercase()),
            None => "Caption styling".into(),
        });
    }
    if let Some(transition) = &pack.transitions {
        if transition.every > 1 {
            facts.push(format!(
                "{} every {} cuts",
                transition.kind.label(),
                transition.every
            ));
        } else {
            facts.push(format!("{} transitions", transition.kind.label()));
        }
    }
    if let Some(motion) = pack.clips.as_ref().and_then(|clips| clips.motion) {
        facts.push(motion.label().to_string());
    }
    if let Some(aspect) = &pack.aspect {
        facts.push(aspect.clone());
    }
    if facts.is_empty() {
        if !pack.text.is_empty() || !pack.overlays.is_empty() {
            facts.push("On-screen text".into());
        }
        if pack.background.is_some() {
            facts.push("Background colour".into());
        }
        if pack.sound.is_some() {
            facts.push("Sound".into());
        }
    }
    if facts.is_empty() {
        "No changes defined".into()
    } else {
        facts.join(", ")
    }
}

fn paint_palette(ui: &mut egui::Ui, width: f32, colors: &[Color]) {
    if colors.is_empty() {
        ui.weak("No colours set");
        return;
    }
    let (strip, _) = ui.allocate_exact_size(egui::vec2(width, 12.0), egui::Sense::hover());
    let segment = strip.width() / colors.len() as f32;
    for (index, color) in colors.iter().enumerate() {
        let left = strip.left() + segment * index as f32;
        let rect = egui::Rect::from_min_size(
            egui::pos2(left, strip.top()),
            egui::vec2(segment, strip.height()),
        );
        ui.painter().rect_filled(rect, 0, content_color(*color));
    }
}

impl Services {
    pub fn styles_tab(
        &mut self,
        ui: &mut egui::Ui,
        project: &Project,
    ) -> Option<(String, PathBuf)> {
        let applied = project.style.as_ref().map(|style| style.name.as_str());
        if let Some(name) = applied {
            let title = self.style_cards.get(name).map_or_else(
                || style_title(name).into(),
                |card| std::borrow::Cow::Borrowed(card.title.as_str()),
            );
            ui.label(format!("Style: {title}"));
        }
        if ui.button("Manage skills").clicked() {
            self.open_manage_skills();
        }
        if self.style_cards.is_empty() {
            if self.skills_busy {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Checking installed styles…");
                });
            } else {
                ui.label("No styles installed. Add one or open the catalog.");
            }
            return None;
        }

        ui.add(
            egui::TextEdit::singleline(&mut self.style_query)
                .hint_text("Search styles")
                .desired_width(f32::INFINITY),
        );
        ui.horizontal_wrapped(|ui| {
            for (value, label) in StyleFilter::CHIPS {
                ui.selectable_value(&mut self.style_filter, value, label);
            }
        });
        let query = self.style_query.trim().to_lowercase();
        let mut matches = Vec::new();
        for skill in &self.my_skills {
            let Some(card) = self.style_cards.get(&skill.name) else {
                continue;
            };
            if !self.style_filter.includes(&card.kinds, project.kind)
                || !query
                    .split_whitespace()
                    .all(|word| card.search.contains(word))
            {
                continue;
            }
            let is_applied = applied == Some(skill.name.as_str());
            matches.push((skill, card, is_applied));
        }
        matches.sort_unstable_by(
            |(a_skill, a_card, a_applied), (b_skill, b_card, b_applied)| {
                let order = |card: &StyleCard, applied: bool| {
                    (
                        Reverse(applied),
                        Reverse(card.kinds.contains(&project.kind)),
                        Reverse(card.installed),
                    )
                };
                order(a_card, *a_applied)
                    .cmp(&order(b_card, *b_applied))
                    .then_with(|| a_skill.name.cmp(&b_skill.name))
            },
        );
        if matches.is_empty() {
            ui.label("No styles match this search and category.");
            if ui.button("Show all styles").clicked() {
                self.style_query.clear();
                self.style_filter = StyleFilter::All;
            }
            return None;
        }
        let now = SystemTime::now();
        let mut apply = None;
        for row in matches.chunks(2) {
            ui.columns(2, |columns| {
                for (ui, (skill, card, is_applied)) in columns.iter_mut().zip(row) {
                    egui::Frame::new()
                        .fill(BG_RAISED)
                        .stroke(egui::Stroke::new(1.0, LINE))
                        .corner_radius(CARD_RADIUS)
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| {
                            let width = ui.available_width();
                            ui.add_sized(
                                [width, 17.0],
                                egui::Label::new(egui::RichText::new(&card.title).strong())
                                    .truncate(),
                            )
                            .on_hover_text(&card.title);
                            paint_palette(ui, width, &card.colors);
                            ui.add_sized(
                                [width, 17.0],
                                egui::Label::new(egui::RichText::new(&card.facts).small())
                                    .truncate(),
                            )
                            .on_hover_text(&card.facts);
                            ui.horizontal_wrapped(|ui| {
                                if *is_applied {
                                    ui.colored_label(OK, "Applied");
                                }
                                if card.is_new(now) {
                                    ui.colored_label(ACCENT, "New");
                                }
                            });
                            if !*is_applied
                                && ui
                                    .add_enabled(!self.skills_busy, primary("Apply style"))
                                    .on_disabled_hover_text("Wait for the skills check to finish.")
                                    .clicked()
                            {
                                apply = Some((skill.name.clone(), skill.dir.clone()));
                            }
                        });
                }
            });
        }
        apply
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_without_kinds_are_any_video_not_suited_to_current_kind() {
        assert!(!StyleFilter::ForThisVideo.includes(&[], VideoKind::Explainer));
        assert!(StyleFilter::AnyVideo.includes(&[], VideoKind::Explainer));
        assert!(StyleFilter::ForThisVideo.includes(&[VideoKind::Explainer], VideoKind::Explainer));
        assert!(StyleFilter::TalkingHead.includes(&[VideoKind::Documentary], VideoKind::Explainer));
        assert_eq!(style_title("veecut-editorial"), "Editorial");
    }

    #[test]
    fn new_badge_expires_at_seven_days() {
        let installed = SystemTime::now();
        let card = StyleCard {
            title: String::new(),
            search: String::new(),
            facts: String::new(),
            kinds: Vec::new(),
            colors: Vec::new(),
            installed: Some(installed),
        };
        assert!(card.is_new(installed));
        assert!(card.is_new(installed + Duration::from_secs(604_799)));
        assert!(!card.is_new(installed + Duration::from_secs(604_800)));
    }
}
