//! Transitions: a click puts one on the cut nearest to the playhead, or on the selected one.
use super::*;
use crate::previews::{self, Subject};
use veecut_engine::render::Sample;

#[derive(Clone, Copy, Default, PartialEq)]
pub(in crate::app) enum Part {
    #[default]
    All,
    Fades,
    Slides,
    Zooms,
    Glitches,
}

impl Part {
    fn holds(self) -> &'static [TransitionKind] {
        use TransitionKind as T;
        match self {
            Self::All => T::ALL,
            Self::Fades => &[
                T::Crossfade,
                T::Dip,
                T::FadeWhite,
                T::Blur,
                T::LightLeak,
                T::Flash,
            ],
            Self::Slides => &[
                T::SlideLeft,
                T::SlideRight,
                T::SlideUp,
                T::SlideDown,
                T::Wipe,
                T::Split,
                T::Whip,
            ],
            Self::Zooms => &[T::ZoomIn, T::ZoomOut, T::Focus, T::Circle, T::Spin],
            Self::Glitches => &[T::Glitch, T::Shake, T::Negative, T::Pixelate, T::Tiles],
        }
    }
}

#[derive(Default)]
pub(in crate::app) struct Transitions {
    part: Part,
    /// The cut selected on the timeline, and where the playhead was then.
    pub(super) chosen: Option<(String, f64)>,
    /// The length while its slider is held.
    length: Option<f64>,
}

impl Studio {
    pub(super) fn transitions(&mut self, ui: &mut egui::Ui) {
        let all = [
            (Part::All, "All"),
            (Part::Fades, "Fades"),
            (Part::Slides, "Slides"),
            (Part::Zooms, "Zooms"),
            (Part::Glitches, "Glitches"),
        ];
        let mut room = parts(ui, &mut self.browse.transitions.part, &all);
        let ui = &mut room;
        let Some(cut) = self.current_cut() else {
            if kit::empty(ui, Icon::INTERSECT, "No cuts yet", Some("Split here")) {
                self.run_command(shortcuts::Command::Split, &ui.ctx().clone());
            }
            return;
        };
        let now = self.transition_on(&cut);
        self.cut_row(ui, &cut, now.as_ref());
        let kinds = self.browse.transitions.part.holds();
        let own = self.own_footage();
        let mut chosen = None;
        scroll(ui, "transitions", |ui| {
            previews::grid(ui, kinds.len() + 1, |ui, index| {
                let Some(kind) = index.checked_sub(1).map(|index| kinds[index]) else {
                    let none = kit::Card::new("None")
                        .selected(now.is_none())
                        .without_plus()
                        .show(ui, |ui, rect| {
                            let icon = Icon::PROHIBIT.size(22.0);
                            icon.paint(ui.painter(), rect.center(), theme::TEXT_MUTED);
                        });
                    if none.once() && now.is_some() {
                        chosen = Some(None);
                    }
                    return;
                };
                let subject = Subject::Sample(Sample::Transition(kind));
                let previews = &mut self.browse.previews;
                let picked = kit::Card::new(kind.label())
                    .selected(now.as_ref().is_some_and(|now| now.kind == kind))
                    .show(ui, |ui, rect| {
                        previews.paint(ui, rect, &subject, own.as_ref())
                    });
                picked.card.dnd_set_drag_payload(kind);
                self.show_carried(ui, &picked.card, &subject);
                if picked.once() {
                    chosen = Some(Some(kind));
                }
            });
        });
        if let Some(kind) = chosen {
            self.put_transition(&ui.ctx().clone(), kind);
        }
    }

    fn transition_on(&self, cut: &str) -> Option<Transition> {
        let item = self.document.as_ref()?.project.item(cut)?;
        item.clip()?.transition.clone()
    }

