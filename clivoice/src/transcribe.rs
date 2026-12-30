//! Local speech recognition with Qwen3-ASR.

use std::time::Instant;

use anyhow::{Context, Result, bail};
use sherpa_onnx::{OfflineQwen3ASRModelConfig, OfflineRecognizer, OfflineRecognizerConfig};

use crate::{
    audio::{self, SAMPLE_RATE},
    log::log,
    models::{self, ears},
};

/// Sounds that people make while they think or agree, and that mean nothing to
/// an agent.
const FILLERS: [&str; 11] = [
    "ah", "eh", "er", "hm", "hmm", "m", "mhm", "mm", "mmhmm", "uh", "um",
];

/// Names that developers say, and that the model would otherwise mishear.
const WORDS: &str = "CLI Voice,CLI,Codex,Claude,Gemini,MCP,GitHub";

pub struct Transcriber {
    recognizer: OfflineRecognizer,
    /// The scripts of the languages that the user speaks. Empty means any.
    scripts: Vec<Script>,
}

impl Transcriber {
    pub fn load() -> Result<Self> {
        let scripts = scripts(&std::env::var("CLIVOICE_LANGUAGES").unwrap_or_default())?;
        let path = |model: models::Model| anyhow::Ok(models::utf8(&model.path()?)?.to_owned());
        ears::MERGES.path()?;
        ears::TOKENIZER.path()?;
        let vocabulary = ears::VOCABULARY.path()?;
        let mut config = OfflineRecognizerConfig::default();
        config.model_config.qwen3_asr = OfflineQwen3ASRModelConfig {
            conv_frontend: Some(path(ears::FRONTEND)?),
            encoder: Some(path(ears::ENCODER)?),
            decoder: Some(path(ears::DECODER)?),
            tokenizer: Some(models::utf8(vocabulary.parent().unwrap())?.to_owned()),
            // Enough for the longest piece of speech that `turn` hands over.
            max_total_len: 1024,
            max_new_tokens: 400,
            hotwords: Some(words(&std::env::var("CLIVOICE_WORDS").unwrap_or_default())),
            ..Default::default()
        };
        // Using every thread is slower than using about half of them.
        let threads = std::thread::available_parallelism().map_or(4, usize::from);
        config.model_config.num_threads = (threads / 2).clamp(2, 12) as i32;
        Ok(Self {
            recognizer: OfflineRecognizer::create(&config)
                .context("The speech recognition model could not be loaded")?,
            scripts,
        })
    }

    /// Transcribe 16 kHz mono audio in whichever language is spoken. Returns
    /// `None` if nothing in it was meant for the agent.
    pub fn transcribe(&self, samples: &[f32]) -> Option<String> {
        let started = Instant::now();
        let stream = self.recognizer.create_stream();
        stream.accept_waveform(SAMPLE_RATE as i32, samples);
        self.recognizer.decode(&stream);
        let text = stream.get_result()?.text;
        let text = text.trim();
        let ignored = if !is_meaningful(text) {
            Some("ignored, no words: ")
        } else if !is_in(&self.scripts, text) {
            Some("ignored, another language: ")
        } else {
            None
        };
        let (voice, background) = audio::voice_and_background(samples);
        log!(
            "RECOGNISED",
            "{}\"{text}\" (sound {:.1} s, took {:.1} s, voice {voice:.0} dB, background {background:.0} dB)",
            ignored.unwrap_or_default(),
            samples.len() as f32 / SAMPLE_RATE as f32,
            started.elapsed().as_secs_f32()
        );
        ignored.is_none().then(|| text.to_owned())
    }
}

