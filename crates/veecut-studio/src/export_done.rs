//! What Export shows once it has started: the picture it is on and how long it still takes, then the
//! finished video with what to do with it, or why there is none.
use super::*;

/// What the check found, in words for someone who only wants to post it.
struct Finding {
    words: String,
    /// The moment in the file it is about.
    at: Option<f64>,
    /// How loud it is, when it is too quiet.
    quiet: Option<f32>,
}

/// How loud videos on TikTok and YouTube are, in LUFS.
const USUAL: f32 = -14.0;

impl Studio {
    /// A running export. Closing the window leaves it running.
    pub(super) fn export_progress(&mut self, ctx: &egui::Context) {
        let export = &mut self.export;
        let current = self
            .document
            .as_ref()
            .is_some_and(|doc| export.belongs_to(doc));
        let title = match export.test_range {
            _ if !current => "Exporting your other project",
            Some(_) => "Exporting a part",
            None => "Exporting",
        };
        export.take_picture(ctx);
        let (stage, part) = export
            .progress
            .lock()
            .map_or(("", 0.0), |state| (state.stage, state.part));
        let stopping = export.cancel.load(Ordering::Relaxed);
        // Only the picture says how far it is, and it is nearly all of the work. The sound alone
        // is told once each part of it is done.
        let part = (stage == "Making the picture" && !stopping).then_some(part);
        let sound = !export.save.video && export.test_range.is_none();
        let words = match stage {
            _ if stopping => "Stopping",
            "" => "Getting ready",
            stage => stage,
        };
        let height = (ctx.content_rect().height() - 220.0).clamp(140.0, 380.0);
        let mut hide = false;
        let dialog = kit::dialog(ctx, title, if sound { 380.0 } else { 460.0 }, |ui| {
            if !sound {
                export.picture_ui(ui, egui::vec2(ui.available_width(), height));
                ui.add_space(8.0);
            }
            kit::progress(ui, part.map(|part| part as f32));
            ui.horizontal(|ui| {
                ui.label(match part {
                    Some(part) => format!("{words}  {:.0}%", part * 100.0),
                    None => words.into(),
                });
                let left = part.and_then(|part| time_left(export.began.elapsed(), part));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.weak(left.unwrap_or_default());
                });
            });
            kit::buttons(ui, |ui| {
                hide = ui.add(kit::filled("Keep editing")).clicked();
                let stop = ui.add_enabled(!stopping, kit::quiet((Icon::STOP, "Stop")));
                if stop.clicked() {
                    export.cancel.store(true, Ordering::Relaxed);
                }
            });
        });
        if hide || dialog.close {
            export.open = false;
        }
    }

    /// The finished video, or why there is none.
    pub(super) fn export_done(&mut self, ctx: &egui::Context) {
        if let Some(Err(error)) = &self.export.result {
            let mut back = false;
            let dialog = kit::dialog(ctx, "Export failed", 460.0, |ui| {
                ui.label("Nothing was saved, and your edit is as it was.");
                kit::scroll(ui, "export_error", 260.0, |ui| error_ui(ui, error));
                back = kit::buttons(ui, |ui| ui.add(kit::filled("Back to export")).clicked());
            });
            self.export.receipt = !back && !dialog.close;
            self.export.open = !dialog.close;
            return;
        }
        self.export.take_picture(ctx);
        let video = match &self.export.result {
            Some(Ok(path)) => Some(path.clone()),
            _ => None,
        };
        let from = self.export.test_range.map(|(from, _)| from);
        let title = match (&video, from) {
            (Some(_), None) => "Your video is ready",
            (Some(_), Some(_)) => "Your part is ready",
            (None, _) => "Saved",
        };
        let height = (ctx.content_rect().height() - 190.0).clamp(160.0, 400.0);
        let wide = if video.is_some() { 680.0 } else { 420.0 };
        let (mut done, mut again, mut act) = (false, false, None);
        let dialog = kit::dialog(ctx, title, wide, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                if let Some(video) = &video {
                    let size = egui::vec2((ui.available_width() * 0.46).min(300.0), height);
                    if self.export.picture_ui(ui, size) {
                        self.export.play(video);
                    }
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    act = self.receipt_ui(ui, video.as_deref(), height);
                });
            });
            kit::buttons(ui, |ui| {
                done = ui.button("Done").clicked();
                again = ui.add(kit::quiet("Export another")).clicked();
            });
        });
        if done || dialog.close || act.is_some() {
            self.export.open = false;
        } else if again {
            self.export.receipt = false;
            self.export.quiet = None;
        }
        match act {
            Some(Look::Review) => {
                self.menus.review = true;
                self.expanded_preview = false;
            }
            Some(Look::Moment(at)) => self.seek(at + from.unwrap_or(0.0)),
            Some(Look::Louder(quiet)) => self.export_louder(quiet, ctx),
            None => {}
        }
    }

    /// Brings the edit to the usual loudness, as one step to undo, and exports it again.
    fn export_louder(&mut self, quiet: f32, ctx: &egui::Context) {
        let Some(doc) = &self.document else { return };
        let now = doc.project.audio.target_lufs;
        // One that is set to the usual already falls short because of a few loud moments.
        let target = if now < USUAL - 0.5 {
            USUAL
        } else {
            (now + USUAL - quiet).clamp(USUAL, -8.0)
        };
        let louder = Op::Set {
            path: "/audio/target_lufs".into(),
            value: json!(target),
        };
        if !self.apply(vec![louder]) {
            return;
        }
        self.export.open = true;
        self.export.receipt = false;
        (self.export.preset, self.export.level, self.export.save) = self.export.made;
        self.suggest_next_export();
        match self.start_export(ctx) {
            Ok(()) => self.export.quiet = Some(quiet),
            Err(problem) => self.export.problem = Some(problem),
        }
    }

    /// Everything beside the picture: what was saved, what to do with it, and what was found.
    fn receipt_ui(&mut self, ui: &mut egui::Ui, video: Option<&Path>, height: f32) -> Option<Look> {
        let mut act = None;
        if let Some(video) = video {
            let mut facts = size_text(self.export.bytes);
            if let Some(Check::Done(Ok(report))) = &self.export.check {
                let length = short_duration(report.duration);
                facts = format!("{length}, {} x {}, {facts}", report.width, report.height);
            }
            kit::two_lines(ui, &filename(video), &facts, theme::TEXT_MUTED);
            if let Some((from, until)) = self.export.test_range {
                let clock = crate::timeline::fine_clock;
                ui.weak(format!("Only {} to {}", clock(from), clock(until)));
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(kit::filled((Icon::PLAY.filled(true), "Play")))
                    .clicked()
                {
                    self.export.play(video);
                }
                if ui.button((Icon::FOLDER_OPEN, "Show in folder")).clicked() {
                    self.export.show_file(video);
                }
                let copy = if self.export.copied {
                    (Icon::CHECK.tint(theme::OK), "Copied")
                } else {
                    (Icon::COPY, "Copy")
                };
                let copy = ui.button(copy);
                let copy = copy.on_hover_text("Paste it in a chat or a folder");
                if copy.clicked() {
                    match copy_file(video) {
                        Ok(()) => self.export.copied = true,
                        Err(error) => {
                            let words = format!("Could not copy the video: {error:#}");
                            self.export.problem = Some(words);
                        }
                    }
                }
            });
            ui.add_space(6.0);
        }
        egui::ScrollArea::vertical()
            .max_height((height - 100.0).max(80.0))
            .show(ui, |ui| {
                for file in self.export.beside.clone() {
                    let ending = file.extension().and_then(|end| end.to_str());
                    let sound = SOUND_FILES.iter().any(|(end, _)| Some(*end) == ending);
                    let icon = match ending {
                        Some("jpg") => Icon::IMAGE,
                        _ if sound => Icon::MUSIC_NOTES,
                        _ => Icon::SUBTITLES,
                    };
                    ui.horizontal(|ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(egui::Vec2::splat(20.0), egui::Sense::hover());
                        icon.paint(ui.painter(), rect.center(), theme::TEXT_MUTED);
                        let show = kit::icon_button(Icon::FOLDER_OPEN, "Show in folder");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add(show).clicked() {
                                self.export.show_file(&file);
                            }
                            let play = kit::icon_button(Icon::PLAY, "Play");
                            if sound && ui.add(play).clicked() {
                                self.export.play(&file);
                            }
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.add(egui::Label::new(filename(&file)).truncate());
                                },
                            );
                        });
                    });
                }
                if let Some(problem) = &self.export.beside_problem {
                    kit::finding(ui, Tone::Warn, problem, |_| {});
                }
                if video.is_some() {
                    act = self.findings_ui(ui);
                    self.posting_ui(ui);
                }
                if let Some(problem) = &self.export.problem {
                    error_ui(ui, problem);
                }
            });
        act
    }

    /// What the check of the file found, and what is still open in the edit.
    fn findings_ui(&self, ui: &mut egui::Ui) -> Option<Look> {
        let mut act = None;
        match &self.export.check {
            Some(Check::Running(_)) => {
                ui.horizontal(|ui| {
                    theme::busy(ui);
                    ui.weak("Checking the file");
                });
            }
            Some(Check::Done(Ok(report))) => {
                let before = self.export.quiet.zip(report.integrated_lufs);
                if let Some(words) = before.and_then(|(before, now)| louder(before, now)) {
                    kit::finding(ui, Tone::Good, &words, |_| {});
                }
                let found = findings(report);
                for finding in &found {
                    kit::finding(ui, Tone::Warn, &finding.words, |ui| {
                        // A part is only a test, and the second try is the last.
                        if let Some(quiet) = finding.quiet
                            && self.export.quiet.is_none()
                            && self.export.test_range.is_none()
                            && ui.small_button("Make it louder").clicked()
                        {
                            act = Some(Look::Louder(quiet));
                        }
                        if let Some(at) = finding.at
                            && ui.small_button("Look").clicked()
                        {
                            act = Some(Look::Moment(at));
                        }
                    });
                }
                if found.is_empty() {
                    kit::finding(ui, Tone::Good, "Picture and sound are fine", |_| {});
                }
            }
            Some(Check::Done(Err(error))) => {
                let words = format!("Could not check the file: {error}");
                kit::finding(ui, Tone::Warn, &words, |_| {});
            }
            None => {}
        }
        // The check is about the file; notes that are still open are about the edit.
        let doc = self.document.as_ref()?;
        let reviews = inspector::pending_reviews(&doc.project).count();
        for (words, name, _) in checks(&[], reviews, 0) {
            kit::finding(ui, Tone::Warn, &words, |ui| {
                if ui.small_button(name).clicked() {
                    act = Some(Look::Review);
                }
            });
        }
        act
    }

    /// What a site asks for when the video goes up: a label for generated clips, and credits.
    fn posting_ui(&self, ui: &mut egui::Ui) {
        let Some(doc) = &self.document else { return };
        let used = veecut_engine::footage::used_assets(&doc.project);
        let sources = doc.project.sources.iter();
        let sources: Vec<_> = sources
            .filter(|(asset, _)| used.contains(asset.as_str()))
            .map(|(_, source)| source)
            .collect();
        let generated = |source: &&&Source| source.provider.eq_ignore_ascii_case("higgsfield");
        if sources.iter().any(|source| generated(&source)) {
            let words = "It has AI clips. TikTok and YouTube ask you to say so.";
            kit::finding(ui, Tone::Plain, words, |_| {});
        }
        let credits: Vec<&str> = sources
            .iter()
            .filter_map(|source| source.credit.as_deref())
            .collect();
        if !credits.is_empty() {
            kit::finding(ui, Tone::Plain, "Credits go in the description", |ui| {
                if ui.small_button("Copy credits").clicked() {
                    ui.ctx().copy_text(credits.join("\n"));
                }
            });
        }
    }
}

