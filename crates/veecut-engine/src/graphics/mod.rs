//! Shared Rust text renderer for preview and export. Layouts and finished layers are cached.
//!
//! Caption lead, phone-safe region and edged caption boxes follow Herk Edit Kit (MIT).
//! Unboxed copy samples the underlying footage and gets an outline where its letters would be below
//! 3:1 contrast, unless it has one that keeps it readable on any picture, as captions have.
//! Caption choices follow free247editor (MIT). Font files are OFL; licenses sit beside them.
//! Montserrat comes from JulietaUla/Montserrat/fonts/ttf; other families from google/fonts/ofl.
//! Inter is a static instance of that upstream font at wght=600, opsz=14 (fontTools 4.68).
//! Playfair Display Bold Italic is Google's official static release at google/fonts commit
//! d08233f9c581786e8c834a1f0695a4f27869c119. Bodoni Moda is a fontTools 4.68 static
//! instance (wght=700, opsz=96) from google/fonts/ofl/bodonimoda at
//! 634558fcbd9225a88591dec164f9fdb2716d0bf5. Montserrat Black is the designer's static TTF
//! at 679ead9bcd0d6cef6d3712369dc49fe72e8bd8d7. All three retain their upstream OFL text.
//! Documentary type sizes and six-frame keyword blur are from NextPhase Editor V1's published
//! measurements. Reveal shapes the complete page, then hides future words without moving slots.
//! `ink_on_light` changes white or near-white (every channel at least 224) unboxed copy to dark
//! ink on light pictures without anything dark in them. `contrast.rs` has the rule, `wrap.rs` where
//! the lines of a caption page end and how large its letters can be.
//! Placement and caption reports use the same complete-page bounds.
//! Run ignored `documentary_proof` for documentary PNGs and a warm draw benchmark.
//! Run the ignored `visual_proof` test for PNG samples and a warm-frame draw benchmark.
//! Captions share one slot chosen against the full face track; see `placement.rs` for collision
//! handling and `Graphics::caption_placements` for what was drawn where.
//!
//! Timings and sizes follow published measurements in Jad M.H's (NextPhase AI) Arcade Motion
//! Graphics / Motion Graphics V3 skills; code written fresh. Press Start 2P is the upstream OFL
//! TTF from https://github.com/google/fonts/tree/main/ofl/pressstart2p.
//! DM Sans Bold and Light are fontTools 4.68 static instances (opsz=14, wght=700 and 300) of
//! google/fonts/ofl/dmsans at 06bfe0d62a98375cb09c942fa18e68bd32cff057, with the upstream OFL text.

mod clear;
mod contrast;
mod over;
mod placement;
mod raster;
#[cfg(test)]
mod tests;
mod timing;
mod wrap;

