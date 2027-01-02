//! The picture: something shown beside the speaker, cutaways, a hidden spot, camera, colour, shape.

use anyhow::{Context, Result, bail};
use serde_json::json;

use super::place::{Side, around, beside, overlap};
use super::said::Said;
use super::{Edit, Report, nothing, quote};
use crate::derive::{self, Job};
use crate::hide;
use crate::look;
use crate::ops::{self, Op};
use crate::project::{
    Adjust, AssetKind, AssetRole, Backdrop, Canvas, CaptionMode, CaptionStyle, Color, Effect, Fit,
    Fx, Item, ItemBody, LookPreset, Point, Project, Rect, Shape, ShapeKind, Stroke, TextPreset,
    TrackKind, VideoKind, Zoom,
};
use crate::recipes::{self, Camera, count};
use crate::skills;
use crate::stickers;

/// An overlay track above the others with nothing on it between `from` and `to`.
pub(super) fn free_track(p: &mut Project, name: &str, from: f64, to: f64) -> Result<String> {
    ops::free_track(p, TrackKind::Overlay, name, from, to)
}

/// Puts the black bars back above everything after a picture went on top of them.
pub(super) fn raise_bars(p: &mut Project) -> Result<()> {
    let Some(item) = p.item(BARS).cloned() else {
        return Ok(());
    };
    ops::apply(p, &Op::Delete { item: BARS.into() })?;
    let track = free_track(p, "Bars", item.start, item.end())?;
    ops::apply(p, &Op::AddItem { track, item })?;
    Ok(())
}

pub(super) fn sticker(edit: &mut Edit) -> Result<Report> {
    let words = edit.values.text("sticker").expect("required");
    let Some(sticker) = stickers::find(&words) else {
        let near: Vec<&str> = stickers::search(&words)
            .iter()
            .map(|s| s.name)
            .take(3)
            .collect();
        if near.is_empty() {
            bail!(
                "There is no sticker for {}. `veecut sticker` lists them.",
                quote(&words, 40)
            );
        }
        bail!(
            "There is no sticker for {}. Close ones: {}.",
            quote(&words, 40),
            near.join(", ")
        );
    };
    edit.find_faces()?;
    let put = stickers::Put {
        seconds: edit.values.seconds("seconds").unwrap_or(3.0),
        ..stickers::Put::at(edit.values.seconds("at").unwrap_or(edit.scene.at))
    };
    let id = stickers::add(&mut edit.p, edit.scene.dir(), sticker, &put)?;
    let start = edit.p.item(&id).map_or(put.at, |item| item.start);
    edit.changed.push(id);
    edit.look_at = Some(start + 1.0);
    raise_bars(&mut edit.p)?;
    Ok((
        format!("Added the {} sticker", sticker.name),
        Some(format!("at {}", super::clock(start))),
    ))
}

/// Pictures and clips in Files that nothing shows yet.
pub(super) fn unused(p: &Project) -> Vec<&str> {
    p.assets
        .iter()
        .filter(|asset| {
            asset.kind != AssetKind::Audio
                && !stickers::is_picture(asset)
                && !matches!(
                    asset.role,
                    AssetRole::Mask | AssetRole::Logo | AssetRole::Voice
                )
                && !p
                    .tracks
                    .iter()
                    .flat_map(|track| &track.items)
                    .filter_map(Item::clip)
                    .any(|clip| clip.asset == asset.id)
        })
        .map(|asset| asset.id.as_str())
        .collect()
}