/// What a row of the finished video leads to.
enum Look {
    Review,
    Moment(f64),
    /// Export again, louder than this.
    Louder(f32),
}

impl Export {
    /// Takes the newest picture the worker left.
    fn take_picture(&mut self, ctx: &egui::Context) {
        let picture = self
            .progress
            .lock()
            .ok()
            .and_then(|mut it| it.picture.take());
        if let Some(picture) = picture {
            let linear = egui::TextureOptions::LINEAR;
            self.live = Some(ctx.load_texture("export", picture, linear));
        }
    }

    /// The newest picture, in a frame of `size`. Once the video is there it has a play button, and
    /// this is true when that was pressed.
    fn picture_ui(&self, ui: &mut egui::Ui, size: egui::Vec2) -> bool {
        let sense = if self.running {
            egui::Sense::hover()
        } else {
            egui::Sense::click()
        };
        let (rect, response) = ui.allocate_exact_size(size, sense);
        ui.painter()
            .rect_filled(rect, theme::CARD_RADIUS, theme::BG_APP);
        match &self.live {
            Some(texture) => {
                paint_texture(ui, rect, texture);
            }
            None if self.running => {
                ui.put(rect, theme::busy);
            }
            None => {}
        }
        if self.running {
            return false;
        }
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Play the video"));
        let radius = if response.hovered() { 28.0 } else { 26.0 };
        let shade = egui::Color32::from_black_alpha(150);
        ui.painter().circle_filled(rect.center(), radius, shade);
        // A triangle looks centred a little to the right.
        let center = rect.center() + egui::vec2(1.5, 0.0);
        let play = Icon::PLAY.filled(true).size(24.0);
        play.paint(ui.painter(), center, egui::Color32::WHITE);
        kit::ring(ui, &response, rect, theme::CARD_RADIUS);
        response.clicked()
    }

