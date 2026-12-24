//! Right-hand panels: item inspector, caption style and look/audio settings.
//!
//! Continuous inputs keep a local draft; the app receives one edit after release or focus loss.

use std::{
    cell::RefCell,
    ops::RangeInclusive,
    path::{Path, PathBuf},
};

use eframe::egui::{self, ComboBox, DragValue, Id, Response, Slider, TextEdit, Ui, emath::Numeric};
use serde_json::{Map, Value, json};
use veecut_engine::{
    graphics::{CaptionPlacement, FaceFit, Graphics, Slot, clear_frame},
    ops::Op,
    project::*,
    render::math::pose_at,
    style::{Placement, Spot},
};

use crate::{
    app::{AUTO_REVIEW_AT, AUTO_REVIEW_PREFIX, AUTO_SUMMARY_PREFIX},
    theme::{WARN, content_color},
};

#[path = "camera.rs"]
mod camera;

const LOOKS: &[LookPreset] = &[
    LookPreset::Natural,
    LookPreset::Warm,
    LookPreset::Cool,
    LookPreset::BlackWhite,
    LookPreset::TealOrange,
    LookPreset::Vivid,
    LookPreset::Matte,
];

fn look_label(look: LookPreset) -> &'static str {
    match look {
        LookPreset::Natural => "Natural",
        LookPreset::Warm => "Warm",
        LookPreset::Cool => "Cool",
        LookPreset::BlackWhite => "Black and white",
        LookPreset::TealOrange => "Teal and orange",
        LookPreset::Vivid => "Vivid",
        LookPreset::Matte => "Matte",
    }
}

struct Typography {
    dir: PathBuf,
    fonts: Vec<String>,
    graphics: Graphics,
    families: Vec<String>,
}

thread_local! {
    // ponytail: one loaded font set per UI thread; cache more only if Studio opens multiple projects.
    static TYPOGRAPHY: RefCell<Option<Typography>> = const { RefCell::new(None) };
}

fn with_typography<R>(project: &Project, dir: &Path, f: impl FnOnce(&mut Typography) -> R) -> R {
    TYPOGRAPHY.with_borrow_mut(|cached| {
        if !cached
            .as_ref()
            .is_some_and(|t| t.dir == dir && t.fonts == project.fonts)
        {
            let mut graphics = Graphics::new();
            graphics.load_project_fonts(project, dir);
            let families = graphics.font_families();
            *cached = Some(Typography {
                dir: dir.to_owned(),
                fonts: project.fonts.clone(),
                graphics,
                families,
            });
        }
        f(cached.as_mut().expect("typography initialized"))
    })
}

fn font_menu(ui: &mut Ui, selected: &mut String, families: &[String]) -> bool {
    ComboBox::from_id_salt("font")
        .selected_text(selected.as_str())
        .show_ui(ui, |ui| {
            for family in families {
                if ui
                    .selectable_label(selected.eq_ignore_ascii_case(family), family)
                    .clicked()
                    && !selected.eq_ignore_ascii_case(family)
                {
                    selected.clone_from(family);
                    return true;
                }
            }
            false
        })
        .inner
        .unwrap_or(false)
}

/// Inspector for the selected item, or project settings when nothing is selected.
pub(crate) fn show(
    ui: &mut Ui,
    project: &Project,
    selected: Option<&str>,
    dir: &Path,
    playhead: f64,
    thumbnail: impl FnOnce(&Ui, egui::Rect, &Asset) -> bool,
) -> Vec<Op> {
    let mut ops = Vec::new();
    ui.push_id("inspector", |ui| {
        let found = selected
            .and_then(|id| project.find(id))
            .map(|(t, i)| (&project.tracks[t], &project.tracks[t].items[i]));
        match found {
            // A selected item comes first; the draft's receipt and review notes follow, folded.
            Some((track, item)) => {
                ui.push_id(item.id.as_str(), |ui| {
                    ops.extend(item_inspector(
                        ui, project, track, item, dir, playhead, thumbnail,
                    ));
                });
                ui.separator();
                receipt(ui, project, false);
                needs_review(ui, project, &mut ops);
            }
            None => {
                receipt(ui, project, true);
                needs_review(ui, project, &mut ops);
                project_inspector(ui, project, &mut ops);
            }
        }
    });
    finish_form(ui, ops)
}

/// The lines Auto-edit stored with the project about what it did, the cuts first.
pub(crate) fn summary(project: &Project) -> impl Iterator<Item = &str> {
    project
        .markers
        .iter()
        .filter(|marker| marker.at == AUTO_REVIEW_AT)
        .filter_map(|marker| marker.note.strip_prefix(AUTO_SUMMARY_PREFIX))
}

/// What the auto-edit did to the recording. Shown in the Inspector (open when nothing is
/// selected) and under the steps of the Guide tab.
pub(crate) fn receipt(ui: &mut Ui, project: &Project, open: bool) {
    let mut lines = summary(project).peekable();
    if lines.peek().is_none() {
        return;
    }
    egui::CollapsingHeader::new(egui::RichText::new("What VeeCut did to your recording").heading())
        .id_salt(("receipt", open))
        .default_open(open)
        .show(ui, |ui| {
            for line in lines {
                ui.label(line);
            }
        });
    ui.separator();
}

/// Auto-edit review notes nobody has dismissed yet, with their marker index.
pub(crate) fn pending_reviews(project: &Project) -> impl Iterator<Item = (usize, &Marker)> {
    project.markers.iter().enumerate().filter(|(_, marker)| {
        marker.at == AUTO_REVIEW_AT && !marker.done && marker.note.starts_with(AUTO_REVIEW_PREFIX)
    })
}

pub(crate) fn needs_review(ui: &mut Ui, project: &Project, ops: &mut Vec<Op>) {
    let mut pending = pending_reviews(project).peekable();
    if pending.peek().is_none() {
        return;
    }
    ui.heading("Needs review");
    let duration = project.duration();
    for (index, marker) in pending {
        ui.push_id(("auto_review", index), |ui| {
            ui.group(|ui| {
                let note = marker.note.trim_start_matches(AUTO_REVIEW_PREFIX);
                if note.contains('*') {
                    ui.label(crate::timeline::strip_emphasis(note));
                } else {
                    ui.label(note);
                }
                ui.horizontal_wrapped(|ui| {
                    let at = review_play_at(note).filter(|&at| at < duration);
                    let label = if at.is_some() {
                        "Play this part"
                    } else {
                        "Play from start"
                    };
                    if duration > 0.0 && ui.button(label).clicked() {
                        request_play(ui.ctx(), at.unwrap_or(0.0));
                    }
                    if ui.button("Dismiss").clicked() {
                        ops.push(set(&format!("/markers/{index}/done"), json!(true)));
                    }
                });
            });
        });
    }
    ui.weak("Source times use the original footage. Timeline times use this edit.");
    ui.add_space(8.0);
    ui.separator();
}

/// Project-wide caption style.
pub(crate) fn captions(ui: &mut Ui, project: &Project, dir: &Path) -> Vec<Op> {
    let mut ops = Vec::new();
    ui.push_id("inspector_captions", |ui| {
        ui.heading("Captions");
        ui.weak("Applies to every caption.");
        let mut s = project.captions.clone();
        let mut ch = pick(
            ui,
            "mode",
            "Mode",
            &mut s.mode,
            CaptionMode::ALL,
            CaptionMode::label,
        );
        if s.mode == CaptionMode::Off {
            if ch {
                ops.push(set("/captions", json!(s)));
            }
            return;
        }
        with_typography(project, dir, |typefaces| {
            ui.label("Font");
            ch |= font_menu(ui, &mut s.font, &typefaces.families);
            ch |= caption_position(ui, project, &mut s.position, &mut typefaces.graphics);
        });
        ch |= size_slider(
            ui,
            "Size",
            &mut s.size,
            0.01..=0.2,
            project.canvas.height as f32,
        );
        ch |= color(ui, "Text color", &mut s.color);
        ch |= color(ui, "Highlight color", &mut s.highlight);
        ch |= ui.checkbox(&mut s.shadow, "Shadow").changed();
        ch |= ui.checkbox(&mut s.uppercase, "Uppercase").changed();
        ch |= ui
            .checkbox(&mut s.ink_on_light, "Dark text on light pictures")
            .on_hover_text("For white words with a white highlight. Other colors stay as they are.")
            .changed();
        ch |= section(ui, "Advanced", false, |ui| {
            let mut ch = slider(ui, "Custom position", &mut s.position, 0.0..=1.0);
            ch |= slider(ui, "Outline", &mut s.stroke, 0.0..=0.5);
            ui.small("Page targets take effect when you rebuild. Names and short phrases may stay together.");
            ch |= drag(ui, "Words per page", &mut s.max_words, 1..=12, 0.1, "");
            ch |= drag(ui, "Line length", &mut s.max_chars, 6..=60, 0.2, "");
            ch
        });
        if ch {
            ops.push(set("/captions", json!(s)));
        }
    });
    finish_form(ui, ops)
}

