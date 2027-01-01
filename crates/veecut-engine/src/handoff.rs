//! An edit for another editor: FCPXML 1.10, which Final Cut Pro and DaVinci Resolve import, with
//! the captions beside it as SRT. The media stays where it is and is only pointed at.
//!
//! The order, cuts, speed, framing, volume and layers come along. What VeeCut draws itself does
//! not, and [`Handoff::left_out`] names it.

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::captions;
use crate::fsutil;
use crate::project::{
    Asset, AssetKind, AssetRole, Clip, Fit, Item, ItemBody, Look, Point, Project, Track, TrackKind,
};
use crate::render::math::cover_crop;

#[derive(Clone, Debug, PartialEq)]
pub struct Handoff {
    pub fcpxml: String,
    /// What stays in VeeCut, such as "2 titles", for the person to hear before they go on.
    pub left_out: Vec<String>,
}

/// The files [`save`] wrote.
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub fcpxml: PathBuf,
    /// The captions, when the edit has any.
    pub srt: Option<PathBuf>,
    pub left_out: Vec<String>,
}

/// Seconds as a fraction, the way FCPXML writes every time.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Time(i64, i64);

impl Time {
    fn new(num: i64, den: i64) -> Self {
        let (mut a, mut b) = (num.abs().max(1), den);
        if num == 0 {
            return Time(0, 1);
        }
        while b != 0 {
            (a, b) = (b, a % b);
        }
        Time(num / a, den / a)
    }

    fn plus(self, other: Time) -> Self {
        Time::new(self.0 * other.1 + other.0 * self.1, self.1 * other.1)
    }
}

impl fmt::Display for Time {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Time(num, 1) => write!(f, "{num}s"),
            Time(num, den) => write!(f, "{num}/{den}s"),
        }
    }
}

/// A frame rate as the length of one frame.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rate(i64, i64);

impl Rate {
    /// The rate editors know that is nearest to `fps`: phones and screen recorders store odd
    /// averages such as 29.83.
    fn of(fps: f64) -> Self {
        const KNOWN: [Rate; 15] = [
            Rate(1001, 24000),
            Rate(100, 2400),
            Rate(100, 2500),
            Rate(1001, 30000),
            Rate(100, 3000),
            Rate(100, 4800),
            Rate(100, 5000),
            Rate(1001, 60000),
            Rate(100, 6000),
            Rate(100, 9000),
            Rate(100, 10000),
            Rate(1001, 120000),
            Rate(100, 12000),
            Rate(1001, 240000),
            Rate(100, 24000),
        ];
        let off = |rate: &Rate| (rate.1 as f64 / rate.0 as f64 - fps).abs();
        KNOWN
            .into_iter()
            .min_by(|a, b| off(a).total_cmp(&off(b)))
            .expect("the list is not empty")
    }

    /// The frame nearest to `seconds`.
    fn frame(self, seconds: f64) -> i64 {
        (seconds * self.1 as f64 / self.0 as f64).round() as i64
    }

    fn time(self, frames: i64) -> Time {
        Time::new(frames * self.0, self.1)
    }
}

/// One element of the main storyline, with what is attached to it.
struct Host {
    /// Timeline frames it covers.
    from: i64,
    to: i64,
    /// Its own clock at `from`; attached clips are placed on it.
    local: Time,
    open: String,
    attached: String,
    close: &'static str,
}

struct Writer<'a> {
    project: &'a Project,
    dir: &'a Path,
    /// The timeline's rate.
    rate: Rate,
    /// Resource ids of the assets used so far, by asset id.
    assets: BTreeMap<&'a str, String>,
    resources: String,
    left_out: BTreeMap<&'static str, usize>,
}

