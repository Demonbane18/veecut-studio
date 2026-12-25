//! Music under the whole edit: what VeeCut makes itself, the person's own songs, and free ones
//! from the web. Whichever is added repeats to the end and goes down when somebody speaks.
use super::{find::Finder, *};
use veecut_engine::{
    derive,
    footage::{self, MediaKind},
    generate::Media,
    recipes,
    sfx::{self, Bed},
};

const SONGS: &[&str] = &["mp3", "wav", "m4a", "aac", "flac", "ogg", "aiff"];

/// What people look for when they have no song in mind yet.
const MOODS: [&str; 5] = ["Chill", "Happy", "Epic", "Lofi", "Sad"];

/// Music by VeeCut, to hear before it is chosen.
pub(in crate::app) struct Taste {
    pub of: Bed,
    pub file: PathBuf,
    pub levels: Vec<f32>,
    pub seconds: f64,
}

pub(in crate::app) struct Music {
    pub(super) finder: Finder,
    /// Made on first use.
    tastes: Option<Job<Vec<Taste>>>,
    shelf: Shelf,
}

impl Default for Music {
    fn default() -> Self {
        Self {
            finder: Finder::new(MediaKind::Music),
            tastes: None,
            shelf: Shelf::default(),
        }
    }
}

impl Music {
    pub(super) fn poll(&mut self) {
        self.finder.poll();
        self.shelf.poll();
        if let Some(tastes) = &mut self.tastes {
            tastes.poll();
        }
    }

    /// The music by VeeCut, made the first time somebody asks. None until it is there.
    pub fn tastes(&mut self, ws: &Workspace) -> Option<&Result<Vec<Taste>, String>> {
        let ws = ws.clone();
        let tastes = self
            .tastes
            .get_or_insert_with(|| Job::spawn(move |_| tastes(&ws)));
        tastes.result.as_ref()
    }

    pub(super) fn ready(&self) -> bool {
        let tasted = self.tastes.as_ref().is_some_and(|job| job.result.is_some());
        let listed = tasted || self.finder.open() && !self.finder.empty_handed();
        self.finder.ready() && listed && self.shelf_ready()
    }

    pub(super) fn shelf_ready(&self) -> bool {
        self.shelf.job.is_none()
    }

    pub(super) fn levels(&mut self, file: &Path) -> &[f32] {
        self.shelf.about(file).0
    }
}

/// How loud a song is over time, and how long it is.
type Levels = (Vec<f32>, f64);

/// The songs in the workspace's music folder and in the project, with how each looks. Only the
/// ones in sight are read, one at a time.
#[derive(Default)]
struct Shelf {
    folder: PathBuf,
    files: Vec<PathBuf>,
    looked: Option<Instant>,
    known: HashMap<PathBuf, Levels>,
    job: Option<(PathBuf, Job<Levels>)>,
}

impl Shelf {
    /// Lists the folder again, at most once a second.
    fn look(&mut self, folder: PathBuf) {
        let fresh = |at: &Instant| at.elapsed() < Duration::from_secs(1);
        if self.folder == folder && self.looked.as_ref().is_some_and(fresh) {
            return;
        }
        let song = |path: &PathBuf| {
            let ending = path.extension().and_then(|ending| ending.to_str());
            let ending = ending.unwrap_or_default().to_ascii_lowercase();
            !filename(path).starts_with('.') && SONGS.contains(&ending.as_str())
        };
        let entries = std::fs::read_dir(&folder).into_iter().flatten().flatten();
        self.files = entries.map(|entry| entry.path()).filter(song).collect();
        self.files.sort();
        self.folder = folder;
        self.looked = Some(Instant::now());
    }

    fn about(&mut self, file: &Path) -> (&[f32], f64) {
        if !self.known.contains_key(file) {
            if self.job.is_none() {
                let of = file.to_owned();
                self.job = Some((file.to_owned(), Job::spawn(move |_| levels(&of))));
            }
            return (&[], 0.0);
        }
        let (levels, seconds) = &self.known[file];
        (levels, *seconds)
    }

    fn poll(&mut self) {
        if let Some((_, job)) = &mut self.job
            && let Some(result) = job.finished()
            && let Some((file, _)) = self.job.take()
        {
            self.known.insert(file, result.unwrap_or_default());
        }
    }
}