fn spot_label(spot: Spot) -> &'static str {
    match spot {
        Spot::Upper => "Upper",
        Spot::Middle => "Middle",
        Spot::Lower => "Lower",
    }
}

fn position_label(y: f32) -> &'static str {
    [Spot::Upper, Spot::Middle, Spot::Lower]
        .into_iter()
        .find(|s| (Placement::Named(*s).fraction() - y).abs() < 0.001)
        .map_or("Custom", spot_label)
}

fn caption_position_status<'a>(
    ui: &mut Ui,
    style: &CaptionStyle,
    placements: impl Iterator<Item = &'a CaptionPlacement>,
) {
    let mut drawn = None;
    let (mut pages, mut smaller, mut moved, mut hidden) = (0, 0, 0, 0);
    for page in placements {
        pages += 1;
        smaller += usize::from(page.smaller(style));
        if page.face == FaceFit::Hidden {
            hidden += 1;
            continue;
        }
        moved += usize::from(page.slot != Slot::Requested);
        drawn.get_or_insert(match page.slot {
            Slot::Upper => "Upper",
            Slot::Lower => "Lower",
            Slot::Requested if page.clamped && page.requested < 0.5 => "Upper",
            Slot::Requested if page.clamped => "Lower",
            Slot::Requested if style.mode == CaptionMode::Subtitle && style.position == 0.70 => {
                "Lower"
            }
            Slot::Requested => position_label(page.requested),
        });
    }
    let requested = position_label(style.position);
    ui.label(format!("Position: {requested}"));
    if let Some(drawn) = drawn {
        if drawn != requested {
            ui.weak(format!("Shown at: {drawn}"));
        }
    } else if hidden > 0 {
        ui.label("No captions are visible.");
    }
    if smaller > 0 {
        ui.weak(format!(
            "Smaller in {smaller} of {pages} pages so the words fit."
        ));
    }
    if moved > 0 {
        ui.weak(format!(
            "Moved in {moved} of {pages} pages to avoid faces or text."
        ));
    }
    if hidden > 0 {
        let noun = if hidden == 1 { "page" } else { "pages" };
        ui.colored_label(
            WARN,
            format!("{hidden} {noun} hidden to stay off the face or avoid other text."),
        );
    }
}

fn caption_position(ui: &mut Ui, project: &Project, y: &mut f32, graphics: &mut Graphics) -> bool {
    caption_position_status(
        ui,
        &project.captions,
        graphics.caption_placements_iter(project),
    );
    ui.horizontal_wrapped(|ui| {
        let mut changed = false;
        for spot in [Spot::Upper, Spot::Middle, Spot::Lower] {
            let target = Placement::Named(spot).fraction();
            let selected = (*y - target).abs() < 0.001;
            if ui.selectable_label(selected, spot_label(spot)).clicked() && !selected {
                *y = target;
                changed = true;
            }
        }
        changed
    })
    .inner
}

/// Color adjustments under Styles.
pub(crate) fn adjust(ui: &mut Ui, project: &Project) -> Vec<Op> {
    let mut ops = Vec::new();
    ui.push_id("inspector_adjust", |ui| {
        ui.heading("Adjust");
        let mut look = project.look.clone();
        ui.label("Preset");
        let mut ch = combo(
            ui,
            "look",
            &mut look.preset,
            LOOKS.iter().copied(),
            look_label,
        );
        ch |= slider(ui, "Brightness", &mut look.brightness, -1.0..=1.0);
        ch |= slider(ui, "Contrast", &mut look.contrast, -1.0..=1.0);
        ch |= slider(ui, "Saturation", &mut look.saturation, -1.0..=1.0);
        ch |= slider(
            ui,
            "Temperature (cool to warm)",
            &mut look.temperature,
            -1.0..=1.0,
        );
        ch |= slider(ui, "Vignette", &mut look.vignette, 0.0..=1.0);
        if ui.small_button("Reset look").clicked() && look != Look::default() {
            look = Look::default();
            ch = true;
        }
        if ch {
            ops.push(set("/look", json!(look)));
        }
    });
    finish_form(ui, ops)
}

/// Final audio mix.
pub(crate) fn audio(ui: &mut Ui, project: &Project) -> Vec<Op> {
    let mut ops = Vec::new();
    ui.push_id("inspector_audio", |ui| {
        ui.heading("Audio mix");
        let mut mix = project.audio.clone();
        let mut ch = ui
            .checkbox(&mut mix.voice_cleanup, "Clean up voice")
            .on_hover_text("Cuts rumble and hiss.")
            .changed();
        let mut lower = mix.duck_db > 0.0;
        if ui
            .checkbox(&mut lower, "Lower music under speech")
            .changed()
        {
            mix.duck_db = if lower { 12.0 } else { 0.0 };
            ch = true;
        }
        ch |= section(ui, "Advanced", false, |ui| {
            let mut ch = drag(
                ui,
                "Loudness target",
                &mut mix.target_lufs,
                -30.0..=-6.0,
                0.1,
                " LUFS",
            );
            ch |= drag(
                ui,
                "True-peak ceiling",
                &mut mix.true_peak_db,
                -9.0..=0.0,
                0.05,
                " dBTP",
            );
            ch |= drag(
                ui,
                "How much to lower music",
                &mut mix.duck_db,
                0.0..=30.0,
                0.1,
                " dB",
            );
            ch
        });
        if ch {
            ops.push(set("/audio", json!(mix)));
        }
    });
    finish_form(ui, ops)
}

// ---------- project settings ----------

fn project_inspector(ui: &mut Ui, project: &Project, ops: &mut Vec<Op>) {
    ui.heading("Project");
    ui.weak(format!(
        "{:.1} s, {} tracks, {} files",
        project.duration(),
        project.tracks.len(),
        project.assets.len()
    ));
    let mut name = project.name.clone();
    ui.label("Name");
    if draft_widget(ui, &mut name, |ui, name| {
        ui.add(TextEdit::singleline(name).desired_width(f32::INFINITY))
    }) {
        ops.push(set("/name", json!(name)));
    }

    ui.weak("Names this edit. It does not re-cut the video.");
    let mut kind = project.kind;
    if pick(
        ui,
        "kind",
        "Video kind",
        &mut kind,
        VideoKind::ALL,
        VideoKind::label,
    ) {
        ops.push(set("/kind", json!(kind)));
    }

    ui.add_space(8.0);
    ui.separator();
    ui.strong("Shape");
    let mut canvas = project.canvas.clone();
    let mut ch = false;
    ui.horizontal_wrapped(|ui| {
        for name in ["9:16", "16:9", "4:5", "1:1"] {
            let Some(preset) = Canvas::from_aspect(name) else {
                continue;
            };
            let same = (preset.width, preset.height) == (canvas.width, canvas.height);
            if ui.selectable_label(same, name).clicked() && !same {
                canvas.width = preset.width;
                canvas.height = preset.height;
                ch = true;
            }
        }
    });
    ch |= color(ui, "Background", &mut canvas.background);
    ch |= section(ui, "Advanced", false, |ui| {
        let mut ch = false;
        if drag(ui, "Width", &mut canvas.width, 16..=8192, 2.0, " px") {
            canvas.width &= !1;
            ch = true;
        }
        if drag(ui, "Height", &mut canvas.height, 16..=8192, 2.0, " px") {
            canvas.height &= !1;
            ch = true;
        }
        ch |= drag(ui, "Frame rate", &mut canvas.fps, 1.0..=120.0, 0.1, " fps");
        ch
    });
    if ch {
        ops.push(set("/canvas", json!(canvas)));
    }
}

// ---------- items ----------

