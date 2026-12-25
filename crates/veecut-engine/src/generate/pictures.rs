use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use anyhow::{Result, anyhow, bail, ensure};

use super::{
    DownloadFailed, Higgsfield, Limits, Outcome, Readiness, SpendRefusal, Stop, check_limits,
    generate, import, prepare_job, read_spend,
};
use crate::config;
use crate::fix::Fix;
use crate::project::{Canvas, Project};
use crate::recipes;
use crate::transcript::{Sentence, Transcript, TranscriptWord};
use crate::workspace::Workspace;

pub const DEFAULT_PICTURE_STYLE: &str =
    "documentary illustration, natural light, clear composition";

#[derive(Clone, Copy, Debug)]
pub struct PictureLine<'a> {
    pub text: &'a str,
    pub start: f64,
    pub end: f64,
}

#[derive(Clone, Debug)]
pub struct PictureQuote {
    pub count: usize,
    pub credits: f64,
    pub balance: f64,
    pub remaining_today: f64,
}

#[derive(Debug)]
pub struct Picture {
    pub path: PathBuf,
    pub asset: String,
}

#[derive(Debug, Default)]
pub struct Pictures {
    pub files: Vec<Option<Picture>>,
    pub review: Vec<String>,
    /// The way out of some of those lines, by the line.
    pub fixes: Vec<(String, Fix)>,
}

/// Keeps transcript sentence boundaries, subdividing long phrases for generated pictures.
/// A phrase is at most six seconds and sixteen words unless one word alone exceeds six seconds.
pub fn picture_sentences(transcript: &Transcript) -> Vec<Sentence> {
    let sentences = transcript.sentences();
    let mut out = Vec::with_capacity(sentences.len());
    let mut pending = Vec::new();
    for sentence in sentences {
        let Some(split) = picture_split(&transcript.words[sentence.first..sentence.end_word])
        else {
            out.push(sentence);
            continue;
        };
        let split = sentence.first + split;
        pending.push((split, sentence.end_word));
        pending.push((sentence.first, split));
        while let Some((first, end_word)) = pending.pop() {
            let words = &transcript.words[first..end_word];
            if let Some(split) = picture_split(words) {
                let split = first + split;
                pending.push((split, end_word));
                pending.push((first, split));
                continue;
            }
            let capacity =
                words.iter().map(|word| word.text.len()).sum::<usize>() + words.len() - 1;
            let mut text = String::with_capacity(capacity);
            for (index, word) in words.iter().enumerate() {
                if index > 0 {
                    text.push(' ');
                }
                text.push_str(&word.text);
            }
            out.push(Sentence {
                first,
                end_word,
                start: words[0].start,
                end: words[words.len() - 1].end,
                text,
            });
        }
    }
    out
}

fn picture_split(words: &[TranscriptWord]) -> Option<usize> {
    if words.len() < 2 || !(words.len() > 16 || words[words.len() - 1].end - words[0].start > 6.0) {
        return None;
    }
    let mut best: usize = 1;
    let mut longest = words[1].start - words[0].end;
    for split in 2..words.len() {
        let gap = words[split].start - words[split - 1].end;
        // Timestamp subtraction can make equal pauses differ by a few floating-point bits.
        // Prefer the centre for ties, including continuous speech with zero-length gaps.
        if gap > longest + 1e-6
            || ((gap - longest).abs() <= 1e-6
                && split.abs_diff(words.len() - split) < best.abs_diff(words.len() - best))
        {
            best = split;
            longest = gap;
        }
    }
    Some(best)
}

/// What every picture prompt ends with. "Collage or panels" is named because a paid run got
/// storyboard grids when the prompt mentioned a video.
const PICTURE_RULES: &str =
    "one single image, not a collage or panels, no text, no letters, no logos";

/// The prompt for one line. Lines after the opening carry the topic, so a phrase such as
/// "keepers placed it behind curved lenses" stays about lighthouses instead of a zoo.
fn picture_prompt(style: &str, topic: &str, line: &str) -> String {
    let style = style.trim().trim_end_matches('.');
    let topic = topic.trim().trim_end_matches('.');
    let line = line.trim().trim_end_matches('.');
    if topic.is_empty() || topic == line {
        format!("{style}. {line}. {PICTURE_RULES}")
    } else {
        format!("{style}. A scene about \"{topic}\": {line}. {PICTURE_RULES}")
    }
}

/// A prompt-only estimate for one default picture. The batch quotes every actual line again.
pub fn picture_estimate(hf: &Higgsfield, canvas: &Canvas) -> Result<f64> {
    let job = prepare_job(
        hf,
        super::Media::Image,
        None,
        &picture_prompt(DEFAULT_PICTURE_STYLE, "", "a scene from the story"),
        None,
        BTreeMap::new(),
        Some(canvas),
    )?;
    hf.quote(&job)
}

enum Event {
    Progress(usize, String),
    Finished(usize, Result<Outcome>),
}