pub(super) fn file_name(p: &Project, asset: &str) -> String {
    p.asset(asset)
        .and_then(|asset| asset.path.file_name())
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// When something is shown: while `phrase` is said, or from `at` (the playhead) for `seconds`.
pub(super) fn when(edit: &mut Edit, lasts: f64) -> Result<(f64, f64)> {
    let end = edit.length();
    let given = edit.values.seconds("seconds");
    let (from, to) = match edit.values.text("phrase") {
        Some(phrase) => {
            let at = edit.scene.at;
            let (a, b) = edit.said()?.once(&phrase, at)?;
            let from = (a - 0.1).max(0.0);
            (from, from + given.unwrap_or((b - from + 0.4).max(2.0)))
        }
        None => {
            let at = edit.values.seconds("at").unwrap_or(edit.scene.at);
            (at, at + given.unwrap_or(lasts))
        }
    };
    let (from, lasts) = edit.time_for(from, to - from)?;
    Ok((from, (from + lasts).min(end)))
}

/// Where a video laid over the edit begins: past the slate and the black it opens with.
pub(super) fn opening(edit: &Edit, asset: &str) -> f64 {
    let video = edit.p.asset(asset).filter(|a| a.kind == AssetKind::Video);
    video.map_or(0.0, |video| {
        let file = edit.p.asset_path(edit.scene.dir(), video);
        recipes::shows_from(&file, video.duration, 0.0, video.duration.min(1.0))
    })
}

pub(super) fn here(edit: &mut Edit) -> Result<Report> {
    let asset = edit.file("file", AssetRole::Image)?.expect("required");
    let (from, to) = when(edit, 3.0)?;
    edit.find_faces()?;
    let side = match edit.values.choice("side") {
        "left" => Side::Left,
        "right" => Side::Right,
        "top" => Side::Top,
        "bottom" => Side::Bottom,
        _ => Side::Clear,
    };
    let full = edit.values.choice("side") == "full";
    let footage = edit.p.asset(&asset).context("the picture vanished")?;
    let (kind, longest) = (footage.kind, footage.duration);
    let aspect = if footage.height == 0 {
        1.0
    } else {
        footage.width as f32 / footage.height as f32
    };
    let (begins, to) = match kind {
        AssetKind::Image => (0.0, to),
        _ if full => (0.0, to.min(from + longest)),
        _ => {
            let begins = opening(edit, &asset);
            (begins, to.min(from + longest - begins))
        }
    };
    let canvas = (edit.p.canvas.width, edit.p.canvas.height);
    let mut graphics = edit.graphics();
    let busy = edit.busy(&mut graphics, from, to, "");
    let frame = if full {
        None
    } else {
        beside(&busy, canvas, aspect, side)
    };
    let name = file_name(&edit.p, &asset);
    edit.look_at = Some((from + to) / 2.0);
    let track = free_track(&mut edit.p, "Pictures", from, to)?;
    let Some(frame) = frame else {
        if !full {
            edit.warnings.push(
                "There is no room beside the face there, so the picture fills the screen.".into(),
            );
        }
        let id = recipes::cut_away(
            edit.scene.dir(),
            &mut edit.p,
            &asset,
            &track,
            from,
            to - from,
        )?;
        raise_bars(&mut edit.p)?;
        edit.changed.push(id);
        return Ok((
            format!("Showed {name}"),
            Some(format!("{} to {}", super::clock(from), super::clock(to))),
        ));
    };
    let done = ops::apply(
        &mut edit.p,
        &Op::AddClip {
            asset,
            track: Some(track),
            start: Some(from),
            index: None,
            src_in: begins,
            duration: Some(to - from),
            frame: Some(frame),
            volume: None,
            duck: None,
        },
    )?;
    let fade = 0.2f64.min((to - from) / 4.0);
    ops::apply(
        &mut edit.p,
        &Op::Patch {
            item: done.items[0].clone(),
            patch: json!({ "radius": 0.02, "fade_in": fade, "fade_out": fade, "muted": true }),
        },
    )?;
    edit.changed.extend(done.items);
    raise_bars(&mut edit.p)?;
    if busy.faces.is_empty()
        && edit.p.kind != VideoKind::Tutorial
        && super::cuts::on_camera(&edit.p)
    {
        edit.warnings
            .push("VeeCut found no face there, so check that nothing is covered.".into());
    }
    let place = match (frame.x + frame.w / 2.0, frame.y + frame.h / 2.0) {
        (x, _) if x < 0.42 => "left",
        (x, _) if x > 0.58 => "right",
        (_, y) if y < 0.5 => "top",
        _ => "bottom",
    };
    Ok((
        format!("Put {name} on the {place}"),
        Some(format!("{} to {}", super::clock(from), super::clock(to))),
    ))
}

/// Sentence starts where a cutaway fits: after the hook, not at the very end, and not over
/// another picture.
pub(super) fn moments(p: &Project, said: Option<&Said>) -> Vec<(f64, f64)> {
    let end = super::length(p);
    let covered: Vec<(f64, f64)> = p
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Overlay && !track.hidden)
        .flat_map(|track| &track.items)
        .filter(|item| item.clip().is_some())
        .map(|item| (item.start, item.end()))
        .collect();
    let starts: Vec<(f64, f64)> = match said {
        Some(said) => said
            .words
            .sentences()
            .iter()
            .map(|s| (s.start, s.end))
            .collect(),
        None => p
            .main()
            .items
            .iter()
            .map(|item| (item.start, item.end()))
            .collect(),
    };
    starts
        .into_iter()
        .map(|(a, b)| (a, a + (b - a).clamp(1.5, 3.0)))
        .filter(|&(a, b)| a >= 3.0 && b < end - 0.5)
        .filter(|&(a, b)| covered.iter().all(|c| c.1 <= a - 0.5 || c.0 >= b + 0.5))
        .collect()
}

pub(super) fn broll(edit: &mut Edit) -> Result<Report> {
    let files: Vec<String> = match edit.file("file", AssetRole::Broll)? {
        Some(asset) => vec![asset],
        None => unused(&edit.p).into_iter().map(str::to_string).collect(),
    };
    if files.is_empty() {
        bail!("Every picture and clip in Files is in the video already. Add one to Files first.");
    }
    let said = if recipes::speakers(&edit.p).is_empty() {
        None
    } else {
        Some(edit.said()?)
    };
    let spots = moments(&edit.p, said.as_ref());
    if spots.is_empty() {
        return nothing("There is no line long enough to cover with footage.");
    }
    let n = files.len().min(spots.len());
    for (k, asset) in files.iter().take(n).enumerate() {
        let (from, to) = spots[k * spots.len() / n];
        let track = free_track(&mut edit.p, "B-roll", from, to)?;
        let id = recipes::cut_away(
            edit.scene.dir(),
            &mut edit.p,
            asset,
            &track,
            from,
            to - from,
        )?;
        edit.changed.push(id);
        edit.look_at.get_or_insert(from + 0.5);
    }
    raise_bars(&mut edit.p)?;
    if n < files.len() {
        edit.warnings.push(format!(
            "{} did not fit: there are more files than lines to cover.",
            count(files.len() - n, "file")
        ));
    }
    Ok((
        format!("Added {}", count(n, "B-roll shot")),
        Some(String::new()),
    ))
}

/// The part of the canvas an area name means.
fn area(name: &str) -> Rect {
    let (w, h) = (0.38, 0.16);
    let (x, y, w, h) = match name {
        "top_left" => (0.0, 0.0, w, h),
        "top" => (0.0, 0.0, 1.0, h),
        "top_right" => (1.0 - w, 0.0, w, h),
        "left" => (0.0, 0.0, w, 1.0),
        "right" => (1.0 - w, 0.0, w, 1.0),
        "bottom_left" => (0.0, 1.0 - h, w, h),
        "bottom" => (0.0, 1.0 - h, 1.0, h),
        "bottom_right" => (1.0 - w, 1.0 - h, w, h),
        _ => (0.3, 0.38, 0.4, 0.24),
    };
    Rect { x, y, w, h }
}

