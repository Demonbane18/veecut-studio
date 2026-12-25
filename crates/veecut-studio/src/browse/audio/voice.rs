//! A voice that reads what is typed: the words, whose voice, how fast, and captions that fit. One
//! of Higgsfield says its price before it reads.
use super::*;
use crate::{generate_panel::price_words, services::Card};
use veecut_engine::speak::{self, Engine, Speak, State};

/// The seconds a voice needs for a word, about.
const WORD: f64 = 0.38;

/// The height the words take at most.
const LONGEST: f32 = 128.0;

/// As many voices of Higgsfield show before somebody wants them all.
const FIRST: usize = 5;

pub(in crate::app) struct Voice {
    text: String,
    /// The code of the language somebody chose. Without one, the words tell.
    language: Option<&'static str>,
    /// The id of the voice somebody chose.
    chosen: Option<String>,
    speed: f64,
    captions: bool,
    speed_open: bool,
    list: Option<List>,
    /// The voice whose download somebody has to agree to, and its bytes.
    asking: Option<(String, u64)>,
    /// Sentences of the last one that a person should listen to.
    pub review: Vec<String>,
    pub(super) own: Option<own::Own>,
    /// All voices of Higgsfield show.
    theirs_open: bool,
    /// A request was about them, so the list goes there once they are in it.
    to_theirs: bool,
    /// Asks Higgsfield which voices it has, once.
    asked: Option<Job<()>>,
    /// The credits for some words in a voice, by both. None in it: it costs nothing.
    price: Option<([String; 2], Job<Option<f64>>)>,
}

impl Default for Voice {
    fn default() -> Self {
        Self {
            text: String::new(),
            language: None,
            chosen: None,
            speed: 1.0,
            captions: true,
            speed_open: false,
            list: None,
            asking: None,
            review: Vec::new(),
            own: None,
            theirs_open: false,
            to_theirs: false,
            asked: None,
            price: None,
        }
    }
}

/// The voices for a language. Downloads and keys arrive from elsewhere, so they are looked up
/// again now and then.
struct List {
    language: &'static str,
    at: Instant,
    voices: Vec<speak::Voice>,
}

impl Voice {
    /// The words stay for the next project; what belongs to the last one goes.
    pub fn reopen(&mut self) {
        self.review.clear();
        self.asking = None;
    }

    pub(super) fn ready(&self) -> bool {
        let priced = self.price.as_ref();
        self.list.is_some() && priced.is_none_or(|(_, job)| job.result.is_some())
    }

    pub(super) fn poll(&mut self) {
        if let Some((_, job)) = &mut self.price {
            job.poll();
        }
        if let Some(asked) = &mut self.asked
            && asked.result.is_none()
        {
            asked.poll();
            if asked.result.is_some() {
                self.refresh();
            }
        }
    }

    /// Puts words and a voice in, which a request named.
    pub(in crate::app) fn prepare(&mut self, words: String, voice: Option<String>) {
        if !words.is_empty() {
            self.text = words;
        }
        self.chosen = voice.or(self.chosen.take());
        (self.theirs_open, self.to_theirs) = (true, true);
        self.refresh();
    }

    pub(super) fn type_in(&mut self, words: String) {
        self.text = words;
    }

    /// Looks the voices up again: one was added, or a download is done.
    pub(super) fn refresh(&mut self) {
        self.list = None;
    }

    pub(super) fn choose(&mut self, id: &str) {
        self.chosen = Some(id.to_owned());
        self.refresh();
    }