/// The edit as FCPXML. Fails when nothing plays in it or a file it uses is missing.
pub fn fcpxml(project: &Project, project_dir: &Path) -> Result<Handoff> {
    let rate = Rate::of(project.canvas.fps);
    let mut writer = Writer {
        project,
        dir: project_dir,
        rate,
        assets: BTreeMap::new(),
        resources: String::new(),
        left_out: BTreeMap::new(),
    };
    if project.canvas.backdrop.is_some() {
        writer.leave_all("background behind the picture");
    }
    if project.hidden.is_some() {
        // The other editor gets the recordings themselves.
        writer.leave_all("cover over names, links and other text, which can be read there");
    }
    let end = rate.frame(project.duration());
    if end == 0 {
        bail!("there is nothing in this edit to hand over yet");
    }
    let mut hosts = Vec::new();
    for item in &project.main().items {
        let (from, to) = (rate.frame(item.start), rate.frame(item.end()));
        if to > from
            && let Some(clip) = item.clip()
        {
            hosts.push(writer.clip(project.main(), item, clip, from, to, None)?);
        }
    }
    // Something on another track can start after the last clip, or there is no clip at all.
    let covered = hosts.last().map_or(0, |host| host.to);
    if covered < end {
        hosts.push(Host {
            from: covered,
            to: end,
            local: Time(0, 1),
            open: format!(
                "<gap name=\"Gap\" offset=\"{}\" start=\"0s\" duration=\"{}\">",
                rate.time(covered),
                rate.time(end - covered)
            ),
            attached: String::new(),
            close: "</gap>",
        });
    }
    let (mut over, mut under) = (0, 0);
    for track in project.tracks.iter().skip(1) {
        let lane = match track.kind {
            TrackKind::Overlay => {
                over += 1;
                over
            }
            TrackKind::Audio => {
                under -= 1;
                under
            }
            TrackKind::Text => {
                writer.leave("title", track.items.len());
                continue;
            }
            // Captions go beside the file as SRT.
            TrackKind::Main | TrackKind::Captions => continue,
        };
        for item in &track.items {
            let Some(clip) = item.clip() else {
                let title = matches!(item.body, ItemBody::Text(_));
                writer.leave(
                    if title {
                        "title"
                    } else {
                        "shape or adjustment layer"
                    },
                    1,
                );
                continue;
            };
            let (from, to) = (rate.frame(item.start), rate.frame(item.end()).min(end));
            let Some(host) = hosts.iter_mut().rfind(|host| host.from <= from) else {
                continue;
            };
            if to <= from {
                continue;
            }
            let at = host.local.plus(rate.time(from - host.from));
            let made = writer.clip(track, item, clip, from, to, Some((lane, at)))?;
            let _ = writeln!(host.attached, "{}{}", made.open, made.close);
        }
    }

    let canvas = &project.canvas;
    let mut xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE fcpxml>\n<fcpxml version=\"1.10\">\n\
         <resources>\n\
         <format id=\"timeline\" frameDuration=\"{frame}\" width=\"{w}\" height=\"{h}\" colorSpace=\"1-1-1 (Rec. 709)\"/>\n\
         {resources}</resources>\n\
         <library>\n<event name=\"VeeCut\">\n<project name=\"{name}\">\n\
         <sequence format=\"timeline\" duration=\"{length}\" tcStart=\"0s\" tcFormat=\"NDF\" audioLayout=\"stereo\" audioRate=\"48k\">\n<spine>\n",
        w = canvas.width,
        h = canvas.height,
        frame = rate.time(1),
        resources = writer.resources,
        name = escape(&project.name),
        length = rate.time(end),
    );
    for host in &hosts {
        let _ = writeln!(xml, "{}\n{}{}", host.open, host.attached, host.close);
    }
    xml += "</spine>\n</sequence>\n</project>\n</event>\n</library>\n</fcpxml>\n";
    Ok(Handoff {
        fcpxml: xml,
        left_out: writer
            .left_out
            .into_iter()
            .map(|(thing, n)| match n {
                0 => thing.to_owned(),
                1 => format!("1 {thing}"),
                n => format!("{n} {thing}s"),
            })
            .collect(),
    })
}