pub(super) fn hide(edit: &mut Edit) -> Result<Report> {
    let mut frame = area(edit.values.choice("area"));
    let drawn = ["x", "y", "w", "h"].map(|id| edit.values.given(id).is_some());
    if drawn != [false; 4] {
        if drawn != [true; 4] {
            bail!("Give all of x, y, w and h, as fractions of the picture.");
        }
        let [x, y, w, h] = ["x", "y", "w", "h"].map(|id| edit.values.number(id) as f32);
        frame = Rect {
            x,
            y,
            w: w.min(1.0 - x),
            h: h.min(1.0 - y),
        };
        if frame.w < 0.01 || frame.h < 0.01 {
            bail!("That box is too small to hide anything.");
        }
    }
    let end = edit.length();
    let from = edit.values.seconds("from").unwrap_or(0.0);
    let to = edit.values.seconds("to").unwrap_or(end).min(end);
    if to - from < 0.1 {
        bail!(
            "Choose a time inside the video, which is {} long.",
            super::clock(end)
        );
    }
    let track = free_track(&mut edit.p, "Effects", from, to)?;
    let id = edit.p.new_id("adjust");
    let mut item = Item::new(
        id.clone(),
        from,
        to - from,
        ItemBody::Adjust(Adjust { frame: Some(frame) }),
    );
    item.effects = vec![Effect {
        fx: Fx::Blur,
        amount: 1.0,
        size: 0.03,
        speed: 0.0,
        color: None,
        seed: 0,
    }];
    ops::apply(&mut edit.p, &Op::AddItem { track, item })?;
    edit.changed.push(id);
    edit.look_at = Some(from + ((to - from) / 2.0).min(1.0));
    let place = if drawn[0] {
        "that spot".to_string()
    } else {
        let label = super::list::choice_label("hide_this", "area", edit.values.choice("area"));
        format!("the {}", label.to_lowercase())
    };
    Ok((
        format!("Blurred {place}"),
        Some(if to - from > end - 0.1 {
            "the whole video".into()
        } else {
            format!("{} to {}", super::clock(from), super::clock(to))
        }),
    ))
}

/// Covers text in the recordings themselves, wherever it shows.
pub(super) fn hide_text(edit: &mut Edit) -> Result<Report> {
    /// Names to tell about by name.
    const NAMED: usize = 12;
    let text = edit
        .values
        .text("text")
        .filter(|text| !text.trim().is_empty());
    let split = |text: &str| -> Vec<String> {
        let texts = text
            .split([',', ';', '\n'])
            .map(|text| text.trim().to_owned());
        texts.filter(|text| !text.is_empty()).collect()
    };
    let what = match (edit.values.choice("what"), text) {
        ("nothing", text) => {
            let Some(hidden) = &mut edit.p.hidden else {
                return nothing("No text is covered.");
            };
            let before = hidden.what.len();
            if let Some(text) = text {
                let texts = split(&text);
                hidden
                    .what
                    .retain(|what| !texts.iter().any(|t| t.eq_ignore_ascii_case(what)));
                if hidden.what.len() == before {
                    return nothing("That is not covered.");
                }
            } else {
                hidden.what.clear();
            }
            if hidden.what.is_empty() {
                edit.p.hidden = None;
                return Ok(("Showed the text on the screen again".into(), None));
            }
            Vec::new()
        }
        (_, Some(text)) => {
            let texts = text
                .split([',', ';', '\n'])
                .map(|text| text.trim().to_owned());
            let texts: Vec<String> = texts.filter(|text| !text.is_empty()).collect();
            // Two letters are in half of all words.
            if let Some(short) = texts
                .iter()
                .find(|t| t.chars().filter(|c| c.is_alphanumeric()).count() < 3)
            {
                bail!("{} is too short to find on a screen.", quote(short, 40));
            }
            texts
        }
        ("text", None) => bail!("Say which words on the screen to cover."),
        (group, None) => vec![group.to_owned()],
    };
    if !hide::ready() {
        bail!("VeeCut can read text in a picture on a Mac and on Windows only.");
    }
    let group = |what: &str| super::list::choice_label("hide_text", "what", what).to_lowercase();
    let named = |what: Vec<&String>| {
        let one = |what: &&String| match hide::GROUPS.contains(&&***what) {
            true => group(what),
            false => quote(what, 40),
        };
        what.iter().map(one).collect::<Vec<_>>().join(", ")
    };
    let has = |what: &String| {
        edit.p
            .hidden
            .iter()
            .any(|hidden| hidden.what.contains(what))
    };
    if !what.is_empty() && what.iter().all(has) && hide::unread(&edit.p).is_empty() {
        return nothing(format!(
            "Already covered: {}.",
            named(what.iter().collect())
        ));
    }
    let doing = "Reading the text on the screen";
    (edit.progress)(doing);
    let (progress, mut told) = (&mut *edit.progress, 0);
    let mut job = Job {
        ws: edit.scene.ws,
        dir: edit.scene.dir(),
        stop: edit.stop,
        progress: &mut |done| {
            let tens = (done * 20.0) as u32 * 5;
            if tens > told && tens < 100 {
                told = tens;
                progress(&format!("{doing}: {tens}%"));
            }
        },
    };
    let covered = hide::hide(&mut job, &mut edit.p, &what);
    edit.gate()?;
    let covered = covered?;
    if what.is_empty() {
        let left = edit
            .p
            .hidden
            .iter()
            .flat_map(|hidden| &hidden.what)
            .map(|w| quote(w, 40));
        let left: Vec<String> = left.collect();
        return Ok((
            format!("Showed it again. Still covered: {}", left.join(", ")),
            None,
        ));
    }
    let missing = named(covered.missing.iter().collect());
    if covered.missing.len() == what.len() {
        return nothing(format!(
            "VeeCut did not find this on the screen: {missing}."
        ));
    }
    if !missing.is_empty() {
        edit.warnings
            .push(format!("Not found on the screen: {missing}."));
    }
    let list = |names: &[String]| {
        let more = names.len().saturating_sub(NAMED);
        let mut said = names[..names.len() - more].join(", ");
        if more > 0 {
            said += &format!(" and {more} more");
        }
        said
    };
    if what.iter().any(|what| what == "names") {
        if !covered.names.is_empty() {
            edit.warnings
                .push(format!("Covered: {}.", list(&covered.names)));
        }
        if !covered.maybe.is_empty() {
            // All of them: what is left out here would stay readable without a word.
            let maybe = covered.maybe.join(", ");
            edit.warnings.push(format!(
                "Not covered, and maybe names too: {maybe}. Say \"hide\" and the name."
            ));
        }
    }
    let letters = |text: &str| text.chars().filter(|c| c.is_alphanumeric()).count();
    let short = |text: &&String| {
        letters(text) <= 4
            && !hide::GROUPS.contains(&&***text)
            && !covered.missing.contains(text)
            && !text.contains(char::is_lowercase)
    };
    let short: Vec<&String> = what.iter().filter(short).collect();
    if !short.is_empty() {
        edit.warnings.push(format!(
            "Short names are missed most, so some places can still show {}. Look for them.",
            named(short)
        ));
    }
    edit.warnings.push("Watch the video before you post it. Names can be missed or misread, and faces and pictures are not covered.".into());
    let first = edit.p.main().items.iter().find_map(|item| {
        let clip = item.clip()?;
        let spots = edit.p.hidden.as_ref()?.spots.get(&clip.asset)?;
        let spot = spots
            .iter()
            .find(|s| s.to > clip.src_in && s.from < clip.src_out(item.duration))?;
        Some(item.start + ((spot.from - clip.src_in) / clip.speed.max(0.01)).max(0.0))
    });
    edit.look_at = first.map(|at| at + 0.1);
    let found = what.iter().filter(|what| !covered.missing.contains(what));
    let found = named(found.collect());
    let places = match covered.places {
        0 | 1 => "in one place at a time".to_string(),
        n => format!("in up to {n} places at once"),
    };
    Ok((format!("Covered {found} on the screen, {places}"), None))
}

