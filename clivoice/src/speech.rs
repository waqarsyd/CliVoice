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

#[derive(Default)]
struct VoiceChoice(Option<(u8, crate::picker::Selection)>);

impl VoiceChoice {
    fn resolve(&mut self, saved: crate::picker::Selection) -> i32 {
        if let Some((id, original)) = self.0 {
            if saved == original {
                return id.into();
            }
            self.0 = None;
        }
        saved.id.into()
    }
}

static STYLE: std::sync::Mutex<(VoiceChoice, f32)> =
    std::sync::Mutex::new((VoiceChoice(None), 1.05));

pub fn set_voice(voice: Option<u8>, speed: Option<f32>) -> Result<(), String> {
    if voice.is_some_and(|v| v > 9) || speed.is_some_and(|s| !(0.7..=1.5).contains(&s)) {
        return Err("Choose voice 0–9 and speed 0.7–1.5.".into());
    }
    let mut style = STYLE.lock().unwrap();
    if let Some(v) = voice {
        style.0 = VoiceChoice(Some((v, crate::picker::saved())));
    }
    if let Some(s) = speed {
        style.1 = s;
    }
    Ok(())
}

pub struct Voice {
    /// `None` if the natural voice is not downloaded.
    natural: Option<OfflineTts>,
}

impl Voice {
    pub fn preview(
        &self,
        id: u8,
        speaker: &mut Option<Speaker>,
        paused: &Arc<AtomicBool>,
        cancel: &CancellationToken,
    ) -> Result<()> {
        let natural = self
            .natural
            .as_ref()
            .context("Run clivoice setup to download natural voices")?;
        let text = "Hi there. What would you like to work on today?";
        let Some(sample) =
            generate_in_style(natural, text, "en", 8, (i32::from(id), 1.05), cancel)?
        else {
            return Ok(());
        };
        let speaker = match speaker {
            Some(speaker) => speaker,
            None => speaker.insert(Speaker::open(paused, cancel)?),
        };
        let rate = sample.sample_rate() as u32;
        speaker.play(&finished(sample.samples(), rate, text), rate);
        speaker.finish(cancel)?;
        Ok(())
    }
    pub fn load() -> Result<Self> {
        let Ok(supertonic) = natural_files() else {
            return Ok(Self { natural: None });
        };
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(4));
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
            crate::log::log!("SYSTEM VOICE", "sent speech to the system voice");
            return speak_with_system(text, paused, cancel);
        };
        let speaker = match speaker {
            Some(speaker) => speaker,
            None => speaker.insert(Speaker::open(paused, cancel)?),
        };
        // Each part is prepared while the one before it plays, so that a long
        // answer starts as quickly as a short one.
        let text = speakable(text);
        let sentences = sentences(&text);
        let mut ends = Vec::new();
        let mut seconds = 0.0;
        let mut rest = &sentences[..];
        // Seconds for each unit of `work`, as measured on this computer.
        let mut pace = None;
        let mut opening = None;
        let mut buffered_seconds = 0.0;
        while !rest.is_empty() {
            let first = pace.is_none();
            let (count, steps) = next_part(rest, speaker.seconds_left() + buffered_seconds, pace);
            let (part, after) = rest.split_at(count);
            rest = after;
            let words = part.join(" ");
            let started = std::time::Instant::now();
            let Some(audio) = generate(natural, &pronounce(&words), language, steps, cancel)?
            else {
                break;
            };
            let measured_pace = started.elapsed().as_secs_f32() / work(&words, steps);
            pace = Some(measured_pace);
            let rate = audio.sample_rate() as u32;
            let samples = finished(audio.samples(), rate, &words);
            let length = samples.len() as f32 / rate as f32;
            if first && buffer_opening(rest, length, measured_pace) {
                opening = Some((samples, rate));
                buffered_seconds = length;
            } else {
                let first_audio = first || opening.is_some();
                if let Some((buffered, buffered_rate)) = opening.take() {
                    speaker.play(&buffered, buffered_rate);
                    buffered_seconds = 0.0;
                }
                speaker.play(&samples, rate);
                if first_audio {
                    crate::log::log!("AUDIO QUEUED", "first natural speech queued for playback");
                }
            }
            // Where each sentence ends is estimated from its length.
            let all: usize = part.iter().map(|sentence| sentence.len()).sum();
            let mut said = 0;
            for sentence in part {
                said += sentence.len();
                ends.push(seconds + length * said as f32 / all as f32);
            }
            seconds += length;
        }
        let heard = seconds - buffered_seconds - speaker.finish(cancel)?;
        let finished = ends.iter().filter(|&&end| end <= heard + 0.05).count();
        let rest = sentences[finished..].join(" ");
        Ok((!rest.is_empty()).then_some(rest))
    }
}

