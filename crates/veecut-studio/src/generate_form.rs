//! The form of Media > Generate: what to make, in the person's words, and one button that says
//! the price before it makes anything.

use super::*;
use crate::{
    icons::Icon,
    kit::{self, Tone},
};

/// Paints the picture or video at a path in a rect. False until it is read.
pub(crate) type Paint<'a> = dyn FnMut(&egui::Ui, egui::Rect, &Path) -> bool + 'a;

/// "1 credit", "4 credits".
pub(crate) fn price_words(price: f64) -> String {
    match credits(price).as_str() {
        "1" => "1 credit".into(),
        number => format!("{number} credits"),
    }
}

impl GeneratePanel {
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        project: &Project,
        dir: &Path,
        file: &Path,
        paint: &mut Paint<'_>,
    ) -> Option<Action> {
        if self.project != file || self.shape != [project.canvas.width, project.canvas.height] {
            self.quote.clear();
            if self.project != file {
                self.start_image = None;
            }
            self.project = file.to_owned();
            self.shape = [project.canvas.width, project.canvas.height];
        }
        if !matches!(self.readiness, Some(Readiness::Ready { .. })) {
            return egui::ScrollArea::vertical()
                .id_salt("generate_connection")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let action = self.connection(ui, |_| {});
                    self.progress_ui(ui);
                    action.map(Action::Account)
                })
                .inner;
        }
        // The price and its button stay in sight under the form.
        let room = (ui.available_height() - self.footer).max(60.0);
        let mut action = None;
        egui::ScrollArea::vertical()
            .id_salt("generate_form")
            .auto_shrink([false, false])
            .max_height(room)
            .min_scrolled_height(room)
            .show(ui, |ui| {
                self.form(ui, project, dir, paint, &mut action);
                self.recent(ui, paint, &mut action);
                ui.add_space(8.0);
                kit::follow_focus(ui);
            });
        let top = ui.cursor().top();
        action = self.footer_ui(ui).or(action);
        ui.add_space(10.0);
        self.footer = ui.cursor().top() - top;
        if action.is_none()
            && self.limits_changed
            && !self.settings
            && !self.busy()
            && !self.checking
        {
            self.limits_changed = false;
            action = Some(Action::SaveLimits);
        }
        action
    }

    fn form(
        &mut self,
        ui: &mut egui::Ui,
        project: &Project,
        dir: &Path,
        paint: &mut Paint<'_>,
        action: &mut Option<Action>,
    ) {
        let mut changed = false;
        ui.horizontal(|ui| {
            let kinds = [(Media::Image, "Picture"), (Media::Video, "Video")];
            if kit::segments(ui, &mut self.media, &kinds) {
                changed = true;
                self.model = self.media.usual_model().into();
                self.models.clear();
                self.params.clear();
                self.models_due = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.limits_ui(ui, action);
                if let Some(Readiness::Ready {
                    credits: balance, ..
                }) = self.readiness
                {
                    let words = egui::RichText::new(price_words(balance)).small();
                    let color = theme::TEXT_MUTED;
                    ui.add(egui::Label::new(words.color(color)).truncate());
                }
            });
        });
        let words = egui::TextEdit::multiline(&mut self.prompt)
            .desired_rows(4)
            .desired_width(f32::INFINITY)
            .hint_text("Describe what to make");
        let words = ui.add(words).accessible_name("What to make");
        changed |= words.changed();

        let default = self.media.usual_model();
        let mut models: Vec<(&str, &str)> = self
            .models
            .iter()
            .map(|model| (model.id.as_str(), model.name.as_str()))
            .collect();
        // The usual one first.
        models.sort_by_key(|(id, _)| *id != default);
        if models.is_empty() {
            models.push((&self.model, "Usual"));
        }
        let mut model = self.model.as_str();
        if kit::choice_row(ui, "Model", &mut model, &models).changed() {
            self.model = model.to_owned();
            self.params.clear();
            self.models_due = true;
            changed = true;
        }
        let ratios: Vec<&str> = self
            .choices("aspect_ratio")
            .filter_map(serde_json::Value::as_str)
            .collect();
        if !ratios.is_empty() {
            let mut shapes = vec![(None, "Same as video")];
            let named = |ratio| (Some(ratio), crate::shapes::name(ratio));
            shapes.extend(ratios.into_iter().map(named));
            let mut ratio = self.ratio.as_deref();
            if kit::choice_row(ui, "Ratio", &mut ratio, &shapes).changed() {
                self.ratio = ratio.map(str::to_owned);
                changed = true;
            }
        }
        if self.media == Media::Video {
            changed |= self.length_ui(ui);
            if self.params.iter().any(|param| param.name == "draft") {
                changed |= kit::toggle_row(ui, "Cheaper draft", &mut self.draft).changed();
            }
        }
        ui.add_space(4.0);
        changed |= self.start_ui(ui, project, dir, paint, action);
        if changed {
            self.quote.clear();
        }
    }

    fn choices(&self, name: &str) -> impl Iterator<Item = &serde_json::Value> {
        let param = self.params.iter().find(|param| param.name == name);
        param.into_iter().flat_map(|param| &param.choices)
    }

    /// The lengths this model makes, or two that all of them do.
    fn length_ui(&mut self, ui: &mut egui::Ui) -> bool {
        if !self.params.iter().any(|param| param.name == "duration") {
            return false;
        }
        let mut lengths: Vec<u32> = self
            .choices("duration")
            .filter_map(|value| value.as_u64()?.try_into().ok())
            .collect();
        if lengths.is_empty() {
            lengths = vec![5, 10];
        }
        let before = self.duration;
        if !lengths.contains(&self.duration) {
            let near = |length: &&u32| length.abs_diff(before);
            self.duration = *lengths.iter().min_by_key(near).expect("a length");
        }
        let words: Vec<String> = lengths.iter().map(|length| format!("{length} s")).collect();
        let all: Vec<(u32, &str)> = lengths
            .into_iter()
            .zip(words.iter().map(String::as_str))
            .collect();
        if all.len() > 3 {
            kit::choice_row(ui, "Length", &mut self.duration, &all);
        } else {
            kit::row(ui, "Length", |ui| {
                kit::segments(ui, &mut self.duration, &all)
            });
        }
        self.duration != before
    }

    /// The picture to start from, on a tile that opens where to take one from. One can be dropped
    /// on it too.
    fn start_ui(
        &mut self,
        ui: &mut egui::Ui,
        project: &Project,
        dir: &Path,
        paint: &mut Paint<'_>,
        action: &mut Option<Action>,
    ) -> bool {
        const NAME: &str = "Start picture";
        let mut start = None;
        let mut gone = false;
        ui.horizontal(|ui| {
            let (rect, tile) =
                ui.allocate_exact_size(egui::Vec2::splat(64.0), egui::Sense::click());
            tile.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, NAME));
            let fill = if tile.hovered() || tile.has_focus() {
                theme::BG_HOVER
            } else {
                theme::BG_RAISED
            };
            ui.painter().rect_filled(rect, theme::RADIUS, fill);
            match &self.start_image {
                Some(path) => {
                    if !paint(ui, rect, path) {
                        ui.place(rect, |ui: &mut egui::Ui| theme::busy(ui));
                    }
                }
                None => {
                    let icon = Icon::IMAGE.size(22.0);
                    icon.paint(ui.painter(), rect.center(), theme::TEXT_MUTED);
                    let corner = rect.right_bottom() - egui::vec2(14.0, 14.0);
                    let plus = Icon::PLUS.size(12.0);
                    plus.paint(ui.painter(), corner, theme::TEXT_MUTED);
                }
            }
            kit::ring(ui, &tile, rect, theme::RADIUS);
            let free = !self.busy() && !self.checking;
            kit::menu(&tile, |ui| {
                ui.add_enabled_ui(free, |ui| {
                    if kit::menu_row(ui, Icon::FRAME_CORNERS, "This frame", "").clicked() {
                        *action = Some(Action::Frame);
                    }
                });
                if kit::menu_row(ui, Icon::FOLDER_OPEN, "Choose a file", "").clicked() {
                    start = rfd::FileDialog::new()
                        .add_filter("Picture", &["png", "jpg", "jpeg", "webp"])
                        .pick_file();
                }
                let assets = project.assets.iter();
                let mut pictures = assets
                    .filter(|asset| asset.kind == AssetKind::Image)
                    .peekable();
                if pictures.peek().is_some() {
                    ui.separator();
                    kit::scroll(ui, "start pictures", 220.0, |ui| {
                        for asset in pictures {
                            let name = crate::app::filename(&asset.path);
                            if kit::menu_row(ui, Icon::IMAGE, &name, "").clicked() {
                                start = Some(dir.join(&asset.path));
                            }
                        }
                    });
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let set = self.start_image.is_some();
                gone = set && ui.add(kit::icon_button(Icon::X, "Take it off")).clicked();
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.add_space(8.0);
                    ui.label(NAME);
                    let words = if set {
                        "Higgsfield gets it, also to say the price."
                    } else {
                        "Optional"
                    };
                    let words = egui::RichText::new(words).small();
                    ui.add(egui::Label::new(words.color(theme::TEXT_MUTED)).wrap());
                });
            });
        });
        if gone {
            self.start_image = None;
        }
        if let Some(path) = start {
            self.start_image = Some(path);
            return true;
        }
        gone
    }

    /// The gear: how much one job and one day may cost, and the way to the account.
    fn limits_ui(&mut self, ui: &mut egui::Ui, action: &mut Option<Action>) {
        let gear = ui.add(kit::icon_button(Icon::GEAR_SIX, "Limits"));
        if gear.clicked() {
            self.settings = !self.settings;
        }
        let mut open = self.settings;
        kit::popover(&gear, &mut open, 230.0, |ui| {
            ui.heading("Spend at most");
            for (name, limit) in [
                ("Each time", &mut self.limits.per_job),
                ("Each day", &mut self.limits.per_day),
            ] {
                let value = egui::DragValue::new(limit)
                    .range(0.0..=1_000_000.0)
                    .speed(1.0)
                    .suffix(" credits");
                let value = kit::row(ui, name, |ui| ui.add(value));
                self.limits_changed |= value.accessible_name(name).changed();
            }
            ui.weak(format!("Used today: {}", price_words(self.spent)));
            let words = "In all your workspaces. Unlimited plans pay credits too.";
            ui.small(egui::RichText::new(words).color(theme::TEXT_MUTED));
            ui.separator();
            if ui.button((Icon::USER, "Account")).clicked() {
                *action = Some(Action::Connections);
                ui.close();
            }
        });
        self.settings = open;
    }

    /// The one button: first it asks for the price, then it says it.
    fn footer_ui(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let mut action = None;
        ui.separator();
        self.progress_ui(ui);
        if self.busy() {
            return None;
        }
        // In line with the form, which leaves room for its scroll bar.
        let wide = egui::vec2(ui.available_width() - 8.0, 32.0);
        let Some((_, price)) = &self.quote.value else {
            if self.error.is_some() && self.models.is_empty() && !self.models_due {
                if ui.button("Try again").clicked() {
                    action = Some(Action::Models);
                }
                return action;
            }
            let ready = !self.checking && !self.models_due && !self.params.is_empty();
            let words = !self.prompt.trim().is_empty();
            let ask = ui.add_enabled_ui(ready && words, |ui| {
                ui.add_sized(wide, kit::filled("See the price"))
            });
            let ask = ask.inner.on_disabled_hover_text(if words {
                "Asking Higgsfield"
            } else {
                "Say what to make first"
            });
            return ask.clicked().then_some(Action::Quote);
        };
        let price = *price;
        let balance = match self.readiness {
            Some(Readiness::Ready { credits, .. }) => credits,
            _ => 0.0,
        };
        let reason = limit_reason(price, self.spent, &self.limits, balance);
        if let Some(reason) = &reason {
            kit::finding(ui, Tone::Warn, reason, |ui| {
                if price <= balance && ui.button("Change").clicked() {
                    self.settings = true;
                }
            });
        }
        let make = format!("Make it, {}", price_words(price));
        ui.add_enabled_ui(!self.checking && reason.is_none(), |ui| {
            if ui.add_sized(wide, kit::filled(make)).clicked() {
                action = Some(Action::Generate);
            }
        });
        action
    }

    /// What was made before, newest first: a press puts it in Files, or looks again for one that
    /// was not ready.
    fn recent(&self, ui: &mut egui::Ui, paint: &mut Paint<'_>, action: &mut Option<Action>) {
        if self.jobs.is_empty() {
            return;
        }
        ui.add_space(6.0);
        ui.heading("Recent");
        let free = !self.busy() && !self.checking;
        kit::card_grid(ui, self.jobs.len(), 1.05, None, |ui, index| {
            let job = &self.jobs[index];
            let failed = ["failed", "cancelled", "canceled", "error"].contains(&&*job.status);
            let (note, does) = match &job.path {
                Some(_) => ("", "Press to see it in Files."),
                None if failed => ("Failed", "Press to look again."),
                None => ("Not ready", "Press to look again."),
            };
            let detail = format!("{}, {}. {does}", job.display_name, price_words(job.credits));
            let work = self.work.as_ref().and_then(|work| work.job.as_ref());
            let card = kit::Card::new(&job.prompt)
                .note(note)
                .detail(&detail)
                .busy(work == Some(&job.job_id))
                .without_plus();
            ui.add_enabled_ui(free, |ui| {
                let shown = card.show(ui, |ui, area| {
                    if let Some(path) = &job.path
                        && paint(ui, area, path)
                    {
                        return;
                    }
                    let icon = if failed {
                        Icon::WARNING.tint(theme::WARN)
                    } else {
                        match job.media {
                            Media::Video => Icon::FILM_STRIP,
                            Media::Image => Icon::IMAGE,
                            Media::Song => Icon::MUSIC_NOTES,
                            Media::Sound | Media::Voice => Icon::WAVEFORM,
                        }
                    };
                    let icon = icon.size(22.0);
                    icon.paint(ui.painter(), area.center(), theme::TEXT_FAINT);
                });
                if shown.once() {
                    *action = Some(match &job.path {
                        Some(path) => Action::Import(path.clone()),
                        None => Action::Resume(job.job_id.clone()),
                    });
                }
            });
        });
    }
}