pub(super) fn punch_ins(edit: &mut Edit) -> Result<Report> {
    let stronger = match edit.values.choice("strength") {
        "soft" => 0.55,
        "strong" => 1.6,
        _ => 1.0,
    };
    if ["at", "phrase"]
        .iter()
        .any(|id| edit.values.given(id).is_some())
    {
        return zoom_in(edit, stronger);
    }
    if !super::cuts::on_camera(&edit.p) {
        bail!("Zooms need someone talking to the camera.");
    }
    let said = edit.said()?;
    edit.find_faces()?;
    let mut camera = Camera::for_kind(edit.p.kind);
    // The zooms people made stay. Those VeeCut put there make room for the new ones.
    let own: std::collections::BTreeMap<String, Vec<Zoom>> = (edit.p.main().items.iter())
        .filter_map(|item| {
            let clip = item.clip()?;
            let own = (clip.zooms.iter()).filter(|zoom| !recipes::punched(&edit.p, clip, zoom));
            Some((item.id.clone(), own.cloned().collect::<Vec<_>>()))
        })
        .filter(|(_, zooms)| !zooms.is_empty())
        .collect();
    camera.scale = 1.0 + (camera.scale - 1.0) * stronger;
    let gaps: Vec<(f64, bool)> = said
        .words
        .words
        .windows(2)
        .filter(|pair| (0.0..0.6).contains(&(pair[1].start - pair[0].end)))
        .map(|pair| {
            let phrase_end = pair[0].text.ends_with([',', '.', ';', ':', '?', '!'])
                || pair[1].start - pair[0].end >= 0.12;
            ((pair[0].end + pair[1].start) / 2.0, phrase_end)
        })
        .collect();
    let voices: Vec<String> = recipes::speakers(&edit.p)
        .iter()
        .map(|asset| asset.id.clone())
        .collect();
    let mut next = edit.p.clone();
    // Zooms measure the edit's length, so music that runs on must not count.
    next.tracks.truncate(1);
    let centers: std::collections::BTreeMap<_, _> = edit
        .p
        .faces
        .iter()
        .filter_map(|(id, track)| Some((id.clone(), crate::analyze::focus(track)?)))
        .collect();
    for item in &mut next.main_mut().items {
        if let Some(clip) = item.clip_mut() {
            clip.zooms.clear();
            clip.focus = clip.focus.or(centers.get(&clip.asset).copied());
        }
    }
    recipes::punch_between(&mut next, &gaps, camera);
    recipes::aim_clips_at_faces(&mut next);
    let by_hand = recipes::aimed_by_hand(&edit.p);
    for id in &by_hand {
        let own = edit
            .p
            .item(id)
            .and_then(Item::clip)
            .and_then(|clip| clip.focus);
        if let Some(clip) = next.item_mut(id).and_then(Item::clip_mut) {
            clip.focus = own;
        }
    }
    let mut ops = Vec::new();
    let mut n = 0;
    for item in &next.main().items {
        let Some(clip) = item.clip().filter(|clip| voices.contains(&clip.asset)) else {
            continue;
        };
        let own = own.get(&item.id).map_or(&[][..], Vec::as_slice);
        let free = |zoom: &&Zoom| {
            let apart = |o: &Zoom| o.at + o.duration <= zoom.at || o.at >= zoom.at + zoom.duration;
            own.iter().all(apart)
        };
        let new: Vec<&Zoom> = clip.zooms.iter().filter(free).collect();
        n += new.len();
        if let Some(first) = new.first() {
            edit.changed.push(item.id.clone());
            edit.look_at.get_or_insert(item.start + first.at);
        }
        let mut zooms: Vec<&Zoom> = own.iter().chain(new).collect();
        zooms.sort_by(|a, b| a.at.total_cmp(&b.at));
        ops.push(Op::Patch {
            item: item.id.clone(),
            patch: json!({ "zooms": zooms, "focus": clip.focus }),
        });
    }
    if n == 0 {
        return nothing(match own.is_empty() {
            true => "The shots are too short for zooms.",
            false => "Your own zooms leave no room for more.",
        });
    }
    ops::apply_all(&mut edit.p, &ops)?;
    recipes::faces::keep_whole(&mut edit.p, &by_hand)?;
    if edit.p.main() == edit.scene.project.main() {
        return nothing("The zooms are already there.");
    }
    reframe(edit, WHOLE)?;
    let kept: usize = own.values().map(Vec::len).sum();
    let detail = match kept {
        0 => String::new(),
        1 => "your own zoom stays".into(),
        _ => "your own zooms stay".into(),
    };
    let before = edit
        .scene
        .project
        .main()
        .items
        .iter()
        .filter_map(Item::clip);
    let before: usize = before.map(|clip| clip.zooms.len()).sum();
    // "Less zoom"
    let title = match stronger < 1.0 && before > kept {
        true => "Made the zooms softer".into(),
        false => format!("Added {}", count(n, "zoom")),
    };
    Ok((title, Some(detail)))
}