fn item_inspector(
    ui: &mut Ui,
    project: &Project,
    track: &Track,
    item: &Item,
    dir: &Path,
    playhead: f64,
    thumbnail: impl FnOnce(&Ui, egui::Rect, &Asset) -> bool,
) -> Option<Op> {
    let name = match &item.body {
        ItemBody::Clip(c) => asset_name(project, &c.asset).unwrap_or("Missing file".into()),
        ItemBody::Text(_) => "Text".into(),
        ItemBody::Caption(_) => "Caption".into(),
        ItemBody::Shape(_) => "Shape".into(),
        ItemBody::Adjust(_) => "Adjustment".into(),
    };
    let heading = ui.add(egui::Label::new(egui::RichText::new(name.as_ref()).heading()).truncate());
    if let Some(clip) = item.clip() {
        heading.on_hover_text(format!(
            "{name}\nClip ID: {}\nFile ID: {}",
            item.id, clip.asset
        ));
    } else {
        heading.on_hover_text(&item.id);
    }
    let fps = project.canvas.fps;
    ui.weak(format!(
        "{}: {} to {}",
        track.name,
        crate::timeline::fine_clock(item.start),
        crate::timeline::fine_clock(item.end())
    ));
    let mut edited = item.clone();
    let mut changed = match &mut edited.body {
        ItemBody::Clip(c) => clip_fields(ui, project, item, track, c, thumbnail),
        ItemBody::Text(t) => {
            let edit = ui.data_mut(|data| data.remove_temp::<String>(Id::unique(EDIT_WORDS)));
            let edit = edit.is_some_and(|id| id == item.id);
            with_typography(project, dir, |fonts| {
                text_fields(ui, t, edit, &fonts.families, project.canvas.height as f32)
            })
        }
        ItemBody::Caption(c) => caption_fields(ui, item.duration, c),
        ItemBody::Shape(shape) => shape_fields(ui, shape, project.canvas.height as f32),
        ItemBody::Adjust(_) => false,
    };
    let adjust = matches!(item.body, ItemBody::Adjust(_));
    let mega = matches!(&item.body, ItemBody::Text(text) if text.preset == TextPreset::Mega);
    let overlay = track.kind == TrackKind::Overlay;
    if overlay || track.kind == TrackKind::Text {
        changed |= motion_fields(ui, item, &mut edited.motion, playhead, fps, adjust);
    }
    if overlay && !mega {
        changed |= effects_fields(ui, &mut edited.effects);
        if !adjust {
            changed |= blend_field(ui, &mut edited.blend);
        }
    }
    if changed {
        patch_op(item, &edited)
    } else {
        None
    }
}

fn key_time(key: &Key, duration: f64) -> f64 {
    if key.t < 0.0 { duration + key.t } else { key.t }
}