impl Studio {
    pub(super) fn music_ui(&mut self, ui: &mut egui::Ui) {
        if self.maker_ui(ui, Media::Song) {
            return;
        }
        let finder = &mut self.browse.audio.music.finder;
        finder.field(ui, "music_search", "Search free music");
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            for mood in MOODS {
                let on = finder.open() && finder.query.trim().eq_ignore_ascii_case(mood);
                if ui.add(kit::chip(mood).selected(on)).clicked() {
                    if on {
                        finder.clear();
                    } else {
                        finder.query = mood.into();
                        finder.start();
                    }
                }
            }
        });
        ui.add_space(2.0);
        let found = finder.open();
        scroll(ui, ("music", found), |ui| {
            if found {
                if let Some(song) = self.found_ui(ui, Part::Music) {
                    self.add_found_music(song);
                }
                // A search that brought nothing leaves what needs no internet.
                if self.browse.audio.music.finder.empty_handed() {
                    self.own_music(ui);
                    self.loops_ui(ui);
                }
                return;
            }
            self.music_in_edit(ui);
            self.own_music(ui);
            self.loops_ui(ui);
            self.maker_row(ui, Media::Song, "");
        });
    }

    /// The music that plays now, and what can be done with it.
    fn music_in_edit(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.document else { return };
        let Some(asset) = recipes::music(&doc.project) else {
            return;
        };
        title(ui, "In this edit");
        let (id, file) = (asset.id.clone(), doc.project.asset_path(doc.dir(), asset));
        let audio = &self.browse.audio;
        let row = kit::SoundRow::new(&sound_name(&doc.project, asset))
            .note(&length(asset.duration))
            .wave(self.waveforms.get(&id).map_or(&[], Vec::as_slice))
            .heard(heard(&audio.player, &id, asset.duration))
            .selected(true)
            .without_plus()
            .show(ui);
        let cuts = doc.project.main().items.len() > 1;
        let (mut beat, mut remove) = (false, false);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            let words = "Cut to the beat";
            let snap = kit::chip((Icon::MAGNET_STRAIGHT.tint(theme::ACCENT), words));
            beat = cuts
                && ui
                    .add_enabled(!self.adding(words), snap)
                    .on_hover_text("Moves the cuts onto the nearest beats")
                    .clicked();
            remove = ui.add(kit::chip((Icon::TRASH, "Remove"))).clicked();
        });
        if row.card.clicked() {
            self.hear(&id, Heard::File(file), ui.ctx());
        }
        if beat {
            self.cut_to_the_beat();
        } else if remove {
            self.browse.audio.player.stop();
            if self.change(|_, project, _| recipes::remove_music(project)) {
                self.post_status(StatusKind::Success, "Music removed. Undo brings it back.");
            }
        }
    }

    pub(in crate::app) fn cut_to_the_beat(&mut self) {
        self.make("Cut to the beat", "Listening for the beat", |bench| {
            let project = &bench.project;
            let song = recipes::music(project).context("There is no music in this edit.")?;
            let file = project.asset_path(bench.dir, song);
            let beats = derive::beats(bench.ws, &file)?;
            let beats = derive::on_timeline(project, &song.id, &beats);
            let whole = (0.0, project.duration());
            let (made, _) = derive::snap(project, bench.dir, &beats, whole)?;
            bench.project = made.project;
            Ok(Made::new(format!("{}.", made.said)))
        });
    }

    /// Songs in the music folder of the workspace and in this project, and a way to add one.
    fn own_music(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.document else { return };
        let shelf = &mut self.browse.audio.music.shelf;
        shelf.look(self.workspace.root.join("my-sounds/music"));
        let playing = recipes::music(&doc.project).map(|asset| asset.id.as_str());
        let mut songs: Vec<(String, PathBuf)> = Vec::new();
        for asset in &doc.project.assets {
            if asset.role == AssetRole::Music
                && Some(asset.id.as_str()) != playing
                && own_sound(&asset.path).is_none()
            {
                let path = doc.project.asset_path(doc.dir(), asset);
                songs.push((sound_name(&doc.project, asset), path));
            }
        }
        let known: HashSet<String> = songs.iter().map(|(_, path)| filename(path)).collect();
        let playing = recipes::music(&doc.project).map(|asset| filename(&asset.path));
        for file in &shelf.files {
            let name = filename(file);
            if !known.contains(&name) && playing.as_ref() != Some(&name) {
                songs.push((stem(file), file.clone()));
            }
        }
        let mut choose = false;
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.heading("My music");
            let right = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(right, |ui| {
                choose = ui.button((Icon::PLUS, "Add music")).clicked();
            });
        });
        let (mut hear, mut add) = (None, None);
        let gap = egui::vec2(0.0, 6.0);
        kit::cells(
            ui,
            songs.len(),
            1,
            kit::SOUND_ROW,
            gap,
            None,
            |ui, index| {
                let (name, file) = &songs[index];
                let id = file.to_string_lossy();
                let busy = self.adding(&id);
                let audio = &mut self.browse.audio;
                let (levels, seconds) = audio.music.shelf.about(file);
                let row = kit::SoundRow::new(name)
                    .note(&length(seconds))
                    .wave(levels)
                    .heard(heard(&audio.player, &id, seconds))
                    .busy(busy)
                    .show(ui);
                if row.add {
                    add = Some(file.clone());
                } else if row.card.clicked() {
                    hear = Some((id.into_owned(), file.clone()));
                }
            },
        );
        if let Some((id, file)) = hear {
            self.hear(&id, Heard::File(file), ui.ctx());
        }
        if choose {
            add = rfd::FileDialog::new()
                .set_title("Choose music")
                .add_filter("Music", SONGS)
                .pick_file();
        }
        if let Some(file) = add {
            self.add_music(file);
        }
    }

    fn add_music(&mut self, file: PathBuf) {
        let id = file.to_string_lossy().into_owned();
        self.make(&id, "Adding the music", move |bench| {
            recipes::set_music(bench.ws, &mut bench.project, bench.dir, &file)?;
            Ok(Made::new(under_the_edit(&stem(&file))))
        });
    }

    fn add_found_music(&mut self, song: footage::Candidate) {
        let id = song.id.clone();
        self.make(&id, "Downloading the music", move |bench| {
            let file = footage::fetch(bench.ws, &song.id)?;
            let project = &mut bench.project;
            footage::add_to_project(bench.ws, project, bench.dir, &file, AssetRole::Music)?;
            recipes::set_music(bench.ws, project, bench.dir, &file.path)?;
            Ok(Made::new(under_the_edit(&song.title)))
        });
    }

    fn loops_ui(&mut self, ui: &mut egui::Ui) {
        title(ui, "Free with VeeCut");
        let making = self
            .browse
            .audio
            .making
            .as_ref()
            .map(|making| making.id.clone());
        let audio = &mut self.browse.audio;
        let tastes = match audio.music.tastes(&self.workspace) {
            None => {
                theme::busy(ui);
                return;
            }
            Some(Err(error)) => {
                ui.colored_label(theme::BAD, error);
                return;
            }
            Some(Ok(tastes)) => tastes,
        };
        let (mut hear, mut add) = (None, None);
        list(ui, |ui| {
            for taste in tastes {
                let name = taste.of.label();
                let row = kit::SoundRow::new(name)
                    .detail(taste.of.about())
                    .wave(&taste.levels)
                    .heard(heard(&audio.player, name, taste.seconds))
                    .busy(making.as_deref() == Some(name))
                    .show(ui);
                if row.add {
                    add = Some(taste.of);
                } else if row.card.clicked() {
                    hear = Some((name, taste.file.clone()));
                }
            }
        });
        if let Some((name, file)) = hear {
            self.hear(name, Heard::File(file), ui.ctx());
        }
        if let Some(bed) = add {
            self.make(bed.label(), "Making the music", move |bench| {
                sfx::lay_bed(bench.ws, &mut bench.project, bench.dir, bed)?;
                Ok(Made::new(under_the_edit(bed.label())))
            });
        }
    }
}

pub(super) fn under_the_edit(name: &str) -> String {
    format!("{name} plays under the whole edit.")
}

/// Twenty seconds of each, in the folder of the sound kit.
fn tastes(ws: &Workspace) -> Result<Vec<Taste>> {
    let folder = sfx::kit_dir(ws);
    std::fs::create_dir_all(&folder)?;
    Bed::ALL
        .into_iter()
        .map(|of| {
            let file = sfx::bed(&folder, of, 20.0)?;
            let (levels, seconds) = levels(&file)?;
            Ok(Taste {
                of,
                file,
                levels,
                seconds,
            })
        })
        .collect()
}
