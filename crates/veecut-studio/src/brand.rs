//! VeeCut's own mark: the icon in the Dock or the taskbar, and the name on the first screen.
//! `scripts/brand.py` makes the pictures in `assets/brand/` from the SVGs beside them.
use eframe::egui::{self, IconData, TextureHandle, TextureOptions};

/// The window's icon. Without one the window library shows its own.
pub fn icon() -> IconData {
    // An app bundle has its icon, which the system draws in the look the person chose.
    let folder = std::env::current_exe();
    let folder = folder.ok().and_then(|exe| Some(exe.parent()?.to_owned()));
    if folder.is_some_and(|folder| folder.ends_with("Contents/MacOS")) {
        return IconData::default();
    }
    let picture: &[u8] = if cfg!(target_os = "macos") {
        include_bytes!("../assets/brand/icon-mac.png")
    } else {
        include_bytes!("../assets/brand/icon.png")
    };
    eframe::icon_data::from_png_bytes(picture).unwrap_or_default()
}

/// The mark with the name beside it.
pub fn name(ui: &mut egui::Ui, height: f32) -> egui::Response {
    let id = egui::Id::unique("brand name");
    let known = ui.data(|data| data.get_temp::<TextureHandle>(id));
    let texture = known.unwrap_or_else(|| {
        let picture = include_bytes!("../assets/brand/word.png");
        let picture = image::load_from_memory(picture).expect("the name is a picture");
        let picture = picture.into_rgba8();
        let size = [picture.width() as usize, picture.height() as usize];
        let picture = egui::ColorImage::from_rgba_unmultiplied(size, &picture);
        // It is three times as large, so that it is sharp on every screen.
        let smooth = TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));
        let texture = ui.ctx().load_texture("brand name", picture, smooth);
        ui.data_mut(|data| data.insert_temp(id, texture.clone()));
        texture
    });
    let size = texture.size_vec2();
    let shown = (texture.id(), size * (height / size.y));
    ui.add(egui::Image::new(shown).alt_text("VeeCut"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_dock_shows_veecut_and_not_the_window_librarys_mark() {
        let icon = super::icon();
        assert!(icon.width >= 256 && icon.width == icon.height);
    }
}