fn key_at_playhead(motion: Option<&Motion>, item: &Item, playhead: f64, fps: f64) -> Option<usize> {
    let frame = (playhead * fps).round();
    motion?
        .keys
        .iter()
        .enumerate()
        .filter_map(|(index, key)| {
            let time = item.start + key_time(key, item.duration);
            ((time * fps).round() == frame).then_some((index, (time - playhead).abs()))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

fn insert_key(item: &Item, motion: &mut Motion, t: f64) -> usize {
    let pose = pose_at(item, t);
    let index = motion
        .keys
        .partition_point(|key| key_time(key, item.duration) < t);
    motion.keys.insert(
        index,
        Key {
            t,
            x: pose.x,
            y: pose.y,
            scale: pose.scale,
            scale_x: pose.scale_x,
            rotate: pose.rotate,
            opacity: pose.opacity,
            reveal: pose.reveal,
            ease: Ease::Linear,
        },
    );
    index
}

fn motion_fields(
    ui: &mut Ui,
    item: &Item,
    motion: &mut Option<Motion>,
    playhead: f64,
    fps: f64,
    opacity_only: bool,
) -> bool {
    section(ui, "Motion keys", false, |ui| {
        let key_here = key_at_playhead(motion.as_ref(), item, playhead, fps);
        let inside = (item.start..=item.end()).contains(&playhead);
        let mut added = None;
        if let Some(index) = key_here {
            if ui.button("Remove key at playhead").clicked() {
                if let Some(keys) = motion.as_mut().map(|motion| &mut motion.keys) {
                    keys.remove(index);
                    if keys.is_empty() {
                        *motion = None;
                    }
                }
                return true;
            }
        } else if ui
            .add_enabled(
                inside && motion.as_ref().is_none_or(|motion| motion.keys.len() < 64),
                egui::Button::new("Add key at playhead"),
            )
            .on_disabled_hover_text(if inside {
                "An item can have up to 64 keys."
            } else {
                "Move the playhead onto this item to add a key."
            })
            .clicked()
        {
            let t = (playhead - item.start).clamp(0.0, item.duration);
            added = Some(insert_key(
                item,
                motion.get_or_insert_with(Motion::default),
                t,
            ));
        }
        let Some(motion) = motion else { return false };
        let mut changed = added.is_some();
        let mut sort = false;
        let len = motion.keys.len();
        for index in 0..len {
            let mut key = motion.keys[index];
            let previous = key;
            let title = crate::timeline::fine_clock(item.start + key_time(&key, item.duration));
            ui.push_id(index, |ui| {
                let mut header = egui::CollapsingHeader::new(title)
                    .id_salt("motion-key")
                    .default_open(len == 1 || key_here == Some(index));
                if added == Some(index) {
                    header = header.open(Some(true));
                }
                header.show(ui, |ui| {
                    key_fields(ui, &mut key, item.duration, opacity_only)
                });
            });
            if key.t != previous.t {
                let t = key_time(&key, item.duration);
                if motion
                    .keys
                    .iter()
                    .enumerate()
                    .any(|(i, other)| i != index && key_time(other, item.duration) == t)
                {
                    ui.weak("Another key is already at that time.");
                    key.t = previous.t;
                } else {
                    sort = true;
                }
            }
            changed |= key != previous;
            motion.keys[index] = key;
        }
        if sort {
            motion
                .keys
                .sort_by(|a, b| key_time(a, item.duration).total_cmp(&key_time(b, item.duration)));
        }
        changed
    })
}

fn key_fields(ui: &mut Ui, key: &mut Key, duration: f64, opacity_only: bool) {
    drag(
        ui,
        "Time (negative counts from end)",
        &mut key.t,
        -duration..=duration,
        0.01,
        " s",
    );
    if !opacity_only {
        drag(ui, "Horizontal offset", &mut key.x, -4.0..=4.0, 0.005, "");
        drag(ui, "Vertical offset", &mut key.y, -4.0..=4.0, 0.005, "");
        drag(ui, "Scale", &mut key.scale, 0.001..=16.0, 0.01, "x");
        drag(ui, "Width scale", &mut key.scale_x, 0.001..=16.0, 0.01, "x");
        drag(ui, "Rotation", &mut key.rotate, -3600.0..=3600.0, 0.5, "°");
        slider(ui, "Reveal", &mut key.reveal, 0.0..=1.0);
    }
    slider(ui, "Opacity", &mut key.opacity, 0.0..=1.0);
    pick(
        ui,
        "ease",
        "Ease into key",
        &mut key.ease,
        &[
            Ease::Linear,
            Ease::In,
            Ease::Out,
            Ease::InOut,
            Ease::Back,
            Ease::Expo,
            Ease::Step,
        ],
        |ease| match ease {
            Ease::Linear => "Linear",
            Ease::In => "Ease in",
            Ease::Out => "Ease out",
            Ease::InOut => "Ease in and out",
            Ease::Back => "Overshoot",
            Ease::Expo => "Exponential",
            Ease::Step => "Hold",
        },
    );
}

fn effect_with_defaults(fx: Fx) -> Effect {
    let mut effect = Effect {
        fx,
        amount: 1.0,
        size: 0.0,
        speed: 0.0,
        color: None,
        seed: 0,
    };
    for param in fx.params() {
        match (param.field, param.default) {
            (ParamField::Amount, ParamValue::Number(value)) => effect.amount = value as f32,
            (ParamField::Size, ParamValue::Number(value)) => effect.size = value as f32,
            (ParamField::Speed, ParamValue::Number(value)) => effect.speed = value as f32,
            (ParamField::Seed, ParamValue::Number(value)) => effect.seed = value as u32,
            (ParamField::Color, ParamValue::Color(value)) => effect.color = value,
            _ => unreachable!("effect parameter type must match its field"),
        }
    }
    effect
}

fn effects_fields(ui: &mut Ui, effects: &mut Vec<Effect>) -> bool {
    section(ui, "Effects", false, |ui| {
        let mut changed = false;
        let mut remove = None;
        for (index, effect) in effects.iter_mut().enumerate() {
            ui.push_id(index, |ui| {
                changed |= section(ui, effect.fx.label(), true, |ui| {
                    let mut edit = false;
                    for param in effect.fx.params() {
                        edit |= effect_field(ui, effect, param);
                    }
                    if ui.small_button("Remove effect").clicked() {
                        remove = Some(index);
                    }
                    edit
                });
            });
        }
        if let Some(index) = remove {
            effects.remove(index);
            changed = true;
        }
        ui.add_enabled_ui(effects.len() < 8, |ui| {
            ui.menu_button("Add effect", |ui| {
                for &fx in Fx::ALL {
                    if ui.button(fx.label()).clicked() {
                        effects.push(effect_with_defaults(fx));
                        changed = true;
                        ui.close();
                    }
                }
            });
        })
        .response
        .on_disabled_hover_text("An item can have up to eight effects.");
        changed
    })
}

fn effect_field(ui: &mut Ui, effect: &mut Effect, param: &Param) -> bool {
    let Param {
        field,
        label,
        range,
        default,
    } = *param;
    if let (ParamField::Color, ParamValue::Color(initial)) = (field, default) {
        return optional(
            ui,
            label,
            &mut effect.color,
            initial.unwrap_or(Color::WHITE),
            color_button,
        );
    }
    let (min, max) = range.expect("numeric effect parameter has a range");
    let value = match field {
        ParamField::Amount => &mut effect.amount,
        ParamField::Size => &mut effect.size,
        ParamField::Speed => &mut effect.speed,
        ParamField::Seed => {
            return slider_field(ui, label, &mut effect.seed, 100.0, |v| {
                Slider::new(v, min as u32..=max as u32)
            });
        }
        ParamField::Color => unreachable!("color effect parameter has a color default"),
    };
    slider(ui, label, value, min as f32..=max as f32)
}

fn blend_field(ui: &mut Ui, blend: &mut Blend) -> bool {
    section(ui, "Blend", false, |ui| {
        pick(
            ui,
            "blend",
            "Mode",
            blend,
            &[
                Blend::Normal,
                Blend::Multiply,
                Blend::Screen,
                Blend::Add,
                Blend::Overlay,
            ],
            |blend| match blend {
                Blend::Normal => "Normal",
                Blend::Multiply => "Multiply",
                Blend::Screen => "Screen",
                Blend::Add => "Add",
                Blend::Overlay => "Overlay",
            },
        )
    })
}

fn shape_fields(ui: &mut Ui, shape: &mut Shape, height: f32) -> bool {
    section(ui, "Shape", true, |ui| {
        let mut changed = pick(
            ui,
            "shape-kind",
            "Kind",
            &mut shape.kind,
            &[ShapeKind::Rect, ShapeKind::Ellipse, ShapeKind::Line],
            |kind| match kind {
                ShapeKind::Rect => "Rectangle",
                ShapeKind::Ellipse => "Ellipse",
                ShapeKind::Line => "Line",
            },
        );
        let mut fill_mode = match shape.fill {
            None => "None",
            Some(Fill::Color(_)) => "Solid",
            Some(Fill::Gradient { radial: false, .. }) => "Linear gradient",
            Some(Fill::Gradient { radial: true, .. }) => "Radial gradient",
        };
        if pick(
            ui,
            "fill",
            "Fill",
            &mut fill_mode,
            &["None", "Solid", "Linear gradient", "Radial gradient"],
            |mode| mode,
        ) {
            let (from, to, angle) = match shape.fill {
                None => (Color::WHITE, Color::BLACK, 0.0),
                Some(Fill::Color(from)) => (from, Color::BLACK, 0.0),
                Some(Fill::Gradient {
                    from, to, angle, ..
                }) => (from, to, angle),
            };
            shape.fill = match fill_mode {
                "None" => None,
                "Solid" => Some(Fill::Color(from)),
                _ => Some(Fill::Gradient {
                    from,
                    to,
                    angle,
                    radial: fill_mode == "Radial gradient",
                }),
            };
            changed = true;
        }
        match &mut shape.fill {
            Some(Fill::Color(fill)) => changed |= color(ui, "Fill color", fill),
            Some(Fill::Gradient {
                from,
                to,
                angle,
                radial,
            }) => {
                changed |= color(ui, "Start color", from);
                changed |= color(ui, "End color", to);
                if !*radial {
                    changed |= drag(ui, "Angle", angle, -360.0..=360.0, 0.5, "°");
                }
            }
            None => {}
        }
        changed |= optional(
            ui,
            "Stroke",
            &mut shape.stroke,
            Stroke {
                color: Color::WHITE,
                width: 0.003,
            },
            |ui, stroke| color_button(ui, &mut stroke.color),
        );
        if let Some(stroke) = &mut shape.stroke {
            changed |= size_slider(ui, "Stroke width", &mut stroke.width, 0.0..=0.5, height);
        }
        if shape.kind == ShapeKind::Rect {
            changed |= size_slider(ui, "Corner radius", &mut shape.radius, 0.0..=1.0, height);
        }
        changed
    })
}

fn asset_name<'a>(project: &'a Project, id: &str) -> Option<std::borrow::Cow<'a, str>> {
    project
        .asset(id)?
        .path
        .file_name()
        .map(|name| name.to_string_lossy())
}

fn clip_fields(
    ui: &mut Ui,
    project: &Project,
    item: &Item,
    track: &Track,
    c: &mut Clip,
    thumbnail: impl FnOnce(&Ui, egui::Rect, &Asset) -> bool,
) -> bool {
    let kind = track.kind;
    let dur = item.duration;
    let asset = project.asset(&c.asset);
    let src_max = asset
        .map(|a| a.duration)
        .filter(|d| *d > 0.0)
        .unwrap_or(1e6);
    let visual = kind.is_visual() && asset.is_some_and(|a| a.kind != AssetKind::Audio);
    let sound = asset
        .is_some_and(|a| a.kind == AssetKind::Audio || (a.kind == AssetKind::Video && a.has_audio));
    let mut ch = false;
    if visual && let Some(asset) = asset {
        ch |= camera::controls(ui, project, track, item, c, asset, thumbnail);
    }
    if sound {
        ch |= section(ui, "Audio", true, |ui| {
            let mut ch = slider(ui, "Volume", &mut c.volume, 0.0..=2.0);
            ch |= ui.checkbox(&mut c.muted, "Mute").changed();
            if kind == TrackKind::Audio {
                ch |= ui
                    .checkbox(&mut c.duck, "Lower while someone speaks")
                    .changed();
                ch |= drag(ui, "Fade in", &mut c.fade_in, 0.0..=dur, 0.02, " s");
                ch |= drag(ui, "Fade out", &mut c.fade_out, 0.0..=dur, 0.02, " s");
            }
            ch
        });
    }
    if asset.is_some_and(|a| a.kind != AssetKind::Image) {
        ch |= section(ui, "Timing", true, |ui| {
            ui.weak(format!(
                "Source: {} to {}",
                crate::timeline::fine_clock(c.src_in),
                crate::timeline::fine_clock(c.src_out(dur)),
            ));
            let mut ch = drag(ui, "Source start", &mut c.src_in, 0.0..=src_max, 0.02, " s");
            ch |= drag(ui, "Speed", &mut c.speed, 0.1..=16.0, 0.01, "x");
            ch
        });
    }
    if !visual {
        return ch;
    }
    let height = project.canvas.height as f32;
    ch |= section(ui, "Picture", true, |ui| {
        let mut ch = slider(ui, "Opacity", &mut c.opacity, 0.0..=1.0);
        ch |= optional(ui, "Subject focus", &mut c.focus, Point::CENTER, point);
        ch
    });
    ch |= section(ui, "Color and effects", true, |ui| {
        let mut look = c.grade.as_ref().map(|grade| grade.look);
        ui.label("Look");
        let mut ch = combo(
            ui,
            "grade",
            &mut look,
            std::iter::once(None).chain(TreatLook::ALL.iter().copied().map(Some)),
            |look| look.map_or("None", TreatLook::label),
        );
        if ch {
            match look {
                Some(look) => c.grade.get_or_insert_with(Treatment::default).look = look,
                None => c.grade = None,
            }
        }
        if let Some(grade) = &mut c.grade {
            ch |= slider(ui, "Halftone", &mut grade.halftone, 0.0..=1.0);
            ch |= slider(ui, "Vignette", &mut grade.vignette, 0.0..=1.0);
            ch |= size_slider(ui, "Pixel size", &mut grade.pixelate, 0.0..=0.08, height);
            ch |= optional(
                ui,
                "Recolor",
                &mut grade.recolor,
                Recolor {
                    from: 0.0,
                    to: 30.0,
                    target: 120.0,
                },
                |_, _| false,
            );
            if let Some(recolor) = &mut grade.recolor {
                ch |= slider(ui, "From (degrees)", &mut recolor.from, 0.0..=360.0);
                ch |= slider(ui, "To (degrees)", &mut recolor.to, 0.0..=360.0);
                ch |= slider(ui, "Target (degrees)", &mut recolor.target, 0.0..=360.0);
            }
        }
        ch
    });
    if c.mask.is_some() {
        ch |= section(ui, "Mask", true, |ui| {
            let Some(mask) = &mut c.mask else {
                return false;
            };
            ui.label(asset_name(project, &mask.asset).unwrap_or("Missing mask file".into()))
                .on_hover_text(&mask.asset);
            let mut ch = size_slider(ui, "Outline", &mut mask.outline, 0.0..=0.05, height);
            if ui.button("Remove mask").clicked() {
                c.mask = None;
                ch = true;
            }
            ch
        });
    }
    ch |= section(ui, "Zooms", true, |ui| {
        let mut ch = false;
        let mut remove = None;
        for (i, z) in c.zooms.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    ui.strong(format!("Zoom {}", i + 1));
                    if ui.small_button("Remove").clicked() {
                        remove = Some(i);
                    }
                });
                ch |= drag(ui, "Starts at", &mut z.at, 0.0..=dur, 0.02, " s");
                ch |= drag(
                    ui,
                    "Length",
                    &mut z.duration,
                    0.05..=dur.max(0.05),
                    0.02,
                    " s",
                );
                ch |= drag(ui, "Scale", &mut z.scale, 1.0..=4.0, 0.01, "x");
                ch |= drag(ui, "Ease in and out", &mut z.ease, 0.0..=dur, 0.02, " s");
                ch |= optional(ui, "Own focus", &mut z.focus, Point::CENTER, point);
            });
        }
        if let Some(i) = remove {
            c.zooms.remove(i);
            ch = true;
        }
        if ui.button("Add zoom").clicked() {
            c.zooms.push(Zoom {
                at: 0.0,
                duration: dur.min(1.0),
                scale: 1.12,
                focus: None,
                ease: 0.0,
            });
            ch = true;
        }
        ch
    });
    ch |= section(ui, "Fades", false, |ui| {
        drag(ui, "Fade in", &mut c.fade_in, 0.0..=dur, 0.02, " s")
            | drag(ui, "Fade out", &mut c.fade_out, 0.0..=dur, 0.02, " s")
    });
    ch |= section(ui, "Frame (picture in picture)", false, |ui| {
        let default = Rect {
            x: 0.55,
            y: 0.55,
            w: 0.4,
            h: 0.4,
        };
        let default = clear_frame(project, item, default);
        let mut ch = optional(ui, "Place in a frame", &mut c.frame, default, rect);
        if let Some(frame) = c.frame {
            let frame_width = frame.w * project.canvas.width as f32;
            ch |= scaled_size_slider(
                ui,
                "Corner radius",
                &mut c.radius,
                0.0..=0.5,
                frame_width,
                height,
            );
        }
        ch
    });
    ch
}

