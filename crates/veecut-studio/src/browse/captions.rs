//! Captions: their look, their words page by page, and the spoken lines they come from.
use super::*;

#[derive(Clone, Copy, Default, PartialEq)]
pub(in crate::app) enum Part {
    #[default]
    Style,
    Words,
    Lines,
}

#[derive(Default)]
pub(in crate::app) struct Captions {
    pub part: Part,
    pub bar: CaptionBar,
    pub speech: speech::Speech,
    /// Add captions, while VeeCut listens to an edit.
    pub listening: Option<listening::Listening>,
    /// Why Add captions did not work the last time, for the open project.
    pub listening_error: Option<String>,
    /// The spoken language in the style file at this path, once shown.
    pub language: Option<(PathBuf, String)>,
}

impl Captions {
    /// For another project: its own words, and nothing left over from the last one. Listening
    /// goes on for the project it began in.
    pub fn reopen(&mut self) {
        *self = Self {
            part: self.part,
            listening: self.listening.take(),
            language: self.language.take(),
            ..Self::default()
        };
    }

    /// Whether the spoken lines are on screen, whose place the timeline marks.
    pub fn lines(&self, tab: Tab) -> bool {
        tab == Tab::Captions && self.part == Part::Lines
    }
}

impl Studio {
    pub(super) fn captions(&mut self, ui: &mut egui::Ui) {
        let all = [
            (Part::Style, "Style"),
            (Part::Words, "Words"),
            (Part::Lines, "Lines"),
        ];
        let mut room = parts(ui, &mut self.browse.captions.part, &all);
        let part = self.browse.captions.part;
        if part == Part::Lines {
            self.speech_ui(&mut room);
            return;
        }
        self.browse.captions.speech.confirming = false;
        scroll(&mut room, ("captions", part == Part::Words), |ui| {
            if !self.has_captions() {
                self.add_captions_ui(ui);
            } else if part == Part::Words {
                self.caption_words(ui);
            }
            if part == Part::Style
                && let Some(doc) = &self.document
            {
                let keyed = Default::default();
                let scene = inspector::Scene {
                    project: &doc.project,
                    dir: doc.dir(),
                    playhead: self.playhead,
                    size: self.still_size,
                    keyed: &keyed,
                };
                let changes = inspector::captions(ui, &mut self.inspector, &scene);
                self.apply(changes);
            }
        });
    }

    /// Steps through the captions, opens the one at the playhead in the inspector, and makes all
    /// of them again from what was said.
    fn caption_words(&mut self, ui: &mut egui::Ui) {
        let Some(doc) = &self.document else { return };
        let [prev, here, next] =
            self.browse
                .captions
                .bar
                .neighbors(&doc.project, doc.revision, self.playhead);
        let mut pick = None;
        ui.horizontal(|ui| {
            for (icon, name, page) in [
                (Icon::CARET_LEFT, "Previous", prev),
                (Icon::CARET_RIGHT, "Next", next),
            ] {
                let button = ui.add_enabled(page.is_some(), kit::tool(icon, name));
                if button.clicked() {
                    pick = page.map(|page| (page.id.clone(), Some(page.start)));
                }
            }
            let edit = egui::Button::new((Icon::PENCIL_SIMPLE, "Edit words"));
            if ui.add_enabled(here.is_some(), edit).clicked() {
                pick = here.map(|page| (page.id.clone(), None));
            }
        });
        ui.add_space(4.0);
        if let Some(Item {
            body: ItemBody::Caption(caption),
            ..
        }) = here
        {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(caption_phrase(caption))
                        .text_style(egui::TextStyle::Heading),
                )
                .wrap(),
            );
        } else {
            ui.weak("No caption here.");
        }
        ui.add_space(8.0);
        let rebuild = ui
            .button((Icon::ARROWS_CLOCKWISE, "Rebuild from speech…"))
            .clicked();
        if let Some((id, at)) = pick {
            self.selection = [id].into();
            if let Some(at) = at {
                self.seek(at);
            }
        } else if rebuild {
            self.apply(inspector::take_draft(ui.ctx()));
            if let Err(error) = self.review_captions() {
                self.notice(format!("{error:#}"));
            }
        }
    }
}

/// Rebuild the timeline index once per edit. Only the visible label needs formatting.
#[derive(Default)]
pub(in crate::app) struct CaptionBar {
    revision: Option<u64>,
    pages: Vec<(usize, usize)>,
}