/// Writes the hand-off to `out`, and the captions beside it with the same name and `.srt`.
pub fn save(project: &Project, project_dir: &Path, out: &Path) -> Result<Saved> {
    let handoff = fcpxml(project, project_dir)?;
    let beside = out.with_extension("srt");
    if beside.exists() && !out.exists() {
        bail!(
            "{} is there already and is not from a hand-off. Choose another name.",
            beside.display()
        );
    }
    if let Some(folder) = out.parent() {
        std::fs::create_dir_all(folder)
            .with_context(|| format!("creating {}", folder.display()))?;
    }
    fsutil::write_atomic(out, handoff.fcpxml.as_bytes())?;
    let srt = captions::to_srt(project);
    let srt = if srt.is_empty() {
        None
    } else {
        fsutil::write_atomic(&beside, srt.as_bytes())?;
        Some(beside)
    };
    Ok(Saved {
        fcpxml: out.to_owned(),
        srt,
        left_out: handoff.left_out,
    })
}

impl<'a> Writer<'a> {
    fn leave(&mut self, thing: &'static str, n: usize) {
        if n > 0 {
            *self.left_out.entry(thing).or_default() += n;
        }
    }

    /// Something left out that has no number, such as a look.
    fn leave_all(&mut self, thing: &'static str) {
        self.left_out.insert(thing, 0);
    }

    /// `item` for timeline frames `from..to`: on the main storyline or, with `attached`, in a
    /// lane at a time on its host's clock.
    fn clip(
        &mut self,
        track: &Track,
        item: &Item,
        clip: &'a Clip,
        from: i64,
        to: i64,
        attached: Option<(i32, Time)>,
    ) -> Result<Host> {
        let asset = self
            .project
            .asset(&clip.asset)
            .with_context(|| format!("no asset {:?}", clip.asset))?;
        let reference = self.asset(asset)?;
        self.note_what_stays(track, item, clip);

        let still = asset.kind == AssetKind::Image;
        // A clip that plays faster or slower has its own clock: source time over speed.
        let retimed = !still && (clip.speed - 1.0).abs() > 1e-6;
        let local = if still {
            Time(0, 1)
        } else if retimed {
            self.rate.time(self.rate.frame(clip.src_in / clip.speed))
        } else {
            let source = Rate::of(asset.fps);
            let source = if asset.fps > 0.0 { source } else { self.rate };
            source.time(source.frame(clip.src_in))
        };
        let tag = if still { "video" } else { "asset-clip" };
        let mut open = format!("<{tag} ref=\"{reference}\"");
        if let Some((lane, _)) = attached {
            let _ = write!(open, " lane=\"{lane}\"");
        }
        let offset = attached.map_or_else(|| self.rate.time(from), |(_, at)| at);
        let _ = write!(
            open,
            " offset=\"{offset}\" name=\"{}\" start=\"{local}\" duration=\"{}\"",
            escape(&file_name(asset)),
            self.rate.time(to - from)
        );
        if track.hidden {
            open += " enabled=\"0\"";
        }
        let sound = asset.has_audio || asset.kind == AssetKind::Audio;
        if track.kind == TrackKind::Audio && asset.kind == AssetKind::Video {
            open += " srcEnable=\"audio\"";
        }
        if sound {
            let role = match asset.role {
                AssetRole::Music => "music",
                AssetRole::Sfx => "effects",
                _ => "dialogue",
            };
            let _ = write!(open, " audioRole=\"{role}\"");
        }
        open.push('>');
        if retimed {
            let frames = self.rate.frame(asset.duration / clip.speed).max(to - from);
            let clock = self.rate.time(frames);
            let source = Time::new(
                clock.0 * (clip.speed * 1000.0).round() as i64,
                clock.1 * 1000,
            );
            let _ = write!(
                open,
                "<timeMap><timept time=\"0s\" value=\"0s\" interp=\"linear\"/><timept time=\"{clock}\" value=\"{source}\" interp=\"linear\"/></timeMap>"
            );
        }
        if track.kind.is_visual() && asset.kind != AssetKind::Audio {
            open += &self.framing(clip, asset);
        }
        if sound {
            let silent = track.kind == TrackKind::Overlay && !clip.heard;
            let gain = if clip.muted || track.muted || silent || clip.volume <= 0.0 {
                Some(-96.0)
            } else {
                Some(20.0 * clip.volume.log10()).filter(|db| db.abs() >= 0.05)
            };
            if let Some(db) = gain {
                let _ = write!(open, "<adjust-volume amount=\"{db:.1}dB\"/>");
            }
        }
        Ok(Host {
            from,
            to,
            local,
            open,
            attached: String::new(),
            close: if still { "</video>" } else { "</asset-clip>" },
        })
    }

