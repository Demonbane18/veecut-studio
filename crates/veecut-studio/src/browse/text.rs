//! Text: styles as pictures of themselves. A click puts one on the video, ready to type in.
use super::thing::Thing;
use super::*;
use crate::previews::{self, Subject};
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;
use veecut_engine::{config, fsutil};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app) enum Part {
    #[default]
    Titles,
    Animated,
    Social,
    Basic,
    Mine,
}

#[derive(Default)]
pub(in crate::app) struct Texts {
    pub part: Part,
    query: String,
    /// The person's own styles, once somebody looked.
    mine: Option<Vec<Style>>,
}

impl Texts {
    /// Shows the cards with these words, whatever part they are in.
    pub fn find(&mut self, words: &str) {
        self.query = words.into();
    }
}

/// A text with its look, how it moves and its effects, under a name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Style {
    name: String,
    text: Text,
    #[serde(default)]
    effects: Vec<Effect>,
}

impl Style {
    fn item(&self) -> Item {
        let mut item = Item::new("text", 0.0, 3.0, ItemBody::Text(self.text.clone()));
        item.effects.clone_from(&self.effects);
        item
    }
}

/// The built-in styles.
static STYLES: LazyLock<Vec<(Part, Style)>> = LazyLock::new(styles);

const fn rgb(color: u32) -> Color {
    Color::rgb((color >> 16) as u8, (color >> 8) as u8, color as u8)
}

const INK: Color = rgb(0x17171C);
const YELLOW: Color = rgb(0xFFD60A);
const RED: Color = rgb(0xFF3B48);
const PINK: Color = rgb(0xFF2D68);
const BLUE: Color = rgb(0x1E6EFF);
const GREEN: Color = rgb(0x1FBF62);

