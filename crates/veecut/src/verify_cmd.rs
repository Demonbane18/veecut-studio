//! `veecut qa FILE --words` and the MCP tool `verify_words`: transcribe a render again and list
//! the words that did not come through.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use schemars::JsonSchema;
use serde::Deserialize;
use veecut_engine::config::Config;
use veecut_engine::project::Project;
use veecut_engine::qa;
use veecut_engine::transcribe::{Provider, TranscribeOptions};
use veecut_engine::workspace::ExportName;

use crate::commands::{Ctx, Out, ProjectArg, rel};

#[derive(Deserialize, JsonSchema)]
pub struct VerifyWordsArgs {
    /// The rendered video: a path, or a name in outbox/ such as my-edit-v2.mp4.
    pub file: PathBuf,
    #[serde(flatten)]
    pub project: ProjectArg,
}

impl Ctx {
    /// `veecut qa FILE --words`: the standard render check, then the words check, so adding
    /// `--words` never drops the size, loudness and black-frame checks. The JSON is the words
    /// report with the standard report's fields beside it (the two share no field name).
    pub fn qa_with_words(
        &self,
        args: VerifyWordsArgs,
        progress: &mut dyn FnMut(&str),
    ) -> Result<Out> {
        let file = self.render_file(&args.file)?;
        let standard = crate::commands::qa(&file)?;
        let words = self.verify_words(
            VerifyWordsArgs {
                file,
                project: args.project,
            },
            progress,
        )?;
        let mut json = words.json;
        if let (Some(all), serde_json::Value::Object(standard)) =
            (json.as_object_mut(), standard.json)
        {
            all.extend(standard);
        }
        Ok(Out::new(format!("{}\n{}", standard.text, words.text), json))
    }

    /// Transcribes a render again and compares it with the project's transcript. Uses local
    /// whisper.cpp unless the user's config picked Groq, so nothing is uploaded by default.
    pub fn verify_words(
        &self,
        args: VerifyWordsArgs,
        progress: &mut dyn FnMut(&str),
    ) -> Result<Out> {
        let file = self.render_file(&args.file)?;
        let (dir, project) = self.words_project(&file, &args.project)?;
        let config = Config::load()?;
        let opts = TranscribeOptions {
            provider: Some(match config.transcribe.provider.as_str() {
                "groq" => Provider::Groq,
                _ => Provider::Local,
            }),
            model: Some(config.transcribe.local_model).filter(|m| !m.is_empty()),
            ..Default::default()
        };
        let r = qa::check_words(&project, &dir, &file, &opts, progress, &Default::default())?;
        let mut text = format!(
            "Words in {} ({}): {} of {} heard as written.",
            rel(&self.ws, &file),
            r.provider,
            r.matched,
            r.expected
        );
        for i in &r.issues {
            let _ = write!(text, "\n  {}  {:?} ", clock(i.at), i.expected);
            let _ = match &i.heard {
                Some(h) => write!(text, "heard as {h:?}"),
                None => write!(text, "missing"),
            };
            if let Some(s) = &i.near_sound {
                let _ = write!(text, ", sound {s} starts there");
            }
            if i.near_cut {
                let _ = write!(text, ", next to a cut");
            }
        }
        let _ = write!(text, "\n{}", r.verdict);
        Ok(Out::new(text, serde_json::to_value(&r)?))
    }

    /// A named draft/final belongs to its project, not whichever project was saved last.
    /// Custom output names need an explicit selector rather than a guess.
    fn words_project(&self, file: &Path, arg: &ProjectArg) -> Result<(PathBuf, Project)> {
        let named = file
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(ExportName::from_stem);
        if matches!(named, Some((_, ExportName::Section(_)))) {
            bail!(
                "{} is a section test. Check words on a full video, or use veecut qa without --words for this file.",
                file.display()
            );
        }
        if arg.project.is_some() {
            return self.project(arg);
        }
        let (slug, _) = named.with_context(|| {
            format!(
                "cannot identify the project for {}; pass --project <slug> or a project.json path",
                file.display()
            )
        })?;
        self.project(&ProjectArg {
            project: Some(slug.into()),
        })
        .with_context(|| {
            format!(
                "finding the project for {}; use --project to select it",
                file.display()
            )
        })
    }

    /// A path as given, or a name inside outbox/ or the workspace.
    fn render_file(&self, path: &Path) -> Result<PathBuf> {
        let candidates = [
            path.to_path_buf(),
            self.ws.outbox().join(path),
            self.ws.root.join(path),
        ];
        if let Some(file) = candidates.iter().find(|candidate| candidate.is_file()) {
            return Ok(std::path::absolute(file)?);
        }
        if let Some(folder) = candidates.iter().find(|candidate| candidate.is_dir()) {
            bail!(
                "{} is a folder; give a video file name to check",
                folder.display()
            );
        }
        bail!("{} not found (also looked in outbox/)", path.display())
    }
}