    /// How the picture sits on the canvas: filled around its subject, whole, or as a small
    /// picture. FCPXML moves a picture in percent of the canvas height, up being positive.
    fn framing(&mut self, clip: &Clip, asset: &Asset) -> String {
        let (w, h) = (
            f64::from(self.project.canvas.width),
            f64::from(self.project.canvas.height),
        );
        let (pw, ph) = (f64::from(asset.width), f64::from(asset.height));
        if pw < 1.0 || ph < 1.0 {
            return String::new();
        }
        let percent = |dx: f64, dy: f64| format!("{:.3} {:.3}", dx / h * 100.0, -dy / h * 100.0);
        if let Some(frame) = clip.frame {
            let (fw, fh) = (f64::from(frame.w) * w, f64::from(frame.h) * h);
            let whole = (w / pw).min(h / ph);
            let scale = (fw / pw).min(fh / ph) / whole;
            let dx = f64::from(frame.x) * w + fw / 2.0 - w / 2.0;
            let dy = f64::from(frame.y) * h + fh / 2.0 - h / 2.0;
            return format!(
                "<adjust-conform type=\"fit\"/><adjust-transform position=\"{}\" scale=\"{scale:.4} {scale:.4}\"/>",
                percent(dx, dy)
            );
        }
        if clip.fit == Fit::Contain {
            return "<adjust-conform type=\"fit\"/>".into();
        }
        let focus = clip.focus.unwrap_or(Point::CENTER);
        let crop = cover_crop(pw, ph, w, h, f64::from(focus.x), f64::from(focus.y));
        let zoom = w / crop.w;
        let dx = (pw / 2.0 - crop.x) * zoom - w / 2.0;
        let dy = (ph / 2.0 - crop.y) * zoom - h / 2.0;
        let mut out = String::from("<adjust-conform type=\"fill\"/>");
        if dx.abs() >= 0.5 || dy.abs() >= 0.5 {
            let _ = write!(out, "<adjust-transform position=\"{}\"/>", percent(dx, dy));
        }
        out
    }

    /// Counts what this clip loses on the way.
    fn note_what_stays(&mut self, track: &Track, item: &Item, clip: &Clip) {
        self.leave(
            "zoom",
            clip.zooms.len() + usize::from(clip.ken_burns.is_some()),
        );
        self.leave("transition", usize::from(clip.transition.is_some()));
        self.leave("cut-out speaker", usize::from(clip.cut_out()));
        let blurred = clip.mask.is_some() && !clip.cut_out();
        self.leave("blurred background", usize::from(blurred));
        self.leave("crop", usize::from(clip.crop.is_some()));
        self.leave("turned clip", usize::from(clip.turn != 0));
        self.leave("mirrored clip", usize::from(clip.flip_x || clip.flip_y));
        self.leave("shape cut-out", usize::from(clip.shape.is_some()));
        self.leave("green screen", usize::from(clip.key.is_some()));
        self.leave("clip animation", usize::from(clip.anim.is_some()));
        self.leave("voice effect", usize::from(clip.voice.is_some()));
        self.leave("moving layer", usize::from(item.motion.is_some()));
        self.leave(
            "open rights check",
            usize::from(
                self.project
                    .sources
                    .get(&clip.asset)
                    .is_some_and(|source| source.blocks_final()),
            ),
        );
        if clip.grade.is_some()
            || clip.tune.is_some()
            || clip.filter.is_some()
            || !item.effects.is_empty()
            || self.project.look != Look::default()
        {
            self.leave_all("color and effects");
        }
        if clip.clean.is_some() {
            self.leave_all("voice clean-up");
        }
        if clip.duck && self.project.audio.duck_db > 0.0 && track.kind == TrackKind::Audio {
            self.leave_all("music getting quieter while someone speaks");
        }
        if clip.fade_in > 0.0 || clip.fade_out > 0.0 {
            self.leave_all("fades");
        }
    }

