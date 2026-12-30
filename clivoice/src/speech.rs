//! Speaking aloud: with a natural voice if it has been downloaded, or else with
//! a voice that the operating system already has.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result};
use sherpa_onnx::{
    GenerationConfig, OfflineTts, OfflineTtsConfig, OfflineTtsModelConfig,
    OfflineTtsSupertonicModelConfig,
};
use tokio_util::sync::CancellationToken;

use crate::{
    audio::Speaker,
    models::{self, voice},
};

/// The languages that the natural voice can speak. Others use the system voice.
const LANGUAGES: [&str; 31] = [
    "en", "ko", "ja", "ar", "bg", "cs", "da", "de", "el", "es", "et", "fi", "fr", "hi", "hr", "hu",
    "id", "it", "lt", "lv", "nl", "pl", "pt", "ro", "ru", "sk", "sl", "sv", "tr", "uk", "vi",
];

pub struct Voice {
    /// `None` if the natural voice is not downloaded.
    natural: Option<OfflineTts>,
}

impl Voice {
    pub fn load() -> Result<Self> {
        let Ok(supertonic) = natural_files() else {
            return Ok(Self { natural: None });
        };
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(6));
        let config = OfflineTtsConfig {
            model: OfflineTtsModelConfig {
                supertonic,
                num_threads: threads as i32,
                ..Default::default()
            },
            ..Default::default()
        };
        let natural =
            OfflineTts::create(&config).context("The natural voice could not be loaded")?;
        Ok(Self {
            natural: Some(natural),
        })
    }

    /// Speak `text` and return once it has been heard. If `cancel` fires, stop
    /// and return the part that was not heard. While `paused` is set, be silent.
    /// `language` is a two-letter code. `speaker` is opened if need be, and can
    /// be passed in again to start sooner.
    pub fn speak(
        &self,
        text: &str,
        language: Option<&str>,
        speaker: &mut Option<Speaker>,
        paused: &Arc<AtomicBool>,
        cancel: &CancellationToken,
    ) -> Result<Option<String>> {
        let language = language.unwrap_or_else(|| language_of(text));
        let Some(natural) = self
            .natural
            .as_ref()
            .filter(|_| LANGUAGES.contains(&language))
        else {
            return speak_with_system(text, paused, cancel);
        };
        let speaker = match speaker {
            Some(speaker) => speaker,
            None => speaker.insert(Speaker::open(paused, cancel)?),
        };
        // Each sentence is prepared while the one before it plays, so that a
        // long answer starts as quickly as a short one.
        let sentences = sentences(text);
        let mut ends = Vec::new();
        let mut seconds = 0.0;
        for sentence in &sentences {
            let Some(audio) = generate(natural, &pronounce(sentence), language, cancel)? else {
                break;
            };
            speaker.play(audio.samples(), audio.sample_rate() as u32);
            seconds += audio.samples().len() as f32 / audio.sample_rate() as f32;
            ends.push(seconds);
        }
        let heard = seconds - speaker.finish(cancel)?;
        let finished = ends.iter().filter(|&&end| end <= heard + 0.05).count();
        let rest = sentences[finished..].join(" ");
        Ok((!rest.is_empty()).then_some(rest))
    }
}

/// Spell names the way they should sound, whichever agent wrote them.
fn pronounce(text: &str) -> String {
    let mut spoken = String::new();
    for word in text.split_inclusive(|c: char| !c.is_ascii_alphanumeric()) {
        let name = word.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
        let end = &word[name.len()..];
        match name {
            "CLI" | "cli" => spoken.push_str("C L I"),
            name if name.eq_ignore_ascii_case("clivoice") => spoken.push_str("C L I Voice"),
            name => spoken.push_str(name),
        }
        spoken.push_str(end);
    }
    spoken
}