    fn play(&mut self, video: &Path) {
        if let Err(error) = open::that(video) {
            self.problem = Some(format!("Could not open the video: {error:#}"));
        }
    }

    fn show_file(&mut self, file: &Path) {
        if let Err(error) = reveal(file) {
            self.problem = Some(format!("Could not show the file: {error:#}"));
        }
    }
}

/// Puts the file itself on the clipboard, as copying it in a folder does.
pub(in crate::app) fn copy_file(path: &Path) -> Result<()> {
    Ok(arboard::Clipboard::new()?.set().file_list(&[path])?)
}

/// "About 40 s left", once enough is done to tell.
fn time_left(elapsed: Duration, part: f64) -> Option<String> {
    if elapsed < Duration::from_secs(3) || part < 0.02 {
        return None;
    }
    let left = elapsed.as_secs_f64() * (1.0 - part) / part;
    Some(match left {
        ..10.0 => "A few seconds left".into(),
        // In steps of five, so that it does not change with every look.
        ..55.0 => format!("About {:.0} s left", (left / 5.0).ceil() * 5.0),
        _ => format!("About {:.0} min left", (left / 60.0).max(1.0).round()),
    })
}

/// The problems of `report` in plain words. One nobody put into words yet is said as it is.
fn findings(report: &QaReport) -> Vec<Finding> {
    let mut black = report
        .black_segments
        .iter()
        .filter(|dark| dark.end - dark.start >= 0.4);
    let word = |problem: &String| {
        let mut quiet = None;
        let (words, at) = if problem.starts_with("the file has no audio") {
            ("It has no sound".into(), None)
        } else if problem.starts_with("true peak") {
            ("The loudest parts may crackle".into(), None)
        } else if problem.starts_with("integrated loudness") {
            quiet = report.integrated_lufs.filter(|loud| *loud < USUAL);
            let than = if quiet.is_some() { "quieter" } else { "louder" };
            (format!("It is {than} than most videos"), None)
        } else if problem.starts_with("black from")
            && let Some(dark) = black.next()
        {
            let clock = crate::timeline::fine_clock(dark.start);
            let long = dark.end - dark.start;
            (
                format!("The picture is black at {clock} for {long:.1} s"),
                Some(dark.start),
            )
        } else {
            (sentence(problem), None)
        };
        Finding { words, at, quiet }
    };
    report.problems.iter().map(word).collect()
}