/// `m:ss.mmm`.
fn clock(t: f64) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as u64;
    format!("{}:{:02}.{:03}", ms / 60_000, ms / 1000 % 60, ms % 1000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::time::{Duration, SystemTime};
    use veecut_engine::ops;
    use veecut_engine::project::{ItemBody, PROJECT_FILE};
    use veecut_engine::transcript::Transcript;

    #[test]
    fn render_words_select_its_project_and_map_mid_source_clips() {
        let (_temp, ctx, dir) = crate::commands::tests::speech_project();
        let selector = ProjectArg {
            project: Some("my-edit".into()),
        };
        let (_, mut project) = ctx.project(&selector).unwrap();
        ops::apply_all(
            &mut project,
            &ops::parse_ops(
                r#"[
                    {"op":"set","path":"/assets/0/duration","value":300.0},
                    {"op":"set","path":"/kind","value":"clips"},
                    {"op":"patch","item":"clip-1","patch":{
                        "src_in":100.0,"speed":2.0,"duration":2.0
                    }},
                    {"op":"add_clip","asset":"speech","src_in":200.0,"duration":4.0},
                    {"op":"patch","item":"clip-2","patch":{"speed":0.5}}
                ]"#,
            )
            .unwrap(),
        )
        .unwrap();
        project.save(&dir.join(PROJECT_FILE)).unwrap();
        let transcript: Transcript = serde_json::from_value(serde_json::json!({
            "asset":"speech", "provider":"test", "duration":300.0,
            "words":[
                {"text":"intro","start":0.0,"end":1.0},
                {"text":"Well","start":99.8,"end":100.4},
                {"text":"what","start":101.0,"end":102.0},
                {"text":"cut","start":104.0,"end":105.0},
                {"text":"again","start":200.0,"end":200.5},
                {"text":"end","start":201.0,"end":201.5},
                {"text":"excluded","start":201.8,"end":202.2}
            ]
        }))
        .unwrap();
        transcript.save(&dir.join("transcript.json")).unwrap();

        let other = ctx.ws.projects().join("other");
        fs::create_dir_all(&other).unwrap();
        project.save(&other.join(PROJECT_FILE)).unwrap();
        let touch = |path: &Path, secs| {
            std::fs::OpenOptions::new()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(secs))
                .unwrap();
        };
        touch(&dir.join(PROJECT_FILE), 10);
        touch(&other.join(PROJECT_FILE), 20);
        assert_eq!(
            ctx.project(&ProjectArg::default()).unwrap().0,
            other.canonicalize().unwrap(),
            "the old implicit selection picks the unrelated newer project"
        );

        for name in [
            "my-edit-v12.mp4",
            "my-edit-final.mp4",
            "my-edit-v12-16x9.mp4",
            "my-edit-final-9x16.mp4",
            "my-edit-v2-4x5.mp4",
            "my-edit-final-1x1.mp4",
        ] {
            let file = ctx.ws.outbox().join(name);
            let (selected_dir, selected) =
                ctx.words_project(&file, &ProjectArg::default()).unwrap();
            assert_eq!(selected_dir, dir.canonicalize().unwrap());
            let placed = Transcript::load(&selected_dir.join("transcript.json"))
                .unwrap()
                .placed_words(&selected);
            let expected = [
                ("Well", 0.0, 0.2),
                ("what", 0.5, 1.0),
                ("again", 2.0, 3.0),
                ("end", 4.0, 5.0),
            ];
            assert_eq!(placed.len(), expected.len());
            for (word, (text, start, end)) in placed.iter().zip(expected) {
                assert_eq!(word.text, text);
                assert!((word.timeline_start - start).abs() < 1e-6);
                assert!((word.timeline_end - end).abs() < 1e-6);
            }
            let captions = veecut_engine::captions::build(&selected, &transcript);
            let caption_words: Vec<_> = captions
                .iter()
                .flat_map(|item| {
                    let ItemBody::Caption(caption) = &item.body else {
                        unreachable!()
                    };
                    caption.words.iter().map(|word| {
                        (
                            word.text.as_str(),
                            item.start + word.start,
                            item.start + word.end,
                        )
                    })
                })
                .collect();
            assert_eq!(caption_words.len(), expected.len());
            for ((text, start, end), expected) in caption_words.iter().zip(expected) {
                assert_eq!(*text, expected.0);
                assert!((start - expected.1).abs() < 1e-6);
                assert!((end - expected.2).abs() < 1e-6);
            }
        }
        let explicit = ProjectArg {
            project: Some("other".into()),
        };
        assert_eq!(
            ctx.words_project(Path::new("my-edit-v1.mp4"), &explicit)
                .unwrap()
                .0,
            other.canonicalize().unwrap()
        );
        for file in ["my-edit-v3-section.mp4", "my-edit-v4-16x9-section.mp4"] {
            for selector in [&ProjectArg::default(), &explicit] {
                let error = ctx.words_project(Path::new(file), selector).unwrap_err();
                assert!(error.to_string().contains("full video"), "{error:#}");
            }
        }
        let error = ctx
            .words_project(Path::new("custom.mp4"), &ProjectArg::default())
            .unwrap_err();
        assert!(error.to_string().contains("--project"));
    }
}