fn transition_default(kind: TransitionKind, fps: f64, duration: f64) -> f64 {
    let seconds = match kind {
        TransitionKind::Crossfade | TransitionKind::Dip => 0.5,
        TransitionKind::Flash => 1.0 / fps,
        TransitionKind::Negative | TransitionKind::Glitch | TransitionKind::Whip => 4.0 / fps,
        TransitionKind::Tiles | TransitionKind::Focus => 9.0 / fps,
        TransitionKind::Pixelate => 0.4,
    };
    seconds.min(duration)
}

/// `edit` puts the cursor in the words.
fn text_fields(ui: &mut Ui, t: &mut Text, edit: bool, families: &[String], height: f32) -> bool {
    ui.label("Content");
    let mut ch = draft_widget(ui, &mut t.text, |ui, text| {
        let words = ui.add(
            TextEdit::multiline(text)
                .desired_rows(3)
                .desired_width(f32::INFINITY)
                .hint_text("Put *asterisks* around words to use the accent color"),
        );
        if edit {
            words.request_focus();
            words.scroll_to_me(None);
        }
        words
    });
    ch |= pick(
        ui,
        "preset",
        "Preset",
        &mut t.preset,
        TextPreset::ALL,
        TextPreset::label,
    );
    ch |= section(ui, "Style overrides", true, |ui| {
        let s = &mut t.style;
        let mut ch = false;
        ui.weak("Unchecked fields use the preset.");
        ch |= optional(
            ui,
            "Font",
            &mut s.font,
            "Montserrat".to_string(),
            |ui, f| font_menu(ui, f, families),
        );
        ch |= optional(ui, "Size", &mut s.size, 0.05, |ui, v| {
            size_slider(ui, "", v, 0.005..=0.5, height)
        });
        ch |= optional(ui, "Text color", &mut s.color, Color::WHITE, color_button);
        ch |= optional(
            ui,
            "Accent color",
            &mut s.accent,
            Color::YELLOW,
            color_button,
        );
        ch |= optional(
            ui,
            "Background color",
            &mut s.background,
            Color::BLACK.with_alpha(160),
            color_button,
        );
        ch |= optional(ui, "Outline", &mut s.stroke, 0.1, |ui, v| {
            dv(ui, v, 0.0..=1.0, 0.005, "")
        });
        ch |= optional(ui, "Uppercase", &mut s.uppercase, true, |ui, v| {
            ui.checkbox(v, "on").changed()
        });
        ch |= optional(ui, "Align", &mut s.align, Align::Center, |ui, a| {
            combo(
                ui,
                "align",
                a,
                [Align::Left, Align::Center, Align::Right],
                |a| match a {
                    Align::Left => "Left",
                    Align::Center => "Center",
                    Align::Right => "Right",
                },
            )
        });
        if ui.small_button("Reset all overrides").clicked() && *s != TextStyle::default() {
            *s = TextStyle::default();
            ch = true;
        }
        ch
    });
    ch |= section(ui, "Position and animation", true, |ui| {
        let mut ch = optional(ui, "Own position", &mut t.position, Point::CENTER, point);
        if t.position.is_none() {
            ui.weak("Using the preset's place inside the safe area.");
        }
        ch |= pick(
            ui,
            "anim_in",
            "Animate in",
            &mut t.anim_in,
            Anim::ALL,
            Anim::label,
        );
        ch |= pick(
            ui,
            "anim_out",
            "Animate out",
            &mut t.anim_out,
            Anim::ALL,
            Anim::label,
        );
        ch
    });
    ch
}

const EDIT_WORDS: &str = "edit-words";

/// Puts the cursor in the words of title `id` when the Inspector next shows it.
pub(crate) fn edit_words(ctx: &egui::Context, id: &str) {
    ctx.data_mut(|data| data.insert_temp(Id::unique(EDIT_WORDS), id.to_owned()));
}

/// Where a title is drawn, as its `position`. See [`Graphics::text_position`].
pub(crate) fn text_position(
    project: &Project,
    dir: &Path,
    item: &Item,
    [width, height]: [u32; 2],
) -> Option<Point> {
    with_typography(project, dir, |fonts| {
        fonts
            .graphics
            .text_position(&project.canvas, item, (width, height))
    })
}

pub(crate) fn request_play(ctx: &egui::Context, at: f64) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::unique("play-this-part"), at));
}