/// One zoom at one moment, toward whoever is there. Another one in its place makes room for it.
fn zoom_in(edit: &mut Edit, stronger: f32) -> Result<Report> {
    let (from, to) = when(edit, 2.5)?;
    edit.find_faces()?;
    let shown = edit.p.main_at(from).map(|(_, item)| item.clone());
    let Some(item) = shown.filter(|item| item.clip().is_some()) else {
        bail!("Nothing is on screen at {}.", super::clock(from));
    };
    // A cut right behind it would make a jump of it, so it begins a little earlier then.
    let from = from.min(item.end() - 1.0).max(item.start);
    let mut zoom = Zoom {
        at: from - item.start,
        duration: to.min(item.end()) - from,
        scale: 1.0 + 0.3 * stronger,
        focus: None,
        ease: 0.3,
    };
    zoom.focus = beside_faces(edit, &item, from, to)?;
    let mut aimed = edit.p.clone();
    let clip = aimed
        .main_mut()
        .items
        .iter_mut()
        .find(|other| other.id == item.id);
    if let Some(clip) = clip.and_then(Item::clip_mut) {
        let face = edit.p.faces.get(&clip.asset);
        clip.focus = clip
            .focus
            .or(face.and_then(|track| crate::analyze::focus(track)));
        clip.zooms = vec![zoom.clone()];
    }
    recipes::aim_clips_at_faces(&mut aimed);
    let clip = aimed.item(&item.id).and_then(Item::clip);
    zoom.focus = clip.and_then(|clip| clip.zooms[0].focus);
    let apart = |o: &&Zoom| o.at + o.duration <= zoom.at || o.at >= zoom.at + zoom.duration;
    let zooms = &item.clip().expect("just checked").zooms;
    let mut zooms: Vec<&Zoom> = zooms.iter().filter(apart).chain([&zoom]).collect();
    zooms.sort_by(|a, b| a.at.total_cmp(&b.at));
    let op = Op::Patch {
        item: item.id.clone(),
        patch: json!({ "zooms": zooms }),
    };
    ops::apply(&mut edit.p, &op)?;
    reframe(edit, &[(from, to)])?;
    edit.look_at = Some(from + 0.6);
    edit.changed.push(item.id);
    let lasts = super::seconds(zoom.duration);
    Ok((
        format!("Zoomed in at {}", super::clock(from)),
        Some(format!("for {lasts}")),
    ))
}

/// The moments a request is about, in timeline seconds. It leaves the rest of the edit alone.
pub(super) type Within<'a> = &'a [(f64, f64)];
pub(super) const WHOLE: Within = &[(0.0, f64::INFINITY)];

fn is_within(item: &Item, moments: Within) -> bool {
    let mut moments = moments.iter();
    moments.any(|&(from, to)| item.start < to - 0.01 && item.end() > from + 0.01)
}

/// What a zoom between two moments goes to when it is nobody's face: on a screen where the pointer
/// is or something changes, or else its middle, and in other footage what there is to see.
fn beside_faces(edit: &mut Edit, item: &Item, from: f64, to: f64) -> Result<Option<Point>> {
    let clip = item.clip().expect("the caller chose a clip");
    let asset = edit.p.asset(&clip.asset);
    let Some(asset) = asset.filter(|asset| asset.kind == AssetKind::Video) else {
        return Ok(None);
    };
    let file = edit.p.asset_path(edit.scene.dir(), asset);
    let source = |t: f64| clip.src_in + (t.min(item.end()) - item.start) * clip.speed;
    let ids = [item.id.clone()];
    if screens(edit, &ids)?.contains(&clip.asset) {
        let there = derive::on_screen(&file, (source(from), source(to)))?;
        return Ok(Some(there.unwrap_or(Point::CENTER)));
    }
    let seen = (edit.p.faces.get(&clip.asset)).is_some_and(|faces| !faces.is_empty());
    if clip.focus.is_some() || seen {
        return Ok(None);
    }
    let aims = derive::aims(edit.scene.ws, edit.scene.dir(), edit.stop, &edit.p, &ids);
    Ok(aims.into_iter().next().flatten())
}

/// Nudges shots whose new framing left no place for a caption, the way a recipe finishes.
pub(super) fn reframe(edit: &mut Edit, moments: Within) -> Result<()> {
    let mut ops = edit.graphics().caption_reframes(&edit.p, false);
    ops.retain(|op| match op {
        Op::Patch { item, .. } => (edit.p.item(item)).is_some_and(|item| is_within(item, moments)),
        _ => true,
    });
    ops::apply_all(&mut edit.p, &ops)?;
    Ok(())
}

/// The black bars of the cinematic look: one box whose thick edges are the bars.
pub const BARS: &str = "cinema-bars";

pub(super) fn has_bars(p: &Project) -> bool {
    p.item(BARS).is_some()
}

pub(super) fn remove_bars(p: &mut Project) -> Result<()> {
    ops::apply(p, &Op::Delete { item: BARS.into() })?;
    Ok(())
}

pub(super) fn cinematic(edit: &mut Edit) -> Result<Report> {
    let (contrast, saturation, vignette) = match edit.values.choice("strength") {
        "soft" => (0.06, -0.04, 0.15),
        "strong" => (0.2, -0.12, 0.45),
        _ => (0.12, -0.08, 0.3),
    };
    // Its blue shadows would take the warmth out of a dark shot again.
    let mut clips = edit.p.main().items.iter().filter_map(Item::clip);
    let warm = clips.any(|clip| clip.tune.is_some_and(|tune| tune.temperature > 0.0));
    let preset = if warm {
        LookPreset::Warm
    } else {
        LookPreset::TealOrange
    };
    ops::apply(
        &mut edit.p,
        &Op::Set {
            path: "/look".into(),
            value: json!({
                "preset": preset, "brightness": 0.0, "contrast": contrast,
                "saturation": saturation, "temperature": 0.0, "vignette": vignette,
            }),
        },
    )?;
    if edit.p.item(BARS).is_some() {
        ops::apply(&mut edit.p, &Op::Delete { item: BARS.into() })?;
    }
    if edit.values.choice("bars") == "on" {
        let end = edit.length();
        let shape = edit.p.canvas.width as f32 / edit.p.canvas.height as f32;
        // The 2.39:1 frame of a cinema screen; in a tall video it would leave a slit.
        let bar = if shape > 1.2 {
            ((1.0 - shape / 2.39) / 2.0).max(0.05)
        } else {
            0.065
        };
        let track = free_track(&mut edit.p, "Bars", 0.0, end)?;
        let item = Item::new(
            BARS,
            0.0,
            end,
            ItemBody::Shape(Shape {
                kind: ShapeKind::Rect,
                frame: Some(Rect {
                    x: -0.5,
                    y: bar / 2.0,
                    w: 2.0,
                    h: 1.0 - bar,
                }),
                fill: None,
                stroke: Some(Stroke {
                    color: Color::BLACK,
                    width: bar,
                }),
                radius: 0.0,
                anim: None,
            }),
        );
        ops::apply(&mut edit.p, &Op::AddItem { track, item })?;
        edit.changed.push(BARS.into());
    }
    if edit.p == *edit.scene.project {
        return nothing("The video already has that look.");
    }
    edit.look_at = Some(edit.scene.at);
    Ok(("Made it cinematic".into(), Some(String::new())))
}