    fn language(&self) -> &'static str {
        self.language.unwrap_or_else(|| speak::language(&self.text))
    }

    /// The voices that can read the words, and which one is chosen.
    fn voices(&mut self) -> (&[speak::Voice], usize) {
        const STALE: Duration = Duration::from_secs(3);
        let language = self.language();
        let fresh = |list: &List| list.language == language && list.at.elapsed() < STALE;
        if !self.list.as_ref().is_some_and(fresh) {
            if self.asked.is_none() && speak::voices_are_old() {
                self.asked = Some(Job::spawn(|_| speak::refresh_voices()));
            }
            let mut voices = speak::voices_in(language);
            // Voices of other companies are there for people who gave their key.
            voices.retain(|voice| !matches!(voice.state, State::NeedsKey { .. }));
            // The person's own voice comes first.
            if let Some(own) = voices.iter().position(|voice| voice.name == own::NAME) {
                voices[..=own].rotate_right(1);
            }
            let at = Instant::now();
            self.list = Some(List {
                language,
                at,
                voices,
            });
        }
        let voices = &self.list.as_ref().expect("looked up").voices;
        let chosen = |voice: &speak::Voice| Some(&voice.id) == self.chosen.as_ref();
        let chosen = voices.iter().position(chosen);
        // Nobody chose: the best one, which is not the person's own.
        let best = || voices.iter().position(|voice| voice.name != own::NAME);
        (voices, chosen.or_else(best).unwrap_or(0))
    }
}

/// What happens to the words, for a voice of another company.
fn sent_to(engine: Engine) -> Option<&'static str> {
    match engine {
        Engine::Gemini => Some("Your words go to Google, which may charge you."),
        Engine::ElevenLabs => Some("Your words go to ElevenLabs, which may charge you."),
        Engine::Higgsfield => Some("Your words go to Higgsfield, also to say the price."),
        Engine::Phonon | Engine::Zonos => None,
    }
}

impl Studio {
    pub(super) fn voice_ui(&mut self, ui: &mut egui::Ui) {
        self.voice_footer(ui);
        scroll(ui, "voice", |ui| {
            let voice = &mut self.browse.audio.voice;
            let field = egui::TextEdit::multiline(&mut voice.text)
                .id(egui::Id::unique("voice words"))
                .hint_text("Type or paste what to say")
                .desired_rows(4)
                .desired_width(f32::INFINITY)
                .margin(egui::Margin::symmetric(10, 8));
            // A long script scrolls in its box, so that the voices stay in sight.
            egui::ScrollArea::vertical()
                .id_salt("voice words")
                .max_height(LONGEST)
                .show(ui, |ui| ui.add(field).accessible_name("What to say"));
            ui.add_space(2.0);
            self.voice_options(ui);
            self.voice_review(ui);
            self.voice_rows(ui);
        });
        self.voice_download(ui.ctx());
        self.own_voice_dialog(ui.ctx());
    }