pub(crate) fn take_play(ctx: &egui::Context) -> Option<f64> {
    ctx.data_mut(|data| data.remove_temp(egui::Id::unique("play-this-part")))
}

fn caption_line(words: &[Word]) -> String {
    words
        .iter()
        .map(|word| word.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

fn apply_caption_line(words: &mut Vec<Word>, line: &str, duration: f64) {
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.is_empty() {
        return;
    }
    if parts.len() == words.len() {
        for (word, text) in words.iter_mut().zip(parts) {
            word.text = text.to_string();
        }
        return;
    }
    let step = (duration / parts.len() as f64).max(0.01);
    let old = std::mem::take(words);
    for (i, text) in parts.iter().enumerate() {
        let emphasis = old.iter().any(|word| word.text == *text && word.emphasis);
        let start = i as f64 * step;
        words.push(Word {
            text: (*text).to_string(),
            start,
            end: (start + step).min(duration.max(start + 0.01)),
            emphasis,
        });
    }
}

fn review_play_at(note: &str) -> Option<f64> {
    let note = note.to_ascii_lowercase();
    let bytes = note.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let end = end_of_number(&note, i);
            if looks_like_time(&note, i) && !is_source_time(&note[i..]) {
                if let Ok(at) = note[i..end].parse::<f64>() {
                    if at.is_finite() {
                        return Some(at);
                    }
                }
            }
            i = end;
            continue;
        }
        i += 1;
    }
    None
}

fn end_of_number(text: &str, start: usize) -> usize {
    let bytes = text.as_bytes();
    let mut i = start;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'.' {
        let frac = i + 1;
        if frac < bytes.len() && bytes[frac].is_ascii_digit() {
            i = frac + 1;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
        }
    }
    i
}

fn looks_like_time(note: &str, start: usize) -> bool {
    let before = note[..start].trim_end();
    let after = note[end_of_number(note, start)..].trim_start();
    (before.ends_with("timeline") || before.ends_with("at"))
        && (after.starts_with('s') || after.starts_with('-'))
}

fn is_source_time(from_number: &str) -> bool {
    let rest = skip_number(from_number).trim_start();
    let rest = if let Some(rest) = rest.strip_prefix('-') {
        skip_number(rest.trim_start())
    } else {
        rest
    };
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('s').unwrap_or(rest);
    rest.trim_start().starts_with("of the source")
}

fn skip_number(text: &str) -> &str {
    &text[end_of_number(text, 0)..]
}
fn caption_fields(ui: &mut Ui, dur: f64, c: &mut Caption) -> bool {
    ui.label("Caption");
    let mut line = caption_line(&c.words);
    let mut ch = draft_widget(ui, &mut line, |ui, line| {
        ui.add(
            TextEdit::singleline(line)
                .desired_width(f32::INFINITY)
                .hint_text("The words in this caption"),
        )
    });
    if ch {
        apply_caption_line(&mut c.words, &line, dur);
    }
    ch |= section(ui, "Word timing", false, |ui| {
        ui.weak("Times are relative to the start of this caption.");
        let mut ch = false;
        for (i, w) in c.words.iter_mut().enumerate() {
            ui.push_id(i, |ui| {
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("{}.", i + 1));
                    ch |= draft_widget(ui, &mut w.text, |ui, text| {
                        ui.add(TextEdit::singleline(text).desired_width(90.0))
                    });
                    ch |= ui.checkbox(&mut w.emphasis, "Emphasis").changed();
                });
                ch |= drag(ui, "Start", &mut w.start, 0.0..=dur, 0.01, " s");
                ch |= drag(ui, "End", &mut w.end, 0.0..=dur, 0.01, " s");
            });
        }
        ch
    });
    ch
}

// ---------- ops ----------

fn set(path: &str, value: Value) -> Op {
    Op::Set {
        path: path.into(),
        value,
    }
}

/// Merge patch that turns `old` into `new`; None when they are equal.
fn patch_op(old: &Item, new: &Item) -> Option<Op> {
    let (o, n) = (
        serde_json::to_value(old).ok()?,
        serde_json::to_value(new).ok()?,
    );
    diff(&o, &n).map(|patch| Op::Patch {
        item: old.id.clone(),
        patch,
    })
}

/// RFC 7386 merge patch from `old` to `new`. Keys that vanish become explicit nulls, so a
/// cleared optional field or style override is really removed. Arrays are replaced whole.
fn diff(old: &Value, new: &Value) -> Option<Value> {
    if old == new {
        return None;
    }
    let (Value::Object(o), Value::Object(n)) = (old, new) else {
        return Some(new.clone());
    };
    let mut patch = Map::new();
    for (k, v) in n {
        match o.get(k) {
            Some(ov) => {
                if let Some(d) = diff(ov, v) {
                    patch.insert(k.clone(), d);
                }
            }
            None => {
                patch.insert(k.clone(), v.clone());
            }
        }
    }
    for k in o.keys().filter(|k| !n.contains_key(*k)) {
        patch.insert(k.clone(), Value::Null);
    }
    Some(Value::Object(patch))
}

#[derive(Clone, Copy)]
struct Signal {
    field: Id,
    holding: bool,
}

#[derive(Clone)]
struct PendingGesture {
    field: Id,
    seen_on: u64,
    ops: Vec<Op>,
}

#[derive(Clone, Default)]
struct Gestures {
    signal: Option<Signal>,
    pending: Option<PendingGesture>,
}

impl Gestures {
    fn finish_form(&mut self, pass: u64, ops: Vec<Op>) -> Vec<Op> {
        let Some(signal) = self.signal.take() else {
            return ops;
        };
        if self
            .pending
            .as_ref()
            .is_some_and(|p| p.field == signal.field)
        {
            self.pending = None;
        }
        if !signal.holding || ops.is_empty() {
            return ops;
        }
        self.pending
            .replace(PendingGesture {
                field: signal.field,
                seen_on: pass,
                ops,
            })
            .map_or_else(Vec::new, |p| p.ops)
    }
}

fn gestures<R>(ctx: &egui::Context, f: impl FnOnce(&mut Gestures) -> R) -> R {
    ctx.data_mut(|data| f(data.get_temp_mut_or_default(Id::new("inspector-gestures"))))
}

fn finish_form(ui: &Ui, ops: Vec<Op>) -> Vec<Op> {
    let pass = ui.ctx().cumulative_pass_nr();
    gestures(ui.ctx(), |g| g.finish_form(pass, ops))
}

/// A hidden field cannot return a focus-loss response. Finish its last draft anyway.
pub(crate) fn finish_frame(ctx: &egui::Context) -> Vec<Op> {
    let pass = ctx.cumulative_pass_nr();
    gestures(ctx, |g| {
        if g.pending.as_ref().is_some_and(|p| p.seen_on != pass) {
            g.pending.take().map_or_else(Vec::new, |p| p.ops)
        } else {
            Vec::new()
        }
    })
}

/// Finish a field before an app action that reads or replaces the document.
pub(crate) fn take_draft(ctx: &egui::Context) -> Vec<Op> {
    gestures(ctx, |g| g.pending.take().map_or_else(Vec::new, |p| p.ops))
}

fn draft_widget<T: Clone + PartialEq + Send + Sync + 'static>(
    ui: &mut Ui,
    value: &mut T,
    widget: impl FnOnce(&mut Ui, &mut T) -> Response,
) -> bool {
    draft_control(ui, value, |ui, draft| {
        let response = widget(ui, draft);
        response.is_pointer_button_down_on() || (response.has_focus() && !response.drag_stopped())
    })
}

fn draft_control<T: Clone + PartialEq + Send + Sync + 'static>(
    ui: &mut Ui,
    value: &mut T,
    widget: impl FnOnce(&mut Ui, &mut T) -> bool,
) -> bool {
    let field = ui.next_auto_id().with("inspector-draft");
    let pending = gestures(ui.ctx(), |g| {
        g.pending.as_ref().is_some_and(|p| p.field == field)
    });
    let previous = ui
        .data_mut(|data| data.remove_temp::<Option<T>>(field))
        .flatten();
    let mut draft = previous
        .filter(|_| pending)
        .unwrap_or_else(|| value.clone());
    let holding = widget(ui, &mut draft);
    let changed = draft != *value;
    if pending || (changed && holding) {
        gestures(ui.ctx(), |g| g.signal = Some(Signal { field, holding }));
    }
    if holding && changed {
        ui.data_mut(|data| data.insert_temp(field, Some(draft.clone())));
    }
    *value = draft;
    changed
}