impl CaptionBar {
    fn neighbors<'a>(
        &mut self,
        project: &'a Project,
        revision: u64,
        at: f64,
    ) -> [Option<&'a Item>; 3] {
        let item = |&(track, page): &(usize, usize)| &project.tracks[track].items[page];
        if self.revision != Some(revision) {
            self.pages.clear();
            for (track, t) in project.tracks.iter().enumerate() {
                if t.kind == TrackKind::Captions {
                    self.pages.extend((0..t.items.len()).map(|i| (track, i)));
                }
            }
            self.pages.sort_unstable_by(|a, b| {
                let (a, b) = (item(a), item(b));
                a.start.total_cmp(&b.start).then_with(|| a.id.cmp(&b.id))
            });
            self.revision = Some(revision);
        }
        let past = self.pages.partition_point(|p| item(p).start <= at);
        // A shorter overlapping page may already have ended.
        let here = self.pages[..past].iter().rposition(|p| at < item(p).end());
        let prev = here.unwrap_or(past).checked_sub(1);
        let next = here.map_or(past, |i| i + 1);
        [
            prev.map(|i| item(&self.pages[i])),
            here.map(|i| item(&self.pages[i])),
            self.pages.get(next).map(item),
        ]
    }
}

fn caption_phrase(caption: &Caption) -> String {
    let mut text = String::new();
    for (index, word) in caption.words.iter().take(6).enumerate() {
        if index > 0 {
            text.push(' ');
        }
        text.extend(word.text.chars().filter(|c| *c != '*'));
    }
    if caption.words.len() > 6 {
        text.push('…');
    }
    if text.is_empty() {
        "Caption".into()
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stop(id: &str, start: f64, end: f64) -> Item {
        Item::new(
            id,
            start,
            end - start,
            ItemBody::Caption(Caption {
                words: vec![Word {
                    text: id.into(),
                    start: 0.0,
                    end: end - start,
                    emphasis: false,
                }],
            }),
        )
    }

    #[test]
    fn caption_navigation_follows_the_playhead() {
        let mut project = Project::new("captions", VideoKind::default(), Canvas::vertical());
        let ti = project.track_of_kind(TrackKind::Captions).unwrap();
        project.tracks[ti].items = vec![
            stop("c", 5.0, 6.0),
            stop("b", 2.0, 4.0),
            stop("a", 0.0, 2.0),
        ];
        let mut bar = CaptionBar::default();
        let mut ids = |t| {
            bar.neighbors(&project, 0, t)
                .map(|page| page.map(|p| p.id.as_str()))
        };
        assert_eq!(ids(0.0), [None, Some("a"), Some("b")]);
        assert_eq!(ids(1.9), [None, Some("a"), Some("b")]);
        assert_eq!(ids(2.0), [Some("a"), Some("b"), Some("c")]);
        assert_eq!(ids(4.5), [Some("b"), None, Some("c")]);
        assert_eq!(ids(5.5), [Some("b"), Some("c"), None]);
        project.tracks[ti].items = vec![stop("long", 0.0, 5.0), stop("short", 1.0, 2.0)];
        assert_eq!(bar.neighbors(&project, 1, 1.0)[1].unwrap().id, "short");
        assert_eq!(bar.neighbors(&project, 1, 2.0)[1].unwrap().id, "long");
        project.tracks[ti].items.clear();
        assert_eq!(bar.neighbors(&project, 2, 2.0), [None; 3]);
    }

    #[test]
    #[ignore = "timing probe for a long caption track"]
    fn caption_navigation_cost() {
        let mut project = Project::new("captions", VideoKind::default(), Canvas::vertical());
        let ti = project.track_of_kind(TrackKind::Captions).unwrap();
        project.tracks[ti].items = (0..4000)
            .map(|i| stop(&format!("p{i}"), i as f64, (i + 1) as f64))
            .collect();
        let mut bar = CaptionBar::default();
        for warm in [false, true] {
            let start = Instant::now();
            for n in 0..500 {
                let revision = if warm { 499 } else { n };
                let pages = bar.neighbors(&project, revision, std::hint::black_box(n as f64 * 7.5));
                assert!(pages[1].is_some());
            }
            eprintln!(
                "Caption navigation 4000 pages warm={warm}: {:?} per lookup",
                start.elapsed() / 500
            );
        }
    }
}
