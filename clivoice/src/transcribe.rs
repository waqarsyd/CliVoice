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

/// Recognition uses this many threads at most. On a processor with fast and slow
/// cores, 12 threads took three times as long as 4 for a short sentence.
const THREADS: usize = 4;
/// A voice this loud, in decibels, is close to the microphone. Its words are
/// worth a second try if they come out in a language the user does not speak.
const CLOSE: f32 = -20.0;

pub struct Transcriber {
    /// Names that help the model with spelling.
    hints: Vec<String>,
    recognizer: OfflineRecognizer,
    /// The scripts of the languages that the user speaks. Empty means any.
    scripts: Vec<Script>,
    speaks_english: bool,
}

impl Transcriber {
    pub fn load() -> Result<Self> {
        let languages = std::env::var("CLIVOICE_LANGUAGES").unwrap_or_default();
        let scripts = scripts(&languages)?;
        let path = |model: models::Model| anyhow::Ok(models::utf8(&model.path()?)?.to_owned());
        ears::MERGES.path()?;
        ears::TOKENIZER.path()?;
        let vocabulary = ears::VOCABULARY.path()?;
        let hints =
            words(&std::env::var("CLIVOICE_WORDS").unwrap_or_else(|_| "CLI Voice,Codex".into()));
        let mut config = OfflineRecognizerConfig::default();
        config.model_config.qwen3_asr = OfflineQwen3ASRModelConfig {
            conv_frontend: Some(path(ears::FRONTEND)?),
            encoder: Some(path(ears::ENCODER)?),
            decoder: Some(path(ears::DECODER)?),
            tokenizer: Some(models::utf8(vocabulary.parent().unwrap())?.to_owned()),
            // Enough for the longest piece of speech that `turn` hands over.
            max_total_len: 1024,
            max_new_tokens: 400,
            hotwords: (!hints.is_empty()).then(|| hints.join(",")),
            ..Default::default()
        };
        let threads = std::thread::available_parallelism().map_or(THREADS, usize::from);
        config.model_config.num_threads = threads.min(THREADS) as i32;
        Ok(Self {
            hints,
            recognizer: OfflineRecognizer::create(&config)
                .context("The speech recognition model could not be loaded")?,
            scripts,
            speaks_english: languages.split(',').any(|code| code.trim() == "en"),
        })
    }

    /// Transcribe 16 kHz mono audio in whichever language is spoken. Returns
    /// `None` if nothing in it was meant for the agent.
    pub fn transcribe(&self, samples: &[f32]) -> Option<String> {
        let started = Instant::now();
        let (voice, background) = audio::voice_and_background(samples);
        let mut raw = self.recognize(samples, None)?;
        let mut result = understand(&raw, &self.hints, &self.scripts);
        // The model must not be told the language from the start, because it
        // then makes up words for sounds that are not speech.
        let is_foreign = result == Err(Ignored::Language);
        if let Some(language) = self.second_try(&raw, is_foreign && voice >= CLOSE) {
            log!("RETRY", "in {language}, instead of \"{}\"", raw.trim());
            raw = self.recognize(samples, Some(language))?;
            result = understand(&raw, &self.hints, &self.scripts);
        }
        log!(
            "RECOGNISED",
            "{}\"{}\" (sound {:.1} s, took {:.1} s, voice {voice:.0} dB, background {background:.0} dB)",
            result.as_ref().err().map_or("", |ignored| ignored.reason()),
            raw.trim(),
            samples.len() as f32 / SAMPLE_RATE as f32,
            started.elapsed().as_secs_f32()
        );
        result.ok()
    }

    fn recognize(&self, samples: &[f32], language: Option<&str>) -> Option<String> {
        let stream = self.recognizer.create_stream();
        if let Some(language) = language {
            stream.set_option("language", language);
        }
        // Nobody says more than this in the time. It ends the endless
        // repetition that the model can fall into with background sound.
        let most = (samples.len() / SAMPLE_RATE as usize * 15 + 40).min(400);
        stream.set_option("max_new_tokens", &most.to_string());
        stream.accept_waveform(SAMPLE_RATE as i32, samples);
        self.recognizer.decode(&stream);
        Some(stream.get_result()?.text)
    }

