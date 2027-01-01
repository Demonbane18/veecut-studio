//! The box: what is given and typed, what is still missing, and the button that makes the first
//! cut. While that runs, the box shows how far it is.

use veecut_engine::speak::Sample;

use super::{pictures::Price, *};
use crate::app::browse::audio::{heard, player::Heard};
use crate::generate_panel::price_words;
use crate::icons::{self, Icon};

const WIDTH: f32 = 720.0;
const PAD: i8 = 14;
/// A file, or the place for one that is missing.
const TILE: egui::Vec2 = egui::vec2(104.0, 66.0 + 20.0);

/// Why a first cut cannot start, in one line, and the one button that helps.
struct Trouble {
    words: String,
    /// The whole reason, in a tooltip.
    detail: String,
    fix: Option<(String, Fix)>,
}

#[derive(Clone)]
enum Fix {
    GetFfmpeg,
    CopyInstall,
    Speech,
    Remove(PathBuf),
    KeepFirstVideo,
    Kind(VideoKind),
}

/// The field for a script, lines or a wish.
pub(super) fn field() -> egui::Id {
    egui::Id::unique("start_words")
}

impl Need {
    fn tile(self) -> (Icon, &'static str) {
        match self {
            Self::Recording => (Icon::VIDEO_CAMERA, "Add a recording"),
            Self::Song => (Icon::MUSIC_NOTES_PLUS, "Add a song"),
            Self::Footage => (Icon::IMAGES, "Add clips"),
            Self::Lines => (Icon::TEXT_T, "Write the lines"),
            Self::Voice => (Icon::ARTICLE, "Paste a script"),
            Self::Pictures => (Icon::IMAGES, "Add pictures"),
        }
    }
}

