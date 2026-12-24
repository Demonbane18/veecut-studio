//! `veecut sticker`: puts a sticker on the video, or lists the built-in ones.

use std::path::Path;

use anyhow::{Context, Result, bail};
use clap::Args;
use serde_json::json;
use veecut_engine::actions::parse_seconds;
use veecut_engine::project::LoopAnim;
use veecut_engine::stickers::{self, Group, Put, Sticker};

use crate::commands::{Ctx, Out, ProjectArg, project_error};

#[derive(Args)]
pub struct StickerArgs {
    /// Its name in English or Tagalog, for example fire, "thumbs up" or puso, or a picture file
    /// of your own. Without one the built-in stickers are listed.
    pub name: Option<String>,
    /// When it comes in, for example 5 or 0:05.
    #[arg(long, value_name = "TIME", value_parser = seconds, default_value = "0")]
    at: f64,
    /// How long it stays.
    #[arg(long = "for", value_name = "TIME", value_parser = seconds, default_value = "3")]
    lasts: f64,
    /// What it keeps doing: pulse, float, wiggle, spin, blink or shake.
    #[arg(long = "loop", value_name = "MOVE", value_parser = repeat, default_value = "none")]
    repeat: LoopAnim,
    /// List only the stickers these words find.
    #[arg(long, value_name = "WORDS", conflicts_with = "name")]
    pub find: Option<String>,
    #[command(flatten)]
    pub project: ProjectArg,
}

fn seconds(text: &str) -> Result<f64, String> {
    parse_seconds(text).ok_or_else(|| "give seconds or m:ss, for example 5 or 0:05".into())
}

fn repeat(text: &str) -> Result<LoopAnim, String> {
    let known = LoopAnim::ALL.iter();
    let mut named = known.filter(|kind| kind.label().eq_ignore_ascii_case(text));
    let wrong = "use pulse, float, wiggle, spin, blink, shake or none";
    named.next().copied().ok_or_else(|| wrong.into())
}

/// The built-in stickers by kind, or those `words` find, the closest first.
pub fn list(words: Option<&str>) -> Result<Out> {
    let found: Vec<&Sticker> = match words {
        Some(words) => stickers::search(words),
        None => stickers::all().collect(),
    };
    let names = |of: &[&Sticker]| of.iter().map(|s| s.name).collect::<Vec<_>>().join(", ");
    let text = match words {
        Some(words) if found.is_empty() => bail!("no sticker for {words:?}"),
        Some(_) => names(&found),
        None => {
            let mut lines = vec![
                "Stickers. veecut sticker NAME --at SECONDS, or the action add_sticker.".to_owned(),
            ];
            for group in Group::ALL {
                let of: Vec<_> = found
                    .iter()
                    .copied()
                    .filter(|s| s.group == *group)
                    .collect();
                lines.push(format!("  {}: {}", group.label(), names(&of)));
            }
            lines.join("\n")
        }
    };
    let rows = found.iter().map(|sticker| {
        json!({
            "name": sticker.name,
            "id": sticker.id(),
            "kind": sticker.group.label(),
            "words": sticker.words,
        })
    });
    Ok(Out::new(
        format!("{text}\n"),
        json!({ "names": rows.collect::<Vec<_>>() }),
    ))
}

impl Ctx {
    pub fn sticker(&self, args: StickerArgs) -> Result<Out> {
        let name = args.name.context("name a sticker")?;
        let put = Put {
            seconds: args.lasts,
            repeat: args.repeat,
            ..Put::at(args.at)
        };
        let file = Path::new(&name);
        let known = stickers::find(&name);
        if known.is_none() && !(file.is_file() && stickers::is_readable(file)) {
            let near = stickers::search(&name);
            let near: Vec<&str> = near.iter().map(|s| s.name).take(5).collect();
            if near.is_empty() {
                bail!("no sticker is called {name:?}; `veecut sticker` lists them");
            }
            bail!(
                "no sticker is called {name:?}. Close ones: {}",
                near.join(", ")
            );
        }
        let dir = self.writable_project(&args.project)?.0;
        let added = self.ws.edit_project(&dir, |project| {
            let id = match known {
                Some(sticker) => stickers::add(project, &dir, sticker, &put)?,
                None => stickers::add_file(project, &dir, file, &put)?,
            };
            let item = project.item(&id).context("the sticker vanished")?;
            Ok((id, item.start, item.duration))
        });
        let (id, start, duration) = added.map_err(project_error)?;
        let name = known.map_or(name.as_str(), |sticker| sticker.name);
        Ok(Out::new(
            format!("Added {name} as {id} at {start:.2} s for {duration:.2} s\n"),
            json!({ "item": id, "name": name, "start": start, "duration": duration }),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::tests::speech_project;

    #[test]
    fn a_sticker_is_one_step_and_a_wrong_name_says_what_is_close() {
        let (_temp, ctx, dir) = speech_project();
        let load = || veecut_engine::project::Project::load(&dir.join("project.json")).unwrap();
        let before = load();
        let args = |name: &str| StickerArgs {
            name: Some(name.into()),
            at: 1.0,
            lasts: 2.0,
            repeat: LoopAnim::Wiggle,
            find: None,
            project: ProjectArg::default(),
        };
        let out = ctx.sticker(args("puso")).unwrap();
        assert_eq!(out.json["name"], "Red heart");
        let after = load();
        let item = after.item(out.json["item"].as_str().unwrap()).unwrap();
        assert_eq!((item.start, item.duration), (1.0, 2.0));
        assert_eq!(stickers::repeat(item), LoopAnim::Wiggle);
        assert!(dir.join("stickers/Red heart.webp").is_file());
        ctx.ws.undo(&dir).unwrap();
        assert_eq!(load().tracks, before.tracks);
        let error = ctx.sticker(args("chris")).err().unwrap().to_string();
        assert!(error.contains("Christmas tree"), "{error}");
        assert_eq!(load().tracks, before.tracks);
    }

    #[test]
    fn the_list_has_every_sticker_and_a_search_only_what_it_finds() {
        let all = list(None).unwrap();
        for sticker in stickers::all() {
            assert!(all.text.contains(sticker.name), "{}", sticker.name);
        }
        let food = list(Some("kape")).unwrap();
        assert_eq!(food.json["names"][0]["id"], "hot_beverage");
        assert!(list(Some("quarterly")).is_err());
    }
}