/// Quotes and approves the whole batch before creating jobs. Imports only; callers place clips.
/// Failed, still-running and unstarted lines retain their input slots and receive review notes.
/// `topic` is the video's opening line (or name), which every picture prompt keeps in view.
#[allow(clippy::too_many_arguments)]
pub fn pictures_for_lines(
    ws: &Workspace,
    hf: &Higgsfield,
    lines: &[PictureLine<'_>],
    topic: &str,
    style: &str,
    project: &mut Project,
    project_dir: &Path,
    limits: &Limits,
    approve: &mut dyn FnMut(&PictureQuote) -> Result<f64>,
    progress: &mut dyn FnMut(&str),
) -> Result<Pictures> {
    pictures_for_lines_until(
        ws,
        hf,
        lines,
        topic,
        style,
        project,
        project_dir,
        limits,
        approve,
        progress,
        &Stop::default(),
    )
}

/// [`pictures_for_lines`] that `cancel` stops: no price check, approval or new paid job starts
/// once it is set, and running waits end (their jobs stay resumable).
#[allow(clippy::too_many_arguments)]
pub fn pictures_for_lines_until(
    ws: &Workspace,
    hf: &Higgsfield,
    lines: &[PictureLine<'_>],
    topic: &str,
    style: &str,
    project: &mut Project,
    project_dir: &Path,
    limits: &Limits,
    approve: &mut dyn FnMut(&PictureQuote) -> Result<f64>,
    progress: &mut dyn FnMut(&str),
    cancel: &Stop,
) -> Result<Pictures> {
    let cancelled = || -> Result<()> {
        ensure!(!cancel.is_stopped(), "picture generation cancelled");
        Ok(())
    };
    if lines.is_empty() {
        return Ok(Pictures::default());
    }
    ensure!(
        !style.trim().is_empty() && !style.contains('\0') && !topic.contains('\0'),
        "picture style must be nonempty, and style and topic must contain no null characters"
    );
    let mut previous_end = 0.0;
    for (index, line) in lines.iter().enumerate() {
        ensure!(
            !line.text.trim().is_empty() && !line.text.contains('\0'),
            "picture line {} must be nonempty and contain no null characters",
            index + 1
        );
        ensure!(
            line.start.is_finite()
                && line.end.is_finite()
                && line.start >= previous_end
                && line.end > line.start,
            "picture line {} needs finite, ordered, non-overlapping times with 0 <= start < end",
            index + 1
        );
        previous_end = line.end;
    }
    check_limits(0.0, 0.0, 0.0, limits)?;
    let spent = read_spend(&config::home())?;
    progress("Checking picture prices");
    let mut template = prepare_job(
        hf,
        super::Media::Image,
        None,
        &picture_prompt(style, topic, lines[0].text),
        None,
        BTreeMap::new(),
        Some(&project.canvas),
    )?;
    template.project = Some(project_dir.to_string_lossy().into_owned());
    template.prompt.clear();
    let mut jobs = Vec::with_capacity(lines.len());
    let mut total = 0.0;
    for line in lines {
        cancelled()?;
        let mut job = template.clone();
        job.prompt = picture_prompt(style, topic, line.text);
        let credits = hf.quote(&job)?;
        total += credits;
        jobs.push((job, credits));
    }
    ensure!(total.is_finite(), "Higgsfield picture total is not finite");
    for (_, credits) in &jobs {
        check_limits(*credits, *credits, spent, limits)?;
    }
    // The per-job cap applies above to each picture, not to their combined price.
    let batch_limits = Limits {
        per_job: total,
        per_day: limits.per_day,
    };
    check_limits(total, total, spent, &batch_limits)?;
    let balance = match hf.status() {
        Readiness::Ready { credits, .. } => credits,
        Readiness::NotInstalled => bail!("Higgsfield CLI is not installed"),
        Readiness::SignedOut => bail!("Connect Higgsfield before generating pictures"),
        Readiness::NoWorkspace => bail!("Choose a Higgsfield billing workspace first"),
        Readiness::CheckFailed(message) => bail!("{message}"),
    };
    ensure!(
        total <= balance,
        "{total} credits for pictures exceeds the Higgsfield balance of {balance}"
    );
    cancelled()?;
    let accepted = approve(&PictureQuote {
        count: lines.len(),
        credits: total,
        balance,
        remaining_today: limits.per_day - spent,
    })?;
    check_limits(total, accepted, spent, &batch_limits)?;
    cancelled()?;

    let next = AtomicUsize::new(0);
    let stop = Stop::default();
    let (sender, receiver) = mpsc::channel();
    let mut results: Vec<Option<Result<Outcome>>> =
        std::iter::repeat_with(|| None).take(lines.len()).collect();
    thread::scope(|scope| {
        for _ in 0..lines.len().min(3) {
            let sender = sender.clone();
            let jobs = &jobs;
            let next = &next;
            let stop = &stop;
            scope.spawn(move || {
                while !stop.is_stopped() && !cancel.is_stopped() {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some((job, credits)) = jobs.get(index) else {
                        break;
                    };
                    let result = generate(
                        ws,
                        hf,
                        job,
                        *credits,
                        limits,
                        Duration::from_secs(120),
                        stop,
                        &mut |message| {
                            let _ = sender.send(Event::Progress(index, message.into()));
                        },
                    );
                    let refused = result
                        .as_ref()
                        .is_err_and(|error| error.is::<SpendRefusal>());
                    if refused {
                        stop.stop();
                    }
                    // A running server job still occupies this worker's slot.
                    let retire = refused || matches!(&result, Ok(Outcome::Running { .. }));
                    if sender.send(Event::Finished(index, result)).is_err() || retire {
                        break;
                    }
                }
            });
        }
        drop(sender);
        for event in receiver {
            // Cancel also ends the waits under way; their jobs stay in history to resume.
            if cancel.is_stopped() {
                stop.stop();
            }
            match event {
                Event::Progress(index, message) => {
                    progress(&format!(
                        "Picture {} of {}: {message}",
                        index + 1,
                        lines.len()
                    ));
                }
                Event::Finished(index, result) => results[index] = Some(result),
            }
        }
    });

    let mut pictures = Pictures {
        files: Vec::with_capacity(lines.len()),
        review: Vec::new(),
        fixes: Vec::new(),
    };
    let mut refusal = None;
    let folder = || {
        let name = project_dir.file_name().unwrap_or(project_dir.as_os_str());
        name.to_string_lossy().into_owned()
    };
    for (line, result) in lines.iter().zip(results) {
        let note = |reason: &str| {
            format!(
                "The picture at {} for \"{}\" is missing. {reason}",
                recipes::clock(line.start),
                line.text
            )
        };
        let fetch = |job: &str| Fix::FetchPicture {
            job: job.into(),
            project: folder(),
            at: line.start,
        };
        let picture = match result {
            Some(Ok(Outcome::Done(generated))) => {
                match import(ws, project, project_dir, &generated, None) {
                    Ok(asset) => Some(Picture {
                        path: generated.path,
                        asset,
                    }),
                    Err(error) => {
                        let says = note(&format!("It was made, but could not be added: {error:#}"));
                        pictures
                            .fixes
                            .push((says.clone(), fetch(&generated.job_id)));
                        pictures.review.push(says);
                        None
                    }
                }
            }
            Some(Ok(Outcome::Running { job_id })) => {
                let says = note("Higgsfield is still making it.");
                pictures.fixes.push((says.clone(), fetch(&job_id)));
                pictures.review.push(says);
                None
            }
            Some(Err(error)) => {
                let message = match error.downcast_ref::<DownloadFailed>() {
                    // Paid and finished: fetching it into this slot is free.
                    Some(failed) => {
                        let says = note(
                            "Higgsfield made it, but it did not download. Fetching it again is free.",
                        );
                        pictures.fixes.push((says.clone(), fetch(&failed.job_id)));
                        says
                    }
                    None => note(&format!("{error:#}")),
                };
                if error.is::<SpendRefusal>() {
                    refusal.get_or_insert_with(|| anyhow!(message));
                } else {
                    pictures.review.push(message);
                }
                None
            }
            None => {
                pictures.review.push(note(
                    "It was not started, because Higgsfield is still making others. Try again when they are done.",
                ));
                None
            }
        };
        pictures.files.push(picture);
    }
    if let Some(error) = refusal {
        return Err(error);
    }
    Ok(pictures)
}

#[cfg(test)]
mod sentence_tests {
    use super::picture_sentences;
    use crate::transcript::{Transcript, TranscriptWord};

    fn transcript(words: &[(&str, f64, f64)]) -> Transcript {
        Transcript {
            asset: "voice".into(),
            provider: "test".into(),
            language: Some("en".into()),
            duration: words.last().map_or(0.0, |word| word.2),
            words: words
                .iter()
                .map(|&(text, start, end)| TranscriptWord {
                    text: text.into(),
                    start,
                    end,
                    confidence: None,
                })
                .collect(),
        }
    }

    #[test]
    fn long_picture_sentence_splits_at_its_longest_pause() {
        let transcript = transcript(&[
            ("the", 0.0, 1.1),
            ("lamp", 1.1, 2.2),
            ("turns", 2.8, 3.9),
            ("above", 3.9, 5.0),
            ("the", 5.0, 6.1),
            ("dark", 6.1, 7.2),
            ("sea", 7.2, 8.3),
        ]);
        assert_eq!(transcript.sentences().len(), 1);
        let spans = picture_sentences(&transcript);
        assert_eq!(spans.len(), 2);
        assert_eq!((spans[0].first, spans[0].end_word), (0, 2));
        assert_eq!((spans[0].start, spans[0].end), (0.0, 2.2));
        assert_eq!(spans[0].text, "the lamp");
        assert_eq!((spans[1].first, spans[1].end_word), (2, 7));
        assert_eq!((spans[1].start, spans[1].end), (2.8, 8.3));
        assert_eq!(spans[1].text, "turns above the dark sea");
    }

    #[test]
    fn fast_picture_sentence_splits_over_sixteen_words_even_at_short_pauses() {
        for pause in [0.3, 0.2] {
            let mut input = transcript(&[]);
            input.words =
                "a single flame was not enough so keepers placed it behind large curved lenses and watched the ships come home"
                    .split_whitespace()
                    .enumerate()
                    .map(|(index, text)| {
                        let offset = if index >= 4 { pause } else { 0.0 };
                        TranscriptWord {
                            text: text.into(),
                            start: index as f64 * 0.1 + offset,
                            end: (index + 1) as f64 * 0.1 + offset,
                            confidence: None,
                        }
                    })
                    .collect();
            input.duration = 2.0 + pause;
            assert_eq!(input.words.len(), 20);
            assert_eq!(input.sentences().len(), 1);
            let spans = picture_sentences(&input);
            assert_eq!(
                spans
                    .iter()
                    .map(|span| (span.first, span.end_word))
                    .collect::<Vec<_>>(),
                [(0, 4), (4, 20)]
            );
            assert_eq!(spans[0].text, "a single flame was");
            assert_eq!(spans[1].start, input.words[4].start);
            assert_eq!(spans[1].end, input.words[19].end);
        }
    }

    #[test]
    fn equal_picture_pauses_and_continuous_speech_split_near_the_centre() {
        for step in [0.01, 0.31] {
            let mut input = transcript(&[]);
            input.words = (0..1024)
                .map(|index| {
                    let start = index as f64 * step;
                    TranscriptWord {
                        text: format!("word{index}"),
                        start,
                        end: start + 0.01,
                        confidence: None,
                    }
                })
                .collect();
            let spans = picture_sentences(&input);
            assert_eq!(spans.len(), 64);
            for (index, span) in spans.iter().enumerate() {
                assert_eq!((span.first, span.end_word), (index * 16, (index + 1) * 16));
                assert!(span.end - span.start <= 6.0);
            }
        }
    }

    #[test]
    fn picture_sentences_keep_existing_boundaries_and_indivisible_words() {
        for input in [
            transcript(&[]),
            transcript(&[("one.", 0.0, 0.5), ("two", 0.5, 0.8), ("three?", 0.8, 1.2)]),
            transcript(&[("drawn-out", 0.0, 7.5)]),
        ] {
            assert_eq!(picture_sentences(&input), input.sentences());
        }
        let mut at_limit = transcript(&[]);
        at_limit.words = (0..16)
            .map(|index| TranscriptWord {
                text: format!("word{index}"),
                start: index as f64 * 0.375,
                end: (index + 1) as f64 * 0.375,
                confidence: None,
            })
            .collect();
        assert_eq!(picture_sentences(&at_limit), at_limit.sentences());
    }

    #[test]
    fn observed_unpunctuated_narration_gets_bounded_ordered_picture_phrases() {
        // The 22.479s synthetic lighthouse narration, as returned by local large-v3-turbo.
        let input = transcript(&[
            ("lighthouses", 0.0, 0.84),
            ("guided", 0.84, 1.18),
            ("ships", 1.18, 1.46),
            ("long", 1.46, 1.7999999999999998),
            ("before", 1.7999999999999998, 2.3),
            ("satellites", 2.3, 2.9000000000000004),
            ("existed", 2.9000000000000004, 3.2),
            ("a", 3.48, 3.82),
            ("single", 3.82, 4.12),
            ("flame", 4.12, 4.37),
            ("was", 4.37, 4.58),
            ("not", 4.58, 4.760000000000001),
            ("enough", 4.760000000000001, 5.0600000000000005),
            ("so", 5.5, 5.800000000000001),
            ("keepers", 5.800000000000001, 6.1000000000000005),
            ("placed", 6.2, 6.5),
            ("it", 6.5, 6.74),
            ("behind", 6.74, 7.140000000000001),
            ("large", 7.140000000000001, 7.46),
            ("curved", 7.46, 7.8),
            ("lenses", 7.8, 8.1),
            ("the", 8.46, 8.66),
            ("lens", 8.66, 8.94),
            ("bent", 8.94, 9.139999999999999),
            ("the", 9.139999999999999, 9.29),
            ("light", 9.29, 9.54),
            ("into", 9.54, 9.739999999999998),
            ("a", 9.739999999999998, 9.92),
            ("narrow", 9.92, 10.22),
            ("beam", 10.22, 10.42),
            ("that", 10.42, 10.700000000000001),
            ("sailors", 10.700000000000001, 11.000000000000002),
            ("could", 11.000000000000002, 11.250000000000002),
            ("see", 11.250000000000002, 11.400000000000002),
            ("from", 11.400000000000002, 11.68),
            ("far", 11.68, 12.040000000000001),
            ("away", 12.040000000000001, 12.24),
            ("each", 12.46, 12.96),
            ("lighthouse", 12.96, 13.32),
            ("flashed", 13.32, 13.620000000000001),
            ("in", 13.620000000000001, 13.74),
            ("its", 13.74, 13.92),
            ("own", 13.92, 14.139999999999999),
            ("rhythm", 14.139999999999999, 14.44),
            ("so", 14.72, 14.98),
            ("a", 14.98, 15.26),
            ("captain", 15.26, 15.56),
            ("knew", 15.56, 16.0),
            ("exactly", 16.0, 16.34),
            ("which", 16.34, 16.66),
            ("coast", 16.66, 16.91),
            ("was", 16.91, 17.14),
            ("near", 17.14, 17.34),
            ("today", 17.6, 18.0),
            ("most", 18.0, 18.32),
            ("lights", 18.32, 18.62),
            ("run", 18.62, 18.77),
            ("on", 18.77, 18.88),
            ("their", 18.88, 19.18),
            ("own", 19.18, 19.34),
            ("but", 19.6, 19.75),
            ("the", 19.75, 20.02),
            ("old", 20.02, 20.4),
            ("towers", 20.4, 20.7),
            ("still", 20.7, 21.04),
            ("stand", 21.04, 21.34),
            ("watch", 21.34, 21.619999999999997),
            ("over", 21.619999999999997, 21.819999999999997),
            ("the", 21.819999999999997, 22.099999999999998),
            ("sea", 22.099999999999998, 22.26),
        ]);
        assert_eq!(input.words.len(), 70);
        assert_eq!(input.sentences().len(), 1);
        let spans = picture_sentences(&input);
        assert!(spans.len() > 1);
        // The two longest pauses, 0.44s and 0.36s, are selected before the shorter ones.
        assert_eq!((spans[0].first, spans[0].end_word), (0, 13));
        assert_eq!((spans[1].first, spans[1].end_word), (13, 21));
        let mut next = 0;
        for span in &spans {
            assert_eq!(span.first, next);
            assert!(span.end_word > span.first);
            assert!(span.end_word - span.first <= 16);
            assert!(span.end - span.start <= 6.0);
            assert_eq!(span.start, input.words[span.first].start);
            assert_eq!(span.end, input.words[span.end_word - 1].end);
            next = span.end_word;
        }
        assert_eq!(next, 70);
        assert_eq!(
            spans
                .iter()
                .map(|span| span.text.as_str())
                .collect::<Vec<_>>()
                .join(" "),
            input.text()
        );
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Command;

    use crate::project::VideoKind;

    const FAKE: &str = r##"#!/bin/sh
set -eu
ws="$HIGGSFIELD_PICTURES_WS"
printf '%s %s\n' "$1" "$2" >> "$ws/calls"
case "$1 $2" in
  'account status')
    printf '{"credits":%s,"subscription_plan_type":"test"}\n' "$(cat "$ws/balance")" ;;
  'model list')
    test "$3" = --image
    printf '%s\n' '[{"job_type":"gpt_image_2_6","display_name":"GPT Image 2.6"}]' ;;
  'model get')
    test "$3" = gpt_image_2_6
    printf '%s\n' '{"display_name":"GPT Image 2.6","type":"image","params":[{"name":"prompt","type":"string","required":true},{"name":"aspect_ratio","type":"string","enum":["9:16","16:9","3:4","1:1"]}]}' ;;
  'generate cost'|'generate create')
    action="$2"
    test "$3" = gpt_image_2_6
    shift 3
    test "$1" = --prompt
    prompt="$2"
    shift 2
    test "$#" = 3
    test "$1" = --aspect-ratio
    test "$2" = 3:4
    test "$3" = --json
    case "$prompt" in
      *line-0:*) index=0; price=0.5 ;;
      *line-1:*) index=1; price=0.75 ;;
      *line-2:*) index=2; price=1 ;;
      *line-3:*) index=3; price=1 ;;
      *line-4:*) index=4; price=1 ;;
      *line-5:*) index=5; price=1 ;;
      *'a scene from the story'*) index=estimate; price=0.75 ;;
      *) echo 'Error: unexpected picture prompt' >&2; exit 1 ;;
    esac
    if test "$action" = cost; then
      printf '%s\n' "$prompt" >> "$ws/quote-$index"
      if test -f "$ws/approved"; then
        case "$HIGGSFIELD_PICTURES_CASE" in
          fresh-price) price=2 ;;
          fresh-mismatch) price=1.25 ;;
        esac
      fi
      printf '{"credits":%s}\n' "$price"
    else
      test -f "$ws/approved"
      printf '%s\n' "$index" >> "$ws/created"
      printf '%s start\n' "$index" >> "$ws/events"
      printf '["picture-%s"]\n' "$index"
    fi ;;
  'generate wait')
    test -s "$ws/.veecut/higgsfield-jobs.json"
    if test "$HIGGSFIELD_PICTURES_CASE" = partial && test "$3" = picture-1; then
      printf '%s\n' '{"status":"failed"}'
    else
      printf '%s\n' '{"status":"running"}'
    fi ;;
  *) echo 'Error: unexpected fake picture command' >&2; exit 1 ;;
