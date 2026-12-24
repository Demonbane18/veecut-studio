//! A clip: how it fills the picture, its sound and time, its colour, zooms, fades and frame.
use super::*;

pub(super) fn form(
    ui: &mut Ui,
    project: &Project,
    track: &Track,
    item: &Item,
    c: &mut Clip,
    thumbnail: impl FnOnce(&Ui, egui::Rect, &Asset) -> bool,
) -> bool {
    let kind = track.kind;
    let dur = item.duration;
    let asset = project.asset(&c.asset);
    let visual = kind.is_visual() && asset.is_some_and(|a| a.kind != AssetKind::Audio);
    let heard = asset
        .is_some_and(|a| a.kind == AssetKind::Audio || (a.kind == AssetKind::Video && a.has_audio));
    let mut ch = false;
    if visual && let Some(asset) = asset {
        ch |= camera::form(ui, project, track, item, c, asset, thumbnail);
    }
    if heard {
        ch |= sound::form(ui, c, kind, dur);
    }
    if asset.is_some_and(|a| a.kind != AssetKind::Image) {
        ch |= section(ui, "Time", true, |ui| {
            let end = asset.map(|a| a.duration).filter(|d| *d > 0.0);
            let range = 0.0..=end.unwrap_or(1e6);
            let mut ch = drag(ui, "Starts at", &mut c.src_in, range, 0.02, TIME);
            ch |= drag(ui, "Speed", &mut c.speed, 0.1..=16.0, 0.01, Unit::TIMES);
            ch
        });
    }
    if !visual {
        return ch;
    }
    let height = project.canvas.height as f32;
    ch |= section(ui, "Picture", true, |ui| {
        let unit = Unit::PERCENT;
        let mut ch = slider(ui, "Opacity", &mut c.opacity, 0.0..=1.0, unit, 1.0);
        ch |= optional_rows(ui, "Keep in view", &mut c.focus, Point::CENTER, point);
        ch
    });
    ch |= section(ui, "Color", true, |ui| grade(ui, &mut c.grade, height));
    if c.mask.is_some() {
        ch |= section(ui, "Mask", true, |ui| {
            mask(ui, project, &mut c.mask, height)
        });
    }
    ch |= section(ui, "Zooms", false, |ui| zooms(ui, &mut c.zooms, dur));
    ch |= section(ui, "Fades", false, |ui| sound::fades(ui, c, dur));
    ch |= section(ui, "Frame", false, |ui| {
        let default = Rect {
            x: 0.55,
            y: 0.55,
            w: 0.4,
            h: 0.4,
        };
        let default = clear_frame(project, item, default);
        let mut ch = optional_rows(ui, "Picture in picture", &mut c.frame, default, rect);
        if let Some(frame) = c.frame {
            let width = frame.w * project.canvas.width as f32;
            ch |= size_slider(ui, "Corners", &mut c.radius, 0.0..=0.5, width);
        }
        ch
    });
    ch
}

fn grade(ui: &mut Ui, grade: &mut Option<Treatment>, height: f32) -> bool {
    let mut look = grade.as_ref().map(|grade| grade.look);
    let looks = std::iter::once(None).chain(TreatLook::ALL.iter().copied().map(Some));
    let name = |look: Option<TreatLook>| look.map_or("None", TreatLook::label);
    let mut ch = pick(ui, "Look", &mut look, looks, name);
    if ch {
        match look {
            Some(look) => grade.get_or_insert_with(Treatment::default).look = look,
            None => *grade = None,
        }
    }
    let Some(grade) = grade else { return ch };
    let (unit, turn) = (Unit::PERCENT, Unit::DEGREES);
    ch |= slider(ui, "Halftone", &mut grade.halftone, 0.0..=1.0, unit, 0.0);
    ch |= slider(ui, "Vignette", &mut grade.vignette, 0.0..=1.0, unit, 0.0);
    ch |= size_slider(ui, "Pixels", &mut grade.pixelate, 0.0..=0.08, height);
    let default = Recolor {
        from: 0.0,
        to: 30.0,
        target: 120.0,
    };
    ch |= optional_rows(ui, "Recolor", &mut grade.recolor, default, |ui, hues| {
        slider(ui, "From", &mut hues.from, 0.0..=360.0, turn, 0.0)
            | slider(ui, "To", &mut hues.to, 0.0..=360.0, turn, 30.0)
            | slider(ui, "Becomes", &mut hues.target, 0.0..=360.0, turn, 120.0)
    });
    ch
}

fn mask(ui: &mut Ui, project: &Project, on: &mut Option<Mask>, height: f32) -> bool {
    let Some(mask) = on else {
        return false;
    };
    let name = asset_name(project, &mask.asset).unwrap_or("Missing mask file".into());
    ui.add(egui::Label::new(name.as_ref()).truncate());
    let mut ch = size_slider(ui, "Outline", &mut mask.outline, 0.0..=0.05, height);
    if ui.button((Icon::TRASH, "Remove mask")).clicked() {
        *on = None;
        ch = true;
    }
    ch
}

fn zooms(ui: &mut Ui, zooms: &mut Vec<Zoom>, duration: f64) -> bool {
    let mut ch = false;
    let mut remove = None;
    for (index, zoom) in zooms.iter_mut().enumerate() {
        ui.push_id(index, |ui| {
            let away = |ui: &mut Ui| {
                if ui.add(kit::icon_button(Icon::TRASH, "Remove")).clicked() {
                    remove = Some(index);
                }
            };
            let title = format!("Zoom {}", index + 1);
            ch |= kit::section(ui, &title, true, away, |ui| {
                let long = 0.05..=duration.max(0.05);
                drag(ui, "Starts at", &mut zoom.at, 0.0..=duration, 0.02, TIME)
                    | drag(ui, "Length", &mut zoom.duration, long, 0.02, TIME)
                    | slider(ui, "Scale", &mut zoom.scale, 1.0..=4.0, Unit::PERCENT, 1.12)
                    | drag(ui, "Ease", &mut zoom.ease, 0.0..=duration, 0.02, TIME)
                    | optional_rows(ui, "Aim", &mut zoom.focus, Point::CENTER, point)
            })
            .unwrap_or(false);
        });
    }
    if let Some(index) = remove {
        zooms.remove(index);
        ch = true;
    }
    if ui.button((Icon::PLUS, "Add zoom")).clicked() {
        zooms.push(Zoom {
            at: 0.0,
            duration: duration.min(1.0),
            scale: 1.12,
            focus: None,
            ease: 0.0,
        });
        ch = true;
    }
    ch
}