impl Studio {
    pub(super) fn give_ui(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width().min(WIDTH);
        let side = (ui.available_width() - width) / 2.0;
        let typing = ui.memory(|memory| memory.has_focus(field()));
        let edge = if super::super::drops::files_hovering(ui) {
            egui::Stroke::new(2.0, theme::ACCENT)
        } else if typing {
            theme::RING
        } else {
            egui::Stroke::new(1.0, theme::LINE_STRONG)
        };
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(side);
            let frame = egui::Frame::new()
                .fill(theme::BG_FLOAT)
                .corner_radius(14)
                .shadow(ui.visuals().popup_shadow)
                .inner_margin(PAD);
            // What floats has lighter buttons than a card.
            let floats = egui::UiStackInfo::new(egui::UiKind::Popup);
            let floats = egui::UiBuilder::new().ui_stack_info(floats);
            let shown = ui.scope_builder(floats, |ui| {
                frame.show(ui, |ui| {
                    ui.set_width(width - 2.0 * f32::from(PAD));
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                        if self.start.working() {
                            self.work_ui(ui);
                        } else {
                            self.box_ui(ui);
                        }
                    });
                })
            });
            let rect = shown.inner.response.rect;
            self.start.area = Some(rect);
            ui.painter()
                .rect_stroke(rect, 14, edge, egui::StrokeKind::Inside);
        });
    }

    fn box_ui(&mut self, ui: &mut egui::Ui) {
        let kind = self.start.kind_now();
        self.words_ui(ui, kind);
        let needs = self.start.needs(kind);
        self.tiles_ui(ui, &needs);
        let trouble = self.trouble(kind);
        if let Some(error) = self.start.error.clone() {
            self.error_line(ui, &error);
        } else if let Some(getting) = &self.start.ffmpeg {
            getting.show(ui, "Getting ffmpeg");
        } else if let Some(trouble) = &trouble {
            self.trouble_line(ui, trouble);
        } else if let Some(kind) = kind.filter(|_| needs.is_empty()) {
            self.notes_ui(ui, kind);
        }
        let ready = self.first_cut_ready();
        self.bottom_ui(ui, kind, ready);
    }

    /// Whether Make a first cut can be pressed.
    pub(in crate::app) fn first_cut_ready(&self) -> bool {
        let kind = self.start.kind_now();
        kind.is_some()
            && self.start.needs(kind).is_empty()
            && !self.start.looking()
            && self.readiness.result.is_some()
            && self.trouble(kind).is_none()
    }

    /// The field, with a few words on what becomes of what is in it.
    fn words_ui(&mut self, ui: &mut egui::Ui, kind: Option<VideoKind>) {
        let hint = match kind {
            _ if self.start.kind.is_none() && self.start.files.list.is_empty() => {
                "Drop a recording, paste a script, or say what you want"
            }
            Some(VideoKind::Explainer) => "Paste your script. VeeCut reads it out",
            Some(VideoKind::Documentary) if !self.start.anyone_heard() => {
                "Paste a script, or add a recording"
            }
            Some(VideoKind::Promo) => "What the video says, one line for each scene",
            Some(VideoKind::MusicVideo) => "Lyrics, if you want them on screen",
            _ => "Anything else you want?",
        };
        egui::ScrollArea::vertical()
            .id_salt("start_words_scroll")
            .max_height(132.0)
            .show(ui, |ui| {
                let margin = egui::Margin::symmetric(4, 4);
                let words = egui::TextEdit::multiline(&mut self.start.words)
                    .id(field())
                    .frame(egui::Frame::new().inner_margin(margin))
                    .font(egui::FontId::proportional(14.5))
                    .desired_rows(if self.start.files.list.is_empty() {
                        2
                    } else {
                        1
                    })
                    .desired_width(f32::INFINITY)
                    .hint_text(hint);
                if ui
                    .add(words)
                    .accessible_name("What are you making?")
                    .changed()
                {
                    self.start.said();
                }
            });
        let read = &self.start.read;
        let count =
            |n: usize, one: &str, more: &str| format!("{n} {}", if n == 1 { one } else { more });
        let words = match self.start.means(kind) {
            Means::Nothing => return,
            // About how fast people read out loud.
            Means::Script => format!(
                "Script, about {}",
                short_duration((read.words as f64 / 2.5).max(1.0))
            ),
            Means::Lines => format!("{} on screen", count(read.lines, "line", "lines")),
            Means::Lyrics => count(read.lines, "line of lyrics", "lines of lyrics"),
            Means::Wish => return,
        };
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.small(egui::RichText::new(words).color(theme::TEXT_MUTED));
        });
    }

    /// The files in the box, and a place for everything that is missing.
    fn tiles_ui(&mut self, ui: &mut egui::Ui, needs: &[Need]) {
        let kind = self.start.kind_now();
        let script = self.start.means(kind) == Means::Script;
        let finds = kind.is_some_and(|kind| self.start.finds(kind));
        let song = self.start.song(kind).map(Song::name);
        if self.start.files.list.is_empty() && needs.is_empty() && !script && song.is_none() {
            return;
        }
        let mut act = None;
        let mut pressed = None;
        let mut find = None;
        let mut sample = false;
        let (mut voice, mut music) = (None, None);
        egui::ScrollArea::horizontal()
            .id_salt("start_files")
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let last = self.start.files.list.len().saturating_sub(1);
                    for (index, file) in self.start.files.list.iter().enumerate() {
                        act = file_tile(ui, file, index, last, kind).or(act.take());
                    }
                    for need in needs {
                        let (icon, words) = need.tile();
                        if place_tile(ui, icon, words, theme::ACCENT).clicked() {
                            pressed = Some(*need);
                        }
                    }
                    if needs.contains(&Need::Recording) && !script {
                        let words = if self.start.sample.is_some() {
                            "Making it"
                        } else {
                            "Try the sample"
                        };
                        sample = place_tile(ui, Icon::PLAY, words, theme::RAIL).clicked();
                    }
                    // A script can do without pictures, and is better with them.
                    let asked = needs.contains(&Need::Pictures);
                    let bare = script && self.start.files.list.is_empty() && !finds;
                    let suits = script || kind == Some(VideoKind::Documentary);
                    if bare && !asked {
                        let add = place_tile(ui, Icon::IMAGES, "Add pictures", theme::RAIL);
                        if add.clicked() {
                            pressed = Some(Need::Pictures);
                        }
                    }
                    if suits && !finds {
                        let edge = if asked { theme::ACCENT } else { theme::RAIL };
                        let free = place_tile(ui, Icon::GLOBE, "Find free ones", edge);
                        if free.on_hover_text(FIND).clicked() {
                            find = Some(true);
                        }
                    } else if finds {
                        let free = kit::Card::new("Free pictures").without_plus();
                        ui.allocate_ui(TILE, |ui| {
                            let free = free.show(ui, |ui, rect| {
                                let icon = Icon::GLOBE.size(26.0);
                                icon.paint(ui.painter(), rect.center(), theme::ACCENT);
                            });
                            let free = free.card.on_hover_text("Click to do without");
                            if free.clicked() {
                                find = Some(false);
                            }
                        });
                    }
                    if script {
                        let name = self.start.voice().map(|voice| voice.name.as_str());
                        let tip = "Who reads your script";
                        voice = Some(sound_tile(
                            ui,
                            "Voice",
                            name,
                            Icon::PLAY,
                            theme::TRACK_VOICE,
                            tip,
                        ));
                    }
                    if let Some(name) = &song {
                        let tip = "The music it is cut to";
                        let name = Some(name.as_str());
                        music = Some(sound_tile(
                            ui,
                            "Music",
                            name,
                            Icon::MUSIC_NOTES,
                            theme::TRACK_SOUND,
                            tip,
                        ));
                    }
                });
            });
        if let Some(tile) = voice {
            self.start.voices_open ^= tile.clicked();
            let mut open = self.start.voices_open;
            kit::popover(&tile, &mut open, 280.0, |ui| self.voices_ui(ui));
            self.start.voices_open = open;
        }
        if let Some(tile) = music {
            self.start.songs_open ^= tile.clicked();
            let mut open = self.start.songs_open;
            kit::popover(&tile, &mut open, 280.0, |ui| self.songs_ui(ui, kind));
            // A press in it may have closed it.
            self.start.songs_open &= open;
        }
        if let Some(find) = find {
            self.start.options.find = find;
        }
        if sample && self.start.sample.is_none() {
            self.use_sample();
        }
        match pressed {
            Some(Need::Lines | Need::Voice) => {
                ui.memory_mut(|memory| memory.request_focus(field()));
            }
            Some(need) => self.pick_files(Some(need)),
            None => {}
        }
        let files = &mut self.start.files.list;
        match act {
            Some(Tile::Remove(index)) => drop(files.remove(index)),
            Some(Tile::Move(from, to)) => files.swap(from, to),
            Some(Tile::Part(index, part)) => files[index].part = part,
            None => {}
        }
    }

    /// The system's file dialog, for one missing thing or for anything.
    fn pick_files(&mut self, need: Option<Need>) {
        let dialog = rfd::FileDialog::new();
        let (videos, sounds, pictures) = (
            &MEDIA_EXTENSIONS[..5],
            &MEDIA_EXTENSIONS[5..12],
            &MEDIA_EXTENSIONS[12..],
        );
        let dialog = match need {
            Some(Need::Song) => dialog.add_filter("Songs", sounds),
            Some(Need::Recording) => dialog.add_filter("Videos", videos),
            Some(_) => dialog.add_filter("Videos and pictures", &[videos, pictures].concat()),
            None => dialog
                .add_filter("Videos, pictures and sounds", MEDIA_EXTENSIONS)
                .add_filter("Text", &["txt", "md", "lrc"]),
        };
        if let Some(paths) = dialog.pick_files() {
            self.start.give(paths);
        }
    }

    fn bottom_ui(&mut self, ui: &mut egui::Ui, kind: Option<VideoKind>, ready: bool) {
        let empty = self.start.files.list.is_empty() && self.start.read.words == 0;
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), 34.0),
            egui::Layout::right_to_left(egui::Align::Center),
            |ui| {
                let make = kit::primary("Make a first cut").min_size(egui::vec2(0.0, 34.0));
                let make = ui.add_enabled(ready, make);
                let keys = ui.ctx().format_shortcut(&MAKE);
                let key = ready && ui.input_mut(|input| input.consume_shortcut(&MAKE));
                if kit::tip(make, "Make a first cut", &keys).clicked() || key {
                    self.make_first_cut(None);
                }
                // By hand, whatever is there goes on the timeline as it is.
                let (hand, tip) = if self.start.files.list.is_empty() {
                    ("Start empty", "Open the editor with nothing in it")
                } else {
                    ("Edit by hand", "Open the editor with these files, uncut")
                };
                let able = !self.start.looking();
                let hand = ui.add_enabled(able, kit::quiet(hand)).on_hover_text(tip);
                if hand.clicked() {
                    self.edit_by_hand();
                }
                self.more_button(ui, kind);
                if kind.is_some() || !self.start.files.list.is_empty() {
                    self.kind_chip(ui, kind);
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    if ui.button((Icon::UPLOAD_SIMPLE, "Add files")).clicked() {
                        self.pick_files(None);
                    }
                    let folder = kit::tool(Icon::FOLDER_PLUS, "Add a folder");
                    if ui.add(folder).clicked()
                        && let Some(folder) = rfd::FileDialog::new().pick_folder()
                    {
                        self.start.give(vec![folder]);
                    }
                    self.inbox_button(ui);
                    // With a kind chosen, its place is among what is missing.
                    if empty && kind.is_none() {
                        if self.start.sample.is_some() {
                            theme::busy(ui);
                            ui.weak("Making the sample");
                        } else {
                            let sample = kit::quiet((Icon::PLAY, "Try the sample"));
                            let able = self.missing_tool().is_none();
                            if ui.add_enabled(able, sample).clicked() {
                                self.use_sample();
                            }
                        }
                    }
                });
            },
        );
    }

    /// Files that wait in the workspace's inbox, where agents and other programs put them.
    fn inbox_button(&mut self, ui: &mut egui::Ui) {
        let given: HashSet<_> = self.start.files.paths().cloned().collect();
        let new = |path: &PathBuf| !given.contains(path);
        let waiting: Vec<_> = (self.start.inbox.iter())
            .filter(|(path, _)| new(path) && !path.ends_with(SAMPLE))
            .cloned()
            .collect();
        if waiting.is_empty() {
            return;
        }
        let tool = kit::tool(Icon::CLOCK_COUNTER_CLOCKWISE, "Recent recordings");
        let button = ui.add(tool.on(self.start.inbox_open));
        if button.clicked() {
            self.start.inbox_open = !self.start.inbox_open;
        }
        let mut chosen = None;
        let mut asked = None;
        let recent = &self.start.recent.list;
        kit::popover(&button, &mut self.start.inbox_open, 300.0, |ui| {
            ui.heading("Recent recordings");
            ui.add_space(4.0);
            kit::scroll(ui, "start_inbox", 320.0, |ui| {
                let gap = egui::vec2(0.0, 2.0);
                kit::cells(
                    ui,
                    waiting.len(),
                    1,
                    RECENT.y + 8.0,
                    gap,
                    None,
                    |ui, row| {
                        let (path, what) = &waiting[row];
                        let known = recent.iter().find(|file| file.path == *path);
                        if known.is_none() && asked.is_none() {
                            asked = Some(path.clone());
                        }
                        if recent_row(ui, path, *what, known).clicked() {
                            chosen = Some(path.clone());
                        }
                    },
                );
            });
        });
        // Each is read once it is in sight, one after another.
        if let Some(path) = asked
            && !self.start.recent.reading()
            && self.start.recent_asked.insert(path.clone())
        {
            self.start.recent.give(vec![path]);
        }
        if let Some(path) = chosen {
            self.start.give(vec![path]);
        }
    }

    /// The kind VeeCut goes for, to change with one click.
    fn kind_chip(&mut self, ui: &mut egui::Ui, kind: Option<VideoKind>) {
        let caret = Icon::CARET_DOWN.size(12.0);
        let chip = match kind {
            Some(kind) => {
                let about = kinds::about(kind);
                let icon = about.icon.tint(theme::ACCENT);
                ui.add(kit::chip((icon, about.name, caret)))
            }
            None if self.start.looking() => ui.add(kit::chip(("Looking", caret))),
            None => ui.add(kit::chip(("Kind", caret))),
        };
        let chosen = self.start.kind;
        let by = if chosen.is_none() && kind.is_some() {
            "VeeCut chose this. Click to change it"
        } else {
            "Kind of video"
        };
        let name = kind.map_or("Kind", |kind| kinds::about(kind).name);
        let name = format!("Kind: {name}");
        chip.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
        let chip = chip.on_hover_text(by);
        let picked = kit::menu(&chip, |ui| {
            let mut picked = None;
            for of in kinds::ORDER {
                let about = kinds::about(of);
                let mark = if kind == Some(of) { "✓" } else { "" };
                if kit::menu_row(ui, about.icon, about.name, mark).clicked() {
                    picked = Some(Some(of));
                }
            }
            if chosen.is_some() {
                ui.separator();
                if kit::menu_row(ui, Icon::MAGIC_WAND, "Let VeeCut choose", "").clicked() {
                    picked = Some(None);
                }
            }
            picked
        });
        if let Some(Some(kind)) = picked {
            self.start.choose(kind);
        }
    }

    fn more_button(&mut self, ui: &mut egui::Ui, kind: Option<VideoKind>) {
        let more = kit::tool(Icon::SLIDERS_HORIZONTAL, "More").on(self.start.more);
        let more = ui.add(more);
        if more.clicked() {
            self.start.more = !self.start.more;
        }
        let mut open = self.start.more;
        kit::popover(&more, &mut open, 340.0, |ui| self.more_ui(ui, kind));
        self.start.more = open;
    }

    fn more_ui(&mut self, ui: &mut egui::Ui, kind: Option<VideoKind>) {
        let script = self.start.means(kind) == Means::Script;
        let options = &mut self.start.options;
        if let Some(shape) = crate::shapes::row(ui, options.shape, true) {
            options.shape = shape;
        }
        let styles: Vec<(String, String)> = self
            .services
            .look_skills()
            .map(|skill| (skill.name.clone(), style_title(&skill.name)))
            .collect();
        let mut choices = vec![(None, "None")];
        choices.extend(
            styles
                .iter()
                .map(|(name, title)| (Some(name.as_str()), title.as_str())),
        );
        let mut style = options.skill.as_deref();
        if kit::choice_row(ui, "Style", &mut style, &choices).changed() {
            options.skill = style.map(str::to_owned);
        }
        if kind.is_none_or(cut_by_speech) && !script {
            let paces = [
                (None, "Auto"),
                (Some(Pace::Calm), "Calm"),
                (Some(Pace::Natural), "Natural"),
                (Some(Pace::Tight), "Tight"),
            ];
            kit::row(ui, "Pace", |ui| {
                kit::segments(ui, &mut options.pace, &paces)
            });
        }
        if kind == Some(VideoKind::Clips) {
            kit::row(ui, "Clips", |ui| {
                ui.add(
                    egui::DragValue::new(&mut options.clips)
                        .range(1..=10)
                        .speed(0.05),
                );
            });
        }
        let shown = !self.start.files.list.is_empty();
        if kind == Some(VideoKind::Explainer) && shown {
            let mut moves = vec![(None, "Auto")];
            moves.extend(ExplainerMotion::ALL.map(|motion| (Some(motion), motion.label())));
            kit::row(ui, "Movement", |ui| {
                kit::segments(ui, &mut options.motion, &moves)
            });
        }
        let heard = kind.is_none_or(|kind| kind != VideoKind::Vlog && kind != VideoKind::Promo);
        if heard && !script {
            self.language_ui(ui);
        }
        kit::row(ui, "Name", |ui| {
            let auto = self.start.files.name.as_deref().unwrap_or("Auto");
            let name = egui::TextEdit::singleline(&mut self.start.options.name).hint_text(auto);
            ui.add(name.desired_width(f32::INFINITY))
                .accessible_name("Name");
        });
        if let Some(kind) = kind.filter(|kind| pictures::suits(*kind)) {
            self.paid_pictures_ui(ui, kind);
        }
    }

    /// Who can read the script. A press chooses one and plays what it sounds like, which needs no
    /// download.
    fn voices_ui(&mut self, ui: &mut egui::Ui) {
        ui.heading("Voice");
        ui.add_space(4.0);
        let voices = self.start.voices.as_ref().map(|(_, job)| &job.result);
        let Some(Some(Ok(voices))) = voices else {
            theme::busy(ui);
            return;
        };
        let now = self.start.voice().map(|voice| &voice.id);
        let player = &self.browse.audio.player;
        let mut pressed = None;
        kit::scroll(ui, "start_voices", 320.0, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            for voice in voices {
                let Some(about) = about_voice(voice) else {
                    continue;
                };
                let size = match voice.state {
                    speak::State::Download { bytes } => speak::size(bytes),
                    _ => String::new(),
                };
                let row = kit::SoundRow::new(&voice.name)
                    .under(&about)
                    .note(&size)
                    .color(theme::TRACK_VOICE)
                    .heard(heard(player, &voice.id, 3.5))
                    .selected(now == Some(&voice.id))
                    .without_plus()
                    .show(ui);
                if row.card.clicked() {
                    pressed = Some(voice.clone());
                }
            }
        });
        let Some(voice) = pressed else { return };
        match voice.sample() {
            Some(Sample::Bundled(sound)) => self.hear(&voice.id, Heard::Bundled(sound), ui.ctx()),
            Some(Sample::File(file)) => self.hear(&voice.id, Heard::File(file), ui.ctx()),
            // One of another company, which costs a request to hear.
            None => self.browse.audio.player.stop(),
        }
        self.start.options.voice = Some(voice.id);
    }

    /// The music a vlog or a promo can be cut to. A press chooses one and plays it.
    fn songs_ui(&mut self, ui: &mut egui::Ui, kind: Option<VideoKind>) {
        ui.heading("Music");
        ui.add_space(4.0);
        let now = self.start.song(kind);
        let audio = &mut self.browse.audio;
        let mut pressed = None;
        if let Some(file) = &self.start.own_song {
            let name = Song::Own(file).name();
            let row = kit::SoundRow::new(&name)
                .under("yours")
                .heard(heard(&audio.player, &name, 0.0))
                .selected(now == Some(Song::Own(file)))
                .without_plus()
                .show(ui);
            if row.card.clicked() {
                pressed = Some((None, name, file.clone()));
            }
        }
        match audio.music.tastes(&self.workspace) {
            None => {
                theme::busy(ui);
            }
            Some(Err(error)) => {
                ui.colored_label(theme::BAD, error);
            }
            Some(Ok(tastes)) => kit::scroll(ui, "start_songs", 320.0, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                for taste in tastes {
                    let name = taste.of.label();
                    let row = kit::SoundRow::new(name)
                        .under(taste.of.about())
                        .heard(heard(&audio.player, name, taste.seconds))
                        .selected(now == Some(Song::Made(taste.of)))
                        .without_plus()
                        .show(ui);
                    if row.card.clicked() {
                        pressed = Some((Some(taste.of), name.to_owned(), taste.file.clone()));
                    }
                }
            }),
        }
        ui.add_space(4.0);
        if ui.button((Icon::MUSIC_NOTES_PLUS, "My song")).clicked() {
            self.start.songs_open = false;
            self.browse.audio.player.stop();
            self.pick_files(Some(Need::Song));
        }
        if let Some((bed, name, file)) = pressed {
            self.start.options.music = bed;
            self.start.read.mood = None;
            self.hear(&name, Heard::File(file), ui.ctx());
        }
    }

    /// Pictures from Higgsfield, with what they cost before anybody says yes.
    fn paid_pictures_ui(&mut self, ui: &mut egui::Ui, kind: VideoKind) {
        if !self.services.higgsfield_connected() {
            let connect = kit::row(ui, "AI pictures", |ui| ui.button("Connect Higgsfield"));
            if connect
                .on_hover_text("Costs credits. You see the price first")
                .clicked()
            {
                self.services.open_connections(Some(Card::Higgsfield));
            }
            return;
        }
        ui.separator();
        let count = self.start.missing_pictures(kind);
        let canvas = self.start.canvas(kind);
        let mut connect = false;
        let mut again = false;
        let on = &mut self.start.pictures.on.clone();
        match self.start.pictures.price(&canvas, count) {
            Price::Known(estimate) if estimate.count == 0 => {
                ui.weak("Every line has a picture.");
            }
            Price::Known(estimate) => {
                let words = estimate.words();
                kit::toggle_row(ui, "Make pictures with Higgsfield", on);
                ui.label(words);
            }
            Price::Checking => {
                ui.horizontal(|ui| {
                    theme::busy(ui);
                    ui.weak("Asking Higgsfield for the price");
                });
            }
            Price::Connect => {
                ui.label("Higgsfield is signed out.");
                connect = ui.button("Sign in").clicked();
            }
            Price::Problem(problem) => {
                ui.colored_label(theme::WARN, problem);
                again = ui.button("Ask again").clicked();
            }
        }
        self.start.pictures.on = *on;
        if again {
            self.start.pictures.again();
        }
        if connect {
            self.services.open_connections(Some(Card::Higgsfield));
        }
    }

    /// What a first cut downloads, pays or sends, before it does.
    fn notes_ui(&mut self, ui: &mut egui::Ui, kind: VideoKind) {
        let ready = self.readiness.result.as_ref();
        let ready = ready.and_then(|ready| ready.as_ref().ok());
        let listens = self.start.listens(kind);
        let download = ready.and_then(|ready| ready.download.as_deref());
        let paid = self.start.pictures.accepted().map(|paid| paid.words());
        let finds = self.start.finds(kind).then_some(FIND);
        let script = self.start.means(Some(kind)) == Means::Script;
        let sent = self.start.script_goes_to().filter(|_| script);
        let lines = [
            (Icon::DOWNLOAD_SIMPLE, download.filter(|_| listens)),
            (Icon::COINS, paid.as_deref()),
            (Icon::MICROPHONE, sent.as_deref()),
            (Icon::GLOBE, finds),
        ];
        for (icon, words) in lines {
            let Some(words) = words else { continue };
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                let (rect, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
                icon.paint(ui.painter(), rect.center(), theme::TEXT_MUTED);
                ui.weak(words);
            });
        }
    }

    fn error_line(&mut self, ui: &mut egui::Ui, error: &str) {
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            sign(ui, Icon::WARNING_CIRCLE, theme::BAD);
            ui.label("That did not work. Everything is still here.");
            if ui.add(kit::icon_button(Icon::COPY, "Copy")).clicked() {
                ui.ctx().copy_text(error.to_owned());
            }
        });
        // The engine's own words say what to do about it.
        ui.horizontal(|ui| {
            ui.add_space(28.0);
            let words = egui::RichText::new(error).weak();
            ui.add(egui::Label::new(words).wrap());
        });
    }

    fn trouble_line(&mut self, ui: &mut egui::Ui, trouble: &Trouble) {
        let mut fix = None;
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            sign(ui, Icon::WARNING, theme::WARN);
            let words = ui.label(&trouble.words);
            if !trouble.detail.is_empty() {
                words.on_hover_text(&trouble.detail);
            }
            if let Some((label, act)) = &trouble.fix
                && ui.button(label).clicked()
            {
                fix = Some(act.clone());
            }
        });
        match fix {
            None => {}
            Some(Fix::GetFfmpeg) => {
                self.start.ffmpeg = Some(Job::spawn_cancellable(veecut_engine::ffmpeg::fetch));
            }
            Some(Fix::CopyInstall) => {
                ui.ctx().copy_text(INSTALL.into());
                self.post_status(
                    StatusKind::Status,
                    "Copied. Paste it in Terminal, then open VeeCut again.",
                );
            }
            Some(Fix::Speech) => {
                let groq = crate::services::KeyService::Groq;
                self.services.open_connections(Some(Card::Key(groq)));
            }
            Some(Fix::Remove(path)) => self.start.files.list.retain(|file| file.path != path),
            Some(Fix::KeepFirstVideo) => {
                let mut first = true;
                (self.start.files.list)
                    .retain(|file| file.what != InboxKind::Video || std::mem::take(&mut first));
            }
            Some(Fix::Kind(kind)) => self.start.choose(Some(kind)),
        }
    }

    /// Why this computer cannot open or save video, in the engine's words.
    fn missing_tool(&self) -> Option<&String> {
        let ready = self.readiness.result.as_ref()?.as_ref().ok()?;
        ready.tools.first()
    }

    /// The first thing that keeps a first cut of `kind` from starting, besides what is missing.
    fn trouble(&self, kind: Option<VideoKind>) -> Option<Trouble> {
        let ready = self.readiness.result.as_ref()?.as_ref().ok();
        if let Some(tool) = self.missing_tool() {
            let words = match tool.contains(" is version ") {
                true => "This computer has an old ffmpeg. VeeCut opens and saves video with it.",
                false => "One thing is missing: ffmpeg, the free tool that opens and saves video.",
            };
            return Some(Trouble {
                words: words.into(),
                detail: tool.clone(),
                fix: Some(match veecut_engine::ffmpeg::download_size() {
                    Some(size) => {
                        let label = format!("Get it, {} MB", size.div_ceil(1_000_000));
                        (label, Fix::GetFfmpeg)
                    }
                    None => ("Copy the command".into(), Fix::CopyInstall),
                }),
            });
        }
        let files = &self.start.files.list;
        for file in files {
            if let Some(Err(error)) = &file.seen {
                return Some(Trouble {
                    words: format!("{} cannot be opened.", filename(&file.path)),
                    detail: error.clone(),
                    fix: Some(("Remove".into(), Fix::Remove(file.path.clone()))),
                });
            }
        }
        let kind = kind?;
        let videos = self.start.has(InboxKind::Video);
        if kind == VideoKind::Clips && videos > 1 {
            return Some(Trouble {
                words: "Best moments come from one video at a time.".into(),
                detail: String::new(),
                fix: Some(("Keep the first".into(), Fix::KeepFirstVideo)),
            });
        }
        let microphone = kind == VideoKind::Podcast && self.start.has(InboxKind::Audio) > 0;
        if self.start.listens(kind)
            && cut_by_speech(kind)
            && kind != VideoKind::Explainer
            && videos > 0
            && !microphone
            && !self.start.looking()
            && !self.start.anyone_heard()
        {
            return Some(Trouble {
                words: "Nobody can be heard in this video.".into(),
                detail: "It has no sound.".into(),
                fix: Some(("Make a vlog".into(), Fix::Kind(VideoKind::Vlog))),
            });
        }
        let speech = ready.and_then(|ready| ready.speech.as_ref());
        if let Some(speech) = speech.filter(|_| self.start.listens(kind) && cut_by_speech(kind)) {
            return Some(Trouble {
                words: "VeeCut cannot listen to speech yet.".into(),
                detail: speech.clone(),
                fix: Some(("Set it up".into(), Fix::Speech)),
            });
        }
        None
    }

    /// Makes the sample clip on a worker thread; then it is in the box like any other file.
    pub(in crate::app) fn use_sample(&mut self) {
        let workspace = self.workspace.clone();
        self.start.sample = Some(Job::spawn(move |progress| {
            veecut_engine::recipes::sample::install(&workspace, progress)
        }));
    }

    /// The questions of the start screen, over it.
    pub(super) fn start_dialogs(&mut self, ctx: &egui::Context) {
        self.delete_dialog(ctx);
        let Some(need) = &self.start.question else {
            return;
        };
        let need = need.clone();
        let (title, words, icon, yes) = match &need {
            VoiceNeed::Download(need) => (
                format!("Download {}'s voice?", need.voice),
                format!(
                    "{}, once. After that it works without internet, for free.",
                    speak::size(need.bytes)
                ),
                Icon::DOWNLOAD_SIMPLE,
                "Download".to_owned(),
            ),
            VoiceNeed::Credits(need) => (
                format!("Have {} read it?", need.voice),
                "It uses credits of your Higgsfield account. The same words cost nothing more later."
                    .into(),
                Icon::COINS,
                format!("Read it, {}", price_words(need.credits)),
            ),
        };
        let answer = kit::dialog(ctx, &title, 380.0, |ui| {
            ui.label(words);
            kit::buttons(ui, |ui| {
                let yes = ui.add(kit::filled((icon, yes))).clicked();
                let no = ui.add(kit::quiet("Not now")).clicked();
                if yes { Some(true) } else { no.then_some(false) }
            })
        });
        match answer.inner.or(answer.close.then_some(false)) {
            Some(true) => {
                self.start.question = None;
                self.make_first_cut(Some(need));
            }
            Some(false) => self.start.question = None,
            None => {}
        }
    }
}