    /// Language, speed and captions, each in a word or two.
    fn voice_options(&mut self, ui: &mut egui::Ui) {
        let voice = &mut self.browse.audio.voice;
        let heard = voice.language();
        let name = |code: &str| {
            let known = speak::LANGUAGES.iter().find(|known| known.0 == code);
            known.map_or("", |known| known.1)
        };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            let button = ui.add(kit::chip((name(heard), Icon::CARET_DOWN.size(10.0))));
            button
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Language"));
            kit::menu(&button, |ui| {
                let words = format!("As typed ({})", name(speak::language(&voice.text)));
                let mark = |on: bool| if on { "✓" } else { "" };
                let auto = voice.language.is_none();
                if kit::menu_row(ui, Icon::TRANSLATE, &words, mark(auto)).clicked() {
                    voice.language = None;
                }
                for (code, name) in speak::LANGUAGES {
                    let on = mark(voice.language == Some(code));
                    if kit::menu_row(ui, Icon::GLOBE, name, on).clicked() {
                        voice.language = Some(code);
                    }
                }
            });
            let speed = format!("{:.1}×", voice.speed);
            let button = ui.add(kit::chip((Icon::GAUGE, speed)));
            button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Speed"));
            voice.speed_open ^= button.clicked();
            kit::popover(&button, &mut voice.speed_open, 240.0, |ui| {
                let unit = kit::Unit::new(1.0, 1, "×");
                kit::slider_row(ui, "Speed", &mut voice.speed, 0.6..=1.6, unit, 1.0);
            });
            let captions = kit::chip((Icon::CLOSED_CAPTIONING, "Captions"));
            if ui.add(captions.selected(voice.captions)).clicked() {
                voice.captions = !voice.captions;
            }
        });
    }

    /// The sentences of the last voice-over in which VeeCut heard other words than it was given.
    fn voice_review(&mut self, ui: &mut egui::Ui) {
        let voice = &mut self.browse.audio.voice;
        if voice.review.is_empty() {
            return;
        }
        ui.add_space(4.0);
        let mut done = false;
        let first = voice.review[0].clone();
        let words = match voice.review.len() {
            1 => format!("Listen to this one: “{first}”"),
            n => format!("Listen to {n} sentences. The first: “{first}”"),
        };
        kit::finding(ui, kit::Tone::Warn, &words, |ui| {
            done = ui.add(kit::quiet("Done")).clicked();
        });
        if done {
            voice.review.clear();
        }
    }

    fn voice_rows(&mut self, ui: &mut egui::Ui) {
        let audio = &mut self.browse.audio;
        let (voices, chosen) = audio.voice.voices();
        let voices = voices.to_vec();
        ui.add_space(6.0);
        let has_own = voices.iter().any(|voice| voice.name == own::NAME);
        let mut make_own = false;
        ui.horizontal(|ui| {
            ui.heading("Voice");
            let right = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(right, |ui| {
                let words = if has_own { "My voice" } else { "Add my voice" };
                make_own = ui.button((Icon::MICROPHONE, words)).clicked();
            });
        });
        let mut pick = None;
        let connected = self.services.higgsfield_connected();
        let own = &mut self.browse.audio.voice;
        let theirs = |voice: &speak::Voice| voice.engine == Engine::Higgsfield;
        let first = voices.iter().position(theirs).unwrap_or(voices.len());
        let count = voices.len() - first;
        let (mut connect, mut all) = (false, own.theirs_open);
        let asked = own.asked.as_ref().map(|job| job.result.clone());
        // To the chosen one, or else to where they begin.
        let shown = if chosen > first { chosen } else { first };
        let go = count > 0 && std::mem::take(&mut own.to_theirs);
        list(ui, |ui| {
            for (index, voice) in voices.iter().enumerate() {
                if index == shown && go {
                    ui.scroll_to_cursor(Some(egui::Align::TOP));
                }
                if index == first {
                    title(ui, "Higgsfield");
                    let words = "They cost credits, and you see the price first. Higgsfield gives no samples.";
                    let words = egui::RichText::new(words).small().color(theme::TEXT_MUTED);
                    ui.add(egui::Label::new(words).wrap());
                }
                if index >= first + FIRST && !all && index != chosen {
                    continue;
                }
                let color = if voice.name == own::NAME {
                    theme::TRACK_STICKER
                } else {
                    theme::TRACK_VOICE
                };
                let under = voice.credit.unwrap_or(voice.about);
                let icon = match voice.sample() {
                    Some(_) => Icon::PLAY,
                    None => Icon::MICROPHONE,
                };
                let row = kit::SoundRow::new(&voice.name)
                    .icon(icon)
                    .under(under)
                    .color(color)
                    .heard(heard(&self.browse.audio.player, &voice.id, 3.5))
                    .selected(index == chosen)
                    .without_plus()
                    .show(ui);
                if row.card.clicked() {
                    pick = Some(voice.clone());
                }
            }
            if count > FIRST && !all {
                all = ui.button(format!("Show all {count}")).clicked();
            }
            match (connected, asked) {
                (false, _) => {
                    let more = (Icon::PLUS, "More voices with Higgsfield");
                    connect = ui.add(kit::quiet(more)).clicked();
                }
                (true, Some(None)) => {
                    ui.horizontal(|ui| {
                        theme::busy(ui);
                        ui.weak("Asking Higgsfield for its voices");
                    });
                }
                (true, Some(Some(Err(error)))) if count == 0 => {
                    kit::finding(ui, kit::Tone::Warn, &error, |_| {});
                }
                _ => {}
            }
        });
        self.browse.audio.voice.theirs_open = all;
        if connect {
            self.services.open_connections(Some(Card::Higgsfield));
        }
        if make_own {
            self.open_own_voice();
        }
        if let Some(voice) = pick {
            self.browse.audio.voice.chosen = Some(voice.id.clone());
            match voice.sample() {
                Some(speak::Sample::Bundled(sound)) => {
                    self.hear(&voice.id, Heard::Bundled(sound), ui.ctx());
                }
                Some(speak::Sample::File(file)) => {
                    self.hear(&voice.id, Heard::File(file), ui.ctx());
                }
                // One of another company, which costs a request to hear.
                None => self.browse.audio.player.stop(),
            }
        }
    }

    /// The button that adds it, with what that needs first.
    fn voice_footer(&mut self, ui: &mut egui::Ui) {
        if self.browse.audio.making.is_some() {
            // The strip below says how far it is.
            return;
        }
        let voice = &mut self.browse.audio.voice;
        let words = voice.text.split_whitespace().count();
        let speed = voice.speed;
        let (voices, chosen) = voice.voices();
        let Some(chosen) = voices.get(chosen).cloned() else {
            return;
        };
        let note = match chosen.state {
            State::Download { bytes } => format!("Needs one download of {}", speak::size(bytes)),
            _ if words == 0 => String::new(),
            _ => format!("About {}", length(words as f64 * WORD / speed)),
        };
        let paid = chosen.engine == Engine::Higgsfield;
        let of = [chosen.id.clone(), voice.text.trim().to_owned()];
        voice.price.take_if(|(known, _)| *known != of);
        // None while the price is asked for or not known yet.
        let price = match voice.price.as_ref().map(|(_, job)| job.result.as_ref()) {
            Some(Some(Ok(price))) => Some(*price),
            _ => None,
        };
        let asking = matches!(&voice.price, Some((_, job)) if job.result.is_none());
        let failed = match voice.price.as_ref().map(|(_, job)| job.result.as_ref()) {
            Some(Some(Err(error))) => Some(error.clone()),
            _ => None,
        };
        let mut add = false;
        egui::Panel::bottom("voice add")
            .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 8)))
            .show_separator_line(false)
            .show(ui, |ui| {
                if let Some(sent) = sent_to(chosen.engine) {
                    ui.add(egui::Label::new(egui::RichText::new(sent).color(theme::WARN)).wrap());
                }
                if let Some(error) = failed {
                    kit::finding(ui, kit::Tone::Bad, &error, |_| {});
                }
                ui.horizontal(|ui| {
                    let right = egui::Layout::right_to_left(egui::Align::Center);
                    ui.with_layout(right, |ui| {
                        let button = match price {
                            _ if asking => kit::filled("Asking for the price"),
                            Some(Some(credits)) => {
                                kit::filled(format!("Read it, {}", price_words(credits)))
                            }
                            None if paid => kit::filled("See the price"),
                            _ => kit::filled((Icon::PLUS, "Add voice")),
                        };
                        add = ui.add_enabled(words > 0 && !asking, button).clicked();
                        let left = egui::Layout::left_to_right(egui::Align::Center);
                        ui.with_layout(left, |ui| {
                            let note = egui::RichText::new(note).small();
                            ui.add(egui::Label::new(note.color(theme::TEXT_MUTED)).truncate());
                        });
                    });
                });
            });
        if !add {
            return;
        }
        match chosen.state {
            State::Download { bytes } => {
                self.browse.audio.voice.asking = Some((chosen.name, bytes));
            }
            _ if paid && price.is_none() => {
                if let Some(request) = self.voice_request() {
                    let ask = Job::spawn_cancellable(move |_, stop| speak::price(&request, stop));
                    self.browse.audio.voice.price = Some((of, ask));
                }
            }
            _ => self.add_voice(false, price.flatten()),
        }
    }

    /// The words, in the voice that is chosen.
    fn voice_request(&mut self) -> Option<Speak> {
        let voice = &mut self.browse.audio.voice;
        let language = voice.language();
        let (voices, chosen) = voice.voices();
        let chosen = voices.get(chosen)?.id.clone();
        Some(Speak {
            voice: Some(chosen),
            language: Some(language.into()),
            speed: voice.speed,
            ..Speak::new(voice.text.trim())
        })
    }

    /// Asks before the one download, with its size.
    fn voice_download(&mut self, ctx: &egui::Context) {
        let Some((name, bytes)) = &self.browse.audio.voice.asking else {
            return;
        };
        let size = speak::size(*bytes);
        let (mut yes, mut no) = (false, false);
        let dialog = kit::dialog(ctx, "Download this voice?", 380.0, |ui| {
            let words = format!(
                "{name} needs one download of {size}. The other voices of its kind come with it. After that they work without internet and cost nothing."
            );
            ui.add(egui::Label::new(egui::RichText::new(words).color(theme::TEXT_MUTED)).wrap());
            kit::buttons(ui, |ui| {
                yes = ui.add(kit::filled(format!("Download {size}"))).clicked();
                no = ui.button("Not now").clicked();
            });
        });
        if yes || no || dialog.close {
            self.browse.audio.voice.asking = None;
        }
        if yes {
            self.add_voice(true, None);
        }
    }

    /// Reads the words with the chosen voice and puts it at the playhead, or right behind a voice
    /// that is there already. `credits`: what the person agreed to.
    fn add_voice(&mut self, download: bool, credits: Option<f64>) {
        self.browse.audio.player.stop();
        let Some(request) = self.voice_request() else {
            return;
        };
        let request = Speak {
            download,
            credits,
            ..request
        };
        let voice = &mut self.browse.audio.voice;
        voice.review.clear();
        // Once it is read, the same words cost nothing more.
        voice.price = None;
        let (captions, playhead) = (voice.captions, self.playhead);
        if download {
            // The list knows once it is here.
            voice.refresh();
        }
        self.make("voice", "Preparing the voice", move |bench| {
            let spoken = speak::speak(&request, bench.tell, bench.stop)?;
            let at = free_from(&bench.project, playhead, spoken.seconds);
            let project = &mut bench.project;
            let clip =
                speak::add_voice_over(bench.ws, project, bench.dir, &spoken, Some(at), captions)?;
            let long = length(spoken.seconds);
            let name = &spoken.voice.name;
            let said = format!("{name} reads it in {long}. Undo removes it.");
            Ok(Made {
                clip: Some(clip),
                review: spoken.review,
                ..Made::new(said)
            })
        });
    }
}