    /// The resource id of `asset`, described the first time it is used.
    fn asset(&mut self, asset: &'a Asset) -> Result<String> {
        if let Some(id) = self.assets.get(asset.id.as_str()) {
            return Ok(id.clone());
        }
        let path = self.project.asset_path(self.dir, asset);
        // Projects point at media with `../..`, which other editors may take literally.
        let Ok(path) = std::fs::canonicalize(&path) else {
            bail!(
                "{} is not where the project expects it. Find it first, so the other editor can.",
                path.display()
            );
        };
        let n = self.assets.len() + 1;
        let id = format!("media{n}");
        let video = asset.kind != AssetKind::Audio;
        let still = asset.kind == AssetKind::Image;
        let rate = Rate::of(asset.fps);
        let mut attributes = String::new();
        if video {
            // A still has no rate of its own.
            let frame = if still {
                "name=\"FFVideoFormatRateUndefined\"".to_owned()
            } else {
                format!("frameDuration=\"{}\"", rate.time(1))
            };
            let _ = writeln!(
                self.resources,
                "<format id=\"picture{n}\" {frame} width=\"{}\" height=\"{}\"/>",
                asset.width, asset.height
            );
            let _ = write!(
                attributes,
                " hasVideo=\"1\" videoSources=\"1\" format=\"picture{n}\""
            );
        }
        if asset.has_audio || !video {
            attributes += " hasAudio=\"1\" audioSources=\"1\"";
        }
        let length = if still {
            Time(0, 1)
        } else if video && asset.fps > 0.0 {
            rate.time(rate.frame(asset.duration))
        } else {
            self.rate.time(self.rate.frame(asset.duration))
        };
        let _ = writeln!(
            self.resources,
            "<asset id=\"{id}\" name=\"{}\" start=\"0s\" duration=\"{length}\"{attributes}><media-rep kind=\"original-media\" src=\"{}\"/></asset>",
            escape(&file_name(asset)),
            file_url(&path)
        );
        self.assets.insert(asset.id.as_str(), id.clone());
        Ok(id)
    }
}