fn styles() -> Vec<(Part, Style)> {
    use Part::*;
    use TextPreset as Preset;
    let mut all = Vec::new();
    let mut add = |part, name: &str, words: &str, preset: Preset, dress: &dyn Fn(&mut Text)| {
        let mut text = Text {
            text: words.into(),
            preset,
            anim_in: preset.default_anim(),
            anim_out: preset.default_anim(),
            ..Text::default()
        };
        dress(&mut text);
        let style = Style {
            name: name.into(),
            text,
            effects: Vec::new(),
        };
        all.push((part, style));
    };
    let as_is = |_: &mut Text| {};
    let font = |text: &mut Text, font: &str| text.style.font = Some(font.into());
    let boxed = |text: &mut Text, ink: Color, ground: Color| {
        text.style.color = Some(ink);
        text.style.background = Some(ground);
        text.style.stroke = Some(0.0);
        text.style.shadow = Some(false);
    };

    add(Basic, "Title", "Your title", Preset::Title, &|t| {
        t.style.accent = Some(Color::WHITE.with_alpha(0));
    });
    add(Basic, "Plain", "Your text", Preset::Plain, &as_is);
    add(Basic, "Box", "Your text", Preset::Card, &|t| {
        boxed(t, INK, Color::WHITE)
    });
    add(Basic, "Label", "Label", Preset::Label, &as_is);
    add(
        Basic,
        "Name tag",
        "Ana Cruz\nReporter",
        Preset::LowerThird,
        &|t| t.style = t.preset.new_style(),
    );
    add(
        Basic,
        "Name in a box",
        "Ana Cruz\nReporter",
        Preset::LowerThird,
        &as_is,
    );
    add(Basic, "Quote", "So good.", Preset::Quote, &as_is);
    add(Basic, "List", "First\nSecond\nThird", Preset::List, &as_is);
    add(Basic, "Callout", "Look here", Preset::Callout, &as_is);
    add(Basic, "Counter", "1", Preset::Counter, &as_is);
    add(Basic, "Marker", "Your point", Preset::Marker, &|t| {
        t.style.accent = Some(YELLOW);
    });
    add(Basic, "Keyword", "keyword", Preset::Keyword, &as_is);
    add(Basic, "Meter", "Step 2", Preset::Meter, &as_is);

    add(Titles, "Hook", "Wait for this", Preset::Hook, &as_is);
    add(Titles, "Bold", "Big news", Preset::Hook, &|t| {
        font(t, "Archivo Black");
        t.style.color = Some(YELLOW);
    });
    add(Titles, "Poster", "The day we left", Preset::Hook, &|t| {
        t.style.color = Some(RED);
        t.style.stroke = Some(0.0);
    });
    add(Titles, "Neon", "Neon", Preset::Plain, &|t| {
        font(t, "Kaushan Script");
        t.style.color = Some(rgb(0xFFB3F2));
        (t.anim_in, t.anim_secs) = (Anim::Fade, Some(0.3));
    });
    add(Titles, "Chapter", "Chapter 1", Preset::Chapter, &as_is);
    add(Titles, "Magazine", "The good life", Preset::Quote, &|t| {
        t.style.accent = Some(Color::WHITE.with_alpha(0));
        t.style.align = Some(Align::Center);
        t.style.color = Some(rgb(0xF7E8C8));
    });
    add(Titles, "Cinema", "Somewhere", Preset::Plain, &|t| {
        font(t, "DM Sans");
        t.style.weight = Some(300);
        t.style.uppercase = Some(true);
        t.style.tracking = Some(0.28);
        (t.anim_in, t.anim_out) = (Anim::Blur, Anim::Fade);
        t.anim_secs = Some(0.6);
    });
    add(Titles, "Retro game", "Level 1", Preset::Plain, &|t| {
        font(t, "Press Start 2P");
        t.style.color = Some(rgb(0x7CFF6B));
        t.style.uppercase = Some(true);
        (t.anim_in, t.anim_secs) = (Anim::Typewriter, Some(0.6));
    });
    add(Titles, "Brush", "With love", Preset::Plain, &|t| {
        font(t, "Kaushan Script");
        t.style.color = Some(Color::WHITE);
        (t.anim_in, t.anim_secs) = (Anim::Wipe, Some(0.6));
    });
    add(Titles, "Tape", "Breaking", Preset::Card, &|t| {
        boxed(t, INK, YELLOW);
        font(t, "Archivo Black");
        t.style.uppercase = Some(true);
        t.anim_in = Anim::SlideRight;
    });
    add(Titles, "Card", "Good to know", Preset::Card, &as_is);
    add(Titles, "One word", "Go", Preset::Kinetic, &as_is);
    add(Titles, "Shock", "What", Preset::Shock, &as_is);
    add(
        Titles,
        "On black",
        "Later that day",
        Preset::BlackCard,
        &as_is,
    );
    add(Titles, "Behind you", "Big", Preset::Mega, &as_is);
    add(Titles, "End card", "Follow for more", Preset::Cta, &|t| {
        t.style = t.preset.new_style();
    });

    let moves: [(&str, &str, Color, Anim, LoopAnim); 14] = [
        (
            "Typewriter",
            "Inter",
            Color::WHITE,
            Anim::Typewriter,
            LoopAnim::None,
        ),
        ("Pop", "Poppins", rgb(0xFF8FA3), Anim::Pop, LoopAnim::None),
        (
            "Bounce",
            "Archivo Black",
            YELLOW,
            Anim::Bounce,
            LoopAnim::None,
        ),
        (
            "Slide up",
            "Montserrat",
            Color::WHITE,
            Anim::SlideUp,
            LoopAnim::None,
        ),
        (
            "Slide in",
            "Montserrat",
            rgb(0x7FD1FF),
            Anim::SlideRight,
            LoopAnim::None,
        ),
        ("Zoom in", "Anton", RED, Anim::ZoomIn, LoopAnim::None),
        ("Flip", "Poppins", rgb(0xB7A8FF), Anim::Flip, LoopAnim::None),
        (
            "Spin",
            "Archivo Black",
            rgb(0xFF9F43),
            Anim::Spin,
            LoopAnim::None,
        ),
        ("Blur", "DM Sans", Color::WHITE, Anim::Blur, LoopAnim::None),
        (
            "Pulse",
            "Poppins",
            rgb(0xFF6B81),
            Anim::Pop,
            LoopAnim::Pulse,
        ),
        (
            "Float",
            "Montserrat",
            rgb(0x8BE9C1),
            Anim::Fade,
            LoopAnim::Float,
        ),
        (
            "Wiggle",
            "Archivo Black",
            YELLOW,
            Anim::Pop,
            LoopAnim::Wiggle,
        ),
        ("Blink", "Anton", rgb(0x7CFF6B), Anim::None, LoopAnim::Blink),
        ("Shake", "Anton", RED, Anim::None, LoopAnim::Shake),
    ];
    for (name, family, color, enter, repeat) in moves {
        add(Animated, name, name, Preset::Plain, &|t| {
            font(t, family);
            t.style.weight = Some(800);
            t.style.color = Some(color);
            t.style.stroke = Some(0.05);
            t.style.shadow = Some(true);
            t.style.size = Some(0.065);
            t.anim_in = enter;
            t.anim_out = if enter == Anim::None {
                Anim::None
            } else {
                Anim::Fade
            };
            t.anim_loop = repeat;
            t.anim_secs = Some(if enter == Anim::Typewriter { 0.7 } else { 0.4 });
        });
    }

    let social: [(&str, &str, Preset, Color, Color); 10] = [
        (
            "Follow",
            "Follow for more",
            Preset::Label,
            Color::WHITE,
            PINK,
        ),
        (
            "Link in bio",
            "Link in bio",
            Preset::Label,
            INK,
            Color::WHITE,
        ),
        ("Comment", "Comment below", Preset::Card, Color::WHITE, BLUE),
        (
            "Save this",
            "Save this for later",
            Preset::Card,
            INK,
            YELLOW,
        ),
        (
            "Share",
            "Send this to a friend",
            Preset::Card,
            Color::WHITE,
            GREEN,
        ),
        (
            "Handle",
            "@yourname",
            Preset::Label,
            Color::WHITE,
            INK.with_alpha(190),
        ),
        ("Part", "Part 1", Preset::Card, INK, Color::WHITE),
        ("Day", "Day 1", Preset::Card, Color::WHITE, INK),
        ("Price", "₱199", Preset::Label, INK, YELLOW),
        ("New video", "New video", Preset::Label, Color::WHITE, RED),
    ];
    for (name, words, preset, ink, ground) in social {
        add(Social, name, words, preset, &|t| {
            boxed(t, ink, ground);
            font(t, "Poppins");
            t.style.uppercase = Some(false);
            t.style.size = Some(0.036);
            t.anim_in = Anim::Pop;
            t.anim_out = Anim::Fade;
        });
    }
    let calls = [
        ("Wait", "Wait for the end", YELLOW),
        ("Watch this", "Watch this", Color::WHITE),
    ];
    for (name, words, ink) in calls {
        add(Social, name, words, Preset::Hook, &|t| {
            t.style.size = Some(0.06);
            t.style.color = Some(ink);
        });
    }
    add(Social, "Shop now", "Shop now", Preset::Cta, &as_is);

    for (_, style) in &mut all {
        if style.name == "Neon" {
            let mut glow = inspector::usual_effect(Fx::Glow);
            glow.color = Some(rgb(0xFF3BD4));
            glow.size = 0.02;
            style.effects.push(glow);
        }
    }
    all
}