/// The first moment from `at` on where the voice track is free for `seconds`.
pub(super) fn free_from(project: &Project, at: f64, seconds: f64) -> f64 {
    let voice = |track: &&Track| track.kind == TrackKind::Audio && track.name == "Voice";
    let mut at = at;
    if let Some(track) = project.tracks.iter().find(voice) {
        let mut items: Vec<_> = track.items.iter().map(|i| (i.start, i.end())).collect();
        items.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (start, end) in items {
            if start < at + seconds && end > at {
                at = end;
            }
        }
    }
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_voice_waits_for_the_one_that_is_speaking() {
        let mut project = Project::new("v", VideoKind::default(), Canvas::vertical());
        assert_eq!(free_from(&project, 3.0, 2.0), 3.0);
        let track = Op::AddTrack {
            kind: TrackKind::Audio,
            name: Some("Voice".into()),
        };
        ops::apply(&mut project, &track).unwrap();
        let voice = project.tracks.last_mut().unwrap();
        for (id, start, length) in [("a", 2.0, 3.0), ("b", 5.5, 1.0), ("c", 20.0, 4.0)] {
            let clip = ItemBody::Clip(Clip::new("asset", 0.0));
            voice.items.push(Item::new(id, start, length, clip));
        }
        // Half a second between two of them is too short.
        assert_eq!(free_from(&project, 3.0, 2.0), 6.5);
        assert_eq!(free_from(&project, 3.0, 0.4), 5.0);
        assert_eq!(free_from(&project, 0.0, 2.0), 0.0);
        assert_eq!(free_from(&project, 19.0, 2.0), 24.0);
    }

    #[test]
    fn the_list_follows_the_language_of_the_words() {
        let mut voice = Voice {
            text: "Hello there, this is how it works.".into(),
            ..Voice::default()
        };
        assert_eq!(voice.language(), "en");
        let english = voice.voices().0.len();
        voice.text = "Kumusta kayo, ito ang bago kong video.".into();
        assert_eq!(voice.language(), "tl");
        assert!(voice.voices().0.len() < english);
        // A chosen voice stays while it can read the words.
        voice.language = Some("en");
        voice.chosen = Some("phonon/hugh".into());
        let (voices, chosen) = voice.voices();
        assert_eq!(voices[chosen].name, "Hugh");
        voice.language = None;
        let (voices, chosen) = voice.voices();
        assert_ne!(voices[chosen].name, "Hugh");
    }
}