    /// The language to try again in, if `raw` is wrong but probably the user's.
    /// Hindi with English words in it can come out in Urdu or Korean script.
    fn second_try(&self, raw: &str, is_close_but_foreign: bool) -> Option<&'static str> {
        let has_urdu = raw
            .chars()
            .filter_map(Script::of_letter)
            .any(|s| s == Script::Arabic);
        let speaks = |script| self.scripts.contains(&script);
        if has_urdu && speaks(Script::Devanagari) && !speaks(Script::Arabic) {
            Some("Hindi")
        } else {
            // This writes Hindi in Latin letters, which agents understand.
            (is_close_but_foreign && self.speaks_english).then_some("English")
        }
    }
}

/// Why something that was heard is not passed on.
#[derive(Debug, PartialEq)]
enum Ignored {
    NoWords,
    Hints,
    Language,
}

impl Ignored {
    fn reason(&self) -> &'static str {
        match self {
            Self::NoWords => "ignored, no words: ",
            Self::Hints => "ignored, repeated hotword list: ",
            Self::Language => "ignored, another language: ",
        }
    }
}

/// Turn what the model wrote into what the user said, without what it makes up.
fn understand(raw: &str, hints: &[String], scripts: &[Script]) -> Result<String, Ignored> {
    let text = without_loops(&without_labels(raw.trim()));
    if !is_meaningful(&text) {
        return Err(Ignored::NoWords);
    }
    let text = without_hints(&text, hints);
    if !is_meaningful(&text) {
        return Err(Ignored::Hints);
    }
    if !is_in(scripts, &text) {
        return Err(Ignored::Language);
    }
    let text = without_other_scripts(&text, scripts);
    if is_meaningful(&text) {
        Ok(text)
    } else {
        Err(Ignored::NoWords)
    }
}

/// Lower case letters and digits only, to compare words.
fn normalized(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_lowercase()
}

/// The model can write "language Chinese" instead of words when it is unsure.
fn without_labels(text: &str) -> String {
    let words: Vec<_> = text.split_whitespace().collect();
    let is_label = |n: usize| {
        words[n] == "language"
            && words
                .get(n + 1)
                .is_none_or(|name| name.starts_with(|c: char| c.is_ascii_uppercase()))
    };
    let labels = (0..words.len()).filter(|&n| is_label(n)).count();
    // Once could be something that the user says.
    if labels == 0 || labels == 1 && words.len() > 2 {
        return text.to_owned();
    }
    let kept = (0..words.len()).filter(|&n| !is_label(n) && !(n > 0 && is_label(n - 1)));
    kept.map(|n| words[n]).collect::<Vec<_>>().join(" ")
}

/// Shorten the same few words said over and over, which nobody does, to once.
fn without_loops(text: &str) -> String {
    const TOO_OFTEN: usize = 5;
    let mut words: Vec<_> = text.split_whitespace().collect();
    for length in 1..=8 {
        let mut start = 0;
        while start + length * TOO_OFTEN <= words.len() {
            let same = |n: usize| {
                let at = start + n * length;
                words.get(at..at + length).is_some_and(|next| {
                    next.iter()
                        .zip(&words[start..])
                        .all(|(a, b)| normalized(a) == normalized(b))
                })
            };
            let times = (1..).take_while(|&n| same(n)).count() + 1;
            if times >= TOO_OFTEN {
                words.drain(start + length..start + length * times);
            }
            start += 1;
        }
    }
    words.join(" ")
}

/// With sounds that are not speech, the model repeats the hints it was given,
/// all of them and in order. A person rarely does.
fn without_hints(text: &str, hints: &[String]) -> String {
    let hints: Vec<_> = hints
        .iter()
        .flat_map(|hint| hint.split_whitespace())
        .map(normalized)
        .collect();
    let mut words: Vec<_> = text.split_whitespace().collect();
    // "CLI Voice" alone is something that a person says.
    if hints.len() < 3 {
        return text.to_owned();
    }
    let mut start = 0;
    while start + hints.len() <= words.len() {
        let part = &words[start..start + hints.len()];
        let wrong = part
            .iter()
            .zip(&hints)
            .filter(|(word, hint)| normalized(word) != **hint)
            .count();
        // It misspells one now and then, such as "AI Voice".
        if wrong * 4 <= hints.len() && (wrong == 0 || hints.len() > 3) {
            words.drain(start..start + hints.len());
        } else {
            start += 1;
        }
    }
    words.join(" ")
}