/// How long a part takes to prepare, in units that depend on the computer.
fn work(text: &str, steps: i32) -> f32 {
    (text.chars().count() + 50) as f32 * steps as f32
}

const TIMING_MARGIN: f32 = 1.3;
const FEWEST_STEPS: i32 = 5;

/// Hold a short opener until the next part is ready if even its fastest
/// synthesis would outlast the opener. Single-part replies can play at once.
fn buffer_opening(remaining: &[&str], duration: f32, pace: f32) -> bool {
    remaining
        .first()
        .is_some_and(|next| work(next, FEWEST_STEPS) * pace * TIMING_MARGIN >= duration)
}

/// How many of `sentences` to speak in one breath, and in how many steps. The
/// melody of speech runs across sentences, and more steps make it clearer, but
/// both take time. The part has to be ready in the `left` seconds before the user
/// has heard everything so far, because a gap is worse than either.
fn next_part(sentences: &[&str], left: f32, pace: Option<f32>) -> (usize, i32) {
    const LONGEST: usize = 240;
    // The first part is what the user waits for.
    let Some(pace) = pace else {
        return (1, 8);
    };
    // Other programs may take part of the processor in the meantime.
    let is_in_time = |text: &str, steps| work(text, steps) * pace * TIMING_MARGIN < left;
    let Some(steps) = [12, 8]
        .into_iter()
        .find(|&steps| is_in_time(sentences[0], steps))
    else {
        return (1, FEWEST_STEPS);
    };
    let count = (2..=sentences.len())
        .take_while(|&count| {
            let text = sentences[..count].join(" ");
            text.chars().count() <= LONGEST && is_in_time(&text, steps)
        })
        .last();
    (count.unwrap_or(1), steps)
}

/// Even out the loudness, and leave the pause that a person makes. The voice
/// itself leaves silence of varying length at both ends.
fn finished(samples: &[f32], rate: u32, text: &str) -> Vec<f32> {
    const LOUDNESS: f32 = -19.0;
    let time = |milliseconds: usize| rate as usize * milliseconds / 1_000;
    let quietest = samples.iter().fold(0.0_f32, |max, s| max.max(s.abs())) * 0.01;
    let is_sound = |s: &f32| s.abs() > quietest;
    let Some(first) = samples.iter().position(is_sound) else {
        return samples.to_vec();
    };
    let last = samples.iter().rposition(is_sound).unwrap();
    let sound = &samples[first.saturating_sub(time(30))..samples.len().min(last + time(60))];
    let mut levels: Vec<_> = sound
        .chunks(time(50).max(1))
        .map(|part| part.iter().map(|s| s * s).sum::<f32>() / part.len() as f32)
        .collect();
    levels.sort_by(f32::total_cmp);
    let voice = 10.0 * levels[levels.len() * 9 / 10].max(1e-9).log10();
    let peak = quietest * 100.0;
    let gain = 10.0_f32.powf((LOUDNESS - voice).clamp(-9.0, 9.0) / 20.0);
    let gain = gain.min(0.9 / peak);
    let edge = time(5).max(1);
    let length = sound.len();
    let pause = match text.trim_end().chars().next_back() {
        Some('?' | '!') => 260,
        Some('.' | '।' | '…') => 200,
        _ => 120,
    };
    sound
        .iter()
        .enumerate()
        .map(|(n, sample)| {
            let fade = n.min(length - 1 - n).min(edge) as f32 / edge as f32;
            sample * gain * fade
        })
        .chain(std::iter::repeat_n(0.0, time(pause)))
        .collect()
}

