//! Voices that run at Google and ElevenLabs, with the person's own key. They get the script, and may
//! charge the person for every request.

use anyhow::{Context, Result, bail};
use base64::Engine as _;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Sound, post, read_wav};
use crate::generate::Stop;
use crate::transcript::TranscriptWord;

/// Gemini's speech model. https://ai.google.dev/gemini-api/docs/speech-generation
pub(super) fn gemini(text: &str, voice: &str, key: &str, cancel: &Stop) -> Result<Sound> {
    let request = json!({
        "model": "gemini-3.8-flash-tts",
        "store": false,
        "input": [{"type": "user_input", "content": [{"type": "text", "text": text}]}],
        "response_format": {"type": "audio"},
        "generation_config": {"speech_config": [{"voice": voice}]},
    });
    let url = "https://generativelanguage.googleapis.com/v1beta/interactions";
    let body = send(
        "Gemini",
        url,
        ("x-goog-api-key", key.to_string()),
        &request,
        cancel,
    )?;
    gemini_sound(&body)
}

/// The last sound in the answer, a WAV file as base64.
fn gemini_sound(body: &[u8]) -> Result<Sound> {
    let answer: Value = serde_json::from_slice(body).context("reading Gemini's answer")?;
    let sound = answer["steps"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|step| step["content"].as_array().into_iter().flatten())
        .filter(|part| part["type"] == "audio")
        .filter_map(|part| part["data"].as_str())
        .next_back()
        .context("Gemini answered without a recording")?;
    read_wav(&decode(sound)?)
}

/// ElevenLabs, which also says when each character is spoken.
/// https://elevenlabs.io/docs/api-reference/text-to-speech/convert-with-timestamps
pub(super) fn elevenlabs(
    text: &str,
    voice: &str,
    language: &str,
    seed: u32,
    key: &str,
    cancel: &Stop,
) -> Result<(Sound, Vec<TranscriptWord>)> {
    const RATE: u32 = 44_100;
    let request = json!({
        "text": text,
        "model_id": "eleven_v4",
        "language_code": if language == "tl" { "fil" } else { language },
        "seed": seed,
    });
    let url = format!(
        "https://api.elevenlabs.io/v1/text-to-speech/{voice}/with-timestamps?output_format=mp3_44100_128"
    );
    let body = send(
        "ElevenLabs",
        &url,
        ("xi-api-key", key.to_string()),
        &request,
        cancel,
    )?;
    let (mp3, words) = elevenlabs_answer(&body)?;
    let file = tempfile::NamedTempFile::new()?;
    std::fs::write(file.path(), mp3)?;
    let samples = crate::media::pcm_mono(file.path(), RATE, None)?;
    Ok((
        Sound {
            samples,
            rate: RATE,
        },
        words,
    ))
}

fn elevenlabs_answer(body: &[u8]) -> Result<(Vec<u8>, Vec<TranscriptWord>)> {
    #[derive(Deserialize)]
    struct Answer {
        audio_base64: String,
        alignment: Option<Alignment>,
    }
    #[derive(Deserialize)]
    struct Alignment {
        characters: Vec<String>,
        character_start_times_seconds: Vec<f64>,
        character_end_times_seconds: Vec<f64>,
    }
    let answer: Answer = serde_json::from_slice(body).context("reading ElevenLabs' answer")?;
    let mut words: Vec<TranscriptWord> = Vec::new();
    let mut open = false;
    if let Some(a) = answer.alignment {
        let times = a
            .character_start_times_seconds
            .iter()
            .zip(&a.character_end_times_seconds);
        for (character, (&start, &end)) in a.characters.iter().zip(times) {
            if character.trim().is_empty() {
                open = false;
            } else if let Some(word) = words.last_mut().filter(|_| open) {
                word.text.push_str(character);
                word.end = end;
            } else {
                open = true;
                words.push(TranscriptWord {
                    text: character.clone(),
                    start,
                    end,
                    confidence: None,
                });
            }
        }
    }
    Ok((decode(&answer.audio_base64)?, words))
}

fn decode(text: &str) -> Result<Vec<u8>> {
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .context("the recording did not arrive whole")
}

/// Sends a request and turns a refusal into words that name the service, never the key.
fn send(
    service: &str,
    url: &str,
    key: (&'static str, String),
    request: &Value,
    cancel: &Stop,
) -> Result<Vec<u8>> {
    let (status, body) = post(url, &[key], request, &mut || {
        anyhow::ensure!(!cancel.is_stopped(), "cancelled");
        Ok(())
    })
    .with_context(|| format!("asking {service} for the voice"))?;
    if status == 200 {
        return Ok(body);
    }
    let answer: Value = serde_json::from_slice(&body).unwrap_or_default();
    // Google: {"error": {"message"}}. ElevenLabs: {"detail": {"message"}} or {"detail": "…"}.
    let said = answer["error"]["message"]
        .as_str()
        .or_else(|| answer["detail"]["message"].as_str())
        .or_else(|| answer["detail"].as_str())
        .unwrap_or("no reason given");
    let said: String = said.chars().take(300).collect();
    match status {
        401 | 403 => bail!("{service} did not accept your key: {said}"),
        402 | 429 => bail!("{service} says your plan has no more to give right now: {said}"),
        _ => bail!("{service} could not make the voice-over ({status}): {said}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gemini_answer_becomes_sound() {
        let mut wav = std::io::Cursor::new(Vec::new());
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 24_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::new(&mut wav, spec).unwrap();
        for _ in 0..240 {
            writer.write_sample(16_384i16).unwrap();
        }
        writer.finalize().unwrap();
        let data = base64::engine::general_purpose::STANDARD.encode(wav.into_inner());
        let answer = json!({"steps": [
            {"type": "thought"},
            {"type": "model_output", "content": [{"type": "text", "text": "ok"}, {"type": "audio", "data": data}]},
        ]});
        let sound = gemini_sound(answer.to_string().as_bytes()).unwrap();
        assert_eq!((sound.samples.len(), sound.rate), (240, 24_000));
        assert!((sound.samples[0] - 0.5).abs() < 0.001);
        assert!(gemini_sound(br#"{"steps": []}"#).is_err());
    }

    #[test]
    fn elevenlabs_characters_become_words() {
        let answer = json!({
            "audio_base64": "SUQz",
            "alignment": {
                "characters": ["K", "a", "y", "a", " ", "m", "o", "!"],
                "character_start_times_seconds": [0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7],
                "character_end_times_seconds": [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8],
            },
        });
        let (sound, words) = elevenlabs_answer(answer.to_string().as_bytes()).unwrap();
        assert_eq!(sound, b"ID3");
        let got: Vec<(&str, f64, f64)> = words
            .iter()
            .map(|w| (w.text.as_str(), w.start, w.end))
            .collect();
        assert_eq!(got, [("Kaya", 0.0, 0.4), ("mo!", 0.5, 0.8)]);
    }
}