/// Installed looks: the id `skills apply` takes and a short name.
pub(super) fn styles(ws: &crate::workspace::Workspace) -> Vec<(String, String)> {
    skills::installed_skills(ws)
        .unwrap_or_default()
        .into_iter()
        .filter(|skill| skill.has_look)
        .map(|skill| {
            let short = skill.name.strip_prefix("veecut-").unwrap_or(&skill.name);
            let short = short.replace(['-', '_'], " ");
            (skill.name, short)
        })
        .collect()
}

pub(super) fn apply_style(edit: &mut Edit) -> Result<Report> {
    let wanted = edit.values.text("style").expect("required");
    let known = styles(edit.scene.ws);
    let same = |name: &str| name.eq_ignore_ascii_case(wanted.trim());
    let Some((id, short)) = known
        .iter()
        .find(|(id, short)| same(id) || same(short))
        .cloned()
    else {
        bail!(
            "There is no style {}. You have {}.",
            quote(&wanted, 40),
            match known.as_slice() {
                [] => "none yet".to_string(),
                all => all
                    .iter()
                    .map(|(_, short)| short.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            }
        );
    };
    let skill = skills::installed_skill(edit.scene.ws, &id)?;
    look::apply(
        edit.scene.ws,
        &mut edit.p,
        edit.scene.dir(),
        &skill.dir,
        &look::ApplyInput::default(),
    )?;
    if edit.p == *edit.scene.project {
        return nothing(format!("The video already has the {short} style."));
    }
    edit.look_at = Some(edit.scene.at);
    Ok((format!("Applied {short}"), Some(String::new())))
}

pub(super) fn change_shape(edit: &mut Edit) -> Result<Report> {
    let shape = edit.values.choice("shape");
    let wanted = Canvas::from_aspect(shape).expect("a checked choice");
    let fill = edit.values.given("fill");
    let old = edit.p.canvas.clone();
    if (old.width, old.height) == (wanted.width, wanted.height) && fill.is_none() {
        return nothing(format!("The video is already {shape}."));
    }
    edit.find_faces()?;
    let by_hand = recipes::aimed_by_hand(&edit.p);
    ops::apply(
        &mut edit.p,
        &Op::Set {
            path: "/canvas".into(),
            value: json!(Canvas {
                width: wanted.width,
                height: wanted.height,
                backdrop: match fill {
                    Some("bars") => None,
                    // The sides soft, unless the person has chosen something for them.
                    Some("whole") => old.backdrop.clone().or(Some(Backdrop::Blur {
                        amount: super::frame::SOFT,
                    })),
                    _ => old.backdrop.clone(),
                },
                ..old.clone()
            }),
        },
    )?;
    let (whole, let_go) = derive::let_go(edit.scene.ws, edit.scene.dir(), &edit.p)?;
    if !let_go.is_empty() {
        let changes = derive::changes(&edit.p, &whole);
        ops::apply_all(&mut edit.p, &changes)?;
        edit.warnings.push(format!(
            "{} the whole picture again. Say “keep me in the middle” to follow in the new shape.",
            match let_go.len() {
                1 => "One clip that followed you shows".to_string(),
                n => format!("{n} clips that followed you show"),
            }
        ));
    }
    let whole = matches!(fill, Some("bars" | "whole"));
    let ratio = |w: u32, h: u32| w as f32 / h.max(1) as f32;
    // Nobody said how the footage fills the new shape. A screen shows whole, as there are words up
    // to its edges. Of anything else the part stays that has the most to see in it.
    let cut: Vec<String> = (edit.p.main().items.iter())
        .filter(|item| !whole && recipes::cuts_much(&edit.p, item))
        .map(|item| item.id.clone())
        .collect();
    let screens = match fill {
        None => screens(edit, &cut)?,
        Some(_) => Vec::new(),
    };
    if !screens.is_empty() && edit.p.canvas.backdrop.is_none() {
        let backdrop = Some(Backdrop::Blur {
            amount: super::frame::SOFT,
        });
        let canvas = Canvas {
            backdrop,
            ..edit.p.canvas.clone()
        };
        let set = Op::Set {
            path: "/canvas".into(),
            value: json!(canvas),
        };
        ops::apply(&mut edit.p, &set)?;
    }
    let aims = aims(edit, &cut, &screens);
    let (before, after) = (
        ratio(old.width, old.height),
        ratio(wanted.width, wanted.height),
    );
    let mut ops = Vec::new();
    let mut lost = Vec::new();
    for item in &edit.p.main().items {
        let Some(clip) = item.clip() else { continue };
        let whole = whole || screens.contains(&clip.asset);
        let mut patch = json!({});
        if fill.is_some() || whole {
            patch["fit"] = json!(if whole { Fit::Contain } else { Fit::Cover });
        }
        let face = edit
            .p
            .faces
            .get(&clip.asset)
            .and_then(|track| crate::analyze::focus(track));
        let aim = face.or_else(|| *aims.get(&item.id)?);
        if clip.focus.is_none()
            && let Some(aim) = aim
        {
            patch["focus"] = json!(aim);
        }
        if patch != json!({}) {
            ops.push(Op::Patch {
                item: item.id.clone(),
                patch,
            });
        }
        if face.is_none() && !whole && cut.contains(&item.id) {
            lost.push(item.start);
        }
    }
    // A picture laid over the video keeps its own shape.
    for item in edit
        .p
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Overlay)
        .flat_map(|track| &track.items)
    {
        let frame = item.clip().and_then(|clip| clip.frame);
        // Half of a split screen stays half, and one over everything stays over everything.
        let own = |frame: &Rect| {
            super::frame::side_of(*frame).is_none() && (frame.w < 0.99 || frame.h < 0.99)
        };
        if let Some(frame) = frame.filter(own) {
            let mut h = frame.h * after / before;
            let mut w = frame.w;
            if h > 0.6 {
                (w, h) = (w * 0.6 / h, 0.6);
            }
            // One wider than the video stays where it reaches over both sides.
            let hold = |v: f32, size: f32| match size < 1.0 {
                true => v.clamp(0.0, 1.0 - size),
                false => v,
            };
            ops.push(Op::Patch {
                item: item.id.clone(),
                patch: json!({ "frame": Rect {
                    x: hold(frame.x + (frame.w - w) / 2.0, w),
                    y: hold(frame.y + (frame.h - h) / 2.0, h),
                    w,
                    h,
                } }),
            });
        }
    }
    ops::apply_all(&mut edit.p, &ops)?;
    // Of several people the one who speaks shows.
    let unsure = recipes::follow(&mut edit.p, &by_hand)?;
    edit.warnings.extend(recipes::unsure_note(&unsure));
    super::text::in_new_shape(edit)?;
    super::captions::in_new_shape(edit)?;
    let mut aimed = edit.p.clone();
    recipes::aim_clips_at_faces(&mut aimed);
    let ops: Vec<Op> = (aimed.main().items.iter().zip(&edit.p.main().items))
        .filter(|(new, old)| new != old)
        .filter_map(|(new, old)| {
            let clip = new.clip()?;
            let focus = match by_hand.contains(&new.id) {
                true => old.clip()?.focus,
                false => clip.focus,
            };
            Some(Op::Patch {
                item: new.id.clone(),
                patch: json!({ "zooms": clip.zooms, "focus": focus }),
            })
        })
        .collect();
    ops::apply_all(&mut edit.p, &ops)?;
    recipes::faces::keep_whole(&mut edit.p, &by_hand)?;
    super::frame::turn_halves(edit, before, after)?;
    captions_beside(edit, &old)?;
    keep_clear(edit, WHOLE)?;
    reframe(edit, WHOLE)?;
    super::captions::in_one_place(&mut edit.p)?;
    let ops = crate::matte::realign(&edit.p);
    ops::apply_all(&mut edit.p, &ops)?;
    room_behind(edit)?;
    if !lost.is_empty() {
        edit.warnings.push(format!(
            "A lot of the picture is cut off now {}. Say “without cropping” to show all of it.",
            recipes::at_clocks(&lost)
        ));
    }
    edit.look_at = Some(edit.scene.at);
    Ok((
        match shape {
            "9:16" => "Now vertical",
            "16:9" => "Now wide",
            "1:1" => "Now square",
            _ => "Now 4:5, for the feed",
        }
        .into(),
        Some(format!("{}×{}", wanted.width, wanted.height)),
    ))
}

