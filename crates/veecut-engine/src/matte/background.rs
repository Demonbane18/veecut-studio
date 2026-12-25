//! Blurs or takes away what is behind the people in an edit, over any number of cuts. Each clip
//! gets a `mask` of its own, so its speed, crop, moves and mirror keep working and nothing is
//! copied to another track. How strong the blur is stands in the project alone: changing it needs
//! no new mask.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::Instant;

use anyhow::{Context, Result, bail, ensure};

use super::masks::{Masked, Plan, Stretch, workers};
use super::model::Finder;
use super::{Size, adopt, finder};
use crate::analyze;
use crate::derive::{Job, Made, TimeMap, made};
use crate::ops::{self, Op};
use crate::project::{AssetKind, Backdrop, Clip, Item, Mask, Project};

/// Which clips to work on.
#[derive(Clone, Copy, Debug)]
pub enum Part<'a> {
    /// Every main-track video with a person in it.
    Whole,
    /// The same between two timeline seconds. A clip that goes on past one is split there.
    Range(f64, f64),
    /// These clips, on any picture track.
    Clips(&'a [String]),
}

/// Source seconds around a clip in which a face says that somebody is in it: they may look away.
const AROUND: f64 = 5.0;
/// A mask this empty has nobody in it.
const NOBODY: f64 = 0.01;
/// A cut this close to the end of a range is that end.
const NEAR: f64 = 0.1;

/// Blurs the background, from barely soft just above 0 to only its colors at 1.
pub fn blur_background(job: &mut Job, project: &Project, part: Part, amount: f32) -> Result<Made> {
    ensure!(
        amount > 0.0 && amount <= 1.0,
        "The blur must be above 0 and at most 1."
    );
    dress(job, project, part, amount, None)
}

/// Takes the background away. On the main track `behind` shows there instead, or what the canvas
/// has already; on a layer above, whatever is below it.
pub fn remove_background(
    job: &mut Job,
    project: &Project,
    part: Part,
    behind: Option<Backdrop>,
) -> Result<Made> {
    if let Some(Backdrop::Blur { amount }) = behind {
        return blur_background(job, project, part, amount.max(0.05));
    }
    dress(job, project, part, 0.0, behind)
}

/// Shows the background as it was filmed again.
pub fn restore_background(project: &Project, part: Part) -> Result<Made> {
    let (mut next, clips) = choose(project, part)?;
    let mut items = Vec::new();
    for id in clips {
        if clip(&mut next, &id)?.mask.take().is_some() {
            items.push(id);
        }
    }
    ensure!(!items.is_empty(), "The background is as it was filmed.");
    Ok(Made {
        project: made::checked(project, &next)?,
        said: "The background is as it was filmed again".into(),
        items,
        moved: TimeMap::default(),
    })
}

fn dress(
    job: &mut Job,
    project: &Project,
    part: Part,
    blur: f32,
    behind: Option<Backdrop>,
) -> Result<Made> {
    let finder = finder();
    let (mut next, mut clips) = choose(project, part)?;
    let all = clips.len();
    if !matches!(part, Part::Clips(_)) {
        find_faces(job, &mut next, &clips)?;
        clips.retain(|id| somebody(&next, id));
    }
    let bare: Vec<String> = (clips.iter())
        .filter(|id| !has_mask(&next, job, id))
        .cloned()
        .collect();
    let stretches: Vec<Stretch> = (bare.iter())
        .map(|id| stretch(&next, job.dir, id))
        .collect::<Result<_>>()?;
    let plan = Plan::new(job.dir, next.canvas.fps, &finder, &stretches)?;
    if plan.work().is_some() {
        finder.prepare(job.stop)?;
    }
    let masks = plan.make(job, &finder)?;
    for ((id, stretch), mask) in bare.iter().zip(&stretches).zip(&masks) {
        if mask.cover(stretch.from, stretch.to) < NOBODY {
            clips.retain(|clip| clip != id);
            continue;
        }
        let Masked { file, from, .. } = mask;
        let asset = adopt(job.ws, &mut next, job.dir, file)?;
        clip(&mut next, id)?.mask = Some(Mask {
            asset,
            offset: *from,
            outline: 0.0,
            blur,
        });
    }
    ensure!(
        !clips.is_empty(),
        match part {
            Part::Clips(_) => "Nobody was found in this clip.",
            _ => "Nobody was found in front of the camera. Select a clip to try it anyway.",
        }
    );
    for id in &clips {
        clip(&mut next, id)?.mask.as_mut().expect("just made").blur = blur;
    }
    if behind.is_some()
        && next
            .main()
            .items
            .iter()
            .any(|item| clips.contains(&item.id))
    {
        next.canvas.backdrop = behind;
    }
    let mut said = String::from(if blur > 0.0 {
        "Blurred the background"
    } else {
        "Took the background away"
    });
    match all - clips.len() {
        0 => {}
        1 => said.push_str(". 1 clip without a person stays as it is"),
        n => said.push_str(&format!(". {n} clips without a person stay as they are")),
    }
    Ok(Made {
        project: made::checked(project, &next)?,
        said,
        items: clips,
        moved: TimeMap::default(),
    })
}