// ---------- small field widgets; each returns true when the user changed the value ----------

fn section(ui: &mut Ui, title: &str, open: bool, body: impl FnOnce(&mut Ui) -> bool) -> bool {
    egui::CollapsingHeader::new(title)
        .default_open(open)
        .show(ui, body)
        .body_returned
        .unwrap_or(false)
}

/// A number box without a label.
fn dv<T: Numeric + Send + Sync>(
    ui: &mut Ui,
    v: &mut T,
    range: RangeInclusive<T>,
    speed: f64,
    suffix: &str,
) -> bool {
    draft_widget(ui, v, |ui, v| {
        ui.add(
            DragValue::new(v)
                .range(range)
                .clamp_existing_to_range(false)
                .speed(speed)
                .suffix(suffix),
        )
    })
}

/// Label and number box on one line that wraps when the panel is narrow.
fn drag<T: Numeric + Send + Sync>(
    ui: &mut Ui,
    label: &str,
    v: &mut T,
    range: RangeInclusive<T>,
    speed: f64,
    suffix: &str,
) -> bool {
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        dv(ui, v, range, speed, suffix)
    })
    .inner
}

/// Label above a slider that fills the panel width.
fn slider(ui: &mut Ui, label: &str, v: &mut f32, range: RangeInclusive<f32>) -> bool {
    slider_field(ui, label, v, 68.0, |v| Slider::new(v, range))
}

fn size_slider(
    ui: &mut Ui,
    label: &str,
    v: &mut f32,
    range: RangeInclusive<f32>,
    height: f32,
) -> bool {
    scaled_size_slider(ui, label, v, range, height, height)
}

fn scaled_size_slider(
    ui: &mut Ui,
    label: &str,
    v: &mut f32,
    range: RangeInclusive<f32>,
    pixels_per_unit: f32,
    height: f32,
) -> bool {
    let percent = f64::from(100.0 * pixels_per_unit / height);
    slider_field(ui, label, v, 126.0, |v| {
        Slider::new(v, range)
            .custom_formatter(move |value, _| {
                format!(
                    "{:.1}%, {:.0} px",
                    value * percent,
                    value * f64::from(pixels_per_unit)
                )
            })
            .custom_parser(move |input| {
                input
                    .split(',')
                    .next()?
                    .trim()
                    .trim_end_matches('%')
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|n| n.is_finite())
                    .map(|n| n / percent)
            })
    })
}

fn slider_field<T: Numeric + Send + Sync>(
    ui: &mut Ui,
    label: &str,
    value: &mut T,
    reserved: f32,
    slider: impl for<'v> FnOnce(&'v mut T) -> Slider<'v>,
) -> bool {
    let label = (!label.is_empty()).then(|| ui.label(label).id);
    let width = (ui.available_width() - reserved).clamp(40.0, 260.0);
    ui.scope(|ui| {
        ui.spacing_mut().slider_width = width;
        draft_widget(ui, value, |ui, v| {
            let response = ui.add(slider(v).clamping(egui::SliderClamping::Edits));
            if let Some(label) = label {
                response.labelled_by(label)
            } else {
                response
            }
        })
    })
    .inner
}

fn combo<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: &str,
    value: &mut T,
    options: impl IntoIterator<Item = T>,
    label: impl Fn(T) -> &'static str,
) -> bool {
    ComboBox::from_id_salt(id)
        .selected_text(label(*value))
        .show_ui(ui, |ui| {
            let mut changed = false;
            for v in options {
                changed |= ui.selectable_value(value, v, label(v)).changed();
            }
            changed
        })
        .inner
        .unwrap_or(false)
}

fn pick<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: &str,
    label: &str,
    value: &mut T,
    options: &[T],
    name: impl Fn(T) -> &'static str,
) -> bool {
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        combo(ui, id, value, options.iter().copied(), name)
    })
    .inner
}

fn color_button(ui: &mut Ui, c: &mut Color) -> bool {
    draft_control(ui, c, |ui, color| {
        let mut swatch = content_color(*color);
        if ui.color_edit_button_srgba(&mut swatch).changed() {
            let [r, g, b, a] = swatch.to_srgba_unmultiplied();
            *color = Color { r, g, b, a };
        }
        ui.input(|i| i.pointer.primary_down())
    })
}

fn color(ui: &mut Ui, label: &str, c: &mut Color) -> bool {
    ui.horizontal_wrapped(|ui| {
        ui.label(label);
        color_button(ui, c)
    })
    .inner
}

/// Checkbox that turns an optional value on (with `default`) or off (None); the editor shows
/// while it is on. Switching off removes the field from the item.
fn optional<T>(
    ui: &mut Ui,
    label: &str,
    opt: &mut Option<T>,
    default: T,
    edit: impl FnOnce(&mut Ui, &mut T) -> bool,
) -> bool {
    ui.horizontal_wrapped(|ui| {
        let mut on = opt.is_some();
        let mut changed = false;
        if ui.checkbox(&mut on, label).changed() {
            *opt = on.then_some(default);
            changed = true;
        }
        if let Some(v) = opt {
            changed |= edit(ui, v);
        }
        changed
    })
    .inner
}

fn coordinate(ui: &mut Ui, value: &mut f32, min: f32, prefix: &str) -> bool {
    draft_widget(ui, value, |ui, v| {
        ui.add(
            DragValue::new(v)
                .range(min..=1.0)
                .clamp_existing_to_range(false)
                .speed(0.005)
                .fixed_decimals(3)
                .prefix(prefix),
        )
    })
}

fn point(ui: &mut Ui, p: &mut Point) -> bool {
    coordinate(ui, &mut p.x, 0.0, "X ") | coordinate(ui, &mut p.y, 0.0, "Y ")
}

