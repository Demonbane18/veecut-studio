//! Phonon, a small English voice model, in this process: the `ptts` crate on the processor alone.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use ptts::preprocess::Lang;
use ptts::synth::{DeviceKind, Quant, SpeechOptions, Synth, SynthBuilder};
use serde::Deserialize;

use super::Sound;
use crate::generate::Stop;

pub(super) struct Phonon(Synth);

impl Phonon {
    /// The model in `dir`, speaking in the voice of the file `voice`.
    pub(super) fn load(dir: &Path, voice: &Path) -> Result<Self> {
        const VOICE: &str = "voice";
        let config = ptts::checkpoint::read_config(dir.join("config.json"))?;
        SynthBuilder::new(config, dir.join("model.q8.gguf"), Lang::En)
            .quant(Quant::Q80)
            .device(DeviceKind::Cpu)
            .tokenizer(Box::new(Pieces::read(&dir.join("tokenizer.json"))?))
            .add_voice(VOICE, voice)
            .voice(VOICE)
            .build()
            .map(Phonon)
            .context("loading the English voices")
    }

    pub(super) fn say(&self, text: &str, seed: u32, cancel: &Stop) -> Result<Sound> {
        let mut samples = Vec::new();
        let options = SpeechOptions::default().seed(seed.into());
        for part in self.0.stream_with(text, &options)? {
            ensure!(!cancel.is_stopped(), "cancelled");
            samples.extend(part?);
        }
        Ok(Sound {
            samples,
            rate: self.0.sample_rate(),
        })
    }
}

/// The pieces of words the model reads, from its `tokenizer.json`. It is a unigram model with byte
/// fallback, the one kind Phonon has, so these lines stand in for the `tokenizers` crate and the two
/// dozen crates it brings.
struct Pieces {
    /// By id: the piece and how likely it is.
    list: Vec<(String, f64)>,
    ids: HashMap<String, u32>,
    /// The bytes of the longest piece.
    longest: usize,
    /// The score of a character no piece covers.
    unknown: f64,
}

/// Stands for a space in a piece.
const SPACE: char = '▁';

impl Pieces {
    fn read(path: &Path) -> Result<Self> {
        #[derive(Deserialize)]
        struct File {
            model: Model,
        }
        #[derive(Deserialize)]
        struct Model {
            #[serde(rename = "type")]
            kind: String,
            vocab: Vec<(String, f64)>,
        }
        let file: File = serde_json::from_slice(&std::fs::read(path)?)
            .with_context(|| format!("reading {}", path.display()))?;
        ensure!(
            file.model.kind == "Unigram",
            "{} is not a unigram model",
            path.display()
        );
        Ok(Self::new(file.model.vocab))
    }

    fn new(list: Vec<(String, f64)>) -> Self {
        let ids = list
            .iter()
            .zip(0..)
            .map(|(p, id)| (p.0.clone(), id))
            .collect();
        let least = list.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
        Pieces {
            ids,
            longest: list.iter().map(|p| p.0.len()).max().unwrap_or(0),
            unknown: least - 10.0,
            list,
        }
    }

    /// Adds the likeliest pieces of one word, which starts with [`SPACE`].
    fn split(&self, word: &str, out: &mut Vec<u32>) {
        // For every place in the word: the best score up to it, and where its last piece starts.
        let mut best: Vec<Option<(f64, usize)>> = vec![None; word.len() + 1];
        best[0] = Some((0.0, 0));
        for (from, c) in word.char_indices() {
            let Some((score, _)) = best[from] else {
                continue;
            };
            let mut offer = |to: usize, score: f64| {
                if best[to].is_none_or(|(other, _)| score > other) {
                    best[to] = Some((score, from));
                }
            };
            let next = from + c.len_utf8();
            for to in next..=word.len().min(from + self.longest) {
                if let Some(id) = word.get(from..to).and_then(|piece| self.ids.get(piece)) {
                    offer(to, score + self.list[*id as usize].1);
                }
            }
            if !self.ids.contains_key(&word[from..next]) {
                offer(next, score + self.unknown);
            }
        }
        let mut pieces = Vec::new();
        let mut end = word.len();
        while end > 0 {
            let (_, from) = best[end].expect("every character is reached");
            pieces.push(&word[from..end]);
            end = from;
        }
        for piece in pieces.into_iter().rev() {
            match self.ids.get(piece) {
                Some(id) => out.push(*id),
                // A character without a piece is read as its bytes.
                None => out.extend(
                    piece
                        .bytes()
                        .map(|b| self.ids.get(&format!("<0x{b:02X}>")).copied().unwrap_or(0)),
                ),
            }
        }
    }
}

impl ptts::Tokenizer for Pieces {
    fn encode(&self, text: &str) -> xn::Result<Vec<u32>> {
        let mut out = Vec::new();
        if text.is_empty() {
            return Ok(out);
        }
        let text = format!("{SPACE}{}", text.replace(' ', "▁"));
        let mut starts: Vec<usize> = text.match_indices(SPACE).map(|(i, _)| i).collect();
        starts.push(text.len());
        for word in starts.windows(2) {
            self.split(&text[word[0]..word[1]], &mut out);
        }
        Ok(out)
    }

    fn decode(&self, ids: &[u32]) -> xn::Result<String> {
        let mut bytes = Vec::new();
        for id in ids {
            let piece = self.list.get(*id as usize).map_or("", |p| p.0.as_str());
            let byte = piece
                .strip_prefix("<0x")
                .and_then(|p| u8::from_str_radix(p.strip_suffix('>')?, 16).ok());
            match byte {
                Some(byte) => bytes.push(byte),
                None => bytes.extend(piece.replace(SPACE, " ").bytes()),
            }
        }
        Ok(String::from_utf8_lossy(&bytes).trim_start().to_string())
    }
}

#[cfg(test)]
mod tests {
    use ptts::Tokenizer;

    use super::*;

    #[test]
    fn words_become_their_likeliest_pieces() {
        let list = [
            ("<unk>", 0.0),
            ("▁", -3.0),
            ("▁he", -4.0),
            ("▁hell", -9.0),
            ("l", -4.0),
            ("ll", -5.0),
            ("o", -3.0),
            (".", -3.0),
            ("<0xC3>", 0.0),
            ("<0xA9>", 0.0),
        ];
        let pieces = Pieces::new(list.map(|(p, s)| (p.to_string(), s)).to_vec());
        // "▁he" + "ll" + "o" (-12) ties with "▁hell" + "o" (-12), and the shorter start was first.
        let ids = pieces.encode("hello hello.").unwrap();
        assert_eq!(ids, [3, 6, 3, 6, 7]);
        assert_eq!(pieces.decode(&ids).unwrap(), "hello hello.");
        // "é" has no piece, so its two bytes stand for it.
        let ids = pieces.encode("é o").unwrap();
        assert_eq!(ids, [1, 8, 9, 1, 6]);
        assert_eq!(pieces.decode(&ids).unwrap(), "é o");
    }
}