/// "25% louder than before", from two readings in LUFS. None when nobody would hear it.
fn louder(before: f32, now: f32) -> Option<String> {
    let times = 10_f32.powf((now - before) / 20.0);
    let percent = ((times - 1.0) * 100.0).round();
    (percent >= 5.0).then(|| format!("{percent:.0}% louder than before"))
}

/// `text` with a capital first letter.
fn sentence(text: &str) -> String {
    let mut chars = text.trim().chars();
    let first = chars.next().map(char::to_uppercase);
    first.into_iter().flatten().chain(chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use veecut_engine::qa::BlackSegment;

    #[test]
    fn what_the_check_found_is_said_plainly_and_nothing_is_left_out() {
        let dark = |start, end| BlackSegment { start, end };
        let report = QaReport {
            duration: 14.24,
            width: 1080,
            height: 1920,
            fps: 30.0,
            has_audio: true,
            integrated_lufs: Some(-20.0),
            true_peak_db: Some(-0.4),
            // The first is too short to be a problem.
            black_segments: vec![dark(0.0, 0.1), dark(2.0, 3.5)],
            problems: vec![
                "true peak is -0.4 dB, above -1 dBTP".into(),
                "integrated loudness is -20.0 LUFS, more than 1 LU from -14".into(),
                "black from 2.00s to 3.50s (1.50s)".into(),
                "size is 1081x1920, and H.264 needs an even width and height".into(),
            ],
        };
        let found = findings(&report);
        let words: Vec<&str> = found.iter().map(|found| found.words.as_str()).collect();
        assert_eq!(
            words,
            [
                "The loudest parts may crackle",
                "It is quieter than most videos",
                "The picture is black at 0:02.00 for 1.5 s",
                "Size is 1081x1920, and H.264 needs an even width and height",
            ]
        );
        assert_eq!(found[2].at, Some(2.0));
    }

    #[test]
    fn the_time_left_waits_until_it_can_be_told() {
        let after = |seconds, part| time_left(Duration::from_secs(seconds), part);
        assert_eq!(after(1, 0.5), None);
        assert_eq!(after(9, 0.001), None);
        assert_eq!(after(10, 0.9).unwrap(), "A few seconds left");
        assert_eq!(after(10, 0.25).unwrap(), "About 30 s left");
        assert_eq!(after(60, 0.25).unwrap(), "About 3 min left");
        assert_eq!(after(58, 0.5).unwrap(), "About 1 min left");
    }
}
