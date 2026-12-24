//! Native desktop editor for the project files shared with VeeCut's CLI and agents.

mod app;
mod capture;
mod diagnostics;
mod generate_panel;
mod icons;
mod inspector;
mod kit;
mod landing;
mod motion;
mod notes;
mod playback;
mod services;
mod sheet;
mod strips;
#[cfg(test)]
mod testing;
mod theme;
mod timeline;

use std::{path::PathBuf, sync::OnceLock};

/// Workspace and optional project to open in the editor.
pub struct StudioOptions {
    pub workspace: PathBuf,
    pub project: Option<PathBuf>,
}

static WINDOW: OnceLock<eframe::egui::Context> = OnceLock::new();

/// Draws the window again soon. Workers call it after sending the editor something, so that it
/// can rest while nothing happens.
pub(crate) fn wake() {
    if let Some(window) = WINDOW.get() {
        window.request_repaint();
    }
}

/// Opens the native editor and runs until its window closes.
///
/// For documentation, set `VEECUT_STUDIO_SHOTS` to an empty directory and open a project
/// at least three seconds long. The app saves `00-paused.png`, `01-playback.png` and
/// `02-playback.png` from its own framebuffer, then opens the Agent tab and saves
/// `03-agent.png` (agent, model and effort pickers, or the offer to choose an agent), then closes.
/// Playback captures are one second apart. The hook is inactive when the variable is unset and
/// never captures other windows.
/// Set `VEECUT_STUDIO_TAB=media|footage|generate|sources|text|captions|speech|styles|mixes|audio|agent|guide|inspector`
/// to capture only the selected tab and close.
/// `VEECUT_STUDIO_TAB=preview` captures the expanded viewer. With `media`, `VEECUT_STUDIO_QUERY`
/// filters local files and generation prompts instead of starting a network search.
/// `VEECUT_STUDIO_SELECT` selects an item id; `VEECUT_STUDIO_QUERY` supplies the real Footage
/// search (default `moon`). Footage captures wait for the search and thumbnails to finish.
/// `VEECUT_STUDIO_SOURCES=1` opens Footage's Sources list instead of searching.
/// Generate offers to connect Higgsfield until `[higgsfield] connected = true` is in
/// `config.toml`. Then it reads `VEECUT_STUDIO_HIGGSFIELD=connection|quote|finished`: real
/// readiness, a prompt-only price check, or resuming an existing job (use a fake CLI for fixtures).
/// It never creates a job or signs in. `VEECUT_STUDIO_QUERY` fills its prompt.
/// `VEECUT_STUDIO_PICTURE=drag` holds that item halfway through a drag on the picture; `point` turns
/// Point on.
/// `VEECUT_STUDIO_AT` seeks to a nonnegative time in seconds before the first capture.
/// With `speech`, `VEECUT_STUDIO_QUERY` searches kept speech and `VEECUT_STUDIO_AT` selects the match at that time.
/// Use `VEECUT_STUDIO_SIZE=960x640` to set the window size in logical points (minimum 960×640).
/// `VEECUT_STUDIO_DIALOG=connections` opens Connections, over a project or, with
/// `VEECUT_STUDIO_NEW_KIND`, the welcome screen. `VEECUT_STUDIO_CONNECT=<name>` opens the terms on one
/// card, by the name `veecut connect` takes, or `pexels` or `groq`. Neither connects anything.
/// `VEECUT_STUDIO_DIALOG=export` opens the Export dialog without exporting.
/// `VEECUT_STUDIO_DIALOG=section` opens the section picker without exporting.
/// `VEECUT_STUDIO_DIALOG=section-note` opens an unsent draft for those frames.
/// `VEECUT_STUDIO_DIALOG=rebuild` reviews caption pages without applying them.
/// `VEECUT_STUDIO_DIALOG=exports` opens Previous exports without launching a player.
/// `VEECUT_STUDIO_DIALOG=handoff` saves `outbox/handoff.fcpxml` for another editor and says so.
/// `VEECUT_STUDIO_DIALOG=versions|shortcuts` opens that window, `quit` the question Studio asks
/// before it closes on a running export.
/// `VEECUT_STUDIO_DIALOG=review|failed` shows open draft notes or unfinished agent edits.
/// `VEECUT_STUDIO_DIALOG=mix` opens Save style mix without writing a skill.
/// `VEECUT_STUDIO_DIALOG=kit|kit-open|kit-dialog` shows every part of the interface instead of the
/// editor: at rest, with a menu and a popover open, or behind a dialog.
/// `VEECUT_STUDIO_DIALOG=compare` compares the most recent note with saved snapshots.
/// `VEECUT_STUDIO_ERROR=<message>` shows an error in the banner above the status bar. Either
/// option saves only `00-paused.png` and closes.
/// `VEECUT_STUDIO_RELINK=<folder>` runs the missing-media banner's Look in a folder on that
/// folder before the first capture, as if it had been chosen in the dialog.
/// Run without a project and set `VEECUT_STUDIO_NEW_KIND=explainer` (or another kind) to capture
/// the welcome screen. Before the first screenshot, the hook gives the style list and visible
/// thumbnails up to 15 seconds to load.
/// `VEECUT_STUDIO_DROP=<path>` (several separated like `PATH`) makes the app act as if those files
/// hovered over `VEECUT_STUDIO_DROP_ZONE=timeline|picture|files|window` (default window), saving
/// `00-hover.png`, then were dropped there, saving `01-dropped.png` once what the drop started
/// has finished, and closes. It goes through the same input, plan and handler as a real drop, and
/// works on the welcome screen with `VEECUT_STUDIO_NEW_KIND`.
///
/// `VEECUT_STUDIO_FLOW=<empty directory>` in a workspace without projects walks a first edit
/// with the app's own code instead: the sample clip, Auto-edit, three seconds of silent
/// playback, trying and applying Arcade captions, Export at the default quality, checking the file, closing the dialog and
/// opening it again on the result. Each step saves a screenshot (`10-ready.png` to
/// `16-found.png`), and `run` returns an error when a step fails.
pub fn run(opts: StudioOptions) -> anyhow::Result<()> {
    diagnostics::log_crashes();
    veecut_engine::media::raise_open_file_limit();
    if sheet::asked().is_some() {
        return show_kit();
    }
    show(app::Studio::new(opts)?)?;
    anyhow::ensure!(!app::flow::failed(), "the first-edit walk failed");
    Ok(())
}