use std::{
    collections::{BTreeSet, HashMap, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::Arc,
};

use cosmic_text::{FontSystem, SwashCache, fontdb::Source};
use image::RgbaImage;
use tiny_skia::{
    FillRule, FilterQuality, Mask, PathBuilder, PixmapMut, PixmapPaint, Stroke, Transform,
};

use crate::captions::{caption_text, word_lead};
use crate::project::{
    Align, Anim, Canvas, CaptionMode, CaptionStyle, Color, Item, ItemBody, Point, Project, Rect,
    Text, TextPreset, TextStyle, TrackKind, Word,
};
use crate::render::layer::affine;
use crate::render::math::{Pose, pose_at};
pub use clear::{CoveredFace, clear_frame, clear_text, covered_faces, text_frame};
pub(crate) use clear::{
    Covers, Taken, below_forehead, clear_of, eyes_to_mouth, faces, one_size, pieces, place_picture,
    placed_captions,
};
use contrast::Dress;
pub(crate) use contrast::shade_behind;
pub use over::{CoveredText, covered_texts};
use placement::CaptionPlan;
pub use placement::{CaptionPlacement, CaptionReport, FaceFit, Slot, caption_news, caption_report};
pub(crate) use placement::{asked_size, faces_between, in_one_place};
use raster::{ACCENT, CLEAR_OUTLINE, DARK, Geometry, Layer, OUTLINE, Span, Spec};
use timing::{Motion, accents, active_caption, active_word, motion, repeat, spoken_word};

/// The largest font file a project may bring. Fonts with every Chinese character have 30 MB.
const MAX_FONT_BYTES: u64 = 256 << 20;
pub use timing::{Motion as Animated, animation};
pub(crate) use wrap::{MAX_ROWS, Piece, Room, Rows, largest, room};

const FONTS: &[&[u8]] = &[
    include_bytes!("../../assets/fonts/Montserrat/Montserrat-ExtraBold.ttf"),
    include_bytes!("../../assets/fonts/Montserrat/Montserrat-Bold.ttf"),
    include_bytes!("../../assets/fonts/AbrilFatface/AbrilFatface-Regular.ttf"),
    include_bytes!("../../assets/fonts/Anton/Anton-Regular.ttf"),
    include_bytes!("../../assets/fonts/BebasNeue/BebasNeue-Regular.ttf"),
    include_bytes!("../../assets/fonts/Poppins/Poppins-Bold.ttf"),
    include_bytes!("../../assets/fonts/ArchivoBlack/ArchivoBlack-Regular.ttf"),
    include_bytes!("../../assets/fonts/Inter/Inter-SemiBold.ttf"),
    include_bytes!("../../assets/fonts/Montserrat/Montserrat-Black.ttf"),
    include_bytes!("../../assets/fonts/PlayfairDisplay/PlayfairDisplay-BoldItalic.ttf"),
    include_bytes!("../../assets/fonts/BodoniModa/BodoniModa-Bold.ttf"),
    include_bytes!("../../assets/fonts/PressStart2P/PressStart2P-Regular.ttf"),
    include_bytes!("../../assets/fonts/DMSans/DMSans-Bold.ttf"),
    include_bytes!("../../assets/fonts/DMSans/DMSans-Light.ttf"),
    include_bytes!("../../assets/fonts/PlusJakartaSans/PlusJakartaSans[wght].ttf"),
    include_bytes!("../../assets/fonts/KaushanScript/KaushanScript-Regular.ttf"),
];

/// The band behind marker text.
const MARKER: Color = Color::rgb(217, 119, 87);

/// Shaping and raster caches shared across frames. Keep one instance per playback/export.
pub struct Graphics {
    fonts: FontSystem,
    swash: SwashCache,
    families: Vec<String>,
    /// Canonical paths already read, so a project font is parsed once.
    loaded_fonts: BTreeSet<PathBuf>,
    layers: HashMap<u64, Layer>,
    /// How wide words of captions are, in sizes of their letters.
    widths: HashMap<u64, f32>,
    caption_plan: CaptionPlan,
    caption_generation: u64,
    bytes: usize,
    mask: Option<Mask>,
    pub(crate) targets: Option<Vec<(String, Rect)>>,
}

impl Graphics {
    /// Loads bundled OFL faces and system fonts for non-Latin and emoji fallback.
    pub fn new() -> Self {
        Self::with(FontSystem::new())
    }

    /// Only the bundled faces, which the presets use. Ready in a moment, to measure text with.
    fn bundled() -> Self {
        Self::with(FontSystem::new_with_locale_and_db(
            "en-US".into(),
            cosmic_text::fontdb::Database::new(),
        ))
    }

    fn with(mut fonts: FontSystem) -> Self {
        // Prefer our exact bundled faces over different versions installed on the host.
        let bundled = [
            "Montserrat",
            "Abril Fatface",
            "Anton",
            "Bebas Neue",
            "Poppins",
            "Archivo Black",
            "Inter",
            "Playfair Display",
            "Bodoni Moda",
            "Press Start 2P",
            "DM Sans",
            "Plus Jakarta Sans",
            "Kaushan Script",
        ];
        let replaced: Vec<_> = fonts
            .db()
            .faces()
            .filter(|face| {
                face.families
                    .iter()
                    .any(|(name, _)| bundled.contains(&name.as_str()))
            })
            .map(|face| face.id)
            .collect();
        let db = fonts.db_mut();
        for id in replaced {
            db.remove_face(id);
        }
        for bytes in FONTS {
            db.load_font_source(Source::Binary(Arc::new(*bytes)));
        }
        let families = family_list(&fonts);
        Self {
            fonts,
            swash: SwashCache::new(),
            families,
            loaded_fonts: BTreeSet::new(),
            layers: HashMap::new(),
            widths: HashMap::new(),
            caption_plan: CaptionPlan::default(),
            caption_generation: 0,
            bytes: 0,
            mask: None,
            targets: None,
        }
    }

    pub(crate) fn record_target(&mut self, item: &Item, frame: Rect, size: (u32, u32)) {
        if let Some(targets) = &mut self.targets {
            let l = (frame.x / size.0 as f32).max(0.0);
            let t = (frame.y / size.1 as f32).max(0.0);
            let r = ((frame.x + frame.w) / size.0 as f32).min(1.0);
            let b = ((frame.y + frame.h) / size.1 as f32).min(1.0);
            if l < r && t < b {
                targets.push((
                    item.id.clone(),
                    Rect {
                        x: l,
                        y: t,
                        w: r - l,
                        h: b - t,
                    },
                ));
            }
        }
    }

    /// Loads each new file in `project.fonts` into the font database. A missing file is skipped.
    /// Paths are absolute, or relative to `project_dir`, the same way asset paths are.
    pub fn load_project_fonts(&mut self, project: &Project, project_dir: &Path) {
        let mut added = false;
        for font in &project.fonts {
            let path = Path::new(font);
            let path = if path.is_absolute() {
                path.to_path_buf()
            } else {
                project_dir.join(path)
            };
            let key = std::fs::canonicalize(&path).unwrap_or(path);
            if !self.loaded_fonts.insert(key.clone()) {
                continue;
            }
            let Ok(bytes) = crate::fsutil::read_up_to(&key, MAX_FONT_BYTES) else {
                self.loaded_fonts.remove(&key);
                continue;
            };
            if bytes.is_empty() {
                continue;
            }
            self.fonts
                .db_mut()
                .load_font_source(Source::Binary(Arc::new(bytes)));
            added = true;
        }
        if added {
            self.families = family_list(&self.fonts);
            self.caption_plan = CaptionPlan::default();
            self.widths.clear();
        }
    }

    /// Draws only `mega` text. The compositor calls this before its first masked overlay track
    /// (or after all overlays when none is masked), so a cut-out can stand in front of the word.
    pub fn draw_behind(&mut self, project: &Project, t: f64, pixmap: &mut PixmapMut<'_>) {
        if !t.is_finite() {
            return;
        }
        for track in &project.tracks {
            if track.hidden || !matches!(track.kind, TrackKind::Text | TrackKind::Overlay) {
                continue;
            }
            for item in &track.items {
                if let ItemBody::Text(text) = &item.body
                    && text.preset == TextPreset::Mega
                {
                    self.draw_text_item_in(pixmap, project, item, text, t, None);
                }
            }
        }
    }

    /// Draws Text tracks and captions above the graded picture. Overlays draw in track order.
    pub fn draw(&mut self, project: &Project, t: f64, pixmap: &mut PixmapMut<'_>) {
        if !t.is_finite() {
            return;
        }
        for track in &project.tracks {
            if track.hidden {
                continue;
            }
            match track.kind {
                TrackKind::Captions if project.captions.mode != CaptionMode::Off => {
                    if let Some((item, words)) =
                        active_caption(&track.items, t, project.canvas.fps, project.captions.mode)
                    {
                        self.ensure_caption_plan(project);
                        self.caption(item, words, &project.captions, t, &project.canvas, pixmap);
                    }
                }
                TrackKind::Text => {
                    for item in &track.items {
                        if let ItemBody::Text(text) = &item.body
                            && text.preset != TextPreset::Mega
                        {
                            self.draw_text_item_in(pixmap, project, item, text, t, None);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Draws one text item at timeline time `t` into premultiplied RGBA.
    /// A supplied pose overrides the item's keys; `None` evaluates any keys from the item clock.
    pub fn draw_text_item(
        &mut self,
        canvas: &mut RgbaImage,
        project: &Project,
        item: &Item,
        text: &Text,
        t: f64,
        pose: Option<Pose>,
    ) {
        let (w, h) = canvas.dimensions();
        if let Some(mut canvas) = PixmapMut::from_bytes(canvas, w, h) {
            self.draw_text_item_in(&mut canvas, project, item, text, t, pose);
        }
    }

    /// Bundled and system fonts to choose from, sorted: each by one name, without the ones the
    /// system keeps for itself.
    pub fn font_families(&self) -> Vec<String> {
        let names = self.fonts.db().faces().filter_map(|face| {
            // The English name comes first.
            let (name, _) = face.families.first()?;
            (!name.starts_with('.')).then(|| name.clone())
        });
        names.collect::<BTreeSet<_>>().into_iter().collect()
    }

    /// Whether text can be drawn in this font, by any of its names.
    pub fn has_font(&self, name: &str) -> bool {
        self.families
            .iter()
            .any(|own| own.eq_ignore_ascii_case(name))
    }

    fn family<'a>(&'a self, requested: &'a str) -> &'a str {
        self.families
            .iter()
            .find(|name| name.eq_ignore_ascii_case(requested))
            .map(String::as_str)
            .unwrap_or("Montserrat")
    }

    fn cache(&mut self, key: u64, layer: Layer) {
        // ponytail: 64 MiB raster cache flushes as a batch; use LRU if seeking churn becomes costly.
        if self.bytes + layer.image.data().len() > 64 * 1024 * 1024 || self.layers.len() >= 128 {
            self.layers.clear();
            self.bytes = 0;
            self.swash.image_cache.clear();
            self.swash.outline_command_cache.clear();
        }
        self.bytes += layer.image.data().len();
        self.layers.insert(key, layer);
    }

    fn caption(
        &mut self,
        item: &Item,
        words: &[Word],
        style: &CaptionStyle,
        t: f64,
        canvas: &Canvas,
        target: &mut PixmapMut<'_>,
    ) {
        let Some(page) = self.caption_plan.pages.get(&item.id) else {
            return;
        };
        if page.placement.face == FaceFit::Hidden {
            return;
        }
        let relative = t - item.start;
        let unit = if style.mode == CaptionMode::WordPop {
            active_word(words, relative)
        } else {
            0
        };
        let geometry = page.units[unit].layout.geometry;
        let position = caption_position(style.mode, page.anchor, geometry, canvas);
        let spoken = if style.mode == CaptionMode::Highlight {
            spoken_word(words, relative)
        } else {
            None
        };
        let visible = if style.mode == CaptionMode::Reveal {
            words
                .iter()
                .take_while(|word| relative >= word.start - word_lead(canvas.fps))
                .count()
                .max(1)
        } else {
            usize::MAX
        };
        let mut m = Motion::default();
        if style.mode == CaptionMode::WordPop {
            m = motion(
                Anim::Pop,
                ((relative - words[unit].start) / 0.12) as f32,
                false,
            );
            // The word is already readable during the lead; only its size pops.
            m.alpha = 1.0;
        }
        m.scale *= target.height() as f32 / canvas.height as f32;
        let (frame, scale) = layer_frame(
            (geometry.width, geometry.height),
            (target.width(), target.height()),
            position,
            None,
            m.scale,
        );
        let dress = if style.boxed || style.mode == CaptionMode::Subtitle {
            Dress::Own
        } else {
            let fills = caption_fills(style);
            let stroke = if style.mode == CaptionMode::Reveal {
                0.0
            } else {
                style.stroke
            };
            // Letters in a color of their own keep it, for the entire caption page.
            let ink = style.ink_on_light && fills.iter().all(|&fill| raster::near_white(fill));
            contrast::dress(target, frame, &fills, stroke, ink)
        };
        let Some(key) = self.caption_layer(&item.id, unit, style, spoken, visible, dress) else {
            return;
        };
        if let Some(layer) = self.layers.get(&key) {
            let transform = placed_transform(frame, scale);
            let painted = self
                .targets
                .is_some()
                .then(|| raster_bounds(layer, transform, (1.0, usize::MAX)))
                .flatten();
            draw_layer(
                layer,
                target,
                &mut self.mask,
                transform,
                m,
                Anim::None,
                usize::MAX,
                None,
            );
            if let Some(frame) = painted {
                self.record_target(item, frame, (target.width(), target.height()));
            }
        }
    }

    fn caption_layer(
        &mut self,
        item: &str,
        unit: usize,
        style: &CaptionStyle,
        spoken: Option<usize>,
        visible: usize,
        dress: Dress,
    ) -> Option<u64> {
        let mut hash = DefaultHasher::new();
        (
            "caption",
            self.caption_generation,
            item,
            unit,
            visible,
            spoken,
            dress,
        )
            .hash(&mut hash);
        let key = hash.finish();
        if !self.layers.contains_key(&key) {
            let unit = self.caption_plan.pages.get_mut(item)?.units.get_mut(unit)?;
            let spec = &mut unit.spec;
            let reveal = style.mode == CaptionMode::Reveal;
            spec.ink = dress == Dress::Ink;
            spec.glow = dress == Dress::Glowing;
            spec.shadow = style.shadow || reveal || spec.ink;
            spec.stroke = match dress {
                Dress::Own if reveal => 0.0,
                Dress::Own | Dress::Glowing => style.stroke,
                Dress::Ink => 0.0,
                Dress::Outlined => style.stroke.max(CLEAR_OUTLINE),
            };
            spec.outline = match dress {
                Dress::Outlined => contrast::outline(caption_fills(style).into_iter()),
                _ => OUTLINE,
            };
            // Each word occupies an even span; spaces and hard line breaks are odd spans.
            for (i, span) in spec.spans.iter_mut().step_by(2).enumerate() {
                span.color = match style.mode {
                    CaptionMode::Highlight if spoken == Some(i) => style.highlight,
                    CaptionMode::Highlight if style.color == style.highlight => {
                        if style.highlight == Color::WHITE {
                            ACCENT
                        } else {
                            Color::WHITE
                        }
                    }
                    CaptionMode::Reveal if i >= visible => style.color.with_alpha(0),
                    CaptionMode::Pills if span.pill => DARK,
                    _ => style.color,
                };
            }
            let layer =
                raster::render_layout(&mut self.fonts, &mut self.swash, spec, &unit.layout)?;
            self.cache(key, layer);
        }
        Some(key)
    }

    /// `starts` are the words that begin another line. No line is wider than `width` pixels.
    fn caption_spec(
        &self,
        words: &[Word],
        starts: &[usize],
        style: &CaptionStyle,
        (size, width): (f32, f32),
        canvas: &Canvas,
    ) -> Spec {
        let reveal = style.mode == CaptionMode::Reveal;
        let subtitle = style.mode == CaptionMode::Subtitle;
        let mut spans = Vec::with_capacity(words.len() * 2 - 1);
        for (i, w) in words.iter().enumerate() {
            let mut word = Span::new(caption_text(&w.text, style.uppercase), style.color);
            if i > 0 {
                let between = if starts.contains(&i) { "\n" } else { " " };
                spans.push(Span::new(between.into(), style.color));
            }
            word.pill = style.mode == CaptionMode::Pills && w.emphasis;
            word.italic = reveal && accented(w);
            spans.push(word);
        }
        let pop = if style.mode == CaptionMode::WordPop {
            timing::pop_peak()
        } else {
            1.0
        };
        let (font, weight) = self.caption_font(style);
        let stroke = if reveal { 0.0 } else { style.stroke };
        let margin = wrap::MARGIN + stroke.clamp(0.0, 0.5);
        Spec {
            spans,
            font,
            size,
            // The lines are chosen; a hair more than they need keeps them.
            width: width * 1.01 + 2.0 * size * margin,
            height: safe_area(canvas).h * canvas.height as f32 / 1.08 / pop,
            // Only a page taller than the safe area gets smaller for its height.
            max_lines: usize::MAX,
            align: Align::Center,
            stroke,
            margin,
            shadow: style.shadow || reveal,
            background: (style.boxed || subtitle).then_some(if style.boxed {
                DARK
            } else {
                Color::rgba(10, 14, 20, 190)
            }),
            edge: style.boxed,
            accent: style.highlight,
            preset: None,
            weight,
            tracking: None,
            reveal,
            ink: false,
            glow: false,
            outline: OUTLINE,
        }
    }

    /// Finds or renders the layer for a text item on a `w` x `h` px target. Caption placement
    /// measures text through this too, so the hook's box it avoids is the one that draws.
    #[allow(clippy::too_many_arguments)]
    fn text_layer(
        &mut self,
        item: &Item,
        text: &Text,
        defaults: &Preset,
        safe: Rect,
        w: u32,
        h: u32,
        dress: Dress,
    ) -> Option<Built> {
        let layout_bounds = if text.preset == TextPreset::Plain && text.position.is_some() {
            Rect::FULL
        } else {
            safe
        };
        let mut hash = DefaultHasher::new();
        dress.hash(&mut hash);
        item.id.hash(&mut hash);
        text.text.hash(&mut hash);
        (text.preset as u8).hash(&mut hash);
        text.style.font.hash(&mut hash);
        text.style.size.map(f32::to_bits).hash(&mut hash);
        text.style.color.hash(&mut hash);
        text.style.accent.hash(&mut hash);
        text.style.background.hash(&mut hash);
        text.style.stroke.map(f32::to_bits).hash(&mut hash);
        text.style.uppercase.hash(&mut hash);
        text.style.align.map(|a| a as u8).hash(&mut hash);
        text.style.tracking.map(f32::to_bits).hash(&mut hash);
        text.style.weight.hash(&mut hash);
        text.style.shadow.hash(&mut hash);
        w.hash(&mut hash);
        h.hash(&mut hash);
        layout_bounds.w.to_bits().hash(&mut hash);
        layout_bounds.h.to_bits().hash(&mut hash);
        let key = hash.finish();
        if !self.layers.contains_key(&key) {
            let color = text.style.color.unwrap_or(defaults.color);
            let accent = text
                .style
                .accent
                .unwrap_or(if text.preset == TextPreset::Marker {
                    MARKER
                } else {
                    ACCENT
                });
            let upper = text.style.uppercase.unwrap_or(defaults.uppercase);
            let content = match text.preset {
                TextPreset::Quote => format!("“{}”", text.text),
                TextPreset::List => text
                    .text
                    .lines()
                    .map(|s| format!("• {s}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
                _ => text.text.clone(),
            };
            let mut spans = Vec::new();
            let mut line = 0;
            for (value, accented) in accents(&content) {
                for s in value.split_inclusive('\n') {
                    let mut span = Span::new(
                        if upper {
                            s.to_uppercase()
                        } else {
                            s.to_owned()
                        },
                        if accented { accent } else { color },
                    );
                    span.chrome = text.preset == TextPreset::Chapter
                        && text.style.color.is_none()
                        && !accented;
                    if text.preset == TextPreset::LowerThird && line > 0 {
                        span.scale = 0.64;
                    }
                    spans.push(span);
                    if s.ends_with('\n') {
                        line += 1;
                    }
                }
            }
            let font = self
                .family(text.style.font.as_deref().unwrap_or(defaults.font))
                .to_owned();
            let size = fraction(text.style.size.unwrap_or(defaults.size), defaults.size) * h as f32;
            // Glyphs alone, whatever else the style says, unless it speaks of a shadow.
            let bare = text.preset == TextPreset::Plain && text.style.shadow.is_none();
            let stroke = text.style.stroke.unwrap_or(defaults.stroke);
            // These have had their wide outline for a short time only. Their words keep their lines.
            let slim = text.style.stroke.is_none()
                && matches!(
                    text.preset,
                    TextPreset::Title
                        | TextPreset::Quote
                        | TextPreset::Counter
                        | TextPreset::Kinetic
                );
            let own = if slim { 0.025 } else { stroke };
            let margin = match text.preset {
                // Hardly more than its shadow, as it goes from side to side.
                TextPreset::Mega => 0.12,
                _ => wrap::MARGIN + if bare { 0.0 } else { own.clamp(0.0, 0.5) },
            };
            let weight = text.style.weight.unwrap_or(defaults.weight);
            let mut width = layout_bounds.w * w as f32 / 1.08;
            let mut size = size;
            let spaced = text.style.tracking.unwrap_or_default();
            if text.preset == TextPreset::Mega && !text.text.contains('\n') {
                // A head hides part of them, so they are as wide as the picture.
                let words: String = spans.iter().map(|span| span.text.as_str()).collect();
                let whole = (words.trim().to_owned(), false);
                let wide = raster::widths(&mut self.fonts, &font, weight, &[&whole])[0];
                size = size.min(clear::BEHIND * w as f32 / wide.max(0.1));
                width = (wide * 1.02 + 2.0 * margin) * size;
            }
            self.keep_whole(
                &mut spans,
                (&font, weight, spaced),
                width / size - 2.0 * margin,
            );
            let background =
                if bare || matches!(text.preset, TextPreset::Marker | TextPreset::Meter) {
                    None
                } else if text.preset == TextPreset::BlackCard {
                    Some(Color::rgba(0, 0, 0, 0))
                } else {
                    text.style.background.or(defaults.background)
                };
            let spec = Spec {
                spans,
                font,
                size,
                width,
                height: layout_bounds.h * h as f32 / 1.08,
                max_lines: defaults.lines.max(content.lines().count()),
                align: text.style.align.unwrap_or(defaults.align),
                glow: dress == Dress::Glowing,
                stroke: match dress {
                    Dress::Ink => 0.0,
                    _ if bare => 0.0,
                    Dress::Outlined => stroke.max(CLEAR_OUTLINE),
                    Dress::Own | Dress::Glowing => stroke,
                },
                margin,
                shadow: text.style.shadow.unwrap_or(!matches!(
                    text.preset,
                    TextPreset::Marker | TextPreset::Meter | TextPreset::Plain
                )),
                background,
                // The edge of a box that was taken away would be a pale box of its own.
                edge: background.is_some_and(|color| color.a > 0)
                    && matches!(
                        text.preset,
                        TextPreset::Card | TextPreset::Callout | TextPreset::Cta
                    ),
                accent,
                preset: Some(text.preset),
                weight,
                tracking: text.style.tracking,
                reveal: false,
                ink: dress == Dress::Ink,
                outline: match dress {
                    Dress::Outlined => contrast::outline(text_fills(text, defaults).into_iter()),
                    _ => OUTLINE,
                },
            };
            let layer = raster::render(&mut self.fonts, &mut self.swash, spec)?;
            self.cache(key, layer);
        }
        let layer = self.layers.get(&key)?;
        Some(Built {
            key,
            width: layer.image.width(),
            height: layer.image.height(),
        })
    }

    /// The `position` that leaves a text item where it is drawn once its entrance is over: its own
    /// or its preset's place, after the block is kept inside the picture. Moving that point moves
    /// the item by as much. None when it has no words to draw.
    pub fn text_position(
        &mut self,
        canvas: &Canvas,
        item: &Item,
        (w, h): (u32, u32),
    ) -> Option<Point> {
        let ItemBody::Text(text) = &item.body else {
            return None;
        };
        if text.preset == TextPreset::Callout {
            return Some(callout_point(text, safe_area(canvas)));
        }
        let place = self.text_box(canvas, item, (w, h))?;
        Some(Point::new(place.x + place.w / 2.0, place.y + place.h / 2.0))
    }

    /// The box a text item fills once its entrance is over, in fractions of the canvas. None when
    /// it has no words to draw.
    pub fn text_box(&mut self, canvas: &Canvas, item: &Item, (w, h): (u32, u32)) -> Option<Rect> {
        let ItemBody::Text(text) = &item.body else {
            return None;
        };
        let safe = safe_area(canvas);
        if text.preset == TextPreset::Meter {
            return Some(meter_box(text, safe));
        }
        if text.text.trim().is_empty() {
            return None;
        }
        let defaults = Preset::for_kind(text.preset, safe);
        let layer = self.text_layer(item, text, &defaults, safe, w, h, Dress::Own)?;
        let (position, bounds) = text_place(text, &defaults, safe);
        Some(layer_box(
            layer.width,
            layer.height,
            w,
            h,
            position,
            bounds,
            1.0,
        ))
    }

    /// How a preset dresses its words, as the overrides that would say the same.
    pub fn preset_style(preset: TextPreset) -> TextStyle {
        let p = Preset::for_kind(preset, Rect::FULL);
        let bare = matches!(
            preset,
            TextPreset::Marker | TextPreset::Meter | TextPreset::Plain
        );
        TextStyle {
            font: Some(p.font.into()),
            size: Some(p.size),
            color: Some(p.color),
            accent: Some(if preset == TextPreset::Marker {
                MARKER
            } else {
                ACCENT
            }),
            background: p.background,
            stroke: Some(p.stroke),
            uppercase: Some(p.uppercase),
            align: Some(p.align),
            tracking: None,
            weight: Some(p.weight),
            shadow: Some(!bare),
        }
    }

    /// The type size a text item is set in, as a fraction of the canvas height.
    pub fn text_size(text: &Text, canvas: &Canvas) -> f32 {
        let usual = Preset::for_kind(text.preset, safe_area(canvas)).size;
        text.style.size.unwrap_or(usual)
    }

    pub(crate) fn draw_text_item_in(
        &mut self,
        target: &mut PixmapMut<'_>,
        project: &Project,
        item: &Item,
        text: &Text,
        t: f64,
        pose: Option<Pose>,
    ) {
        if !t.is_finite() || !item.contains(t) {
            return;
        }
        let safe = safe_area(&project.canvas);
        let pose = pose.or_else(|| item.motion.as_ref().map(|_| pose_at(item, t - item.start)));
        let (m, anim, exit) = text_motion(item, text, t, pose);
        if m.alpha <= 0.0 || (pose.is_some() && m.reveal <= 0.0) {
            return;
        }
        if text.preset == TextPreset::Meter {
            self.meter(item, text, t, safe, m, target);
            return;
        }
        if text.text.trim().is_empty() {
            return;
        }
        let defaults = Preset::for_kind(text.preset, safe);
        let size = (target.width(), target.height());
        let Some(built) = self.text_layer(item, text, &defaults, safe, size.0, size.1, Dress::Own)
        else {
            return;
        };
        let mut key = built.key;
        let (position, bounds) = text_place(text, &defaults, safe);
        let placed = |layer_size| {
            layer_frame(
                layer_size,
                size,
                Point::new(position.x + m.x * 0.08, position.y + m.y * 0.055),
                bounds,
                m.scale,
            )
        };
        let built_size = (built.width, built.height);
        let (frame, scale) = placed(built_size);
        let keyed = animated(item_transform(frame, size, item, m), frame, size, m);
        if text.preset == TextPreset::BlackCard {
            let background = text.style.background.unwrap_or(Color::BLACK);
            let rect = tiny_skia::Rect::from_xywh(0.0, 0.0, size.0 as f32, size.1 as f32).unwrap();
            target.fill_rect(
                rect,
                &raster::paint(background.with_alpha((f32::from(background.a) * m.alpha) as u8)),
                keyed,
                None,
            );
        } else if let Some(region) = transformed_region(frame, keyed)
            && unboxed(text, &defaults)
        {
            let ink = project.captions.ink_on_light
                && raster::near_white(text.style.color.unwrap_or(defaults.color));
            let fills = text_fills(text, &defaults);
            let stroke = match (text.preset, text.style.stroke) {
                // It looks the same in front of every shot, like the others.
                (TextPreset::Quote, None) => CLEAR_OUTLINE,
                (_, own) => own.unwrap_or(defaults.stroke),
            };
            let dress = contrast::dress(target, region, &fills, stroke, ink);
            if dress != Dress::Own
                && let Some(dressed) =
                    self.text_layer(item, text, &defaults, safe, size.0, size.1, dress)
            {
                key = dressed.key;
            }
        }
        // Cache the six blur steps, never blur full video frames.
        if text.preset == TextPreset::Keyword && anim != Anim::None && !exit {
            let frame = ((t - item.start) * project.canvas.fps.max(1.0))
                .floor()
                .max(0.0) as u8;
            if frame < 6 {
                let mut hash = DefaultHasher::new();
                ("keyword-blur", key, frame).hash(&mut hash);
                let blurred_key = hash.finish();
                if !self.layers.contains_key(&blurred_key)
                    && let Some(layer) = self.layers.get(&key)
                    && let Some(image) = raster::blurred(
                        &layer.image,
                        layer.size * 0.055 * f32::from(6 - frame) / 6.0,
                    )
                {
                    let blurred = Layer {
                        image,
                        glyphs: layer.glyphs.clone(),
                        line_bottoms: layer.line_bottoms.clone(),
                        size: layer.size,
                    };
                    self.cache(blurred_key, blurred);
                }
                if self.layers.contains_key(&blurred_key) {
                    key = blurred_key;
                }
            }
        }
        if text.preset == TextPreset::Callout {
            let point = callout_point(text, safe);
            if let Some(layer) = self.layers.get(&key) {
                let (cx, cy) = center(
                    layer.image.width() as f32,
                    layer.image.height() as f32,
                    target.width() as f32,
                    target.height() as f32,
                    position,
                    safe,
                    m.scale,
                );
                let mut path = PathBuilder::new();
                path.move_to(cx, cy + layer.image.height() as f32 * 0.4);
                path.line_to(
                    point.x * target.width() as f32,
                    point.y * target.height() as f32,
                );
                if let Some(path) = path.finish() {
                    let accent = text
                        .style
                        .accent
                        .unwrap_or(ACCENT)
                        .with_alpha((255.0 * m.alpha) as u8);
                    target.stroke_path(
                        &path,
                        &raster::paint(accent),
                        &Stroke {
                            width: (target.height() as f32 * 0.002).max(1.0),
                            ..Stroke::default()
                        },
                        keyed,
                        None,
                    );
                }
            }
        }
        // A few blur steps, cached like the keyword's.
        let steps = (m.blur / 0.005).round() as u8;
        if steps > 0 {
            let mut hash = DefaultHasher::new();
            ("anim-blur", key, steps).hash(&mut hash);
            let blurred_key = hash.finish();
            if !self.layers.contains_key(&blurred_key)
                && let Some(layer) = self.layers.get(&key)
                && let Some(image) =
                    raster::blurred(&layer.image, f32::from(steps) * 0.005 * size.1 as f32)
            {
                let blurred = Layer {
                    image,
                    glyphs: layer.glyphs.clone(),
                    line_bottoms: layer.line_bottoms.clone(),
                    size: layer.size,
                };
                self.cache(blurred_key, blurred);
            }
            if self.layers.contains_key(&blurred_key) {
                key = blurred_key;
            }
        }
        // Keys alone hold a list and a marker as they end up.
        let held = pose.is_some() && text.anim_secs.is_none();
        let visible_lines = if text.preset == TextPreset::List && !held {
            (((t - item.start) / item.duration.max(0.001) * text.text.lines().count() as f64)
                .floor() as usize
                + 1)
            .min(text.text.lines().count())
        } else {
            usize::MAX
        };
        if let Some(layer) = self.layers.get(&key) {
            let layer_size = (layer.image.width(), layer.image.height());
            let (frame, scale, keyed) = if layer_size == built_size {
                (frame, scale, keyed)
            } else {
                let (frame, scale) = placed(layer_size);
                let keyed = animated(item_transform(frame, size, item, m), frame, size, m);
                (frame, scale, keyed)
            };
            let transform = placed_transform(frame, scale).post_concat(keyed);
            let painted = self
                .targets
                .is_some()
                .then(|| {
                    let reveal = if anim == Anim::Typewriter {
                        1.0
                    } else {
                        m.reveal
                    };
                    raster_bounds(layer, transform, (reveal, visible_lines))
                })
                .flatten();
            draw_layer(
                layer,
                target,
                &mut self.mask,
                transform,
                m,
                anim,
                visible_lines,
                (text.preset == TextPreset::Marker).then(|| {
                    let p = if held {
                        1.0
                    } else {
                        ((t - item.start) / 0.35).clamp(0.0, 1.0) as f32
                    };
                    let eased = if p < 0.5 {
                        2.0 * p * p
                    } else {
                        1.0 - 2.0 * (1.0 - p).powi(2)
                    };
                    (text.style.accent.unwrap_or(MARKER), eased)
                }),
            );
            if let Some(frame) = painted {
                self.record_target(item, frame, size);
            }
        }
    }

    /// Draws the HUD in shared canvas coordinates; the item's own clock drives whole segments.
    #[allow(clippy::too_many_arguments)]
    fn meter(
        &mut self,
        item: &Item,
        text: &Text,
        t: f64,
        safe: Rect,
        m: Motion,
        target: &mut PixmapMut<'_>,
    ) {
        let (w, h) = (target.width() as f32, target.height() as f32);
        let size = (target.width(), target.height());
        let bounds = meter_box(text, safe);
        let mut bar = Rect {
            x: bounds.x * w,
            y: bounds.y * h,
            w: bounds.w * w,
            h: bounds.h * h,
        };
        let keyed = item_transform(bar, size, item, m);
        let reveal_x = if m.reveal < 1.0 {
            bar.x + bar.w * m.reveal
        } else {
            f32::INFINITY
        };
        if self.targets.is_some()
            && let Some(frame) = transformed_region(
                Rect {
                    w: bar.w * m.reveal,
                    ..bar
                },
                keyed,
            )
        {
            self.record_target(item, frame, size);
        }
        if !text.text.trim().is_empty() {
            let defaults = Preset::for_kind(TextPreset::Meter, safe);
            if let Some(built) = self.text_layer(
                item,
                text,
                &defaults,
                safe,
                target.width(),
                target.height(),
                Dress::Own,
            ) && let Some(label) = self.layers.get(&built.key)
            {
                let label_w = bar.w * 0.22;
                let (frame, scale) = layer_frame(
                    (built.width, built.height),
                    size,
                    Point::new((bar.x + label_w / 2.0) / w, (bar.y + bar.h / 2.0) / h),
                    Some(Rect::FULL),
                    (label_w / built.width as f32).min(bar.h / built.height as f32),
                );
                draw_layer(
                    label,
                    target,
                    &mut self.mask,
                    placed_transform(frame, scale).post_concat(keyed),
                    Motion {
                        reveal: ((reveal_x - frame.x) / frame.w).clamp(0.0, 1.0),
                        ..m
                    },
                    Anim::None,
                    usize::MAX,
                    None,
                );
                let offset = label_w + w * 0.01;
                bar.x += offset;
                bar.w -= offset;
            }
        }
        let fill = |target: &mut PixmapMut<'_>, r: Rect, color: Color| {
            let width = r.w.min(reveal_x - r.x);
            if let Some(rect) = tiny_skia::Rect::from_xywh(r.x, r.y, width, r.h) {
                let color = color.with_alpha((f32::from(color.a) * m.alpha).round() as u8);
                target.fill_rect(rect, &raster::paint(color), keyed, None);
            }
        };
        fill(
            target,
            bar,
            text.style.color.unwrap_or(Color::rgb(233, 227, 245)),
        );
        let border = (w * 2.0 / 1080.0).max(1.0).min(bar.h * 0.15);
        let inset = border * 2.0;
        fill(
            target,
            Rect {
                x: bar.x + border,
                y: bar.y + border,
                w: bar.w - 2.0 * border,
                h: bar.h - 2.0 * border,
            },
            Color::rgb(18, 14, 30),
        );
        let gap = (w * 6.0 / 1080.0).min(bar.w / 30.0);
        let seg_w = (bar.w - inset * 2.0 - gap * 11.0) / 12.0;
        let lit =
            (((t - item.start) / item.duration.max(0.001)).clamp(0.0, 1.0) * 12.0).floor() as usize;
        for i in 0..12 {
            let p = i as f32 / 11.0;
            let color = if i < lit {
                text.style.accent.unwrap_or(Color::rgb(
                    (255.0 - 13.0 * p).round() as u8,
                    (90.0 + 71.0 * p).round() as u8,
                    (60.0 - 16.0 * p).round() as u8,
                ))
            } else {
                text.style.background.unwrap_or(Color::rgb(43, 50, 72))
            };
            fill(
                target,
                Rect {
                    x: bar.x + inset + i as f32 * (seg_w + gap),
                    y: bar.y + inset,
                    w: seg_w,
                    h: bar.h - inset * 2.0,
                },
                color,
            );
        }
    }
}

fn family_list(fonts: &FontSystem) -> Vec<String> {
    fonts
        .db()
        .faces()
        .flat_map(|face| face.families.iter().map(|(name, _)| name.clone()))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

impl Default for Graphics {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether a word gets the accent face where its captions use one. That has hair-thin strokes, in
/// which a 4 looks like a 1, so numbers keep their letters.
fn accented(word: &Word) -> bool {
    word.emphasis && !word.text.contains(|c: char| c.is_ascii_digit())
}

/// The colors the words of captions are drawn in, but for those on a pill.
fn caption_fills(style: &CaptionStyle) -> Vec<Color> {
    let spoken = (style.mode == CaptionMode::Highlight).then_some(style.highlight);
    std::iter::once(style.color).chain(spoken).collect()
}

/// The colors the words of a text are drawn in.
fn text_fills(text: &Text, defaults: &Preset) -> Vec<Color> {
    let accented = (accents(&text.text).iter())
        .any(|part| part.1)
        .then(|| text.style.accent.unwrap_or(ACCENT));
    let color = text.style.color.unwrap_or(defaults.color);
    std::iter::once(color).chain(accented).collect()
}

/// Whether the words of a text lie on the picture itself and may need an outline there. The red one
/// behind a cut-out head has none.
fn unboxed(text: &Text, defaults: &Preset) -> bool {
    let background = text.style.background.or(defaults.background);
    background.is_none_or(|color| color.a == 0)
        && !matches!(
            text.preset,
            TextPreset::Mega
                | TextPreset::BlackCard
                | TextPreset::Marker
                | TextPreset::Meter
                | TextPreset::Plain
        )
}

fn fraction(value: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.001, 0.6)
    } else {
        fallback
    }
}

/// For reveal, the anchor is the first baseline rather than the centre of the page. A page wider
/// than the safe area moves as far to the middle of the picture as it has to.
fn caption_position(mode: CaptionMode, anchor: f32, geometry: Geometry, canvas: &Canvas) -> Point {
    let y = if mode == CaptionMode::Reveal {
        let middle = geometry.height as f32 / 2.0;
        anchor + (middle - geometry.baseline) / canvas.height as f32
    } else {
        anchor
    };
    let safe = safe_area(canvas);
    let x = safe.x + safe.w / 2.0;
    let letters = geometry.width as f32 - 2.0 * wrap::MARGIN * geometry.size;
    let half = letters / 2.0 / canvas.width as f32;
    let x = if half > safe.w / 2.0 {
        let left = (wrap::EDGE + half).min(0.5);
        x.clamp(left, 1.0 - left)
    } else {
        x
    };
    Point::new(x, y)
}

/// Normalized safe region. Herk Edit Kit reserves x=90..930, y=200..1600 at 1080×1920.
pub fn safe_area(canvas: &Canvas) -> Rect {
    let aspect = canvas.width as f32 / canvas.height.max(1) as f32;
    if aspect < 0.7 {
        Rect {
            x: 90.0 / 1080.0,
            y: 200.0 / 1920.0,
            w: 840.0 / 1080.0,
            h: 1400.0 / 1920.0,
        }
    } else {
        Rect {
            x: 0.05,
            y: 0.05,
            w: 0.90,
            h: if aspect <= 1.05 { 0.85 } else { 0.90 },
        }
    }
}

/// An outline that keeps unboxed words readable on any picture, like the captions, so that they
/// look the same in front of every shot.
const STANDS_ALONE: f32 = 0.09;

struct Preset {
    font: &'static str,
    size: f32,
    color: Color,
    background: Option<Color>,
    uppercase: bool,
    align: Align,
    position: Point,
    lines: usize,
    stroke: f32,
    weight: u16,
}

impl Preset {
    fn for_kind(kind: TextPreset, safe: Rect) -> Self {
        let mut p = Self {
            font: "Montserrat",
            size: 0.055,
            color: Color::WHITE,
            background: None,
            uppercase: false,
            align: Align::Center,
            position: Point::new(safe.x + safe.w / 2.0, safe.y + safe.h * 0.44),
            lines: 3,
            stroke: 0.025,
            weight: 800,
        };
        match kind {
            TextPreset::Hook => {
                p.font = "Anton";
                p.size = 0.085;
                p.uppercase = true;
                p.stroke = STANDS_ALONE;
                p.position.y = safe.y + safe.h * 0.25;
            }
            TextPreset::Title => {
                p.font = "Montserrat";
                p.size = 0.065;
                p.weight = 700;
                p.stroke = STANDS_ALONE;
            }
            TextPreset::Card => {
                p.font = "Poppins";
                p.size = 0.043;
                p.background = Some(DARK);
                p.weight = 700;
            }
            TextPreset::LowerThird => {
                p.size = 0.037;
                p.align = Align::Left;
                p.background = Some(DARK);
                p.position = Point::new(safe.x + safe.w * 0.35, safe.y + safe.h * 0.83);
                p.lines = 2;
                p.weight = 700;
            }
            TextPreset::Callout => {
                p.font = "Inter";
                p.size = 0.030;
                p.background = Some(DARK);
                p.lines = 2;
                p.weight = 600;
            }
            TextPreset::Counter => {
                p.font = "Bebas Neue";
                p.size = 0.115;
                p.uppercase = true;
                p.color = ACCENT;
                p.lines = 2;
                p.stroke = STANDS_ALONE;
            }
            TextPreset::Label => {
                p.font = "Inter";
                p.size = 0.025;
                p.color = DARK;
                p.background = Some(ACCENT);
                p.uppercase = true;
                p.position.y = safe.y + safe.h * 0.15;
                p.stroke = 0.0;
                p.weight = 600;
            }
            TextPreset::Quote => {
                p.font = "Abril Fatface";
                p.size = 0.052;
                p.align = Align::Left;
                p.lines = 5;
                // Its thin strokes close up in a wide one.
                p.stroke = 0.05;
            }
            TextPreset::List => {
                p.font = "Poppins";
                p.size = 0.038;
                p.align = Align::Left;
                p.background = Some(DARK);
                p.lines = 12;
                p.weight = 700;
            }
            TextPreset::Kinetic => {
                p.font = "Archivo Black";
                p.size = 0.15;
                p.color = ACCENT;
                p.uppercase = true;
                p.lines = 2;
                p.stroke = STANDS_ALONE;
            }
            TextPreset::Cta => {
                p.size = 0.060;
                p.background = Some(DARK);
                p.position.y = safe.y + safe.h * 0.53;
                p.uppercase = true;
            }
            // Sizes and six-frame keyword entrance from NextPhase Editor V1's published measurements.
            TextPreset::Keyword => {
                p.size = 0.14;
                p.stroke = 0.0;
                p.lines = 1;
            }
            TextPreset::Chapter => {
                p.font = "Playfair Display";
                p.size = 0.126;
                p.weight = 700;
                p.stroke = 0.0;
                p.lines = 2;
            }
            TextPreset::Shock => {
                // Mostly a number, for less than a second: every stroke is wide.
                p.font = "Anton";
                p.size = 0.163;
                p.weight = 400;
                p.color = Color::rgb(242, 3, 10);
                p.uppercase = true;
                p.stroke = 0.0;
                p.lines = 1;
            }
            TextPreset::BlackCard => {
                p.font = "Inter";
                p.size = 0.05;
                p.weight = 600;
                p.stroke = 0.0;
                p.position = Point::new(0.5, 0.5);
                p.lines = 1;
            }
            TextPreset::Mega => {
                p.size = 0.52;
                p.weight = 900;
                p.color = Color::rgb(242, 3, 10);
                p.uppercase = true;
                p.stroke = 0.0;
                p.position = Point::new(0.5, 0.36);
                p.lines = 1;
            }
            TextPreset::Marker => {
                p.font = "Inter";
                p.size = 0.055;
                p.color = Color::rgb(28, 27, 30);
                p.stroke = 0.0;
                p.weight = 600;
            }
            TextPreset::Meter => {
                p.font = "Press Start 2P";
                p.size = 0.018;
                p.stroke = 0.0;
                p.lines = 1;
                p.weight = 400;
            }
            TextPreset::Plain => {
                p.font = "Inter";
                p.position = Point::CENTER;
                p.stroke = 0.0;
                p.weight = 400;
            }
        }
        p
    }
}

/// The seconds a text's repeating move takes a round.
const TEXT_LOOP: f64 = 1.2;

fn text_motion(item: &Item, text: &Text, t: f64, pose: Option<Pose>) -> (Motion, Anim, bool) {
    // Text with keys comes and goes by them alone, unless it says how long an animation takes.
    if let Some(pose) = pose
        && text.anim_secs.is_none()
    {
        let mut m: Motion = pose.into();
        let window = item.duration;
        repeat(&mut m, text.anim_loop, t - item.start, window, TEXT_LOOP);
        return (m, Anim::None, false);
    }
    // Plain text and meters ignore the old animations, as projects made before them expect.
    let quiet = matches!(text.preset, TextPreset::Plain | TextPreset::Meter);
    let plays = |anim: Anim| {
        anim != Anim::None
            && (!quiet
                || text.anim_secs.is_some()
                || matches!(
                    anim,
                    Anim::ZoomIn
                        | Anim::ZoomOut
                        | Anim::Spin
                        | Anim::Blur
                        | Anim::Bounce
                        | Anim::Flip
                ))
    };
    let side = match text.anim_secs {
        Some(seconds) => seconds.min(item.duration * 0.5),
        None => item.duration.min(0.6) / 2.0,
    };
    let duration = side as f32;
    let entering = ((t - item.start) as f32 / duration.max(0.001)).clamp(0.0, 1.0);
    let leaving =
        ((t - item.end() + f64::from(duration)) as f32 / duration.max(0.001)).clamp(0.0, 1.0);
    let exit = leaving > 0.0 && plays(text.anim_out);
    let (anim, progress) = if exit {
        (text.anim_out, leaving)
    } else if plays(text.anim_in) {
        (text.anim_in, entering)
    } else {
        (Anim::None, 1.0)
    };
    let mut m = motion(anim, progress, exit);
    if anim == Anim::Fade && !exit {
        if text.preset == TextPreset::LowerThird {
            m.x = -(1.0 - entering).powi(3) * 3.0;
        }
        if text.preset == TextPreset::Kinetic {
            m.scale = 1.0 + 0.28 * (1.0 - entering).powi(3);
        }
    }
    let from = if plays(text.anim_in) { side } else { 0.0 };
    let to = item.duration - if plays(text.anim_out) { side } else { 0.0 };
    let into = t - item.start - from;
    repeat(&mut m, text.anim_loop, into, to - from, TEXT_LOOP);
    if let Some(pose) = pose {
        m.alpha *= pose.opacity;
        m.reveal = m.reveal.min(pose.reveal);
        m.pose = Some(pose);
    }
    (m, anim, exit)
}

/// The turn, card flip and offset an animation adds around the text box `frame`.
fn animated(keyed: Transform, frame: Rect, (w, h): (u32, u32), m: Motion) -> Transform {
    let mut keyed = keyed;
    if m.rotate != 0.0 || m.scale_x != 1.0 {
        let (cx, cy) = (frame.x + frame.w * 0.5, frame.y + frame.h * 0.5);
        let turn = Transform::from_translate(-cx, -cy)
            .post_scale(m.scale_x, 1.0)
            .post_rotate(m.rotate % 360.0)
            .post_translate(cx, cy);
        keyed = keyed.pre_concat(turn);
    }
    keyed.post_translate(m.dx * w as f32, m.dy * h as f32)
}

fn center(
    layer_w: f32,
    layer_h: f32,
    w: f32,
    h: f32,
    position: Point,
    bounds: Rect,
    scale: f32,
) -> (f32, f32) {
    let (half_w, half_h) = (layer_w * scale / 2.0, layer_h * scale / 2.0);
    let x = if position.x.is_finite() {
        position.x * w
    } else {
        w / 2.0
    };
    let y = if position.y.is_finite() {
        position.y * h
    } else {
        h / 2.0
    };
    (
        x.clamp(
            bounds.x * w + half_w,
            ((bounds.x + bounds.w) * w - half_w).max(bounds.x * w + half_w),
        ),
        y.clamp(
            bounds.y * h + half_h,
            ((bounds.y + bounds.h) * h - half_h).max(bounds.y * h + half_h),
        ),
    )
}

/// A cached layer's key and dimensions.
#[derive(Clone, Copy)]
struct Built {
    key: u64,
    width: u32,
    height: u32,
}

/// Where `captions.position` aims: subtitles keep their own low default until it is changed.
fn requested_y(style: &CaptionStyle, safe: Rect) -> f32 {
    if style.mode == CaptionMode::Subtitle && style.position == 0.70 {
        safe.y + safe.h - 0.06
    } else {
        style.position
    }
}

/// Where to center a text layer, with optional bounds for fitting and position clamping.
fn text_place(text: &Text, defaults: &Preset, safe: Rect) -> (Point, Option<Rect>) {
    if text.preset == TextPreset::Plain
        && let Some(position) = text.position
    {
        return (position, None);
    }
    if text.preset == TextPreset::Callout {
        let point = callout_point(text, safe);
        return (
            Point::new(point.x - safe.w * 0.20, point.y - safe.h * 0.14),
            Some(safe),
        );
    }
    (
        text.position.unwrap_or(defaults.position),
        if text.position.is_some() {
            Some(Rect::FULL)
        } else {
            Some(safe)
        },
    )
}

/// One footprint shared by HUD drawing and caption avoidance. Explicit positions are centres.
fn meter_box(text: &Text, safe: Rect) -> Rect {
    let height = fraction(text.style.size.unwrap_or(0.028), 0.028).min(safe.h);
    let width = 0.34f32.min(safe.w);
    let position = text.position.unwrap_or(Point::new(
        safe.x.max(0.06) + width / 2.0,
        safe.y.max(0.06) + height / 2.0,
    ));
    let bounds = if text.position.is_some() {
        Rect::FULL
    } else {
        safe
    };
    Rect {
        x: (position.x - width / 2.0).clamp(bounds.x, (bounds.x + bounds.w - width).max(bounds.x)),
        y: (position.y - height / 2.0)
            .clamp(bounds.y, (bounds.y + bounds.h - height).max(bounds.y)),
        w: width,
        h: height,
    }
}

/// The point a callout's leader line ends on.
fn callout_point(text: &Text, safe: Rect) -> Point {
    text.position
        .unwrap_or(Point::new(safe.x + safe.w * 0.67, safe.y + safe.h * 0.56))
}

/// The fitted box in canvas fractions, before keyed motion.
fn layer_box(
    layer_w: u32,
    layer_h: u32,
    w: u32,
    h: u32,
    position: Point,
    bounds: Option<Rect>,
    scale: f32,
) -> Rect {
    let (frame, _) = layer_frame((layer_w, layer_h), (w, h), position, bounds, scale);
    normalized(frame, (w, h))
}

fn normalized(frame: Rect, (w, h): (u32, u32)) -> Rect {
    Rect {
        x: frame.x / w as f32,
        y: frame.y / h as f32,
        w: frame.w / w as f32,
        h: frame.h / h as f32,
    }
}

fn layer_frame(
    (lw, lh): (u32, u32),
    (w, h): (u32, u32),
    position: Point,
    bounds: Option<Rect>,
    scale: f32,
) -> (Rect, f32) {
    let (lw, lh, w, h) = (lw as f32, lh as f32, w as f32, h as f32);
    let (cx, cy, scale) = if let Some(bounds) = bounds {
        let scale = scale.min(bounds.w * w / lw).min(bounds.h * h / lh);
        let (cx, cy) = center(lw, lh, w, h, position, bounds, scale);
        (cx, cy, scale)
    } else {
        let px = |value: f32, side| {
            if value.is_finite() {
                value * side
            } else {
                side / 2.0
            }
        };
        (px(position.x, w), px(position.y, h), scale)
    };
    (
        Rect {
            x: cx - lw * scale / 2.0,
            y: cy - lh * scale / 2.0,
            w: lw * scale,
            h: lh * scale,
        },
        scale,
    )
}

fn placed_transform(frame: Rect, scale: f32) -> Transform {
    Transform::from_row(scale, 0.0, 0.0, scale, frame.x, frame.y)
}

fn item_transform(frame: Rect, canvas: (u32, u32), item: &Item, m: Motion) -> Transform {
    m.pose.map_or_else(Transform::identity, |pose| {
        affine(
            (frame.x, frame.y, frame.w, frame.h),
            canvas,
            item.motion.as_ref(),
            pose,
        )
        .pre_translate(-frame.x, -frame.y)
    })
}

pub(crate) fn transformed_region(frame: Rect, transform: Transform) -> Option<Rect> {
    if !transform.is_finite() {
        return None;
    }
    let rect =
        tiny_skia::Rect::from_xywh(frame.x, frame.y, frame.w, frame.h)?.transform(transform)?;
    Some(Rect {
        x: rect.x(),
        y: rect.y(),
        w: rect.width(),
        h: rect.height(),
    })
}

fn raster_bounds(
    layer: &Layer,
    transform: Transform,
    (reveal, lines): (f32, usize),
) -> Option<Rect> {
    let width = layer.image.width() as usize;
    let right = (width as f32 * reveal).ceil() as usize;
    let bottom = layer
        .line_bottoms
        .get(lines.saturating_sub(1))
        .map_or(layer.image.height() as usize, |y| y.ceil() as usize);
    let (mut x0, mut y0, mut x1, mut y1) = (right, bottom, 0, 0);
    for (y, row) in layer
        .image
        .data()
        .chunks_exact(width * 4)
        .take(bottom)
        .enumerate()
    {
        for (x, px) in row.as_chunks::<4>().0.iter().take(right).enumerate() {
            if px[3] > 0 {
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
    }
    if x0 >= x1 || y0 >= y1 {
        return None;
    }
    transformed_region(
        Rect {
            x: x0 as f32,
            y: y0 as f32,
            w: (x1 - x0) as f32,
            h: (y1 - y0) as f32,
        },
        transform,
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_layer(
    layer: &Layer,
    target: &mut PixmapMut<'_>,
    mask: &mut Option<Mask>,
    transform: Transform,
    m: Motion,
    anim: Anim,
    visible_lines: usize,
    marker: Option<(Color, f32)>,
) {
    if m.alpha <= 0.0 || m.reveal <= 0.0 {
        return;
    }
    let (width, height) = (layer.image.width() as f32, layer.image.height() as f32);
    if let Some((color, progress)) = marker {
        // Raster padding is 0.38 em; inset 0.13 leaves 0.25 em around the shaped text.
        let inset = layer.size * 0.13;
        let rect = Rect {
            x: inset,
            y: inset,
            w: (width - inset * 2.0) * progress,
            h: height - inset * 2.0,
        };
        if progress > 0.0
            && let Some(path) = raster::rounded_path(
                rect,
                4.0 * target.width() as f32 / 1080.0 / transform.sx.hypot(transform.ky),
            )
        {
            target.fill_path(
                &path,
                &raster::paint(color.with_alpha((color.a as f32 * 0.92 * m.alpha) as u8)),
                FillRule::Winding,
                transform,
                None,
            );
        }
    }
    let clipped = m.reveal < 1.0 || visible_lines < layer.line_bottoms.len();
    if clipped {
        if mask
            .as_ref()
            .is_none_or(|m| m.width() != target.width() || m.height() != target.height())
        {
            *mask = Mask::new(target.width(), target.height());
        }
        if let Some(mask) = mask.as_mut() {
            mask.clear();
            let bottom = layer
                .line_bottoms
                .get(visible_lines.saturating_sub(1))
                .copied()
                .unwrap_or(height);
            let mut path = PathBuilder::new();
            if anim == Anim::Typewriter && m.reveal < 1.0 {
                for r in layer
                    .glyphs
                    .iter()
                    .take((layer.glyphs.len() as f32 * m.reveal).ceil() as usize)
                    .filter(|r| r.y < bottom)
                {
                    if let Some(rect) =
                        tiny_skia::Rect::from_xywh(r.x, r.y, r.w, r.h.min(bottom - r.y))
                    {
                        path.push_rect(rect);
                    }
                }
            } else if let Some(rect) =
                tiny_skia::Rect::from_xywh(0.0, 0.0, width * m.reveal, bottom)
            {
                path.push_rect(rect);
            }
            if let Some(path) = path.finish() {
                mask.fill_path(&path, FillRule::Winding, true, transform);
            }
        }
    }
    target.draw_pixmap(
        0,
        0,
        layer.image.as_ref(),
        &PixmapPaint {
            opacity: m.alpha,
            quality: FilterQuality::Bilinear,
            ..PixmapPaint::default()
        },
        transform,
        if clipped { mask.as_ref() } else { None },
    );
}