impl Studio {
    /// Puts the Hook title at the start of the video, ready to type in.
    pub(in crate::app) fn add_opening_title(&mut self) {
        let hook = STYLES.iter().find(|(_, style)| style.name == "Hook");
        let Some((_, hook)) = hook else { return };
        self.seek(0.0);
        self.put(&Thing::Text(Box::new(hook.item())), "Hook", true);
    }
}

fn file() -> PathBuf {
    config::home().join("text-styles.json")
}

fn own_styles(file: &Path) -> Result<Vec<Style>> {
    match std::fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| format!("reading your styles in {}", file.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error).with_context(|| format!("reading {}", file.display())),
    }
}

/// Adds or takes out a style. A file that cannot be read is left as it is.
fn change_styles(file: &Path, change: impl FnOnce(&mut Vec<Style>)) -> Result<Vec<Style>> {
    let mut styles = own_styles(file)?;
    change(&mut styles);
    std::fs::create_dir_all(file.parent().context("a file has a folder")?)?;
    fsutil::write_atomic(file, &serde_json::to_vec_pretty(&styles)?)?;
    Ok(styles)
}

/// A name for the style of a text that no other has: its first words.
fn name_for(text: &str, taken: &[Style]) -> String {
    let words = crate::timeline::strip_emphasis(text);
    let mut name = String::new();
    for word in words.split_whitespace() {
        if !name.is_empty() && name.chars().count() + word.chars().count() >= 16 {
            break;
        }
        if !name.is_empty() {
            name.push(' ');
        }
        name.extend(word.chars().take(16));
    }
    if name.is_empty() {
        name = "Style".into();
    }
    let free = |name: &str| taken.iter().all(|style| style.name != name);
    let mut names = std::iter::once(name.clone()).chain((2..).map(|n| format!("{name} {n}")));
    names.find(|name| free(name)).expect("some number is free")
}

