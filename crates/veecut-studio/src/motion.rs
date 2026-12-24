//! The system's reduce-motion setting, which the editor follows until its own says otherwise.
use std::thread;

use eframe::egui;
use veecut_engine::config::Config;

use crate::theme;

/// Reads the setting on a worker, since a Linux session bus may take a moment or never answer,
/// and applies it. Runs at launch and whenever the window comes back to the front.
pub(crate) fn follow_system(ctx: &egui::Context) {
    let ctx = ctx.clone();
    thread::spawn(move || {
        let own = Config::load()
            .ok()
            .and_then(|config| config.studio.reduce_motion);
        // Without an answer the editor moves, as on a system without the setting.
        let reduced = own.or_else(reduced).unwrap_or(false);
        if reduced != theme::still(&ctx) {
            theme::set_motion(&ctx, reduced);
            ctx.request_repaint();
        }
    });
}

/// System Settings > Accessibility > Display > Reduce motion.
#[cfg(target_os = "macos")]
fn reduced() -> Option<bool> {
    let workspace = objc2_app_kit::NSWorkspace::sharedWorkspace();
    Some(workspace.accessibilityDisplayShouldReduceMotion())
}

/// Settings > Accessibility > Visual effects > Animation effects, as browsers read it.
#[cfg(windows)]
fn reduced() -> Option<bool> {
    use windows_sys::{
        Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW},
        core::BOOL,
    };
    let mut animations: BOOL = 0;
    // SAFETY: this action writes one BOOL to the pointer, which is valid for the whole call.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&raw mut animations).cast(),
            0,
        )
    };
    (read != 0).then_some(animations == 0)
}

/// The desktop portal's `reduced-motion` (1 is reduced), or GNOME's older animations switch.
#[cfg(target_os = "linux")]
fn reduced() -> Option<bool> {
    use zbus::{blocking::connection::Builder, zvariant::OwnedValue};
    let bus = Builder::session()
        .ok()?
        .method_timeout(std::time::Duration::from_millis(250))
        .build()
        .ok()?;
    let read = |namespace: &str, key: &str| -> Option<OwnedValue> {
        bus.call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.Settings"),
            "ReadOne",
            &(namespace, key),
        )
        .ok()?
        .body()
        .deserialize()
        .ok()
    };
    read("org.freedesktop.appearance", "reduced-motion")
        .and_then(|value| u32::try_from(value).ok())
        .map(|value| value == 1)
        .or_else(|| {
            let value = read("org.gnome.desktop.interface", "enable-animations")?;
            bool::try_from(value).ok().map(|enabled| !enabled)
        })
}

#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
fn reduced() -> Option<bool> {
    None
}