/// Sounds that the natural voice can make, written as `<laugh>`.
const SOUNDS: [&str; 3] = ["laugh", "breath", "sigh"];

/// Take out what only makes sense on screen, in case the agent writes the way
/// it does in text.
fn speakable(text: &str) -> String {
    let mut lines = Vec::new();
    let mut is_code = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("```") {
            is_code = !is_code;
            continue;
        }
        if is_code || line.is_empty() {
            continue;
        }
        let line = line.trim_start_matches('#').trim_start();
        let line = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .unwrap_or(line);
        let words: Vec<_> = without_links(line)
            .replace("**", "")
            .replace("__", "")
            .replace('`', "")
            .replace("->", " to ")
            .replace(['→', '⇒'], " to ")
            .split_whitespace()
            .map(spoken_word)
            .collect();
        lines.push(words.join(" "));
    }
    let text = lines.join("\n");
    // Anything else in angle brackets would be read out as a word.
    let mut spoken = String::new();
    let mut rest = text.as_str();
    while let Some(start) = rest.find('<') {
        spoken.push_str(&rest[..start]);
        rest = &rest[start + 1..];
        match rest.split_once('>') {
            Some((name, after)) if SOUNDS.contains(&name) => {
                spoken.push_str(&format!("<{name}>"));
                rest = after;
            }
            Some((name, after)) if !name.contains('<') => {
                spoken.push_str(name);
                rest = after;
            }
            _ => spoken.push(' '),
        }
    }
    spoken.push_str(rest);
    spoken
}

/// Turn `[the page](https://...)` into its words.
fn without_links(line: &str) -> String {
    let mut plain = String::new();
    let mut rest = line;
    while let Some(middle) = rest.find("](") {
        let (Some(start), Some(end)) = (rest[..middle].rfind('['), rest[middle..].find(')')) else {
            break;
        };
        plain.push_str(&rest[..start]);
        plain.push_str(&rest[start + 1..middle]);
        rest = &rest[middle + end + 1..];
    }
    plain + rest
}

/// Say addresses, paths and file names the way a person does.
fn spoken_word(word: &str) -> String {
    let is_edge = |c: char| {
        matches!(
            c,
            '(' | ')' | '"' | '\'' | ',' | '.' | '!' | '?' | ':' | ';'
        )
    };
    let core = word.trim_matches(is_edge);
    if core.is_empty() {
        return word.to_owned();
    }
    let start = word.find(core).unwrap_or(0);
    let (before, after) = (&word[..start], &word[start + core.len()..]);
    let spoken = if core.starts_with("http://") || core.starts_with("https://") {
        "the link".to_owned()
    } else {
        let name = core.rsplit(['/', '\\']).next().unwrap_or(core);
        let is_path = core.matches(['/', '\\']).count() > 1 || core.starts_with(['/', '~', '.']);
        match name.rsplit_once('.') {
            Some((stem, end)) if !stem.is_empty() && is_file_ending(end) => {
                format!(
                    "{} dot {}",
                    stem.replace(['_', '-', '.'], " "),
                    spelled(end)
                )
            }
            _ if is_path && !name.is_empty() => name.replace(['_', '-'], " "),
            _ => core.to_owned(),
        }
    };
    format!("{before}{spoken}{after}")
}