impl Studio {
    pub(super) fn text(&mut self, ui: &mut egui::Ui) {
        let all = [
            (Part::Titles, "Titles"),
            (Part::Animated, "Animated"),
            (Part::Social, "Social"),
            (Part::Basic, "Basic"),
            (Part::Mine, "Mine"),
        ];
        let before = self.browse.texts.part;
        let mut room = parts(ui, &mut self.browse.texts.part, &all);
        let ui = &mut room;
        let tab = &mut self.browse.texts;
        if tab.part != before {
            tab.query.clear();
        }
        let part = tab.part;
        kit::search(
            ui,
            egui::Id::unique("text_search"),
            &mut tab.query,
            "Search text",
        );
        ui.add_space(4.0);
        let query = tab.query.trim().to_lowercase();
        if query.is_empty() && part == Part::Mine {
            self.own_texts(ui);
            return;
        }
        let shown: Vec<&Style> = (STYLES.iter())
            .filter(|(of, style)| {
                let words = [&style.name, &style.text.text];
                if query.is_empty() {
                    *of == part
                } else {
                    words.iter().any(|w| w.to_lowercase().contains(&query))
                }
            })
            .map(|(_, style)| style)
            .collect();
        if shown.is_empty() {
            kit::empty(ui, Icon::TEXT_T, "Nothing found", None);
            return;
        }
        scroll(ui, ("text", shown[0].name.as_str()), |ui| {
            previews::grid(ui, shown.len(), |ui, index| {
                self.style_card(ui, shown[index]);
            });
        });
    }

    fn style_card(&mut self, ui: &mut egui::Ui, style: &Style) -> egui::Response {
        let item = Box::new(style.item());
        let thing = Thing::Text(item.clone());
        self.thing_card(ui, &style.name, &thing, &Subject::Text(item), None)
    }

    fn own_texts(&mut self, ui: &mut egui::Ui) {
        if self.browse.texts.mine.is_none() {
            let mine = own_styles(&file()).unwrap_or_else(|error| {
                self.notice(format!("{error:#}"));
                Vec::new()
            });
            self.browse.texts.mine = Some(mine);
        }
        let mine = self.browse.texts.mine.clone().unwrap_or_default();
        let selected = self.selected_text();
        let save = if selected.is_some() {
            ui.button((Icon::PLUS, "Save this style")).clicked()
        } else if mine.is_empty() {
            kit::empty(ui, Icon::TEXT_T, "Select a text to save its style", None)
        } else {
            false
        };
        if let Some(item) = selected.filter(|_| save) {
            self.keep_style(&item);
            return;
        }
        ui.add_space(4.0);
        let mut remove = None;
        scroll(ui, "own text", |ui| {
            previews::grid(ui, mine.len(), |ui, index| {
                let card = self.style_card(ui, &mine[index]);
                card.context_menu(|ui| {
                    ui.set_width(150.0);
                    if kit::menu_row(ui, Icon::TRASH, "Remove", "").clicked() {
                        remove = Some(index);
                    }
                });
            });
        });
        if let Some(index) = remove {
            let gone = &mine[index];
            self.change_own(|styles| styles.retain(|style| style != gone));
        }
    }

    fn selected_text(&self) -> Option<Item> {
        let project = &self.document.as_ref()?.project;
        let [id] = self.selection.iter().collect::<Vec<_>>()[..] else {
            return None;
        };
        let item = project.item(id)?;
        matches!(item.body, ItemBody::Text(_)).then(|| item.clone())
    }

    fn keep_style(&mut self, item: &Item) {
        let ItemBody::Text(text) = &item.body else {
            return;
        };
        let mut text = text.clone();
        // Where it stood belongs to that video.
        text.position = None;
        let effects = item.effects.clone();
        self.change_own(|styles| {
            let name = name_for(&text.text, styles);
            let style = Style {
                name,
                text,
                effects,
            };
            styles.insert(0, style);
        });
    }

    fn change_own(&mut self, change: impl FnOnce(&mut Vec<Style>)) {
        match change_styles(&file(), change) {
            Ok(styles) => self.browse.texts.mine = Some(styles),
            Err(error) => self.notice(format!("Could not save the style: {error:#}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_of_text_has_a_card() {
        for preset in TextPreset::ALL {
            let mut cards = STYLES.iter().map(|(_, style)| style.text.preset);
            assert!(cards.any(|card| card == *preset), "no card adds {preset:?}");
        }
    }

    #[test]
    fn own_styles_are_kept_and_a_broken_file_is_not_written_over() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("new/text-styles.json");
        assert!(own_styles(&file).unwrap().is_empty());
        let style = &STYLES[0].1;
        let named = |styles: &mut Vec<Style>, words: &str| {
            let name = name_for(words, styles);
            styles.push(Style {
                name,
                ..style.clone()
            });
        };
        change_styles(&file, |styles| named(styles, "*Big* news from me today")).unwrap();
        let kept = change_styles(&file, |styles| named(styles, "Big news from me today")).unwrap();
        assert!(own_styles(&file).unwrap() == kept);
        let names: Vec<_> = kept.iter().map(|style| style.name.as_str()).collect();
        assert_eq!(names, ["Big news from me", "Big news from me 2"]);

        std::fs::write(&file, b"{ half").unwrap();
        assert!(change_styles(&file, Vec::clear).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"{ half");
    }
}