const MAKE: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Enter);
const SAMPLE: &str = veecut_engine::recipes::sample::SAMPLE_NAME;
/// What leaves this computer when VeeCut looks for pictures.
const FIND: &str = "Searches free picture sites for words of your script.";
const INSTALL: &str = if cfg!(target_os = "macos") {
    "brew install ffmpeg"
} else if cfg!(windows) {
    "winget install Gyan.FFmpeg"
} else {
    "sudo apt install ffmpeg"
};

enum Tile {
    Remove(usize),
    Move(usize, usize),
    Part(usize, Option<Part>),
}

/// What somebody has to know of a voice before choosing it. `None` for one that waits for a key.
pub(super) fn about_voice(voice: &Voice) -> Option<String> {
    let about = voice.credit.unwrap_or(voice.about);
    Some(match voice.state {
        speak::State::NeedsKey { .. } => return None,
        // Up front, where a narrow list does not cut it off.
        _ if voice.engine == speak::Engine::Higgsfield => "Higgsfield, costs credits".into(),
        _ if !voice.engine.is_free() => {
            format!("{:?}, may cost. {about}", voice.engine)
        }
        _ => about.to_owned(),
    })
}

/// A voice or a song beside the files, with a sign that it can be heard. `name`: None while it is
/// looked for.
fn sound_tile(
    ui: &mut egui::Ui,
    what: &str,
    name: Option<&str>,
    icon: Icon,
    color: egui::Color32,
    tip: &str,
) -> egui::Response {
    let (all, tile) = ui.allocate_exact_size(TILE, egui::Sense::click());
    let words = format!("{what}: {}", name.unwrap_or(what));
    tile.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &words));
    let rect = all.with_max_y(all.max.y - 20.0);
    let fill = if tile.hovered() || tile.has_focus() {
        theme::LINE_STRONG
    } else {
        theme::BG_HOVER
    };
    ui.painter().rect_filled(rect, 8, fill);
    if name.is_some() {
        ui.painter().circle_filled(rect.center(), 17.0, color);
        let icon = icon.filled(true).size(16.0);
        icon.paint(ui.painter(), rect.center(), egui::Color32::WHITE);
    } else {
        ui.place(rect, |ui: &mut egui::Ui| theme::busy(ui));
    }
    let name = egui::RichText::new(name.unwrap_or(what)).small();
    let below = all.with_min_y(rect.bottom() + 4.0);
    kit::line(ui, below, name, theme::TEXT, egui::Align::Center);
    kit::ring(ui, &tile, rect, 8);
    tile.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tip)
}