/// The system voices cannot pause, so stop instead.
fn speak_with_system(
    text: &str,
    paused: &AtomicBool,
    cancel: &CancellationToken,
) -> Result<Option<String>> {
    let stop = cancel.child_token();
    let result = std::thread::scope(|scope| {
        let speaking = scope.spawn(|| platform::speak(&pronounce(text), &stop));
        while !speaking.is_finished() {
            if paused.load(Ordering::Relaxed) {
                stop.cancel();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        speaking.join().unwrap()
    });
    match result {
        Err(_) if stop.is_cancelled() => Ok(Some(text.to_owned())),
        result => result.map(|()| None),
    }
}

/// Name the voice that will be used.
pub fn describe_voice() -> Result<String> {
    if natural_files().is_ok() {
        return Ok(format!("natural, in {} languages", LANGUAGES.len()));
    }
    let name = platform::describe_voice()?;
    Ok(format!("{name}. For a natural voice, run `clivoice setup`"))
}

fn natural_files() -> Result<OfflineTtsSupertonicModelConfig> {
    let path = |model: models::Model| anyhow::Ok(Some(models::utf8(&model.path()?)?.to_owned()));
    Ok(OfflineTtsSupertonicModelConfig {
        duration_predictor: path(voice::DURATION_PREDICTOR)?,
        text_encoder: path(voice::TEXT_ENCODER)?,
        vector_estimator: path(voice::VECTOR_ESTIMATOR)?,
        vocoder: path(voice::VOCODER)?,
        tts_json: path(voice::SETTINGS)?,
        unicode_indexer: path(voice::CHARACTERS)?,
        voice_style: path(voice::STYLES)?,
    })
}

/// Returns `None` if `cancel` fires.
fn generate(
    natural: &OfflineTts,
    text: &str,
    language: &str,
    cancel: &CancellationToken,
) -> Result<Option<sherpa_onnx::GeneratedAudio>> {
    let options = GenerationConfig {
        speed: 1.1,
        num_steps: 8,
        extra: Some(HashMap::from([("lang".to_owned(), language.into())])),
        ..Default::default()
    };
    let stop = cancel.clone();
    let audio = natural.generate_with_config(
        &text.replace('\0', " "),
        &options,
        Some(move |_: &[f32], _: f32| !stop.is_cancelled()),
    );
    if cancel.is_cancelled() {
        return Ok(None);
    }
    audio
        .map(Some)
        .context("The natural voice could not say this text")
}

/// Split text after each sentence, keeping very short ones with the next.
fn sentences(text: &str) -> Vec<&str> {
    const SHORTEST: usize = 20;
    let mut found = Vec::new();
    let mut start = 0;
    let mut characters = text.char_indices().peekable();
    while let Some((index, character)) = characters.next() {
        let end = index + character.len_utf8();
        let before_space = characters
            .peek()
            .is_none_or(|(_, next)| next.is_whitespace());
        let ends = match character {
            '.' | '!' | '?' => before_space,
            '।' | '。' | '！' | '？' | '\n' => true,
            _ => false,
        };
        if ends && text[start..end].trim().chars().count() >= SHORTEST {
            found.push(text[start..end].trim());
            start = end;
        }
    }
    let rest = text[start..].trim();
    if !rest.is_empty() {
        found.push(rest);
    }
    found
}

/// Guess the language from the script. Latin script is taken to be English.
fn language_of(text: &str) -> &'static str {
    text.chars()
        .find_map(|character| match character {
            '\u{0900}'..='\u{097F}' => Some("hi"),
            '\u{0600}'..='\u{06FF}' => Some("ar"),
            '\u{0370}'..='\u{03FF}' => Some("el"),
            '\u{0400}'..='\u{04FF}' => Some("ru"),
            '\u{3040}'..='\u{30FF}' => Some("ja"),
            '\u{AC00}'..='\u{D7AF}' => Some("ko"),
            _ => None,
        })
        .unwrap_or("en")
}

#[cfg(windows)]
mod platform {
    use anyhow::{Context, Result, bail};
    use tokio_util::sync::CancellationToken;
    use windows::{
        Win32::{
            Media::Speech::{
                ISpVoice, SPF_ASYNC, SPF_IS_NOT_XML, SPF_PURGEBEFORESPEAK, SPRS_DONE,
                SPVOICESTATUS, SpVoice,
            },
            System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree},
        },
        core::{HSTRING, PCWSTR},
    };

    fn voice() -> Result<ISpVoice> {
        crate::audio::prepare_thread();
        unsafe { CoCreateInstance(&SpVoice, None, CLSCTX_ALL) }
            .context("Windows speech is not available")
    }

    pub fn speak(text: &str, cancel: &CancellationToken) -> Result<()> {
        let voice = voice()?;
        // Without SPF_IS_NOT_XML, text such as "<T>" would be parsed as markup.
        let flags = (SPF_ASYNC.0 | SPF_IS_NOT_XML.0) as u32;
        unsafe { voice.Speak(&HSTRING::from(text.replace('\0', " ")), flags, None) }.context(
            "Speech could not be played. Check that speakers or headphones are connected",
        )?;
        loop {
            let mut status = SPVOICESTATUS::default();
            unsafe {
                voice.WaitUntilDone(50)?;
                voice.GetStatus(&mut status, std::ptr::null_mut())?;
            }
            if status.dwRunningState == SPRS_DONE.0 as u32 {
                status.hrLastResult.ok().context("Speech playback failed")?;
                return Ok(());
            }
            if cancel.is_cancelled() {
                let purge = (SPF_ASYNC.0 | SPF_PURGEBEFORESPEAK.0) as u32;
                unsafe { voice.Speak(PCWSTR::null(), purge, None) }?;
                bail!("Speech was cancelled");
            }
        }
    }

    pub fn describe_voice() -> Result<String> {
        let token =
            unsafe { voice()?.GetVoice() }.context("Windows has no speech voice installed")?;
        unsafe {
            let name = token.GetStringValue(PCWSTR::null())?;
            let text = name.to_string();
            CoTaskMemFree(Some(name.0 as *const _));
            Ok(text?)
        }
    }
}

#[cfg(not(windows))]
mod platform {
    use std::{
        io::{ErrorKind, Write},
        process::{Child, Command, Stdio},
        thread::sleep,
        time::Duration,
    };

    use anyhow::{Context, Result, bail};
    use tokio_util::sync::CancellationToken;

