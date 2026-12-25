//! `veecut find`, `veecut fetch` and `veecut sources`: free, licence-tracked footage and music.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::IsTerminal;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};
use clap::Args;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use veecut_engine::footage::{self, Candidate, MediaKind, Provider, SearchOptions};
use veecut_engine::fsutil;
use veecut_engine::ops::{self, Op};
use veecut_engine::project::{AssetRole, PROJECT_FILE, Source};
use veecut_engine::workspace::{Conflict, Workspace};

use crate::commands::{
    APPROVAL_IS_HUMAN, Ctx, Out, ProjectArg, apply_computed_ops, media_ops, project_error, rel,
};

#[derive(Args, Deserialize, JsonSchema, Default)]
pub struct FindArgs {
    /// What to look for: the real thing a line is about, or a picture idea like "dripping tap".
    pub idea: String,
    /// Pictures only.
    #[arg(long, conflicts_with = "videos")]
    #[serde(default)]
    pub images: bool,
    /// Videos only.
    #[arg(long)]
    #[serde(default)]
    pub videos: bool,
    /// Music, only what a published video may use. From openverse.
    #[arg(long, conflicts_with_all = ["images", "videos", "sounds"])]
    #[serde(default)]
    pub music: bool,
    /// Sound effects, only what a published video may use. From openverse.
    #[arg(long, conflicts_with_all = ["images", "videos"])]
    #[serde(default)]
    pub sounds: bool,
    /// Providers, comma separated: nasa, commons, archive, openverse, pexels. Default: every
    /// keyless one, plus pexels when PEXELS_API_KEY is set.
    #[arg(long, value_name = "LIST")]
    #[serde(default)]
    pub from: Option<String>,
    /// Results per provider, 1 to 20. Default: 4.
    #[arg(long)]
    #[serde(default)]
    pub count: Option<usize>,
}

#[derive(Args, Deserialize, JsonSchema, Default)]
pub struct FetchArgs {
    /// A number from the last `veecut find`, or a candidate id such as nasa:PIA01637.
    pub item: String,
    /// What it is for: broll, image, music or sfx. Default: what it is.
    #[arg(long)]
    #[serde(default)]
    pub role: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: ProjectArg,
}

#[derive(Args, Deserialize, JsonSchema, Default)]
#[serde(default)]
pub struct SourcesArgs {
    /// The user checked this flagged asset's rights and allows it in the final render. Needs an
    /// interactive terminal; not offered over MCP: approving is the user's decision.
    #[arg(long, value_name = "ASSET")]
    #[serde(skip)]
    pub approve: Option<String>,
    /// Flag an asset whose rights need a check; needs --reason.
    #[arg(long, value_name = "ASSET", requires = "reason")]
    pub flag: Option<String>,
    /// Why the flagged asset needs a check.
    #[arg(long)]
    pub reason: Option<String>,
    /// Credit lines for the found files the edit uses, ready for the video description.
    #[arg(long)]
    pub credits: bool,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: ProjectArg,
}

/// The last search, so `veecut fetch 3` works by number.
#[derive(Serialize, Deserialize)]
struct LastFind {
    query: String,
    candidates: Vec<Candidate>,
    warnings: Vec<String>,
}

fn find_dir(ws: &Workspace) -> PathBuf {
    ws.root.join(".veecut").join("find")
}

