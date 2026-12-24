//! VeeCut's own mark: the icon in the Dock or the taskbar, the name on the first screen, and the way home.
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
    let word = include_bytes!("../assets/brand/word.png");
    ui.add(picture(ui, "brand name", word, height).alt_text("VeeCut"))
}

/// The mark alone.
pub fn mark(ui: &egui::Ui, height: f32) -> egui::Image<'static> {
    let mark = include_bytes!("../assets/brand/mark.png");
    picture(ui, "brand mark", mark, height)
}

fn picture(ui: &egui::Ui, what: &str, png: &[u8], height: f32) -> egui::Image<'static> {
    let id = egui::Id::unique(what);
    let known = ui.data(|data| data.get_temp::<TextureHandle>(id));
    let texture = known.unwrap_or_else(|| {
        let picture = image::load_from_memory(png).expect("the brand's own picture");
        let picture = picture.into_rgba8();
        let size = [picture.width() as usize, picture.height() as usize];
        let picture = egui::ColorImage::from_rgba_unmultiplied(size, &picture);
        // It is three times as large, so that it is sharp on every screen.
        let smooth = TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));
        let texture = ui.ctx().load_texture(what, picture, smooth);
        ui.data_mut(|data| data.insert_temp(id, texture.clone()));
        texture
    });
    let size = texture.size_vec2();
    egui::Image::new((texture.id(), size * (height / size.y)))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_dock_shows_veecut_and_not_the_window_librarys_mark() {
        let icon = super::icon();
        assert!(icon.width >= 256 && icon.width == icon.height);
    }
}