    /// Programs that read text from standard input and play it, best first.
    #[cfg(target_os = "macos")]
    const PROGRAMS: &[(&str, &[&str])] = &[("say", &["-f", "-"])];
    #[cfg(not(target_os = "macos"))]
    const PROGRAMS: &[(&str, &[&str])] = &[("espeak-ng", &["--stdin"]), ("espeak", &["--stdin"])];

    const MISSING: &str = "No speech program found. On Linux, install espeak-ng";

    /// Start the first program that is installed. Its output is discarded because
    /// this process's standard output carries MCP messages.
    fn start() -> Result<(&'static str, Child)> {
        for &(program, args) in PROGRAMS {
            let child = Command::new(program)
                .args(args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            match child {
                Ok(child) => return Ok((program, child)),
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(error).with_context(|| format!("{program} failed to start"));
                }
            }
        }
        bail!(MISSING)
    }

    pub fn speak(text: &str, cancel: &CancellationToken) -> Result<()> {
        let (program, mut child) = start()?;
        // Dropping the handle closes the pipe, which tells the program to begin.
        let sent = child.stdin.take().unwrap().write_all(text.as_bytes());
        loop {
            if let Some(status) = child.try_wait()? {
                if !status.success() {
                    bail!("{program} could not play the speech ({status})");
                }
                return sent.with_context(|| format!("{program} did not accept the text"));
            }
            if cancel.is_cancelled() {
                child.kill()?;
                child.wait()?;
                bail!("Speech was cancelled");
            }
            sleep(Duration::from_millis(20));
        }
    }

    pub fn describe_voice() -> Result<String> {
        let path = std::env::var_os("PATH").unwrap_or_default();
        PROGRAMS
            .iter()
            .find(|(program, _)| {
                std::env::split_paths(&path).any(|dir| dir.join(program).is_file())
            })
            .map(|(program, _)| format!("system default, through {program}"))
            .context(MISSING)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_split_into_sentences() {
        assert_eq!(
            sentences(
                "I fixed the login bug. All 12 tests pass in version 2.5 now! Anything else?"
            ),
            [
                "I fixed the login bug.",
                "All 12 tests pass in version 2.5 now!",
                "Anything else?"
            ]
        );
        assert_eq!(
            sentences("Okay. I am creating it now."),
            ["Okay. I am creating it now."]
        );
        assert_eq!(sentences("Done"), ["Done"]);
        assert!(sentences(" \n ").is_empty());
        assert_eq!(
            sentences("मैंने फ़ाइल बना दी है और जाँच ली है। अब क्या करना है?").len(),
            2
        );
    }

    #[test]
    fn our_name_is_spelled_out() {
        assert_eq!(
            pronounce("CliVoice works in the Codex CLI. क्या clivoice's तैयार है?"),
            "C L I Voice works in the Codex C L I. क्या C L I Voice's तैयार है?"
        );
        assert_eq!(pronounce("Click the client."), "Click the client.");
    }

    #[test]
    fn language_follows_the_script() {
        assert_eq!(language_of("All done"), "en");
        assert_eq!(language_of("File बन गई है"), "hi");
        assert_eq!(language_of("123"), "en");
    }

    /// Needs the models from `clivoice setup`.
    #[test]
    #[ignore = "needs the downloaded models"]
    fn the_natural_voice_can_be_understood() {
        let live = CancellationToken::new();
        let voice = Voice::load().unwrap();
        let natural = voice
            .natural
            .as_ref()
            .expect("the natural voice is not downloaded");
        let transcriber = crate::transcribe::Transcriber::load().unwrap();
        for (text, language, expected) in [
            (
                "I created the file and all the tests are passing.",
                "en",
                &["created", "file", "tests", "passing"][..],
            ),
            (
                &pronounce("CliVoice is ready to use with Codex."),
                "en",
                &["CLI Voice", "Codex"][..],
            ),
            (
                "मैंने फ़ाइल बना दी है। अब आप क्या करना चाहते हैं?",
                "hi",
                &["बना", "अब", "आप", "क्या", "करना"][..],
            ),
        ] {
            let started = std::time::Instant::now();
            let audio = generate(natural, text, language, &live).unwrap().unwrap();
            let rate = audio.sample_rate() as u32;
            eprintln!(
                "{language}: {:.1} s of speech in {:?}",
                audio.samples().len() as f32 / rate as f32,
                started.elapsed()
            );
            let samples = crate::audio::resample(audio.samples(), rate, crate::audio::SAMPLE_RATE);
            let started = std::time::Instant::now();
            let heard = transcriber.transcribe(&samples).unwrap();
            let took = started.elapsed();
            eprintln!("heard {heard} in {took:?}");
            assert!(took.as_secs() < 10, "recognition is far too slow");
            for word in expected {
                assert!(heard.contains(word), "{word:?} is missing");
            }
        }
        let cancelled = CancellationToken::new();
        cancelled.cancel();
        assert!(
            generate(natural, "This is never heard.", "en", &cancelled)
                .unwrap()
                .is_none()
        );
        assert_eq!(transcriber.transcribe(&vec![0.0; 32_000]), None);
    }
}