/// A picture in the list of recent recordings.
const RECENT: egui::Vec2 = egui::vec2(56.0, 40.0);

/// A recording that waits in the workspace: its picture, its name and how long it is.
fn recent_row(
    ui: &mut egui::Ui,
    path: &Path,
    what: InboxKind,
    known: Option<&files::File>,
) -> egui::Response {
    let (rect, row) = ui.allocate_exact_size(ui.available_size(), egui::Sense::click());
    let name = filename(path);
    row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
    if row.hovered() || row.has_focus() {
        ui.painter()
            .rect_filled(rect, theme::RADIUS, theme::BG_HOVER);
    }
    let corner = rect.min + egui::vec2(4.0, 4.0);
    let picture = egui::Rect::from_min_size(corner, RECENT);
    match known.and_then(|file| file.picture.as_ref()) {
        Some(texture) => kit::cover_face(ui, picture, texture),
        None => {
            let (fill, ink) = match what {
                InboxKind::Audio => (theme::TRACK_SOUND, theme::TEXT),
                _ => (theme::BG_HOVER, theme::TEXT_MUTED),
            };
            ui.painter().rect_filled(picture, theme::RADIUS, fill);
            let icon = icon_of(what).size(18.0);
            icon.paint(ui.painter(), picture.center(), ink);
        }
    }
    let seen = known.and_then(files::File::seen);
    let length = seen.filter(|_| what != InboxKind::Image);
    let length = length.map_or(String::new(), |seen| short_duration(seen.info.duration));
    let words = rect
        .with_min_x(picture.right() + 10.0)
        .shrink2(egui::vec2(4.0, 5.0));
    let (upper, lower) = words.split_top_bottom_at_fraction(0.52);
    kit::line(ui, upper, name.as_str(), theme::TEXT, egui::Align::Min);
    let length = egui::RichText::new(length).small();
    kit::line(ui, lower, length, theme::TEXT_MUTED, egui::Align::Min);
    kit::ring(ui, &row, rect, theme::RADIUS);
    row.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn icon_of(what: InboxKind) -> Icon {
    match what {
        InboxKind::Video => Icon::FILM_STRIP,
        InboxKind::Image => Icon::IMAGE,
        InboxKind::Audio => Icon::WAVEFORM,
    }
}

fn sign(ui: &mut egui::Ui, icon: Icon, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(18.0), egui::Sense::hover());
    let icon = icon.filled(true);
    icon.paint(ui.painter(), rect.center(), color);
}