/// Leave out single words in a script that the user does not use.
fn without_other_scripts(text: &str, scripts: &[Script]) -> String {
    let is_other = |c: char| {
        Script::of_letter(c).is_some_and(|script| !scripts.is_empty() && !scripts.contains(&script))
    };
    if !text.contains(is_other) {
        return text.to_owned();
    }
    let kept: String = text
        .chars()
        .map(|c| {
            if is_other(c) || matches!(c, '，' | '。' | '、') {
                ' '
            } else {
                c
            }
        })
        .collect();
    kept.split_whitespace()
        .filter(|word| word.contains(char::is_alphanumeric))
        .collect::<Vec<_>>()
        .join(" ")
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
    // The model answers "language" when it cannot name one, and "system", from
    // its own instructions, when there is only noise.
    words != ["language"]
        && words != ["system"]
        && words != ["the", "system"]
        && !words.iter().all(|word| FILLERS.contains(&word.as_str()))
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

/// The names to listen for, such as "Kubernetes, FastAPI".
fn words(list: &str) -> Vec<String> {
    list.split(',')
        .map(str::trim)
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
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

/// Whether most words of `text` are in one of `scripts`. Sound that is not speech tends
/// to come out in some other language.
fn is_in(scripts: &[Script], text: &str) -> bool {
    if scripts.is_empty() {
        return true;
    }
    // Chinese has about as many characters as English has words, so count
    // words. Otherwise, "ChatGPT" would outweigh a whole Chinese sentence.
    let (mut expected, mut other) = (0, 0);
    for word in text.split(|c: char| !c.is_alphanumeric() && Script::of_letter(c).is_none()) {
        let letters: Vec<_> = word.chars().filter_map(Script::of_letter).collect();
        let foreign = letters.iter().filter(|s| !scripts.contains(s)).count();
        let han = letters.iter().filter(|s| **s == Script::Han).count();
        // Single letters are often made up from noise.
        expected += usize::from(letters.len() - foreign > 1);
        other += if han == foreign { foreign } else { 1 };
    }
    other == 0 || expected > other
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
    fn made_up_words_are_left_out() {
        let mine = scripts("en,hi").unwrap();
        let few = words("CLI Voice,Codex");
        let many = words("CLI Voice,CLI,Codex,Claude,Gemini,MCP,GitHub");
        let hear = |text, hints: &[String]| understand(text, hints, &mine);
        // All of these came from background sound in real conversations.
        for text in [
            "CLI Voice CLI Codex Claude Gemini MCP GitHub。",
            "AI Voice CLI Codex Claude Gemini MCP GitHub。",
            "CLI Voice CLI Codex Claude Gemini MCP GitHub。 AI Voice CLI Codex Claude Gemini MCP GitHub。",
        ] {
            assert_eq!(hear(text, &many), Err(Ignored::Hints), "{text}");
        }
        assert_eq!(hear("CLI Voice Codex.", &few), Err(Ignored::Hints));
        for text in [
            "language Chinese language Chinese",
            "language",
            "The system.",
            "嗯",
        ] {
            assert!(hear(text, &few).is_err(), "{text}");
        }
        for text in [
            "主任，F P S。",
            "我这些 related 词都不会。",
            "那ChatGPT，那也差不多，做这个，ChatGPT，那也做这个。ChatGPT，那也做这个。",
        ] {
            assert_eq!(hear(text, &few), Err(Ignored::Language), "{text}");
        }
        assert_eq!(
            hear(
                "Features are important. CLI Voice CLI Codex Claude Gemini MCP GitHub。",
                &many
            ),
            Ok("Features are important.".into())
        );
        assert_eq!(
            hear("I am not able to view the. 呃，log。", &few),
            Ok("I am not able to view the. log".into())
        );
        assert_eq!(hear("no no no no no no stop", &few), Ok("no stop".into()));
    }

    #[test]
    fn what_people_say_is_kept() {
        let mine = scripts("en,hi").unwrap();
        let hints = words(" CLI Voice, , Codex ");
        assert_eq!(hints, ["CLI Voice", "Codex"]);
        for text in [
            "Open CLI Voice and Codex.",
            "Stop the CLI Voice.",
            "Change the language to Hindi.",
            "Loop five, five, five.",
            "मेरे लिए एक website बनाओ।",
            "No, no, no!",
            "OK.",
        ] {
            assert_eq!(understand(text, &hints, &mine), Ok(text.into()));
        }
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