fn file_name(asset: &Asset) -> String {
    asset
        .path
        .file_name()
        .unwrap_or(asset.path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// `path` as a `file://` URL, with everything but plain characters percent-encoded.
fn file_url(path: &Path) -> String {
    let text = path.to_string_lossy();
    // Windows puts this before a canonical path.
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    let text = text.replace('\\', "/");
    let mut url = String::from("file://");
    if !text.starts_with('/') {
        url.push('/');
    }
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'.' | b'_' | b'~' | b':' => {
                url.push(byte as char);
            }
            _ => {
                let _ = write!(url, "%{byte:02X}");
            }
        }
    }
    url
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::{self, Op};
    use crate::project::{Canvas, ItemBody, VideoKind};
    use serde_json::json;

    fn edit(dir: &Path) -> Project {
        let mut project = Project::new("Ana & Ben", VideoKind::default(), Canvas::vertical());
        for (id, name, kind, role, size, fps, sound) in [
            (
                "talk",
                "my talk #1.mp4",
                "video",
                "source",
                (1920, 1080),
                29.97,
                true,
            ),
            (
                "view",
                "view.mp4",
                "video",
                "broll",
                (1920, 1080),
                25.0,
                false,
            ),
            (
                "still",
                "photo.png",
                "image",
                "image",
                (800, 600),
                0.0,
                false,
            ),
            ("song", "song.mp3", "audio", "music", (0, 0), 0.0, true),
        ] {
            std::fs::write(dir.join(name), "x").unwrap();
            project.assets.push(
                serde_json::from_value(json!({
                    "id": id, "path": name, "kind": kind, "role": role, "duration": if kind == "image" { 0.0 } else { 60.0 },
                    "width": size.0, "height": size.1, "fps": fps, "has_audio": sound,
                }))
                .unwrap(),
            );
        }
        let overlay = project.track_of_kind(TrackKind::Overlay).unwrap();
        let overlay = project.tracks[overlay].id.clone();
        let music = project.track_of_kind(TrackKind::Audio).unwrap();
        let music = project.tracks[music].id.clone();
        for op in [
            json!({"op":"add_clip","asset":"talk","track":"main","src_in":10.0,"duration":2.0}),
            json!({"op":"add_clip","asset":"talk","track":"main","src_in":20.0,"duration":3.0}),
            json!({"op":"add_clip","asset":"view","track":overlay,"src_in":1.0,"duration":1.0,"start":2.5}),
            json!({"op":"add_clip","asset":"still","track":overlay,"duration":1.0,"start":4.0,"frame":{"x":0.5,"y":0.0,"w":0.5,"h":0.25}}),
            json!({"op":"add_clip","asset":"song","track":music,"start":0.0,"volume":0.5}),
            // Added music ends with the picture; someone pulled this one out by a second.
            json!({"op":"trim","item":"clip-5","end":6.0}),
        ] {
            let op: Op = serde_json::from_value(op).unwrap();
            ops::apply(&mut project, &op).unwrap();
        }
        project
    }

    #[test]
    fn cuts_layers_and_sound_arrive_at_the_same_times() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = edit(dir.path());
        project.tracks[0].items[0].clip_mut().unwrap().focus = Some(Point::new(0.0, 0.5));
        let made = fcpxml(&project, dir.path()).unwrap();
        let xml = &made.fcpxml;
        assert!(xml.contains("<project name=\"Ana &amp; Ben\">"));
        assert!(xml.contains("my%20talk%20%231.mp4"), "{xml}");
        // 10 s into a 29.97 fps file is frame 300; the clip fills the frame around its left edge.
        let clip = |text: &str| {
            xml.lines()
                .find(|line| line.contains(" offset=") && line.contains(text))
                .unwrap()
        };
        let first = clip("offset=\"0s\" name=\"my talk #1.mp4\"");
        assert!(
            first.contains("start=\"1001/100s\" duration=\"2s\""),
            "{first}"
        );
        assert!(
            first.contains("<adjust-conform type=\"fill\"/><adjust-transform position=\"60.764"),
            "{first}"
        );
        // 20 s is nearest to frame 599.
        let second = clip("offset=\"2s\" name=\"my talk #1.mp4\"");
        assert!(
            second.contains("start=\"599599/30000s\" duration=\"3s\""),
            "{second}"
        );
        // The cutaway starts 0.5 s into the second clip, on that clip's own clock.
        let view = clip("name=\"view.mp4\" start=");
        assert!(
            view.contains("lane=\"1\" offset=\"614599/30000s\""),
            "{view}"
        );
        assert!(view.contains("start=\"1s\" duration=\"1s\""), "{view}");
        // The picture in the top right quarter: right of the middle and above it.
        let still = clip("name=\"photo.png\" start=");
        assert!(still.contains("position=\"14.062 37.500\""), "{still}");
        // Music runs a second past the picture, over a gap.
        assert!(xml.contains("<gap name=\"Gap\" offset=\"5s\" start=\"0s\" duration=\"1s\">"));
        let song = clip("name=\"song.mp3\" start=");
        assert!(song.contains("lane=\"-1\" offset=\"1001/100s\""), "{song}");
        assert!(
            song.contains("audioRole=\"music\"") && song.contains("amount=\"-6.0dB\""),
            "{song}"
        );
        assert!(
            made.left_out
                .contains(&"music getting quieter while someone speaks".to_owned())
        );
    }

    #[test]
    fn an_overlay_is_silent_until_heard_and_what_veecut_draws_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = edit(dir.path());
        let mut change = |op| {
            ops::apply(&mut project, &serde_json::from_value(op).unwrap()).unwrap();
            fcpxml(&project, dir.path()).unwrap()
        };
        let talk = |made: &Handoff| {
            let lane = |line: &&str| line.contains(" lane=") && line.contains("my talk #1.mp4");
            made.fcpxml.lines().find(lane).unwrap().to_owned()
        };
        let made = change(json!({"op":"add_clip","asset":"talk","track":"broll","duration":1.0}));
        assert!(
            talk(&made).contains("amount=\"-96.0dB\""),
            "{}",
            talk(&made)
        );
        let id = "clip-6";
        let made = change(json!({"op":"patch","item":id,"patch":{"heard":true}}));
        assert!(!talk(&made).contains("adjust-volume"), "{}", talk(&made));
        change(json!({"op":"set","path":"/canvas/backdrop","value":{"blur":{"amount":0.5}}}));
        let made = change(json!({"op":"patch","item":id,"patch":{
            "crop":{"x":0.1,"y":0.0,"w":0.5,"h":1.0}, "flip_x":true, "tune":{"tint":0.2}, "shape":{},
            "key":{}, "clean":0.5, "voice":"radio", "anim":{"enter":"pop"}, "effects":[{"fx":"dust"}],
        }}));
        for thing in [
            "background behind the picture",
            "1 crop",
            "1 mirrored clip",
            "color and effects",
            "1 shape cut-out",
            "1 green screen",
            "voice clean-up",
            "1 voice effect",
            "1 clip animation",
        ] {
            assert!(
                made.left_out.iter().any(|t| t == thing),
                "{thing}: {:?}",
                made.left_out
            );
        }
    }

    #[test]
    fn a_retimed_clip_keeps_its_source_and_a_missing_file_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = edit(dir.path());
        project.tracks[0].items[1].clip_mut().unwrap().speed = 2.0;
        let xml = fcpxml(&project, dir.path()).unwrap().fcpxml;
        let fast = xml.lines().find(|line| line.contains("<timeMap>")).unwrap();
        // Source second 20 at double speed is second 10 on the clip's clock.
        assert!(fast.contains("start=\"10s\" duration=\"3s\""), "{fast}");
        assert!(fast.contains("time=\"30s\" value=\"60s\""), "{fast}");
        std::fs::remove_file(dir.path().join("view.mp4")).unwrap();
        let error = fcpxml(&project, dir.path()).unwrap_err().to_string();
        assert!(error.contains("view.mp4"), "{error}");
        let empty = Project::new("Empty", VideoKind::default(), Canvas::square());
        assert!(fcpxml(&empty, dir.path()).is_err());
    }

    #[test]
    fn odd_frame_rates_take_the_nearest_one_editors_know() {
        assert_eq!(Rate::of(29.83), Rate(1001, 30000));
        assert_eq!(Rate::of(30.0), Rate(100, 3000));
        assert_eq!(Rate::of(23.976), Rate(1001, 24000));
        assert_eq!(Rate::of(59.94), Rate(1001, 60000));
        assert_eq!(Time::new(6006, 600), Time(1001, 100));
        assert_eq!(Time::new(0, 24000).to_string(), "0s");
        assert_eq!(
            file_url(Path::new("/Users/a b/ñ.mp4")),
            "file:///Users/a%20b/%C3%B1.mp4"
        );
        assert_eq!(
            file_url(Path::new(r"\\?\C:\Videos\a.mp4")),
            "file:///C:/Videos/a.mp4"
        );
    }

    #[test]
    fn captions_go_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut project = edit(dir.path());
        let out = dir.path().join("out/edit.fcpxml");
        assert_eq!(save(&project, dir.path(), &out).unwrap().srt, None);
        let captions = project.track_of_kind(TrackKind::Captions).unwrap();
        project.tracks[captions].items.push(Item::new(
            "cap-1",
            0.5,
            1.0,
            ItemBody::Caption(crate::project::Caption {
                words: vec![crate::project::Word {
                    text: "Hello".into(),
                    start: 0.0,
                    end: 1.0,
                    emphasis: false,
                }],
            }),
        ));
        let saved = save(&project, dir.path(), &out).unwrap();
        let srt = std::fs::read_to_string(saved.srt.unwrap()).unwrap();
        assert!(
            srt.contains("00:00:00,500 --> 00:00:01,500\nHello"),
            "{srt}"
        );
    }
}
