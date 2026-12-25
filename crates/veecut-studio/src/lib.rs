//! Native desktop editor for the project files shared with VeeCut's CLI and agents.

mod app;
mod brand;
mod changes;
mod diagnostics;
mod generate_panel;
mod icons;
mod inspector;
mod kit;
mod landing;
mod motion;
mod notes;
mod playback;
mod previews;
mod services;
mod shapes;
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
/// `VEECUT_STUDIO_SHOTS` makes it take pictures of itself and close, `VEECUT_STUDIO_FLOW` walk a
/// first edit. Both are explained with their switches in docs/studio.md, "For development".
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
    let size = app::capture::window_size()?;
    // Capture geometry is explicit; AppKit can constrain the initial window to its work area.
    let automated = std::env::var_os("VEECUT_STUDIO_SHOTS").is_some()
        || std::env::var_os("VEECUT_STUDIO_FLOW").is_some();
    let exact_capture = cfg!(target_os = "macos") && automated;
    let native = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("VeeCut Studio")
            .with_icon(brand::icon())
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
            #[cfg(target_os = "macos")]
            quit_like_closing();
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

/// Quit in the menu, and Command Q, end the program at once. Here they close the window instead,
/// which asks first when work would be lost.
#[cfg(target_os = "macos")]
fn quit_like_closing() {
    use objc2::{MainThreadMarker, sel};
    let Some(main) = MainThreadMarker::new() else {
        return;
    };
    let app = objc2_app_kit::NSApplication::sharedApplication(main);
    let menu = app.mainMenu().and_then(|bar| bar.itemAtIndex(0)?.submenu());
    let Some((menu, window)) = menu.zip(app.windows().firstObject()) else {
        return;
    };
    for item in menu.itemArray() {
        if item.action() == Some(sel!(terminate:)) {
            // SAFETY: every window has performClose:, which takes the sender. The window lives as
            // long as the program, and the item does not keep it.
            unsafe {
                item.setTarget(Some(&window));
                item.setAction(Some(sel!(performClose:)));
            }
        }
    }
}
