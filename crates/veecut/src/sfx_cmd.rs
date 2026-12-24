//! `veecut sfx`: the built-in synthesized sound kit, and `veecut music`: the built-in music.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use clap::Args;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use veecut_engine::sfx::{self, Bed};

use crate::commands::{Ctx, Out, ProjectArg, apply_computed_ops, media_ops, project_error, rel};

#[derive(Args, Deserialize, JsonSchema, Default)]
#[serde(default)]
pub struct MusicArgs {
    /// pads, plucks or beat. It takes the place of the edit's music. Without a name: the list.
    pub name: Option<String>,
    /// Save the music as a WAV file here instead of adding it to a project. Needs --seconds.
    #[arg(long, requires_all = ["name", "seconds"])]
    #[serde(skip)]
    pub out: Option<PathBuf>,
    /// How long the file is.
    #[arg(long, requires = "out")]
    #[serde(skip)]
    pub seconds: Option<f64>,
    #[command(flatten)]
    #[serde(flatten)]
    pub project: ProjectArg,
}

/// The music VeeCut can play itself.
fn music_list() -> Out {
    let mut text =
        String::from("Music made by VeeCut, free to use. It fits the edit and ends with it.\n");
    for bed in Bed::ALL {
        let _ = writeln!(text, "  {:<8}{}: {}", bed.slug(), bed.label(), bed.about());
    }
    text += "Add one with `veecut music pads`.";
    let beds: Vec<_> = Bed::ALL
        .iter()
        .map(|bed| json!({ "name": bed, "label": bed.label(), "about": bed.about() }))
        .collect();
    Out::new(text, json!({ "music": beds }))
}

impl Ctx {
    /// Lays one of the built-in beds under the whole edit as one undo step, or lists them.
    pub fn music(&self, args: MusicArgs) -> Result<Out> {
        let Some(name) = &args.name else {
            return Ok(music_list());
        };
        let bed: Bed = name.parse()?;
        if let (Some(out), Some(seconds)) = (&args.out, args.seconds) {
            ensure!(
                out.extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("wav")),
                "{} is not a .wav file name",
                out.display()
            );
            let folder = out.parent().filter(|folder| !folder.as_os_str().is_empty());
            let made = sfx::bed(folder.unwrap_or(Path::new(".")), bed, seconds)?;
            std::fs::rename(&made, out).with_context(|| format!("saving {}", out.display()))?;
            return Ok(Out::new(
                format!("{} for {seconds:.1} s in {}", bed.label(), out.display()),
                json!({ "file": out, "seconds": seconds }),
            ));
        }
        let (dir, base) = self.writable_project(&args.project)?;
        let mut project = base.clone();
        let file = sfx::lay_bed(&self.ws, &mut project, &dir, bed)?;
        let list = media_ops(&base, &project);
        self.ws
            .edit_project(&dir, |current| {
                apply_computed_ops(&dir, &base, current, &list)
            })
            .map_err(project_error)?;
        Ok(Out::new(
            format!(
                "{} under the whole edit ({:.1} s). Undo with `veecut undo`.",
                bed.label(),
                project.duration()
            ),
            json!({ "music": bed, "file": rel(&self.ws, &file), "seconds": project.duration() }),
        ))
    }

    /// Lists the kit (writing any missing file first); `regenerate` writes every file again.
    pub fn sfx(&self, regenerate: bool) -> Result<Out> {
        let kit = if regenerate {
            sfx::regenerate(&self.ws)?
        } else {
            sfx::kit(&self.ws)?
        };
        let folder = rel(&self.ws, &sfx::kit_dir(&self.ws));
        let mut text = format!(
            "Sound kit v{} in {folder} ({} files, 48 kHz, peak {} dBFS)\n",
            sfx::KIT_VERSION,
            kit.len(),
            sfx::PEAK_DB
        );
        for k in &kit {
            let _ = writeln!(
                text,
                "  {:<11} {:>5.3}s  hit at {:>6.1} ms  {}",
                k.name,
                k.duration,
                k.transient * 1000.0,
                k.sound.role()
            );
        }
        let sounds: Vec<_> = kit
            .iter()
            .map(|k| {
                json!({
                    "name": k.name,
                    "sound": k.sound,
                    "role": k.sound.role(),
                    "path": rel(&self.ws, &k.path),
                    "duration": k.duration,
                    "transient": k.transient,
                    "level_lufs": k.level,
                })
            })
            .collect();
        Ok(Out::new(
            text,
            json!({
                "folder": folder,
                "version": sfx::KIT_VERSION,
                "regenerated": regenerate,
                "sounds": sounds,
            }),
        ))
    }
}