/// The project, split at the ends of a range, and the ids of the clips in question.
fn choose(project: &Project, part: Part) -> Result<(Project, Vec<String>)> {
    let mut next = project.clone();
    let video = |p: &Project, item: &Item| {
        let asset = item.clip().and_then(|clip| p.asset(&clip.asset));
        asset.is_some_and(|asset| asset.kind == AssetKind::Video)
    };
    let (from, to) = match part {
        Part::Clips(ids) => {
            for id in ids {
                let (track, item) = next
                    .find(id)
                    .with_context(|| format!("There is no clip {id:?} in this project."))?;
                let track = &next.tracks[track];
                ensure!(
                    track.kind.is_visual() && video(&next, &track.items[item]),
                    "This works on videos, not on pictures, text or sounds."
                );
            }
            return Ok((next, ids.to_vec()));
        }
        Part::Whole => (0.0, f64::INFINITY),
        Part::Range(from, to) => (from, to),
    };
    ensure!(
        from >= 0.0 && to > from,
        "The end must come after the start."
    );
    let cuts = |p: &Project| -> Vec<f64> {
        let items = &p.main().items;
        items.iter().flat_map(|i| [i.start, i.end()]).collect()
    };
    let end = cuts(&next).into_iter().fold(0.0, f64::max);
    ensure!(from < end, "The video is over by then.");
    // From the back: a split leaves what is before it alone.
    let mut ends = [to.min(end), from];
    for at in &mut ends {
        match cuts(&next).iter().find(|cut| (**cut - *at).abs() < NEAR) {
            Some(cut) => *at = *cut,
            None => {
                let track = Some(next.main().id.clone());
                ops::apply(&mut next, &Op::Split { at: *at, track })?;
            }
        }
    }
    let [to, from] = ends;
    let inside = |item: &&Item| item.start > from - 1e-6 && item.end() < to + 1e-6;
    let clips: Vec<String> = (next.main().items.iter())
        .filter(inside)
        .filter(|item| video(&next, item))
        .map(|item| item.id.clone())
        .collect();
    ensure!(!clips.is_empty(), "There is no video in this part.");
    Ok((next, clips))
}

fn clip<'p>(p: &'p mut Project, id: &str) -> Result<&'p mut Clip> {
    p.item_mut(id)
        .and_then(Item::clip_mut)
        .with_context(|| format!("There is no clip {id:?} in this project."))
}

/// Looks for faces in the videos nobody looked for them in yet.
fn find_faces(job: &Job, p: &mut Project, clips: &[String]) -> Result<()> {
    let mut unknown: BTreeMap<String, Stretch> = BTreeMap::new();
    for id in clips {
        let part = stretch(p, job.dir, id)?;
        let asset = clip(p, id)?.asset.clone();
        if !p.faces.contains_key(&asset) {
            let whole = unknown.entry(asset).or_insert(part.clone());
            whole.from = whole.from.min(part.from);
            whole.to = whole.to.max(part.to);
        }
    }
    for (asset, part) in unknown {
        job.check()?;
        let faces = analyze::face_track(&part.file, (part.from, part.to))?;
        p.faces.insert(asset, faces);
    }
    Ok(())
}

/// Whether a face was seen in or around a clip.
fn somebody(p: &Project, id: &str) -> bool {
    let Some((item, clip)) = p.item(id).and_then(|item| Some((item, item.clip()?))) else {
        return false;
    };
    let around = clip.src_in - AROUND..clip.src_out(item.duration) + AROUND;
    (p.faces.get(&clip.asset)).is_some_and(|faces| faces.iter().any(|f| around.contains(&f.t)))
}

/// The part of its file a clip shows.
fn stretch(p: &Project, dir: &std::path::Path, id: &str) -> Result<Stretch> {
    let item = p.item(id).context("the clip is gone")?;
    let clip = item.clip().context("this item is no clip")?;
    let asset = p.asset(&clip.asset).context("The clip has no file.")?;
    let file = p.asset_path(dir, asset);
    if !file.is_file() {
        bail!(
            "{} is missing. `veecut relink` finds a file that moved.",
            file.display()
        );
    }
    let to = clip.src_out(item.duration);
    Ok(Stretch {
        file,
        from: clip.src_in,
        // A clip may run a frame past its file.
        to: if asset.duration > 0.0 {
            to.min(asset.duration)
        } else {
            to
        },
    })
}