    /// What the cut has now: how long it takes, and the same on every cut.
    fn cut_row(&mut self, ui: &mut egui::Ui, cut: &str, now: Option<&Transition>) {
        let Some(doc) = &self.document else { return };
        let project = &doc.project;
        let start = project.item(cut).map_or(0.0, |item| item.start);
        let any = (project.main().items.iter().filter_map(Item::clip))
            .any(|clip| clip.transition.is_some());
        let (mut every, mut none) = (false, false);
        let title = format!("Cut at {}", crate::timeline::format_clock(start));
        kit::row(ui, &title, |ui| {
            ui.add_enabled_ui(any, |ui| {
                let more = ui.add(kit::icon_button(Icon::DOTS_THREE, "More"));
                kit::menu(&more, |ui| {
                    none = kit::menu_row(ui, Icon::TRASH, "Remove all", "").clicked();
                });
            });
            every = ui
                .add_enabled(now.is_some(), egui::Button::new("On every cut"))
                .clicked();
        });
        if let Some(now) = now {
            let usual = now.kind.usual_length(project.canvas.fps);
            let longest = ops::longest(project, cut, now.kind).max(now.duration);
            let mut length = self.browse.transitions.length.unwrap_or(now.duration);
            let range = 0.1..=longest.max(0.2);
            let slider = kit::slider_row(ui, "Length", &mut length, range, Unit::SECONDS, usual);
            let held = slider.is_pointer_button_down_on() || slider.has_focus();
            if held && !slider.drag_stopped() {
                self.browse.transitions.length = Some(length);
            } else if self.browse.transitions.length.take().is_some() || slider.changed() {
                let longer = Transition {
                    kind: now.kind,
                    duration: length,
                };
                self.set_cut(cut, Some(longer));
            }
        }
        ui.add_space(4.0);
        if every || none {
            self.every_cut(now.filter(|_| every).cloned());
        }
    }

    /// Changes one cut. False when the clips beside it are too short.
    fn set_cut(&mut self, cut: &str, transition: Option<Transition>) -> bool {
        let Some(doc) = &self.document else {
            return false;
        };
        let change = ops::one_cut(&doc.project, cut, transition.as_ref());
        if change.skipped > 0 {
            return false;
        }
        self.apply(change.ops);
        true
    }

    /// Puts `kind` on the current cut and plays it, or takes away what is there.
    pub(super) fn put_transition(&mut self, ctx: &egui::Context, kind: Option<TransitionKind>) {
        let Some(cut) = self.current_cut() else {
            self.post_status(
                StatusKind::Warning,
                "Split a clip first. A transition needs a cut.",
            );
            return;
        };
        let Some(doc) = &self.document else { return };
        let project = &doc.project;
        let transition = kind.map(|kind| {
            let usual = kind.usual_length(project.canvas.fps);
            Transition {
                kind,
                duration: usual.min(ops::longest(project, &cut, kind)),
            }
        });
        let at = project.item(&cut).map_or(0.0, |item| item.start);
        if !self.set_cut(&cut, transition) {
            self.post_status(
                StatusKind::Warning,
                "The clips at this cut are too short for it.",
            );
            return;
        }
        self.timeline.cut = Some(cut.clone());
        self.browse.transitions.chosen = Some((cut, at));
        if let Some(kind) = kind {
            self.timeline.last_transition = kind;
            self.audition(ctx, at - 0.8, at + 0.8);
        }
    }

    fn every_cut(&mut self, transition: Option<Transition>) {
        let Some(doc) = &self.document else { return };
        let change = ops::every_cut(&doc.project, transition.as_ref());
        let (cuts, skipped) = (change.cuts, change.skipped);
        self.apply(change.ops);
        let Some(transition) = transition else {
            self.post_status(StatusKind::Success, "Transitions removed.");
            return;
        };
        let mut said = format!("{} on {cuts} cuts.", transition.kind.label());
        if skipped > 0 {
            said += &format!(" {skipped} are too short for it.");
        }
        self.post_status(StatusKind::Success, said);
    }
}