fn rect(ui: &mut Ui, r: &mut Rect) -> bool {
    coordinate(ui, &mut r.x, 0.0, "X ")
        | coordinate(ui, &mut r.y, 0.0, "Y ")
        | coordinate(ui, &mut r.w, 0.01, "Width ")
        | coordinate(ui, &mut r.h, 0.01, "Height ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use veecut_engine::ops;

    #[test]
    fn playhead_keys_reuse_current_pose_and_resolve_end_offsets() {
        let mut item = text_item();
        item.start = 3.0;
        let mut motion = Motion {
            keys: vec![
                Key::default(),
                Key {
                    t: -0.5,
                    x: 0.6,
                    opacity: 0.4,
                    ease: Ease::Linear,
                    ..Key::default()
                },
            ],
            ..Motion::default()
        };
        item.motion = Some(motion.clone());
        assert_eq!(key_at_playhead(Some(&motion), &item, 4.507, 30.0), Some(1));
        assert_eq!(key_at_playhead(Some(&motion), &item, 3.75, 30.0), None);

        assert_eq!(insert_key(&item, &mut motion, 0.75), 1);
        assert_eq!(motion.keys[1].x, 0.3);
        assert_eq!(motion.keys[1].opacity, 0.7);
        assert_eq!(motion.keys[2].t, -0.5);
        assert_eq!(key_at_playhead(Some(&motion), &item, 3.75, 30.0), Some(1));
    }

    #[test]
    fn every_effect_on_the_menu_uses_its_declared_defaults() {
        for &fx in Fx::ALL {
            let effect = effect_with_defaults(fx);
            assert_eq!(effect.fx, fx);
            for param in fx.params() {
                let actual = match param.field {
                    ParamField::Amount => ParamValue::Number(f64::from(effect.amount)),
                    ParamField::Size => ParamValue::Number(f64::from(effect.size)),
                    ParamField::Speed => ParamValue::Number(f64::from(effect.speed)),
                    ParamField::Seed => ParamValue::Number(f64::from(effect.seed)),
                    ParamField::Color => ParamValue::Color(effect.color),
                };
                match (actual, param.default) {
                    (ParamValue::Number(a), ParamValue::Number(b)) => {
                        let expected = if param.field == ParamField::Seed {
                            b
                        } else {
                            f64::from(b as f32)
                        };
                        assert_eq!(a, expected, "{}", param.label);
                    }
                    (a, b) => assert_eq!(a, b, "{}", param.label),
                }
            }
        }
    }

    #[test]
    fn shape_patch_switches_fill_kind_and_clears_optional_fields() {
        let old = Item::new(
            "shape",
            0.0,
            2.0,
            ItemBody::Shape(Shape {
                kind: ShapeKind::Rect,
                frame: None,
                fill: Some(Fill::Color(Color::WHITE)),
                stroke: Some(Stroke {
                    color: Color::BLACK,
                    width: 0.01,
                }),
                radius: 0.0,
            }),
        );
        let mut project = Project::new("t", VideoKind::default(), Canvas::vertical());
        let track = project
            .tracks
            .iter_mut()
            .find(|track| track.kind == TrackKind::Overlay)
            .unwrap();
        track.items.push(old.clone());
        let mut edited = old.clone();
        let ItemBody::Shape(shape) = &mut edited.body else {
            unreachable!()
        };
        shape.fill = Some(Fill::Gradient {
            from: Color::WHITE,
            to: Color::BLACK,
            angle: 45.0,
            radial: false,
        });
        shape.stroke = None;
        shape.radius = 0.15;
        ops::apply(&mut project, &patch_op(&old, &edited).unwrap()).unwrap();
        let (track, item) = project.find(&edited.id).unwrap();
        assert_eq!(project.tracks[track].items[item], edited);
    }

    #[test]
    fn caption_position_reports_moved_and_hidden_pages_separately() {
        let moved = CaptionPlacement {
            item: "moved".into(),
            start: 0.0,
            end: 1.0,
            requested: 0.25,
            bounds: Rect {
                x: 0.1,
                y: 0.75,
                w: 0.8,
                h: 0.1,
            },
            size: 0.045,
            slot: Slot::Lower,
            clamped: false,
            face: FaceFit::Moved,
            face_gaps: false,
        };
        let hidden = CaptionPlacement {
            item: "hidden".into(),
            start: 1.0,
            end: 2.0,
            face: FaceFit::Hidden,
            ..moved.clone()
        };
        let style = CaptionStyle {
            position: 0.25,
            ..CaptionStyle::default()
        };
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            caption_position_status(ui, &style, [&moved, &hidden].into_iter());
        });
        // Headless run: nothing uploads the font atlas, so drop its pending delta on purpose.
        output.textures_delta.clear();
        let labels: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect();
        assert_eq!(
            labels,
            [
                "Position: Upper",
                "Shown at: Lower",
                "Moved in 1 of 2 pages to avoid faces or text.",
                "1 page hidden to stay off the face or avoid other text.",
            ]
        );
    }

    #[test]
    fn caption_size_drag_emits_one_edit_on_release() {
        let mut project = Project::new("t", VideoKind::default(), Canvas::vertical());
        let ctx = egui::Context::default();
        let frame = |project: &Project, events| {
            let mut rect = egui::Rect::NOTHING;
            let mut edits = Vec::new();
            let output = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    let mut size = project.captions.size;
                    let changed = draft_widget(ui, &mut size, |ui, size| {
                        let response = ui.add(Slider::new(size, 0.01..=0.2).show_value(false));
                        rect = response.rect;
                        response
                    });
                    let staged = if changed {
                        let mut captions = project.captions.clone();
                        captions.size = size;
                        vec![set("/captions", json!(captions))]
                    } else {
                        Vec::new()
                    };
                    edits = finish_form(ui, staged);
                    assert!(finish_frame(ui.ctx()).is_empty());
                },
            );
            output.drop_without_applying_deltas();
            (edits, rect)
        };
        let (edits, rect) = frame(&project, Vec::new());
        assert!(edits.is_empty());
        let start = rect.center();
        let end = rect.right_center() - egui::vec2(2.0, 0.0);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        assert!(
            frame(
                &project,
                vec![egui::Event::PointerMoved(start), button(start, true)]
            )
            .0
            .is_empty()
        );
        assert!(
            frame(&project, vec![egui::Event::PointerMoved(end)])
                .0
                .is_empty()
        );
        assert_eq!(project.captions.size, 0.045);

        let edits = frame(&project, vec![button(end, false)]).0;
        assert_eq!(edits.len(), 1);
        ops::apply_all(&mut project, &edits).unwrap();
        assert!(project.captions.size > 0.15);
        assert!(frame(&project, Vec::new()).0.is_empty());
    }

    #[test]
    fn transition_defaults_use_project_frames_and_fit_clip() {
        for fps in [24.0, 60.0] {
            for &kind in TransitionKind::ALL {
                let expected = match kind {
                    TransitionKind::Crossfade | TransitionKind::Dip => 0.5,
                    TransitionKind::Flash => 1.0 / fps,
                    TransitionKind::Negative | TransitionKind::Glitch | TransitionKind::Whip => {
                        4.0 / fps
                    }
                    TransitionKind::Tiles | TransitionKind::Focus => 9.0 / fps,
                    TransitionKind::Pixelate => 0.4,
                };
                assert_eq!(transition_default(kind, fps, 2.0), expected);
                assert_eq!(transition_default(kind, fps, 0.01), 0.01);
            }
        }
    }

    fn text_item() -> Item {
        Item::new(
            "t1",
            0.0,
            2.0,
            ItemBody::Text(Text {
                text: "Hi".into(),
                preset: TextPreset::Card,
                style: TextStyle {
                    color: Some(Color::YELLOW),
                    size: Some(0.1),
                    ..Default::default()
                },
                position: Some(Point::CENTER),
                anim_in: Anim::Fade,
                anim_out: Anim::None,
            }),
        )
    }

    #[test]
    fn patch_removes_cleared_optionals_and_overrides() {
        let old = text_item();
        let mut p = Project::new("t", VideoKind::default(), Canvas::vertical());
        p.tracks[2].items.push(old.clone());

        let mut new = old.clone();
        let ItemBody::Text(t) = &mut new.body else {
            unreachable!()
        };
        t.text = "Yo".into();
        t.style.color = None;
        t.position = None;
        ops::apply(&mut p, &patch_op(&old, &new).unwrap()).unwrap();
        assert_eq!(p.tracks[2].items[0], new);

        // Clearing the last override drops the whole style key.
        let before = new.clone();
        let ItemBody::Text(t) = &mut new.body else {
            unreachable!()
        };
        t.style = TextStyle::default();
        ops::apply(&mut p, &patch_op(&before, &new).unwrap()).unwrap();
        assert_eq!(p.tracks[2].items[0], new);
        assert!(patch_op(&new, &new).is_none());
    }

    fn word(text: &str, start: f64, end: f64, emphasis: bool) -> Word {
        Word {
            text: text.into(),
            start,
            end,
            emphasis,
        }
    }

    #[test]
    fn caption_line_keeps_timings_when_the_word_count_stays() {
        let mut words = vec![word("Helo", 0.0, 0.4, false), word("world", 0.4, 0.9, true)];
        apply_caption_line(&mut words, "Hello world", 0.9);
        assert_eq!(words[0].text, "Hello");
        assert_eq!(
            (words[0].start, words[0].end, words[0].emphasis),
            (0.0, 0.4, false)
        );
        assert_eq!(words[1].text, "world");
        assert!(words[1].emphasis);
        apply_caption_line(&mut words, "   ", 0.9);
        assert_eq!(words.len(), 2);
    }

    #[test]
    fn caption_line_spreads_new_words_across_the_caption() {
        let mut words = vec![word("Hello", 0.0, 1.0, true)];
        apply_caption_line(&mut words, "Hello there", 1.0);
        assert_eq!(words.len(), 2);
        assert_eq!(words[0].text, "Hello");
        assert!(words[0].emphasis);
        assert_eq!(words[1].text, "there");
        assert!(!words[1].emphasis);
        assert!((words[1].start - 0.5).abs() < 1e-9);
    }

    #[test]
    fn review_play_uses_timeline_time_not_source_time() {
        assert_eq!(
            review_play_at("Caption hidden at 2.00-2.50 s. Zoom out."),
            Some(2.0)
        );
        assert_eq!(
            review_play_at("The face was not found, first at timeline 4.2 s."),
            Some(4.2)
        );
        assert_eq!(
            review_play_at("Possible repeat kept at 1.20-2.30s of the source: \"hi\"."),
            None
        );
        assert_eq!(
            review_play_at("Automatic hook: \"Hi\". Check that it works as the opener."),
            None
        );
    }
}