/// The files behind `clips` that show a screen or slides.
fn screens(edit: &mut Edit, clips: &[String]) -> Result<Vec<String>> {
    /// A face this tall is somebody in front of the camera. In a recording of a screen it is small
    /// and in a corner.
    const PERSON: f32 = 0.25;
    let mut files: Vec<&str> = (clips.iter())
        .filter_map(|id| Some(edit.p.item(id)?.clip()?.asset.as_str()))
        .collect();
    files.sort_unstable();
    files.dedup();
    if edit.p.kind == VideoKind::Tutorial || files.is_empty() {
        return Ok(files.into_iter().map(str::to_owned).collect());
    }
    let person = |id: &str| {
        let faces = edit.p.faces.get(id).map_or(&[][..], Vec::as_slice);
        let mut tall: Vec<f32> = faces.iter().map(|face| face.h).collect();
        tall.sort_by(f32::total_cmp);
        tall.get(tall.len() / 2).is_some_and(|tall| *tall >= PERSON)
    };
    let look: Vec<_> = (files.iter())
        .filter(|id| !person(id))
        .filter_map(|id| edit.p.asset(id))
        .filter(|asset| asset.kind == AssetKind::Video)
        .map(|asset| (asset, edit.p.asset_path(edit.scene.dir(), asset)))
        .collect();
    (edit.progress)("Looking at the footage");
    let seen = recipes::by_fours(&look, |(asset, file)| {
        let shows = crate::analyze::shows(file, asset.duration);
        shows.is_ok_and(|shows| shows == crate::analyze::Shows::Screen)
    });
    edit.gate()?;
    let screens = look.iter().zip(seen).filter(|(_, screen)| *screen);
    Ok(screens.map(|((asset, _), _)| asset.id.clone()).collect())
}

/// Where the `clips` that lose much of their picture are aimed when nobody's face says it.
fn aims(
    edit: &mut Edit,
    clips: &[String],
    screens: &[String],
) -> std::collections::HashMap<String, Option<Point>> {
    let unaimed = |id: &&String| {
        let clip = edit.p.item(id).and_then(Item::clip);
        clip.is_some_and(|clip| {
            clip.focus.is_none()
                && !screens.contains(&clip.asset)
                && (edit.p.faces.get(&clip.asset)).is_none_or(Vec::is_empty)
        })
    };
    let clips: Vec<String> = clips.iter().filter(unaimed).cloned().collect();
    if clips.is_empty() {
        return Default::default();
    }
    let aims = derive::aims(edit.scene.ws, edit.scene.dir(), edit.stop, &edit.p, &clips);
    clips.into_iter().zip(aims).collect()
}

/// The middle of the room below a wide picture that a tall video shows whole, as a fraction of the
/// height. None when the picture fills the video.
fn below_picture(p: &Project, canvas: &Canvas) -> Option<f32> {
    let shown = canvas.width as f32 / canvas.height as f32;
    let mut end = 0.0f32;
    for clip in p.main().items.iter().filter_map(Item::clip) {
        let asset = p.asset(&clip.asset).filter(|asset| asset.height > 0)?;
        let picture = asset.width as f32 / asset.height as f32;
        if clip.fit != Fit::Contain || picture <= shown {
            return None;
        }
        end = end.max(0.5 + shown / picture / 2.0);
    }
    let safe = crate::graphics::safe_area(canvas);
    let room = safe.y + safe.h - end;
    (end > 0.0 && room >= 0.1).then_some(end + room / 2.0)
}