/// Whether the mask a clip has is there and reaches from its start to its end.
fn has_mask(p: &Project, job: &Job, id: &str) -> bool {
    let whole = || {
        let mask = p.item(id)?.clip()?.mask.as_ref()?;
        let asset = p.asset(&mask.asset)?;
        let part = stretch(p, job.dir, id).ok()?;
        let frame = 1.5 / asset.fps.max(1.0);
        let reaches = asset.kind == AssetKind::Video
            && mask.offset <= part.from + frame
            && mask.offset + asset.duration >= part.to - frame;
        Some(reaches && p.asset_path(job.dir, asset).is_file())
    };
    whole().unwrap_or(false)
}

/// How long the work will take.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Estimate {
    /// 0 when every mask is there already.
    pub seconds: f64,
    /// The network has to be downloaded first, which takes its own time.
    pub download: bool,
}

impl Estimate {
    /// "about 1 min 20 s"
    pub fn text(&self) -> String {
        let s = self.seconds;
        if s < 10.0 {
            "a few seconds".into()
        } else if s < 55.0 {
            format!("about {:.0} s", (s / 5.0).round() * 5.0)
        } else if s < 570.0 {
            let tens = (s / 10.0).round() as u64;
            match (tens / 6, tens % 6 * 10) {
                (min, 0) => format!("about {min} min"),
                (min, s) => format!("about {min} min {s} s"),
            }
        } else {
            format!("about {:.0} min", s / 60.0)
        }
    }
}

/// Looks of the network that a frame takes in ordinary footage, with everything else that is done
/// to it. Less where people sit and talk, and one where they jump about.
const LOOKS: f64 = 0.3;
/// Seconds one look takes where nothing could be measured.
const LOOK: f64 = 0.8;

/// How long blurring or removing the background would take on this computer as busy as it is now.
/// The first call tries the network once and takes a few seconds.
pub fn estimate(project: &Project, project_dir: &std::path::Path, part: Part) -> Result<Estimate> {
    let finder = finder();
    let (next, clips) = choose(project, part)?;
    let clips = (clips.iter()).filter(|id| {
        let asset = next.item(id).and_then(|item| Some(&item.clip()?.asset));
        let looked = asset.is_some_and(|asset| next.faces.contains_key(asset));
        matches!(part, Part::Clips(_)) || !looked || somebody(&next, id)
    });
    let stretches: Vec<Stretch> = clips
        .map(|id| stretch(&next, project_dir, id))
        .collect::<Result<_>>()?;
    let plan = Plan::new(project_dir, next.canvas.fps, &finder, &stretches)?;
    let Some((frames, size)) = plan.work() else {
        return Ok(Estimate {
            seconds: 0.0,
            download: false,
        });
    };
    let download = !super::ready();
    let look = if download {
        LOOK
    } else {
        one_look(&finder, size)?
    };
    let at_once = workers().min(frames.div_ceil(16)) as f64;
    Ok(Estimate {
        seconds: frames as f64 * LOOKS * look / at_once,
        download,
    })
}

/// Seconds one look takes while every worker looks.
fn one_look(finder: &dyn Finder, size: Size) -> Result<f64> {
    static KNOWN: Mutex<Option<HashMap<Size, f64>>> = Mutex::new(None);
    let known = || KNOWN.lock().expect("nobody panics holding it");
    if let Some(seconds) = known().as_ref().and_then(|all| all.get(&size)) {
        return Ok(*seconds);
    }
    let grey = vec![128; size.0 * size.1 * 3];
    let times: Vec<Result<f64>> = std::thread::scope(|s| {
        let all: Vec<_> = (0..workers())
            .map(|_| {
                s.spawn(|| {
                    let mut look = finder.looker(size)?;
                    let from = Instant::now();
                    look(&grey)?;
                    Ok(from.elapsed().as_secs_f64())
                })
            })
            .collect();
        (all.into_iter())
            .map(|worker| worker.join().expect("looking does not panic"))
            .collect()
    });
    let times: Vec<f64> = times.into_iter().collect::<Result<_>>()?;
    let seconds = times.iter().sum::<f64>() / times.len() as f64;
    known().get_or_insert_default().insert(size, seconds);
    Ok(seconds)
}