/// One file: its picture and length. A click offers what else it can be, the cross takes it out.
fn file_tile(
    ui: &mut egui::Ui,
    file: &files::File,
    index: usize,
    last: usize,
    kind: Option<VideoKind>,
) -> Option<Tile> {
    let mut act = None;
    let (rect, _) = ui.allocate_exact_size(TILE, egui::Sense::hover());
    if !ui.is_rect_visible(rect) {
        return None;
    }
    let mut ui = ui.new_child(egui::UiBuilder::new().id_salt(&file.path).max_rect(rect));
    let name = filename(&file.path);
    let length = file.seen().map(|seen| seen.info.duration);
    let length = length.filter(|_| file.what != InboxKind::Image);
    let note = length.map_or(String::new(), short_duration);
    let card = kit::Card::new(&name)
        .note(&note)
        .busy(file.seen.is_none())
        .without_plus();
    let bad = matches!(file.seen, Some(Err(_)));
    let icon = match file.part {
        Some(Part::Song) => Icon::MUSIC_NOTES,
        Some(Part::Voice) => Icon::MICROPHONE,
        _ if bad => Icon::WARNING,
        _ => icon_of(file.what),
    };
    let picked = card.show(&mut ui, |ui, rect| match &file.picture {
        Some(picture) => kit::cover_face(ui, rect, picture),
        None => {
            ui.painter().rect_filled(rect, 8, theme::BG_HOVER);
            let color = if bad { theme::WARN } else { theme::TEXT_MUTED };
            let icon = icon.size(26.0);
            icon.paint(ui.painter(), rect.center(), color);
        }
    });
    let card = picked.card.on_hover_cursor(egui::CursorIcon::PointingHand);
    // With the keyboard, the menu takes it out.
    if ui.rect_contains_pointer(rect) {
        let corner = egui::Rect::from_min_size(
            egui::pos2(rect.right() - 24.0, rect.top() + 2.0),
            egui::Vec2::splat(22.0),
        );
        ui.painter()
            .circle_filled(corner.center(), 10.0, theme::IMAGE_BADGE);
        let cross = kit::icon_button(Icon::X.size(12.0).tint(egui::Color32::WHITE), "Remove");
        if ui.place(corner, cross).clicked() {
            act = Some(Tile::Remove(index));
        }
    }
    let part = kit::menu(&card, |ui| {
        let mut act = None;
        let row = |ui: &mut egui::Ui, icon, words, part: Option<Part>| {
            let mark = if file.part == part { "✓" } else { "" };
            kit::menu_row(ui, icon, words, mark)
                .clicked()
                .then_some(Tile::Part(index, part))
        };
        let talk = kind.is_some_and(cut_by_speech);
        let narrated = matches!(kind, Some(VideoKind::Explainer | VideoKind::Podcast));
        let choices = match file.what {
            InboxKind::Audio if narrated => &[
                (Icon::MUSIC_NOTES, "Use as song", Part::Song),
                (Icon::MICROPHONE, "Use as voice", Part::Voice),
            ][..],
            InboxKind::Video if talk => &[(Icon::IMAGES, "Show over me", Part::Cutaway)][..],
            _ => &[],
        };
        if !choices.is_empty() {
            act = row(ui, Icon::MAGIC_WAND, "Let VeeCut choose", None);
            for (icon, words, part) in choices {
                act = row(ui, *icon, words, Some(*part)).or(act);
            }
            ui.separator();
        }
        if index > 0 && kit::menu_row(ui, Icon::ARROW_LEFT, "Move left", "").clicked() {
            act = Some(Tile::Move(index, index - 1));
        }
        if index < last && kit::menu_row(ui, Icon::ARROW_RIGHT, "Move right", "").clicked() {
            act = Some(Tile::Move(index, index + 1));
        }
        if kit::menu_row(ui, Icon::X, "Remove", "").clicked() {
            act = Some(Tile::Remove(index));
        }
        act
    });
    act.or(part.flatten())
}

