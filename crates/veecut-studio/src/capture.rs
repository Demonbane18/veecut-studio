//! Opt-in documentation capture of this app's own framebuffer, without desktop automation.

use std::{
    fs::OpenOptions,
    io::Write,
    path::PathBuf,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use eframe::egui;

const ASSET_WAIT: Duration = Duration::from_secs(15);

pub(crate) fn window_size() -> Result<[f32; 2]> {
    match std::env::var("VEECUT_STUDIO_SIZE") {
        Ok(value) => parse_window_size(&value),
        Err(std::env::VarError::NotPresent) => Ok([1440.0, 960.0]),
        Err(error) => Err(error).context("reading VEECUT_STUDIO_SIZE"),
    }
}

fn parse_window_size(value: &str) -> Result<[f32; 2]> {
    let (width, height) = value
        .split_once('x')
        .context("VEECUT_STUDIO_SIZE must be WxH")?;
    let dimension = |part: &str| -> Result<f32> {
        let size: u32 = part.parse().context("VEECUT_STUDIO_SIZE must be WxH")?;
        ensure!(size > 0, "VEECUT_STUDIO_SIZE dimensions must be positive");
        Ok(size as f32)
    };
    Ok([dimension(width)?, dimension(height)?])
}

pub(crate) enum Action {
    None,
    Play,
    /// Open the Agent tab, which shows the model and effort pickers.
    ShowAgent,
    Close,
}
enum Stage {
    Preview,
    AwaitPaused,
    First,
    AwaitFirst(f64),
    Second(f64),
    AwaitLast,
    Agent,
    AwaitAgent,
    Done,
}

pub(crate) struct Capture {
    dir: PathBuf,
    stage: Stage,
    started: Instant,
    tx: mpsc::Sender<Result<()>>,
    rx: mpsc::Receiver<Result<()>>,
    single: bool,
}

impl Capture {
    pub fn from_env(duration: Option<f64>) -> Result<Option<Self>> {
        let Some(dir) = std::env::var_os("VEECUT_STUDIO_SHOTS") else {
            return Ok(None);
        };
        let welcome = std::env::var_os("VEECUT_STUDIO_NEW_KIND").is_some();
        ensure!(
            welcome || duration.is_some_and(|duration| duration >= 3.0),
            "VEECUT_STUDIO_SHOTS needs a project at least 3 seconds long, or VEECUT_STUDIO_NEW_KIND for the new-edit form"
        );
        ensure!(
            !dir.is_empty(),
            "VEECUT_STUDIO_SHOTS must name an output directory"
        );
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("creating screenshot directory {}", dir.display()))?;
        let (tx, rx) = mpsc::channel();
        Ok(Some(Self {
            dir,
            stage: Stage::Preview,
            started: Instant::now(),
            tx,
            rx,
            single: welcome
                || std::env::var_os("VEECUT_STUDIO_TAB").is_some()
                || std::env::var_os("VEECUT_STUDIO_DIALOG").is_some()
                || std::env::var_os("VEECUT_STUDIO_ERROR").is_some(),
        }))
    }

    pub fn advance(
        &mut self,
        ctx: &egui::Context,
        preview_ready: bool,
        assets_ready: bool,
        position: Option<f64>,
        agent_ready: bool,
    ) -> Result<Action> {
        if matches!(self.stage, Stage::Done) {
            return Ok(Action::None);
        }
        let elapsed = self.started.elapsed();
        ensure!(
            elapsed < Duration::from_secs(90),
            "documentation capture timed out; check preview rendering and the audio output device"
        );
        if let Ok(saved) = self.rx.try_recv() {
            saved?;
            match self.stage {
                Stage::AwaitPaused if self.single => {
                    self.stage = Stage::Done;
                    return Ok(Action::Close);
                }
                Stage::AwaitPaused => {
                    self.stage = Stage::First;
                    return Ok(Action::Play);
                }
                Stage::AwaitFirst(at) => self.stage = Stage::Second(at + 1.0),
                Stage::AwaitLast => {
                    self.stage = Stage::Agent;
                    return Ok(Action::ShowAgent);
                }
                Stage::AwaitAgent => {
                    self.stage = Stage::Done;
                    return Ok(Action::Close);
                }
                _ => bail!("received an unexpected documentation screenshot"),
            }
        }
        match self.stage {
            Stage::Preview if preview_ready && (assets_ready || elapsed >= ASSET_WAIT) => {
                if !assets_ready {
                    eprintln!("Studio screenshot: some assets were not ready after 15 seconds");
                }
                self.request(ctx, "00-paused.png", position.unwrap_or_default());
                self.stage = Stage::AwaitPaused;
            }
            Stage::First if position.is_some_and(|at| at >= 1.0) => {
                let at = position.unwrap_or(1.0);
                self.request(ctx, "01-playback.png", at);
                self.stage = Stage::AwaitFirst(at);
            }
            Stage::Second(at) if position.is_some_and(|position| position >= at) => {
                self.request(ctx, "02-playback.png", position.unwrap_or(at));
                self.stage = Stage::AwaitLast;
            }
            Stage::Agent if agent_ready => {
                self.request(ctx, "03-agent.png", position.unwrap_or_default());
                self.stage = Stage::AwaitAgent;
            }
            _ => {}
        }
        Ok(Action::None)
    }

    fn request(&self, ctx: &egui::Context, name: &str, at: f64) {
        shoot(ctx, self.dir.join(name), at, self.tx.clone());
    }
}