esac
"##;

    // Delay cached resume probes, then run the real probe on synthetic PNGs. No media network.
    const PROBE: &str = r##"#!/bin/sh
set -eu
for file do :; done
index="${file##*/}"
index="${index#higgsfield-picture-}"
index="${index%.png}"
ws="$HIGGSFIELD_PICTURES_WS"
if mkdir "$ws/probed-$index" 2>/dev/null; then
  if test "$index" = 0; then
    attempts=0
    until test -f "$ws/finished-1" || test -f "$ws/finished-2"; do
      attempts=$((attempts + 1))
      test "$attempts" -lt 1000 || exit 1
      sleep 0.01
    done
  else
    sleep 0.2
  fi
  "$HIGGSFIELD_PICTURES_PROBE" "$@"
  printf '%s finish\n' "$index" >> "$ws/events"
  : > "$ws/finished-$index"
else
  exec "$HIGGSFIELD_PICTURES_PROBE" "$@"
fi
"##;

    fn subprocess(case: &str) {
        let tmp = tempfile::tempdir().unwrap();
        let executable = tmp.path().join("fake-higgsfield");
        fs::write(&executable, FAKE).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        let ws = tmp.path().join("workspace");
        fs::create_dir(&ws).unwrap();
        fs::write(ws.join("balance"), "30").unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "generate::pictures::tests::fake_picture_process",
                "--nocapture",
            ])
            .env("VEECUT_HIGGSFIELD", executable)
            .env("VEECUT_HOME", tmp.path().join("home"))
            .env("HIGGSFIELD_PICTURES_WS", &ws)
            .env("HIGGSFIELD_PICTURES_CASE", case);
        if case == "parallel" {
            let probe = tmp.path().join("delayed-ffprobe");
            fs::write(&probe, PROBE).unwrap();
            fs::set_permissions(&probe, fs::Permissions::from_mode(0o700)).unwrap();
            command.env("VEECUT_FFPROBE", probe).env(
                "HIGGSFIELD_PICTURES_PROBE",
                crate::media::ffprobe().unwrap(),
            );
        }
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn lines() -> Vec<PictureLine<'static>> {
        [
            "line-0: harbour.",
            "line-1: rain.",
            "line-2: traffic.",
            "line-3: hills.",
            "line-4: market.",
            "line-5: river.",
        ]
        .into_iter()
        .enumerate()
        .map(|(index, text)| PictureLine {
            text,
            start: index as f64 * 2.0,
            end: (index + 1) as f64 * 2.0,
        })
        .collect()
    }

    fn write_spent(ws: &Workspace, credits: f64) {
        let home = config::home();
        fs::create_dir_all(&home).unwrap();
        let entry = super::super::Spend {
            created_at: chrono::Utc::now().to_rfc3339(),
            job_id: "earlier-job".into(),
            model: super::super::IMAGE_MODEL.into(),
            credits,
            workspace: ws.root.clone(),
        };
        fs::write(
            home.join(super::super::LEDGER),
            serde_json::to_vec(&entry).unwrap(),
        )
        .unwrap();
    }

    fn seed_cache(ws: &Workspace, dir: &Path, lines: &[PictureLine<'_>], case: &str) {
        fs::create_dir_all(ws.footage()).unwrap();
        for (index, line) in lines.iter().enumerate() {
            let path = ws.footage().join(format!("higgsfield-picture-{index}.png"));
            image::RgbaImage::from_pixel(32, 32, image::Rgba([index as u8, 20, 30, 255]))
                .save(&path)
                .unwrap();
            let source = crate::project::Source {
                provider: "higgsfield".into(),
                url: format!("https://higgsfield.ai/?job_id=picture-{index}"),
                title: "GPT Image 2.6 (AI-generated)".into(),
                license: super::super::LICENSE.into(),
                credit: Some(format!("AI-generated picture for {}", line.text)),
                ..crate::project::Source::default()
            };
            fs::write(
                path.with_file_name(format!("higgsfield-picture-{index}.png.source.json")),
                serde_json::to_vec(&source).unwrap(),
            )
            .unwrap();
            let cached = case == "parallel" || (case == "partial" && matches!(index, 0 | 3));
            super::super::record_job(
                ws,
                &super::super::JobRecord {
                    job_id: format!("picture-{index}"),
                    model: super::super::IMAGE_MODEL.into(),
                    prompt: picture_prompt(DEFAULT_PICTURE_STYLE, "", line.text),
                    params: [("aspect_ratio".into(), "3:4".into())].into(),
                    credits: match index {
                        0 => 0.5,
                        1 => 0.75,
                        _ => 1.0,
                    },
                    created_at: chrono::Utc::now().to_rfc3339(),
                    project: Some(dir.to_string_lossy().into_owned()),
                    status: if cached { "completed" } else { "pending" }.into(),
                    path: cached.then_some(path),
                    media: super::super::Media::Image,
                    display_name: "GPT Image 2.6".into(),
                },
            )
            .unwrap();
        }
    }

    #[test]
    fn later_picture_prompts_keep_the_topic_in_one_single_image() {
        // From paid runs: "keepers placed it behind curved lenses" alone drew zookeepers and a
        // snow leopard in a lighthouse explainer, and "In a video about" drew storyboard grids.
        let topic = "Lighthouses guided ships long before satellites existed.";
        let later = picture_prompt("ink.", topic, "keepers placed it behind curved lenses");
        assert_eq!(
            later,
            "ink. A scene about \"Lighthouses guided ships long before satellites existed\": keepers placed it behind curved lenses. one single image, not a collage or panels, no text, no letters, no logos"
        );
        assert!(!later.contains("video"));
        // The opening line itself, and a batch without a topic, stay plain.
        assert_eq!(
            picture_prompt("ink", topic, topic),
            "ink. Lighthouses guided ships long before satellites existed. one single image, not a collage or panels, no text, no letters, no logos"
        );
        assert_eq!(
            picture_prompt("ink", "", "rain"),
            "ink. rain. one single image, not a collage or panels, no text, no letters, no logos"
        );
    }

    #[test]
    fn each_line_is_quoted_in_canvas_shape_before_one_approval() {
        subprocess("mapping");
    }

    #[test]
    fn picture_validation_and_empty_batch_do_not_call_higgsfield() {
        subprocess("validation");
    }

    #[test]
    fn picture_estimate_uses_default_prompt_and_shape_without_creating() {
        subprocess("estimate");
    }

    #[test]
    fn picture_limits_balance_and_accepted_total_refuse_before_create() {
        for case in [
            "per-job",
            "total-day",
            "rolling-day",
            "balance",
            "accepted",
            "nonfinite-accepted",
        ] {
            subprocess(case);
        }
    }

    #[test]
    fn fresh_picture_spend_refusals_are_not_missing_picture_fallbacks() {
        for case in ["fresh-price", "fresh-mismatch", "fresh-day"] {
            subprocess(case);
        }
    }

    #[test]
    fn partial_picture_failure_and_running_job_keep_their_line_slots() {
        subprocess("partial");
    }

    #[test]
    fn out_of_order_pictures_import_in_order_with_at_most_three_in_flight() {
        subprocess("parallel");
    }

    #[test]
    fn running_picture_jobs_keep_the_three_server_slots() {
        subprocess("running");
    }

    #[test]
    fn cancel_during_approval_starts_no_paid_job() {
        subprocess("cancel");
    }

    #[test]
    fn fake_picture_process() {
        let Ok(case) = std::env::var("HIGGSFIELD_PICTURES_CASE") else {
            return;
        };
        let hf = Higgsfield::find().expect("VEECUT_HIGGSFIELD points to the fake CLI");
        let ws = Workspace {
            root: std::env::var_os("HIGGSFIELD_PICTURES_WS").unwrap().into(),
        };
        let dir = ws.root.join("projects/pictures");
        fs::create_dir_all(&dir).unwrap();
        let mut project = Project::new("pictures", VideoKind::Explainer, Canvas::new(1080, 1350));
        let limits = Limits {
            per_job: 1.5,
            per_day: 20.0,
        };
        let lines = lines();
        match case.as_str() {
            "mapping" => {
                let mut approvals = 0;
                let error = pictures_for_lines(
                    &ws,
                    &hf,
                    &lines[..3],
                    "",
                    "ink illustration.",
                    &mut project,
                    &dir,
                    &limits,
                    &mut |quote| {
                        approvals += 1;
                        assert_eq!(quote.count, 3);
                        assert_eq!(quote.credits, 2.25);
                        assert_eq!(quote.balance, 30.0);
                        assert_eq!(quote.remaining_today, 20.0);
                        assert!(!ws.root.join("created").exists());
                        anyhow::bail!("test approval denied")
                    },
                    &mut |_| {},
                )
                .unwrap_err();
                assert!(error.to_string().contains("test approval denied"));
                assert_eq!(approvals, 1);
                for (index, expected) in [
                    "ink illustration. line-0: harbour. one single image, not a collage or panels, no text, no letters, no logos\n",
                    "ink illustration. line-1: rain. one single image, not a collage or panels, no text, no letters, no logos\n",
                    "ink illustration. line-2: traffic. one single image, not a collage or panels, no text, no letters, no logos\n",
                ]
                .into_iter()
                .enumerate()
                {
                    assert_eq!(
                        fs::read_to_string(ws.root.join(format!("quote-{index}"))).unwrap(),
                        expected
                    );
                }
                let calls = fs::read_to_string(ws.root.join("calls")).unwrap();
                assert_eq!(
                    calls.lines().filter(|call| *call == "model list").count(),
                    1
                );
                assert_eq!(
                    calls
                        .lines()
                        .filter(|call| *call == "generate cost")
                        .count(),
                    3
                );
                assert!(!ws.root.join("created").exists());
                assert!(project.assets.is_empty());
            }
            "cancel" => {
                // Cancel pressed while the price was being approved: nothing is created.
                let cancel = Stop::default();
                let error = pictures_for_lines_until(
                    &ws,
                    &hf,
                    &lines[..3],
                    "",
                    "ink illustration.",
                    &mut project,
                    &dir,
                    &limits,
                    &mut |quote| {
                        cancel.stop();
                        Ok(quote.credits)
                    },
                    &mut |_| {},
                    &cancel,
                )
                .unwrap_err();
                assert!(error.to_string().contains("cancelled"), "{error:#}");
                assert!(!ws.root.join("created").exists());
                assert!(project.assets.is_empty());
            }
            "validation" => {
                let empty = pictures_for_lines(
                    &ws,
                    &hf,
                    &[],
                    "",
                    "",
                    &mut project,
                    &dir,
                    &limits,
                    &mut |_| panic!("empty batch requested approval"),
                    &mut |_| panic!("empty batch reported progress"),
                )
                .unwrap();
                assert!(empty.files.is_empty() && empty.review.is_empty());
                for invalid in [
                    PictureLine {
                        text: " ",
                        ..lines[0]
                    },
                    PictureLine {
                        text: "bad\0line",
                        ..lines[0]
                    },
                    PictureLine {
                        start: -1.0,
                        ..lines[0]
                    },
                    PictureLine {
                        start: f64::NAN,
                        ..lines[0]
                    },
                    PictureLine {
                        end: f64::INFINITY,
                        ..lines[0]
                    },
                    PictureLine {
                        end: f64::NAN,
                        ..lines[0]
                    },
                    PictureLine {
                        end: 0.0,
                        ..lines[0]
                    },
                ] {
                    assert!(
                        pictures_for_lines(
                            &ws,
                            &hf,
                            &[invalid],
                            "",
                            DEFAULT_PICTURE_STYLE,
                            &mut project,
                            &dir,
                            &limits,
                            &mut |_| panic!("invalid line requested approval"),
                            &mut |_| {},
                        )
                        .is_err()
                    );
                }
                for bad in [
                    vec![lines[1], lines[0]],
                    vec![
                        lines[0],
                        PictureLine {
                            start: 1.0,
                            ..lines[1]
                        },
                    ],
                ] {
                    assert!(
                        pictures_for_lines(
                            &ws,
                            &hf,
                            &bad,
                            "",
                            DEFAULT_PICTURE_STYLE,
                            &mut project,
                            &dir,
                            &limits,
                            &mut |_| panic!("unordered lines requested approval"),
                            &mut |_| {},
                        )
                        .is_err()
                    );
                }
                for style in ["", "bad\0style"] {
                    assert!(
                        pictures_for_lines(
                            &ws,
                            &hf,
                            &lines,
                            "",
                            style,
                            &mut project,
                            &dir,
                            &limits,
                            &mut |_| panic!("invalid style requested approval"),
                            &mut |_| {},
                        )
                        .is_err()
                    );
                }
                assert!(!ws.root.join("calls").exists());
            }
            "estimate" => {
                assert_eq!(picture_estimate(&hf, &project.canvas).unwrap(), 0.75);
                assert_eq!(
                    fs::read_to_string(ws.root.join("quote-estimate")).unwrap(),
                    "documentary illustration, natural light, clear composition. a scene from the story. one single image, not a collage or panels, no text, no letters, no logos\n"
                );
                assert!(!ws.root.join("created").exists());
            }
            "per-job" | "total-day" | "rolling-day" | "balance" | "accepted"
            | "nonfinite-accepted" | "fresh-price" | "fresh-mismatch" | "fresh-day" => {
                let mut limits = limits;
                let expected = match case.as_str() {
                    "per-job" => {
                        limits.per_job = 0.9;
                        "max_credits_per_job"
                    }
                    "total-day" => {
                        limits.per_day = 2.0;
                        "max_credits_per_day"
                    }
                    "rolling-day" => {
                        write_spent(&ws, 19.0);
                        "max_credits_per_day"
                    }
                    "balance" => {
                        fs::write(ws.root.join("balance"), "2").unwrap();
                        "balance of 2"
                    }
                    "nonfinite-accepted" => "accepted credits must be a finite",
                    "fresh-price" => "max_credits_per_job",
                    "fresh-day" => "max_credits_per_day",
                    _ => "price changed",
                };
                let mut approvals = 0;
                let error = pictures_for_lines(
                    &ws,
                    &hf,
                    &lines[..3],
                    "",
                    DEFAULT_PICTURE_STYLE,
                    &mut project,
                    &dir,
                    &limits,
                    &mut |quote| {
                        approvals += 1;
                        fs::write(ws.root.join("approved"), "").unwrap();
                        if case == "fresh-day" {
                            write_spent(&ws, 20.0);
                        }
                        Ok(match case.as_str() {
                            "accepted" => quote.credits + 0.02,
                            "nonfinite-accepted" => f64::NAN,
                            _ => quote.credits,
                        })
                    },
                    &mut |_| {},
                )
                .unwrap_err();
                assert!(error.to_string().contains(expected), "{error:#}");
                assert_eq!(
                    approvals,
                    usize::from(matches!(
                        case.as_str(),
                        "accepted"
                            | "nonfinite-accepted"
                            | "fresh-price"
                            | "fresh-mismatch"
                            | "fresh-day"
                    ))
                );
                assert!(!ws.root.join("created").exists());
                let calls = fs::read_to_string(ws.root.join("calls")).unwrap();
                assert_eq!(
                    calls
                        .lines()
                        .filter(|call| *call == "generate create")
                        .count(),
                    0
                );
                assert!(project.assets.is_empty());
            }
            "partial" | "parallel" | "running" => {
                let lines = if case == "partial" {
                    &lines[..4]
                } else {
                    &lines[..]
                };
                seed_cache(&ws, &dir, lines, &case);
                let mut approvals = 0;
                let caller = thread::current().id();
                let mut messages = Vec::new();
                let pictures = pictures_for_lines(
                    &ws,
                    &hf,
                    lines,
                    "",
                    DEFAULT_PICTURE_STYLE,
                    &mut project,
                    &dir,
                    &limits,
                    &mut |quote| {
                        assert_eq!(thread::current().id(), caller);
                        assert!(!ws.root.join("created").exists());
                        approvals += 1;
                        fs::write(ws.root.join("approved"), "").unwrap();
                        Ok(quote.credits + 0.005)
                    },
                    &mut |message| {
                        assert_eq!(thread::current().id(), caller);
                        messages.push(message.to_owned());
                    },
                )
                .unwrap();
                assert_eq!(approvals, 1);
                assert!(!messages.is_empty());
                assert_eq!(pictures.files.len(), lines.len());
                for (index, slot) in pictures.files.iter().enumerate() {
                    let expected =
                        case == "parallel" || (case == "partial" && matches!(index, 0 | 3));
                    assert_eq!(
                        slot.is_some(),
                        expected,
                        "line {index}: {:?}",
                        pictures.review
                    );
                    if let Some(picture) = slot {
                        assert_eq!(
                            picture.path.file_name().unwrap(),
                            format!("higgsfield-picture-{index}.png").as_str()
                        );
                        let source = &project.sources[&picture.asset];
                        assert_eq!(source.provider, "higgsfield");
                        assert_eq!(
                            source.url,
                            format!("https://higgsfield.ai/?job_id=picture-{index}")
                        );
                        assert!(!source.flag && !source.approved);
                    }
                }
                project.validate().unwrap();
                let created = fs::read_to_string(ws.root.join("created")).unwrap();
                if case == "partial" {
                    assert_eq!(created.lines().count(), 4);
                    assert_eq!(project.assets.len(), 2);
                    assert_eq!(pictures.review.len(), 2);
                    assert!(pictures.review[0].contains("at 0:02"));
                    assert!(pictures.review[0].contains("line-1: rain."));
                    assert!(pictures.review[0].contains("picture-1 failed"));
                    assert!(pictures.review[1].contains("at 0:04"));
                    assert!(pictures.review[1].contains("line-2: traffic."));
                    assert!(matches!(&pictures.fixes[..],
                        [(line, Fix::FetchPicture { job, .. })]
                            if *line == pictures.review[1] && job == "picture-2"));
                } else if case == "running" {
                    assert_eq!(created.lines().count(), 3);
                    assert!(project.assets.is_empty());
                    assert_eq!(pictures.review.len(), 6);
                    assert_eq!(
                        pictures
                            .review
                            .iter()
                            .filter(|note| note.contains("not started"))
                            .count(),
                        3
                    );
                    for (index, note) in pictures.review.iter().enumerate() {
                        assert!(note.contains(lines[index].text));
                    }
                } else {
                    assert_eq!(created.lines().count(), 6);
                    assert_eq!(project.assets.len(), 6);
                    assert!(pictures.review.is_empty());
                    for (asset, picture) in project.assets.iter().zip(&pictures.files) {
                        assert_eq!(asset.id, picture.as_ref().unwrap().asset);
                    }
                    assert_eq!(super::super::spent_today(&config::home()), 5.25);
                    let mut active = 0;
                    let mut peak = 0;
                    let mut finished = Vec::new();
                    for event in fs::read_to_string(ws.root.join("events")).unwrap().lines() {
                        let (index, action) = event.split_once(' ').unwrap();
                        if action == "start" {
                            active += 1;
                            peak = peak.max(active);
                            assert!(active <= 3, "more than three jobs in flight: {event}");
                        } else {
                            assert!(active > 0);
                            active -= 1;
                            finished.push(index.to_owned());
                        }
                    }
                    assert_eq!(active, 0);
                    assert!(peak >= 2, "generation did not overlap");
                    assert_eq!(finished.len(), 6);
                    assert_ne!(finished[0], "0", "fixture must complete out of input order");
                }
            }
            _ => panic!("unknown picture scenario"),
        }
    }
}