/// The place of something missing. A click adds it.
fn place_tile(ui: &mut egui::Ui, icon: Icon, words: &str, color: egui::Color32) -> egui::Response {
    let (all, response) = ui.allocate_exact_size(TILE, egui::Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), words));
    let rect = all.with_max_y(all.max.y - 20.0).shrink(1.0);
    let lit = response.hovered() || response.has_focus();
    if lit {
        ui.painter().rect_filled(rect, 8, theme::BG_HOVER);
    }
    let around = [
        rect.left_top(),
        rect.right_top(),
        rect.right_bottom(),
        rect.left_bottom(),
        rect.left_top(),
    ];
    let edge = egui::Stroke::new(1.5, color);
    let dashes = egui::Shape::dashed_line(&around, edge, 5.0, 4.0);
    ui.painter().extend(dashes);
    let icon = icon.size(icons::TAB + 2.0);
    let ink = if color == theme::ACCENT {
        color
    } else {
        theme::TEXT_MUTED
    };
    icon.paint(ui.painter(), rect.center(), ink);
    let name = all.with_min_y(rect.bottom() + 4.0);
    let small = egui::RichText::new(words).small();
    kit::line(ui, name, small, theme::TEXT, egui::Align::Center);
    kit::ring(ui, &response, rect, 8);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}