fn is_file_ending(end: &str) -> bool {
    const ENDINGS: [&str; 26] = [
        "rs", "js", "ts", "tsx", "jsx", "py", "md", "json", "html", "css", "toml", "yaml", "yml",
        "txt", "exe", "bat", "sh", "ps1", "go", "java", "cs", "cpp", "h", "sql", "env", "lock",
    ];
    ENDINGS.contains(&end)
}

fn spelled(end: &str) -> String {
    match end {
        "json" | "toml" | "yaml" | "java" | "lock" | "go" | "bat" | "env" => end.to_owned(),
        "txt" => "text".to_owned(),
        "py" => "pie".to_owned(),
        end => end
            .to_uppercase()
            .chars()
            .map(String::from)
            .collect::<Vec<_>>()
            .join(" "),
    }
}

/// Without the sounds that only the natural voice can make.
fn without_sounds(text: &str) -> String {
    SOUNDS.iter().fold(text.to_owned(), |text, sound| {
        text.replace(&format!("<{sound}>"), "")
    })
}

/// Spell names the way they should sound, whichever agent wrote them. The voice
/// says "C L I" less clearly: one time in four it was heard as "See our".
fn pronounce(text: &str) -> String {
    let mut spoken = String::new();
    for word in text.split_inclusive(|c: char| !c.is_ascii_alphanumeric()) {
        let name = word.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
        let end = &word[name.len()..];
        match name {
            "CLI" | "cli" => spoken.push_str("See ell eye"),
            name if name.eq_ignore_ascii_case("clivoice") => spoken.push_str("See ell eye Voice"),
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
    let stop = &cancel.child_token();
    let result = std::thread::scope(|scope| {
        let text = without_sounds(&pronounce(&speakable(text)));
        let speaking = scope.spawn(move || platform::speak(&text, stop));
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
    num_steps: i32,
    cancel: &CancellationToken,
) -> Result<Option<sherpa_onnx::GeneratedAudio>> {
    let (sid, speed) = {
        let mut style = STYLE.lock().unwrap();
        (style.0.resolve(crate::picker::saved()), style.1)
    };
    generate_in_style(natural, text, language, num_steps, (sid, speed), cancel)
}

fn generate_in_style(
    natural: &OfflineTts,
    text: &str,
    language: &str,
    num_steps: i32,
    (sid, speed): (i32, f32),
    cancel: &CancellationToken,
) -> Result<Option<sherpa_onnx::GeneratedAudio>> {
    crate::log::log!("VOICE STYLE", "voice {sid}, speed {speed}");
    let options = GenerationConfig {
        sid,
        speed,
        num_steps,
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
    const SHORTEST: usize = 10;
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
        let mut muted = crate::audio::speaker_muted();
        unsafe { voice.SetVolume(if muted { 0 } else { 100 }) }
            .context("Windows speech volume could not be set")?;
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
            let requested = crate::audio::speaker_muted();
            if requested != muted {
                unsafe { voice.SetVolume(if requested { 0 } else { 100 }) }
                    .context("Windows speech volume could not be set")?;
                muted = requested;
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
    #[test]
    fn live_picker_wins_over_previous_session_choice() {
        use crate::picker::{read, save};
        let dir = std::env::temp_dir().join(format!("clivoice-live-{}", std::process::id()));
        save(&dir, 7).unwrap();
        let mut choice = super::VoiceChoice(Some((3, read(&dir))));
        assert_eq!(choice.resolve(read(&dir)), 3);
        std::thread::sleep(std::time::Duration::from_millis(25));
        save(&dir, 7).unwrap();
        assert_eq!(choice.resolve(read(&dir)), 7);
        save(&dir, 2).unwrap();
        assert_eq!(choice.resolve(read(&dir)), 2);
        save(&dir, 7).unwrap();
        assert_eq!(choice.resolve(read(&dir)), 7);
        std::fs::remove_file(dir.join("voice-id.txt")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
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
        assert_eq!(
            sentences("I hear you. Let me check the microphone."),
            ["I hear you.", "Let me check the microphone."]
        );
        assert!(sentences(" \n ").is_empty());
        assert_eq!(
            sentences("मैंने फ़ाइल बना दी है और जाँच ली है। अब क्या करना है?").len(),
            2
        );
    }

    #[test]
    #[ignore = "needs the downloaded models"]
    fn there_are_no_gaps_between_parts() {
        crate::run_at_full_speed();
        let live = CancellationToken::new();
        let voice = Voice::load().unwrap();
        let natural = voice.natural.as_ref().unwrap();
        generate(natural, "Hello there.", "en", 8, &live).unwrap();
        let text = "Okay, I had a look. The login page loads slowly because it asks the server for the same data three times. I would start there, since it is the easiest to fix. After that, the settings page needs a clearer save button.";
        let sentences = sentences(text);
        let mut rest = &sentences[..];
        let started = std::time::Instant::now();
        let (mut heard_until, mut pace, mut buffered_seconds) = (0.0_f32, None, 0.0);
        while !rest.is_empty() {
            let now = started.elapsed().as_secs_f32();
            let (count, steps) =
                next_part(rest, (heard_until - now).max(0.0) + buffered_seconds, pace);
            let words = rest[..count].join(" ");
            rest = &rest[count..];
            let audio = generate(natural, &words, "en", steps, &live)
                .unwrap()
                .unwrap();
            let ready = started.elapsed().as_secs_f32();
            let is_first = pace.is_none();
            let measured_pace = (ready - now) / work(&words, steps);
            pace = Some(measured_pace);
            println!("{ready:.2} s: {steps} steps for \"{words}\"");
            let rate = audio.sample_rate() as u32;
            let length = finished(audio.samples(), rate, &words).len() as f32 / rate as f32;
            if is_first && buffer_opening(rest, length, measured_pace) {
                buffered_seconds = length;
                println!("Holding the opening until the next part is ready");
            } else {
                assert!(
                    is_first || buffered_seconds > 0.0 || ready < heard_until + 0.3,
                    "a gap"
                );
                heard_until = heard_until.max(ready) + buffered_seconds + length;
                buffered_seconds = 0.0;
            }
        }
    }

    #[test]
    fn parts_are_as_good_as_the_time_allows() {
        let long = "This one is about sixty characters long, more or less, okay.";
        let all = [long; 6];
        // The user is waiting for the first one.
        assert_eq!(next_part(&all, 0.0, None), (1, 8));
        // On this computer, 12 steps of `long` take 0.92 seconds.
        let pace = Some(0.0007);
        assert_eq!(next_part(&all, 0.5, pace), (1, 5));
        assert_eq!(next_part(&all, 1.0, pace), (1, 8));
        assert_eq!(next_part(&all, 1.3, pace), (1, 12));
        assert_eq!(next_part(&all, 9.0, pace), (3, 12));
        assert_eq!(next_part(&all[..2], 9.0, pace), (2, 12));
        assert!(!buffer_opening(&[], 1.2, 0.002));
        assert!(!buffer_opening(&[long], 1.2, 0.0007));
        assert!(buffer_opening(&[long], 1.2, 0.002));
    }

    #[test]
    fn each_part_is_equally_loud_and_ends_with_a_pause() {
        let rate = 16_000;
        let quiet = |n: usize| {
            if (4_000..20_000).contains(&n) {
                0.02 * (n as f32 * 0.1).sin()
            } else {
                0.0
            }
        };
        let samples: Vec<_> = (0..32_000).map(quiet).collect();
        let done = finished(&samples, rate, "Ready?");
        // A second of voice, 90 ms around it, and 260 ms of pause.
        assert!((21_000..22_000).contains(&done.len()), "{}", done.len());
        let peak = |s: &[f32]| s.iter().fold(0.0_f32, |max, s| max.max(s.abs()));
        assert!(peak(&done) > 0.05 && peak(&done) < 0.9);
        assert_eq!((done[0], peak(&done[done.len() - 4_000..])), (0.0, 0.0));
        assert_eq!(finished(&[0.0; 100], rate, "."), [0.0; 100]);
    }

    #[test]
    fn what_is_for_the_screen_is_not_read_out() {
        for (written, spoken) in [
            (
                "**Done.** I changed `server.rs`.",
                "Done. I changed server dot R S.",
            ),
            ("See [the guide](https://a.b/c) now.", "See the guide now."),
            ("Open https://example.com/x?y=1.", "Open the link."),
            (
                "It is in src/voice/my_file.py, okay?",
                "It is in my file dot pie, okay?",
            ),
            ("# Result\n- one\n- two", "Result\none\ntwo"),
            ("Here:\n```\nlet x = 1;\n```\nDone.", "Here:\nDone."),
            (
                "<laugh> Good one. <T> is a type.",
                "<laugh> Good one. T is a type.",
            ),
            (
                "Version 1.2.3 and/or 45% in 2.5s.",
                "Version 1.2.3 and/or 45% in 2.5s.",
            ),
            ("मैंने फ़ाइल बना दी है।", "मैंने फ़ाइल बना दी है।"),
        ] {
            assert_eq!(speakable(written), spoken);
        }
        assert_eq!(without_sounds("<sigh> Well."), " Well.");
    }

    #[test]
    fn our_name_is_spelled_out() {
        assert_eq!(
            pronounce("CliVoice works in the Codex CLI. क्या clivoice's तैयार है?"),
            "See ell eye Voice works in the Codex See ell eye. क्या See ell eye Voice's तैयार है?"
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
    fn switch_voices() {
        let natural = Voice::load().unwrap().natural.unwrap();
        assert_eq!(natural.num_speakers(), 10);
        let live = CancellationToken::new();
        for id in 0..10 {
            set_voice(Some(id), Some(1.2)).unwrap();
            let audio = generate(&natural, "Hello there.", "en", 8, &live)
                .unwrap()
                .unwrap();
            assert!(audio.samples().iter().any(|s| s.abs() > 0.01));
        }
        set_voice(Some(0), Some(1.1)).unwrap();
    }

    #[test]
    #[ignore = "needs the downloaded models"]
    fn quiet_phrases() {
        let voice = Voice::load().unwrap().natural.unwrap();
        let live = CancellationToken::new();
        let ears = crate::transcribe::Transcriber::load().unwrap();
        for text in [
            "Blue sky.",
            "Stop.",
            "Open the file.",
            "Testing one two three.",
        ] {
            let audio = generate(&voice, text, "en", 8, &live).unwrap().unwrap();
            let samples = crate::audio::resample(
                audio.samples(),
                audio.sample_rate() as u32,
                crate::audio::SAMPLE_RATE,
            );
            let (level, _) = crate::audio::voice_and_background(&samples);
            for db in [-32.0, -20.0] {
                let gain = 10_f32.powf((db - level) / 20.);
                let input: Vec<_> = samples.iter().map(|s| s * gain).collect();
                eprintln!("{text} {db} dB {:?}", ears.transcribe(&input));
                let padded = [vec![0.; 4000], input, vec![0.; 8000]].concat();
                eprintln!("padded {:?}", ears.transcribe(&padded));
            }
        }
        for text in ["I hear you. Let me check the microphone.", "I hear you."] {
            let start = std::time::Instant::now();
            generate(&voice, text, "en", 8, &live).unwrap().unwrap();
            eprintln!("{text} {:?}", start.elapsed());
        }
    }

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
            let audio = generate(natural, text, language, 8, &live)
                .unwrap()
                .unwrap();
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
            generate(natural, "This is never heard.", "en", 8, &cancelled)
                .unwrap()
                .is_none()
        );
        assert_eq!(transcriber.transcribe(&vec![0.0; 32_000]), None);
    }
}