/// Saves the next frame of this app's own window to `path` and reports on `tx`.
pub(crate) fn shoot(ctx: &egui::Context, path: PathBuf, at: f64, tx: mpsc::Sender<Result<()>>) {
    let context = ctx.clone();
    ctx.request_screenshot(move |image| {
        let result = save_png(&image, &path);
        if result.is_ok() {
            eprintln!(
                "Studio screenshot saved: {} (playhead {at:.3}s)",
                path.display()
            );
        }
        let _ = tx.send(result);
        context.request_repaint();
    });
}

fn save_png(image: &Arc<egui::ColorImage>, path: &std::path::Path) -> Result<()> {
    let mut pixmap = tiny_skia::Pixmap::new(image.size[0] as u32, image.size[1] as u32)
        .context("invalid screenshot dimensions")?;
    for (rgba, pixel) in pixmap.data_mut().chunks_exact_mut(4).zip(&image.pixels) {
        rgba.copy_from_slice(&pixel.to_array());
    }
    let bytes = pixmap.encode_png()?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .with_context(|| {
            format!(
                "creating {} (choose an empty screenshot directory)",
                path.display()
            )
        })?;
    file.write_all(&bytes)
        .with_context(|| format!("saving screenshot {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_size_accepts_positive_whole_dimensions() {
        assert_eq!(parse_window_size("960x640").unwrap(), [960.0, 640.0]);
        for value in [
            "",
            "960",
            "960X640",
            "0x640",
            "960x-640",
            "960x640x1",
            "NaNx640",
        ] {
            assert!(parse_window_size(value).is_err(), "{value}");
        }
    }

    #[test]
    fn paused_capture_waits_for_first_frame_assets_with_a_cap() {
        let (tx, rx) = mpsc::channel();
        let ctx = egui::Context::default();
        let mut capture = Capture {
            dir: PathBuf::new(),
            stage: Stage::Preview,
            started: Instant::now(),
            tx,
            rx,
            single: true,
        };
        let mut frame = |preview, assets| {
            let output = ctx.run_ui(egui::RawInput::default(), |_| {
                capture.advance(&ctx, preview, assets, None, true).unwrap();
            });
            output.drop_without_applying_deltas();
            matches!(capture.stage, Stage::AwaitPaused)
        };
        assert!(!frame(false, true));
        assert!(!frame(true, false));
        assert!(frame(true, true));

        capture.stage = Stage::Preview;
        capture.started -= Duration::from_secs(16);
        let output = ctx.run_ui(egui::RawInput::default(), |_| {
            capture.advance(&ctx, true, false, None, true).unwrap();
        });
        output.drop_without_applying_deltas();
        assert!(matches!(capture.stage, Stage::AwaitPaused));
    }
}