/// Captions stand under a wide picture that a tall video shows whole, not on it. When the picture
/// fills the video again they go back to where they usually are.
fn captions_beside(edit: &mut Edit, old: &Canvas) -> Result<()> {
    let at = edit.p.captions.position;
    let near = |place: Option<f32>| place.is_some_and(|place| (place - at).abs() < 0.005);
    let place = match below_picture(&edit.p, &edit.p.canvas) {
        // On the picture, which is as far above the middle as below it.
        Some(below) if (1.0 - below..below).contains(&at) || at > below => below,
        Some(_) => return Ok(()),
        None if near(below_picture(edit.scene.project, old)) => {
            let low =
                edit.p.kind == VideoKind::Tutorial || edit.p.captions.mode == CaptionMode::Subtitle;
            if low {
                0.88
            } else {
                CaptionStyle::default().position
            }
        }
        None => return Ok(()),
    };
    ops::apply(
        &mut edit.p,
        &Op::Set {
            path: "/captions/position".into(),
            value: json!(place),
        },
    )?;
    Ok(())
}

/// The large words behind somebody need room beside or above the head. Without it they go, with
/// the cut-out in front of them, and the person hears of it.
fn room_behind(edit: &mut Edit) -> Result<()> {
    /// This much of the words has to show.
    const SHOWS: f32 = 0.45;
    let words: Vec<Item> = (edit.p.tracks.iter())
        .filter(|track| !track.hidden)
        .flat_map(|track| &track.items)
        .filter(|item| matches!(&item.body, ItemBody::Text(t) if t.preset == TextPreset::Mega))
        .cloned()
        .collect();
    if words.is_empty() {
        return Ok(());
    }
    let mut graphics = edit.graphics();
    let canvas = edit.p.canvas.clone();
    let size = (canvas.width, canvas.height);
    for item in words {
        let (Some(face), Some(text)) = (
            around(&crate::graphics::faces_between(
                &edit.p,
                item.start,
                item.end(),
            )),
            graphics.text_box(&canvas, &item, size),
        ) else {
            continue;
        };
        // With the hair and the ears.
        let head = Rect {
            x: face.x - face.w * 0.15,
            y: face.y - face.h * 0.35,
            w: face.w * 1.3,
            h: 1.0,
        };
        let shows = |text: Rect| 1.0 - overlap(text, head) / (text.w * text.h).max(1e-6);
        if shows(text) >= SHOWS {
            continue;
        }
        let above = Rect {
            y: head.y - text.h * 0.6,
            ..text
        };
        if above.y >= 0.02 {
            ops::apply(
                &mut edit.p,
                &Op::Patch {
                    item: item.id.clone(),
                    patch: json!({ "position": Point::new(0.5, above.y + above.h / 2.0) }),
                },
            )?;
            continue;
        }
        let front: Vec<String> = (edit.p.tracks.iter())
            .filter(|track| track.kind == TrackKind::Overlay)
            .flat_map(|track| &track.items)
            .filter(|front| front.clip().is_some_and(crate::project::Clip::cut_out))
            .filter(|front| {
                (front.start - item.start).abs() < 0.1 && (front.end() - item.end()).abs() < 0.1
            })
            .map(|front| front.id.clone())
            .collect();
        for id in front.into_iter().chain([item.id.clone()]) {
            ops::apply(&mut edit.p, &Op::Delete { item: id })?;
        }
        if let ItemBody::Text(text) = &item.body {
            edit.warnings.push(format!(
                "{} is off the video at {}: there is no room for it behind the head in this shape.",
                quote(&text.text, 40),
                super::clock(item.start)
            ));
        }
    }
    Ok(())
}

/// Text and pictures during `moments` that lie on a face now move off it.
pub(super) fn keep_clear(edit: &mut Edit, moments: Within) -> Result<()> {
    if edit.p.faces.is_empty() {
        return Ok(());
    }
    let mut graphics = edit.graphics();
    let canvas = edit.p.canvas.clone();
    let size = (canvas.width, canvas.height);
    let layers: Vec<Item> = edit
        .p
        .tracks
        .iter()
        .filter(|track| matches!(track.kind, TrackKind::Text | TrackKind::Overlay))
        .flat_map(|track| &track.items)
        .filter(|item| is_within(item, moments))
        .cloned()
        .collect();
    for item in layers {
        let busy = edit.busy(&mut graphics, item.start, item.end(), &item.id);
        let Some(face) = around(&busy.faces) else {
            continue;
        };
        let covers = |r: Rect| {
            r.x < face.x + face.w
                && r.x + r.w > face.x
                && r.y < face.y + face.h
                && r.y + r.h > face.y
        };
        match &item.body {
            ItemBody::Text(text) if text.position.is_some() && item.motion.is_none() => {
                if graphics.text_box(&canvas, &item, size).is_some_and(covers) {
                    edit.place_text(&item.id, text.position.expect("checked"), false)?;
                }
            }
            ItemBody::Clip(clip) if item.motion.is_none() => {
                // Half of a split screen stays half, whoever talks in the other one.
                let half = |frame: Rect| frame.w > 0.99 || frame.h > 0.99;
                let frame = clip.frame.filter(|frame| covers(*frame) && !half(*frame));
                if let Some(frame) = frame {
                    let aspect = frame.w * canvas.width as f32 / (frame.h * canvas.height as f32);
                    if let Some(frame) = beside(&busy, size, aspect, Side::Clear) {
                        ops::apply(
                            &mut edit.p,
                            &Op::Patch {
                                item: item.id.clone(),
                                patch: json!({ "frame": frame }),
                            },
                        )?;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// The longest stretch of the edit with nothing but the speaker on screen.
pub(super) fn bare_stretch(p: &Project) -> f64 {
    let mut covered: Vec<(f64, f64)> = p
        .tracks
        .iter()
        .filter(|track| track.kind == TrackKind::Overlay && !track.hidden)
        .flat_map(|track| &track.items)
        .filter(|item| item.clip().is_some())
        .map(|item| (item.start, item.end()))
        .collect();
    covered.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut longest, mut at) = (0.0f64, 0.0f64);
    for (from, to) in covered {
        longest = longest.max(from - at);
        at = at.max(to);
    }
    longest.max(super::length(p) - at)
}
