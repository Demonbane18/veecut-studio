//! Rights: every found file with its licence, a tick when it is fine to publish, and the credits
//! for the description.
use super::*;
use crate::app::documentary::source_set;
use crate::kit;

/// What a row asked for.
enum Ask {
    Approve,
    Page(String),
    Question,
    Flag(String),
}

/// A tick or a warning beside its words.
fn mark(ui: &mut egui::Ui, icon: Icon, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
    icon.paint(ui.painter(), rect.center(), color);
}

impl Studio {
    /// The list. True when the person wants to find footage.
    pub(super) fn rights(&mut self, ui: &mut egui::Ui) -> bool {
        let Some(doc) = &self.document else {
            return false;
        };
        let project = &doc.project;
        if project.sources.is_empty() {
            let words = "No found footage to check";
            return kit::empty(ui, Icon::SHIELD_CHECK, words, Some("Find footage"));
        }
        let blocked = project
            .sources
            .values()
            .filter(|s| s.blocks_final())
            .count();
        ui.horizontal(|ui| {
            let (icon, color, words) = match blocked {
                0 => (Icon::CHECK_CIRCLE, theme::OK, "All clear".to_owned()),
                1 => (Icon::WARNING, theme::WARN, "1 to check".to_owned()),
                count => (Icon::WARNING, theme::WARN, format!("{count} to check")),
            };
            mark(ui, icon, color);
            ui.strong(words);
        });
        ui.add_space(4.0);
        let mut asked = None;
        for (asset, source) in &project.sources {
            ui.push_id(asset, |ui| {
                let file = project
                    .asset(asset)
                    .map_or_else(|| asset.clone(), |a| filename(&a.path));
                let title = if source.title.trim().is_empty() {
                    &file
                } else {
                    &source.title
                };
                let detail = format!("{}, {}", source.provider, source.license);
                ui.horizontal(|ui| {
                    let (icon, color) = if source.blocks_final() {
                        (Icon::WARNING, theme::WARN)
                    } else {
                        (Icon::CHECK_CIRCLE, theme::OK)
                    };
                    mark(ui, icon, color);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let more = ui.add(kit::icon_button(
                            Icon::DOTS_THREE,
                            &format!("More for {title}"),
                        ));
                        kit::menu(&more, |ui| {
                            let open = Icon::ARROW_SQUARE_OUT;
                            if kit::menu_row(ui, open, "Open source page", "").clicked() {
                                asked = Some((asset.clone(), Ask::Page(source.url.clone())));
                            }
                            if kit::menu_row(ui, Icon::WARNING, "Flag for review", "").clicked() {
                                asked = Some((asset.clone(), Ask::Question));
                            }
                        });
                        let words = ui.vertical(|ui| {
                            kit::two_lines(ui, title, &detail, theme::TEXT_MUTED);
                        });
                        words.response.on_hover_ui(|ui| {
                            ui.label(title);
                            ui.weak(&file);
                            if let Some(author) = &source.author {
                                ui.weak(format!("By {author}"));
                            }
                            ui.weak(&source.license);
                            ui.weak(&source.url);
                        });
                    });
                });
                if source.blocks_final() {
                    let reason = source.flag_reason.as_deref();
                    let reason = reason.unwrap_or("Check the rights before a final export.");
                    ui.colored_label(theme::WARN, reason);
                    ui.horizontal(|ui| {
                        let approve = ui
                            .button("Approve")
                            .on_hover_text("Only after checking the source and its licence.");
                        if approve.clicked() {
                            asked = Some((asset.clone(), Ask::Approve));
                        }
                        if ui.add(kit::quiet("Source page")).clicked() {
                            asked = Some((asset.clone(), Ask::Page(source.url.clone())));
                        }
                    });
                } else if source.flag {
                    ui.weak("Approved by you");
                }
                if let Some(reason) = self.source_reasons.get_mut(asset) {
                    let field = egui::TextEdit::singleline(reason)
                        .hint_text("Why does it need review?")
                        .desired_width(f32::INFINITY);
                    ui.add(field).accessible_name("Reason");
                    if ui
                        .add_enabled(!reason.trim().is_empty(), egui::Button::new("Flag"))
                        .clicked()
                    {
                        asked = Some((asset.clone(), Ask::Flag(reason.trim().to_owned())));
                    }
                }
                ui.add_space(6.0);
            });
        }
        let credits = project
            .sources
            .values()
            .filter_map(|source| source.credit.as_deref())
            .collect::<Vec<_>>()
            .join("\n");
        if !credits.is_empty() {
            ui.separator();
            if ui.button((Icon::COPY, "Copy credits")).clicked() {
                ui.ctx().copy_text(credits.clone());
            }
            egui::CollapsingHeader::new("Credits for the description").show(ui, |ui| {
                ui.label(&credits);
            });
        }
        match asked {
            None => {}
            Some((asset, Ask::Approve)) => {
                self.apply(vec![source_set(&asset, "approved", json!(true))]);
            }
            Some((asset, Ask::Question)) => {
                self.source_reasons.entry(asset).or_default();
            }
            Some((asset, Ask::Flag(reason))) => {
                self.source_reasons.remove(&asset);
                self.apply(vec![
                    source_set(&asset, "approved", json!(false)),
                    source_set(&asset, "flag", json!(true)),
                    source_set(&asset, "flag_reason", json!(reason)),
                ]);
            }
            Some((_, Ask::Page(url))) => match url.split_once(':') {
                Some(("https" | "http", _)) => {
                    if let Err(error) = open::that(url) {
                        self.notice(format!("Could not open the source page: {error}"));
                    }
                }
                _ => self.notice("The source page is not a web address."),
            },
        }
        false
    }
}