/// Shows every part of the interface in one window, for building with them.
pub fn show_kit() -> anyhow::Result<()> {
    show(sheet::Sheet::new())
}

fn show(app: impl eframe::App + 'static) -> anyhow::Result<()> {
    let size = capture::window_size()?;
    // Capture geometry is explicit; AppKit can constrain the initial window to its work area.
    let automated = std::env::var_os("VEECUT_STUDIO_SHOTS").is_some()
        || std::env::var_os("VEECUT_STUDIO_FLOW").is_some();
    let exact_capture = cfg!(target_os = "macos") && automated;
    let native = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("VeeCut Studio")
            .with_active(!automated)
            .with_inner_size(size)
            .with_decorations(!exact_capture)
            .with_clamp_size_to_monitor_size(!exact_capture)
            .with_min_inner_size([960.0, 640.0]),
        ..Default::default()
    };
    eframe::run_native(
        "VeeCut Studio",
        native,
        Box::new(move |cc| {
            theme::apply(&cc.egui_ctx);
            let _ = WINDOW.set(cc.egui_ctx.clone());
            // Screenshots show where things end up, whatever this computer prefers.
            if automated {
                theme::set_motion(&cc.egui_ctx, true);
            } else {
                motion::follow_system(&cc.egui_ctx);
            }
            let text_size = veecut_engine::config::Config::load()
                .map(|config| config.studio.text_size)
                .unwrap_or_default();
            cc.egui_ctx.set_zoom_factor(text_size.zoom());
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| anyhow::anyhow!("opening the editor: {error}"))
}