impl Ctx {
    /// Searches the providers, writes `.veecut/find/last.json` and the contact sheet
    /// `.veecut/find/last.png`, and lists the numbered candidates.
    pub fn find(&self, args: FindArgs) -> Result<Out> {
        let mut opts = SearchOptions {
            kind: match (args.images, args.videos, args.music, args.sounds) {
                (true, false, false, false) => Some(MediaKind::Image),
                (false, true, false, false) => Some(MediaKind::Video),
                (false, false, true, false) => Some(MediaKind::Music),
                (false, false, false, true) => Some(MediaKind::Sound),
                (_, _, false, false) => None,
                _ => bail!("music and sounds are searched on their own; ask for one thing"),
            },
            ..SearchOptions::default()
        };
        if let Some(list) = &args.from {
            opts.providers = list
                .split(',')
                .filter(|p| !p.trim().is_empty())
                .map(Provider::parse)
                .collect::<Result<_>>()?;
        }
        if let Some(n) = args.count {
            opts.per_provider = n.clamp(1, 20);
        }
        let result = footage::search(&args.idea, &opts)?;
        let dir = find_dir(&self.ws);
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        // There is nothing to see on music.
        let pictures = !opts.kind.is_some_and(MediaKind::is_audio);
        let sheet = dir.join("last.png");
        if pictures {
            footage::contact_sheet(&result.candidates, &sheet)?;
        }
        let last = LastFind {
            query: args.idea.trim().to_string(),
            candidates: result.candidates.clone(),
            warnings: result.warnings.clone(),
        };
        let file = dir.join("last.json");
        let saved = serde_json::to_string_pretty(&last)? + "\n";
        fsutil::write_atomic(&file, saved.as_bytes())?;

        let mut counts = BTreeMap::new();
        for p in opts.providers.iter().filter(|p| pictures || p.has_audio()) {
            counts.insert(p.as_str(), 0usize);
        }
        for c in &result.candidates {
            *counts.entry(c.provider.as_str()).or_default() += 1;
        }
        let mut text = format!(
            "Found {} for {:?}: {}.\n",
            result.candidates.len(),
            last.query,
            counts
                .iter()
                .map(|(p, n)| format!("{p} {n}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
        for (i, c) in result.candidates.iter().enumerate() {
            let _ = writeln!(
                text,
                "{}. [{}] {} · {} · {:?}{} ({})",
                i + 1,
                describe(c),
                c.provider.as_str(),
                c.license,
                c.title,
                c.author
                    .as_deref()
                    .map(|a| format!(" by {a}"))
                    .unwrap_or_default(),
                c.id
            );
            if !pictures {
                let _ = writeln!(text, "   listen: {}", c.page_url);
            }
            if c.flag {
                let _ = writeln!(
                    text,
                    "   FLAGGED: {}",
                    c.flag_reason.as_deref().unwrap_or("check the rights")
                );
            }
        }
        for w in &result.warnings {
            let _ = writeln!(text, "Warning: {w}");
        }
        if pictures {
            let _ = write!(
                text,
                "Contact sheet: {}\nNext: look at the sheet, then `veecut fetch <number>`. Flagged files need the user's rights check before a final render.",
                rel(&self.ws, &sheet)
            );
        } else if result.candidates.is_empty() {
            text += "Try other words, in English.";
        } else {
            text += "Next: listen, then `veecut fetch <number>`. `veecut sources --credits` has the credit line that goes with it.";
        }
        let numbered: Vec<_> = result
            .candidates
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let mut v = serde_json::to_value(c).unwrap_or_default();
                v["index"] = json!(i + 1);
                v
            })
            .collect();
        let mut out = Out::new(
            text,
            json!({
                "query": last.query,
                "candidates": numbered,
                "counts": counts,
                "warnings": result.warnings,
                "sheet": pictures.then(|| rel(&self.ws, &sheet)),
            }),
        );
        if pictures {
            out.png = Some(std::fs::read(&sheet)?);
        }
        Ok(out)
    }

    /// Downloads a candidate into footage/ and adds it to the project with its source.
    pub fn fetch(&self, args: FetchArgs, progress: &mut dyn FnMut(&str)) -> Result<Out> {
        let item = args.item.trim();
        let id = match item.parse::<usize>() {
            Ok(n) => {
                let file = find_dir(&self.ws).join("last.json");
                let Ok(last) = std::fs::read(&file) else {
                    bail!("there is no search to pick from yet; run `veecut find \"IDEA\"` first");
                };
                let last: LastFind = serde_json::from_slice(&last)
                    .context("the last search list is unreadable; run `veecut find` again")?;
                n.checked_sub(1)
                    .and_then(|i| last.candidates.get(i))
                    .with_context(|| {
                        format!(
                            "the last find ({:?}) has {} results, so there is no number {n}",
                            last.query,
                            last.candidates.len()
                        )
                    })?
                    .id
                    .clone()
            }
            Err(_) => item.to_string(),
        };
        let (dir, base) = self.writable_project(&args.project)?;
        let mut p = base.clone();
        progress(&format!("Fetching {id} into footage/"));
        let fetched = footage::fetch(&self.ws, &id)?;
        let role = match &args.role {
            Some(r) => serde_json::from_value::<AssetRole>(json!(r.trim().to_lowercase()))
                .map_err(|_| anyhow!("unknown role {r:?}; use broll, image, music or sfx"))?,
            None => match fetched.candidate.kind {
                MediaKind::Image => AssetRole::Image,
                MediaKind::Video => AssetRole::Broll,
                MediaKind::Music => AssetRole::Music,
                MediaKind::Sound => AssetRole::Sfx,
            },
        };
        let asset = footage::add_to_project(&self.ws, &mut p, &dir, &fetched, role)?;
        let list = media_ops(&base, &p);
        let source = self
            .ws
            .edit_project(&dir, |current| {
                if base.asset(&asset).is_some() && current.asset(&asset) != base.asset(&asset) {
                    return Err(Conflict {
                        path: dir.join(PROJECT_FILE),
                    }
                    .into());
                }
                apply_computed_ops(&dir, &base, current, &list)?;
                Ok(current.sources.get(&asset).cloned())
            })
            .map_err(project_error)?;
        let c = &fetched.candidate;
        let path = rel(&self.ws, &fetched.path);
        let mut text = format!(
            "{asset}: {path} ({}, {role:?})\nLicence: {}{}\nCredit: {}\n",
            describe(c),
            fetched.source.license,
            fetched
                .source
                .license_url
                .as_deref()
                .map(|u| format!(" ({u})"))
                .unwrap_or_default(),
            fetched.source.credit.as_deref().unwrap_or("")
        );
        let approved = source.as_ref().is_some_and(|s| s.approved);
        if fetched.source.flag && !approved {
            let _ = writeln!(
                text,
                "FLAGGED: {}. A final render refuses it until the user checks the rights and runs `veecut sources --approve {asset}`.",
                fetched
                    .source
                    .flag_reason
                    .as_deref()
                    .unwrap_or("check the rights")
            );
        }
        let _ = write!(
            text,
            "Place it with an op, for example {{\"op\":\"add_clip\",\"asset\":\"{asset}\",\"start\":5.0,\"duration\":1.2}}"
        );
        Ok(Out::new(
            text,
            json!({ "asset": asset, "path": path, "role": role, "candidate": c, "source": source }),
        ))
    }

    /// The rights table; approves (a person at a terminal only) or flags through ops so undo
    /// works; credits. Agents run without a terminal, so they cannot approve.
    pub fn sources(&self, args: SourcesArgs) -> Result<Out> {
        if args.approve.is_some() && !std::io::stdin().is_terminal() {
            bail!(APPROVAL_IS_HUMAN);
        }
        let (p, changes) = if args.approve.is_some() || args.flag.is_some() {
            let dir = self.ws.resolve_project(args.project.project.as_deref())?;
            self.ws.edit_project(&dir, |p| {
                let mut changes = Vec::new();
                if let Some(asset) = &args.approve {
                    let s = p.sources.get(asset).with_context(|| {
                        format!("{asset} has no source record; `veecut sources` lists the found files")
                    })?;
                    let line = format!(
                        "Approved {asset} ({}): the user checked its rights.",
                        s.license
                    );
                    ops::apply(
                        p,
                        &Op::Set {
                            path: format!("/sources/{asset}/approved"),
                            value: json!(true),
                        },
                    )?;
                    changes.push(line);
                }
                if let Some(asset) = &args.flag {
                    let reason = args
                        .reason
                        .as_deref()
                        .map(str::trim)
                        .filter(|r| !r.is_empty())
                        .context("--flag needs --reason TEXT saying what must be checked")?;
                    let a = p.asset(asset).with_context(|| {
                        format!("no asset {asset:?} in this project; `veecut status` lists the assets")
                    })?;
                    let mut s = p.sources.get(asset).cloned().unwrap_or_else(|| Source {
                        title: a
                            .path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default(),
                        license: "unknown".into(),
                        provider: "user".into(),
                        ..Source::default()
                    });
                    s.flag = true;
                    s.flag_reason = Some(reason.to_string());
                    s.approved = false;
                    let op = footage::source_op(p, asset, &s)?;
                    ops::apply(p, &op)?;
                    changes.push(format!("Flagged {asset}: {reason}"));
                }
                Ok((p.clone(), changes))
            }).map_err(project_error)?
        } else {
            (self.project(&args.project)?.1, Vec::new())
        };
        let used = footage::used_assets(&p);
        let blocking = footage::blocking_sources(&p);
        let mut text = String::new();
        for c in &changes {
            let _ = writeln!(text, "{c}");
        }
        let credits: Vec<String> = p
            .sources
            .iter()
            .filter(|(id, _)| used.contains(id.as_str()))
            .map(|(_, s)| {
                s.credit.clone().unwrap_or_else(|| {
                    let by = s
                        .author
                        .as_deref()
                        .map(|a| format!(" by {a}"))
                        .unwrap_or_default();
                    format!("\"{}\"{by}, {}: {}", s.title, s.license, s.url)
                })
            })
            .collect();
        if args.credits {
            if credits.is_empty() {
                let _ = writeln!(
                    text,
                    "The edit uses no found files, so there is nothing to credit."
                );
            } else {
                let _ = writeln!(text, "Credits:");
                for c in &credits {
                    let _ = writeln!(text, "{c}");
                }
            }
        } else if p.sources.is_empty() {
            let _ = writeln!(
                text,
                "No found files in this project yet; `veecut find \"IDEA\"` then `veecut fetch <number>`."
            );
        } else {
            for (id, s) in &p.sources {
                let status = if s.blocks_final() {
                    format!(
                        "FLAGGED: {}",
                        s.flag_reason.as_deref().unwrap_or("check the rights")
                    )
                } else if s.flag {
                    "approved by the user".to_string()
                } else {
                    "ok".to_string()
                };
                let _ = writeln!(
                    text,
                    "{id}  {}  {}  {:?}{}  {}  {status}\n    {}",
                    if s.provider.is_empty() {
                        "?"
                    } else {
                        &s.provider
                    },
                    s.license,
                    s.title,
                    s.author
                        .as_deref()
                        .map(|a| format!(" by {a}"))
                        .unwrap_or_default(),
                    if used.contains(id.as_str()) {
                        "in the edit"
                    } else {
                        "not used"
                    },
                    if s.url.is_empty() {
                        "(no source page)"
                    } else {
                        &s.url
                    }
                );
            }
        }
        if !blocking.is_empty() {
            let _ = write!(
                text,
                "A final render is blocked by {} file(s) until the user checks the rights and runs `veecut sources --approve <asset>`. Agents must not approve on their own.",
                blocking.len()
            );
        }
        let rows: Vec<_> = p
            .sources
            .iter()
            .map(|(id, s)| {
                let mut v = serde_json::to_value(s).unwrap_or_default();
                v["asset"] = json!(id);
                v["used"] = json!(used.contains(id.as_str()));
                v["blocks_final"] = json!(s.blocks_final());
                v
            })
            .collect();
        Ok(Out::new(
            text,
            json!({
                "sources": rows,
                "changes": changes,
                "credits": credits,
                "blocking": blocking.iter().map(|(id, _)| id).collect::<Vec<_>>(),
            }),
        ))
    }
}

/// "video 34 s 1920x1080", "picture 5978x3977" or "music 184 s".
fn describe(c: &Candidate) -> String {
    let mut s = match c.kind {
        MediaKind::Video => "video".to_string(),
        MediaKind::Image => "picture".to_string(),
        MediaKind::Music => "music".to_string(),
        MediaKind::Sound => "sound".to_string(),
    };
    if c.duration > 0.0 {
        let _ = write!(s, " {:.1} s", c.duration);
    }
    if c.width > 0 && c.height > 0 {
        let _ = write!(s, " {}x{}", c.width, c.height);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use veecut_engine::project::Project;

    fn cached_fetch_project() -> (tempfile::TempDir, Ctx, PathBuf, String) {
        let (temp, ctx, dir) = crate::commands::tests::speech_project();
        std::fs::create_dir_all(ctx.ws.footage()).unwrap();
        let picture = ctx.ws.footage().join("nasa-synthetic.png");
        image::RgbImage::from_pixel(2, 2, image::Rgb([32, 64, 96]))
            .save(&picture)
            .unwrap();
        let source = Source {
            title: "Synthetic picture".into(),
            provider: "nasa".into(),
            license: "test".into(),
            ..Source::default()
        };
        let sidecar = json!({
            "url": "",
            "title": source.title,
            "provider": source.provider,
            "license": source.license,
            "candidate": {
                "id": "nasa:synthetic", "provider": "nasa", "kind": "image",
                "title": "Synthetic picture", "page_url": "", "thumb_url": "",
                "width": 2, "height": 2, "duration": 0.0,
                "author": null, "license": "test", "license_url": null,
                "credit": null, "flag": false, "flag_reason": null
            }
        });
        std::fs::write(
            picture.with_file_name("nasa-synthetic.png.source.json"),
            serde_json::to_vec(&sidecar).unwrap(),
        )
        .unwrap();
        let file = dir.join(PROJECT_FILE);
        let mut project = Project::load(&file).unwrap();
        let asset = ctx
            .ws
            .add_asset(&mut project, &dir, &picture, AssetRole::Image)
            .unwrap();
        project.sources.get_mut(&asset).unwrap().title = "Before fetch".into();
        // Fixture has an unreferenced asset; removing it is a valid concurrent edit.
        project.save(&file).unwrap();
        (temp, ctx, dir, asset)
    }

    #[test]
    fn fetch_rebases_over_a_note_added_during_download() {
        let (_temp, ctx, dir, asset) = cached_fetch_project();
        let result = ctx
            .fetch(
                FetchArgs {
                    item: "nasa:synthetic".into(),
                    ..Default::default()
                },
                &mut |_| {
                    ctx.note(crate::commands::NoteArgs {
                        note: "Keep this edit".into(),
                        ..Default::default()
                    })
                    .unwrap();
                },
            )
            .unwrap();
        let project = ctx.ws.load_project(&dir).unwrap().project;
        assert_eq!(project.markers.len(), 1);
        assert_eq!(project.markers[0].note, "Keep this edit");
        assert_eq!(project.sources[&asset].title, "Synthetic picture");
        assert_eq!(result.json["source"]["title"], "Synthetic picture");
        assert_eq!(std::fs::read_dir(dir.join(".history")).unwrap().count(), 2);
    }

    #[test]
    fn fetch_does_not_replace_source_changes_made_during_download() {
        let (_temp, ctx, dir, asset) = cached_fetch_project();
        let file = dir.join(PROJECT_FILE);
        let mut after_flag = None;
        let error = ctx
            .fetch(
                FetchArgs {
                    item: "nasa:synthetic".into(),
                    ..Default::default()
                },
                &mut |_| {
                    ctx.sources(SourcesArgs {
                        flag: Some(asset.clone()),
                        reason: Some("Check the licence".into()),
                        ..Default::default()
                    })
                    .unwrap();
                    after_flag = Some(std::fs::read(&file).unwrap());
                },
            )
            .err()
            .unwrap();
        assert!(error.to_string().contains("Nothing was overwritten"));
        assert_eq!(std::fs::read(&file).unwrap(), after_flag.unwrap());
        assert_eq!(std::fs::read_dir(dir.join(".history")).unwrap().count(), 1);
    }

    #[test]
    fn fetch_refuses_a_target_removed_during_download_without_saving() {
        let (_temp, ctx, dir, asset) = cached_fetch_project();
        let file = dir.join(PROJECT_FILE);
        let mut after_removal = None;
        let error = ctx
            .fetch(
                FetchArgs {
                    item: "nasa:synthetic".into(),
                    ..Default::default()
                },
                &mut |_| {
                    ctx.ws
                        .edit_project(&dir, |p| {
                            let assets: Vec<_> =
                                p.assets.iter().filter(|a| a.id != asset).cloned().collect();
                            let mut sources = p.sources.clone();
                            sources.remove(&asset);
                            ops::apply_all(
                                p,
                                &[
                                    Op::Set {
                                        path: "/sources".into(),
                                        value: json!(sources),
                                    },
                                    Op::Set {
                                        path: "/assets".into(),
                                        value: json!(assets),
                                    },
                                ],
                            )?;
                            Ok(())
                        })
                        .unwrap();
                    after_removal = Some(std::fs::read(&file).unwrap());
                },
            )
            .err()
            .unwrap();
        assert_eq!(
            error.to_string(),
            "The project changed while this command ran (another VeeCut command or the editor saved it). Nothing was overwritten. Run the command again."
        );
        assert_eq!(std::fs::read(&file).unwrap(), after_removal.unwrap());
        assert_eq!(std::fs::read_dir(dir.join(".history")).unwrap().count(), 1);
        assert!(
            ctx.ws
                .load_project(&dir)
                .unwrap()
                .project
                .asset(&asset)
                .is_none()
        );
    }
}