fn is_meaningful(text: &str) -> bool {
    let words = text
        .split_whitespace()
        .map(|word| {
            word.chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
                .to_lowercase()
        })
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>();
    // The model answers "language" when it cannot name one.
    words != ["language"] && !words.iter().all(|word| FILLERS.contains(&word.as_str()))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Script {
    Latin,
    Cyrillic,
    Greek,
    Arabic,
    Devanagari,
    Thai,
    Hangul,
    /// Chinese and Japanese.
    Han,
}

impl Script {
    fn of_language(code: &str) -> Option<Self> {
        Some(match code {
            "ru" | "uk" | "bg" | "mk" | "sr" => Self::Cyrillic,
            "el" => Self::Greek,
            "ar" | "fa" | "ur" => Self::Arabic,
            "hi" | "mr" | "ne" => Self::Devanagari,
            "th" => Self::Thai,
            "ko" => Self::Hangul,
            "zh" | "ja" | "yue" => Self::Han,
            _ if (2..=3).contains(&code.len()) && code.chars().all(|c| c.is_ascii_lowercase()) => {
                Self::Latin
            }
            _ => return None,
        })
    }

    fn of_letter(letter: char) -> Option<Self> {
        Some(match letter {
            'a'..='z' | 'A'..='Z' | '\u{C0}'..='\u{24F}' | '\u{1E00}'..='\u{1EFF}' => Self::Latin,
            '\u{370}'..='\u{3FF}' => Self::Greek,
            '\u{400}'..='\u{52F}' => Self::Cyrillic,
            '\u{600}'..='\u{77F}' => Self::Arabic,
            '\u{900}'..='\u{97F}' => Self::Devanagari,
            '\u{E00}'..='\u{E7F}' => Self::Thai,
            '\u{AC00}'..='\u{D7AF}' => Self::Hangul,
            '\u{3040}'..='\u{30FF}' | '\u{3400}'..='\u{9FFF}' => Self::Han,
            _ => return None,
        })
    }
}

/// The names to listen for, with the user's own, such as "Kubernetes, FastAPI".
fn words(own: &str) -> String {
    let own = own
        .split(',')
        .map(str::trim)
        .filter(|word| !word.is_empty());
    WORDS.split(',').chain(own).collect::<Vec<_>>().join(",")
}

pub fn check_languages(list: &str) -> Result<()> {
    scripts(list).map(drop)
}

/// Read a list of language codes such as "en,hi".
fn scripts(list: &str) -> Result<Vec<Script>> {
    list.split(',')
        .map(str::trim)
        .filter(|code| !code.is_empty())
        .map(|code| match Script::of_language(code) {
            Some(script) => Ok(script),
            None => bail!(
                "The list of languages contains {code:?}, which is not a language code such as en or hi"
            ),
        })
        .collect()
}

/// Whether most of `text` is in one of `scripts`. Sound that is not speech tends
/// to come out in some other language.
fn is_in(scripts: &[Script], text: &str) -> bool {
    let letters: Vec<_> = text.chars().filter_map(Script::of_letter).collect();
    let expected = letters.iter().filter(|s| scripts.contains(s)).count();
    scripts.is_empty() || expected * 2 >= letters.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_languages_are_not_meant_for_the_agent() {
        let mine = scripts("en, hi").unwrap();
        assert!(is_in(&mine, "Stop! That is wrong."));
        assert!(is_in(&mine, "मेरे लिए एक website बनाओ।"));
        assert!(!is_in(&mine, "谁会那么怕？谁怕感冒？"));
        assert!(is_in(&scripts("").unwrap(), "谁会那么怕？"));
        assert!(scripts("en,english please").is_err());
    }

    #[test]
    fn users_can_add_their_own_words() {
        assert_eq!(words(""), WORDS);
        assert_eq!(words(" FastAPI, , Asha "), format!("{WORDS},FastAPI,Asha"));
    }

    #[test]
    fn fillers_mean_nothing() {
        assert!(!is_meaningful("Um, hmm."));
        assert!(!is_meaningful("language"));
        assert!(!is_meaningful("..."));
        assert!(is_meaningful("Um, stop."));
        assert!(is_meaningful("हाँ।"));
    }
}
