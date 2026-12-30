//! Telling the user from other people by the sound of their voice.
//!
//! The user teaches it their voice once, with `clivoice learn`. That saves a
//! voice print, which is a list of numbers and not a recording, and never
//! leaves the computer. `clivoice forget` deletes it. Without a voice print,
//! everyone is taken to be the user.

use std::{fs, ops::Range, path::PathBuf};

use anyhow::{Context, Result, bail, ensure};
use sherpa_onnx::{SpeakerEmbeddingExtractor, SpeakerEmbeddingExtractorConfig};

use crate::{
    audio::{self, SAMPLE_RATE},
    models::{self, SPEAKER},
};

const SECOND: usize = SAMPLE_RATE as usize;
/// Voices are compared over this much speech at a time.
const WINDOW: usize = SECOND * 2;
/// Audio kept on each side of where the user was noticed.
const MARGIN: usize = SECOND;
/// A voice at least this similar is the user's. In 2 seconds of the public
/// recordings that the test uses, other people reached 0.37, and the right
/// person nearly always passed 0.5. Real microphones may need another value:
/// the log has the similarity of everything that was heard.
const SAME: f32 = 0.43;
/// Less than this much speech says little about the voice, so only a voice that
/// is clearly someone else's is turned away.
const SHORT: usize = SECOND;
const SAME_IF_SHORT: f32 = 0.25;
/// Less speech than this cannot be judged at all.
const SHORTEST: usize = SECOND / 4;
/// Learning needs this much speech.
const ENOUGH: usize = SECOND * 8;
/// It also needs this share of its parts to sound like the same person. With
/// two people it is about half.
const CONSISTENT: f32 = 0.8;

pub struct Who {
    extractor: SpeakerEmbeddingExtractor,
    user: Vec<f32>,
}

impl Who {
    /// `None` if the user has not taught it their voice.
    pub fn load() -> Result<Option<Self>> {
        let path = file()?;
        if !path.exists() {
            return Ok(None);
        }
        let extractor = extractor()?;
        let user = fs::read_to_string(&path)?
            .split_whitespace()
            .map(str::parse)
            .collect::<std::result::Result<Vec<f32>, _>>()
            .ok()
            .filter(|print| print.len() == extractor.dim() as usize)
            .context("The saved voice print is damaged. Run `clivoice learn` again")?;
        Ok(Some(Self { extractor, user }))
    }

    /// Whether this is certainly the user. For deciding, while someone is still
    /// speaking, whether to stop and listen.
    pub fn is_certain(&self, audio: &[f32]) -> bool {
        self.similarity(audio, SHORT)
            .is_some_and(|similarity| similarity >= SAME)
    }

    /// Find the part of this audio in which the user speaks. Others may have
    /// been talking before and after.
    pub fn find_user(&self, audio: &[f32]) -> Found {
        if speech_in(audio).len() < SHORT {
            return match self.similarity(audio, SHORTEST) {
                Some(best) if best < SAME_IF_SHORT => Found { best, part: None },
                best => Found {
                    best: best.unwrap_or(f32::NAN),
                    part: Some(0..audio.len()),
                },
            };
        }
        let mut best = f32::NEG_INFINITY;
        let mut part: Option<Range<usize>> = None;
        for start in starts(audio.len()) {
            let end = audio.len().min(start + WINDOW);
            let Some(similarity) = self.similarity(&audio[start..end], SHORTEST) else {
                continue;
            };
            best = best.max(similarity);
            if similarity >= SAME {
                // Words at the edges matter more than a little of someone else.
                let from = part.map_or(start.saturating_sub(MARGIN), |part| part.start);
                part = Some(from..audio.len().min(end + MARGIN));
            }
        }
        Found { best, part }
    }

    /// `None` if there is less speech than `least`.
    fn similarity(&self, audio: &[f32], least: usize) -> Option<f32> {
        let speech = speech_in(audio);
        if speech.len() < least {
            return None;
        }
        print_of(&self.extractor, &speech).map(|print| similarity(&print, &self.user))
    }
}

pub struct Found {
    /// How similar the most similar voice is to the user's, up to 1.
    pub best: f32,
    /// `None` if the user does not speak.
    pub part: Option<Range<usize>>,
}

/// Learn the user's voice from a recording of them. Returns the share of it that
/// sounds like the same person.
pub fn learn(audio: &[f32]) -> Result<f32> {
    let (print, agreement) = learn_from(&extractor()?, audio)?;
    let numbers: Vec<_> = print.iter().map(f32::to_string).collect();
    let path = file()?;
    fs::write(&path, numbers.join("\n"))
        .with_context(|| format!("Could not save {}", path.display()))?;
    Ok(agreement)
}

fn learn_from(extractor: &SpeakerEmbeddingExtractor, audio: &[f32]) -> Result<(Vec<f32>, f32)> {
    let speech = speech_in(audio);
    ensure!(
        speech.len() >= ENOUGH,
        "Only {} seconds of speech were heard. Nothing was saved. Please try again, reading aloud until it stops",
        speech.len() / SECOND
    );
    let prints: Vec<_> = starts(speech.len())
        .filter_map(|start| print_of(extractor, &speech[start..start + WINDOW]))
        .collect();
    let mut sum = vec![0.0; extractor.dim() as usize];
    for print in &prints {
        for (total, value) in sum.iter_mut().zip(print) {
            *total += value;
        }
    }
    let user = normalised(sum);
    let (mut same, mut pairs) = (0, 0);
    for (n, print) in prints.iter().enumerate() {
        for other in &prints[..n] {
            pairs += 1;
            same += usize::from(similarity(print, other) >= SAME);
        }
    }
    let agreement = same as f32 / pairs as f32;
    if agreement < CONSISTENT {
        bail!(
            "More than one voice, or too much noise, was heard ({:.0}% the same voice). Nothing was saved. Please try again in a quieter place",
            agreement * 100.0
        );
    }
    Ok((user, agreement))
}

/// Delete the voice print. Returns whether there was one.
pub fn forget() -> Result<bool> {
    let path = file()?;
    if !path.exists() {
        return Ok(false);
    }
    fs::remove_file(&path).with_context(|| format!("Could not delete {}", path.display()))?;
    Ok(true)
}

pub fn is_known() -> bool {
    file().is_ok_and(|path| path.exists())
}

/// Next to the models. A test with a fake microphone has its own, next to the
/// recording, so that it neither uses nor replaces the user's.
fn file() -> Result<PathBuf> {
    let folder = match audio::fake_microphone() {
        Some(recording) => recording.with_file_name(""),
        None => models::folder()?,
    };
    Ok(folder.join("my-voice.txt"))
}

fn extractor() -> Result<SpeakerEmbeddingExtractor> {
    SpeakerEmbeddingExtractor::create(&SpeakerEmbeddingExtractorConfig {
        model: Some(models::utf8(&SPEAKER.path()?)?.to_owned()),
        num_threads: 4,
        ..Default::default()
    })
    .context("The model that tells voices apart could not be loaded")
}

fn print_of(extractor: &SpeakerEmbeddingExtractor, speech: &[f32]) -> Option<Vec<f32>> {
    let stream = extractor.create_stream()?;
    stream.accept_waveform(SAMPLE_RATE as i32, speech);
    stream.input_finished();
    extractor.compute(&stream).map(normalised)
}

fn normalised(mut print: Vec<f32>) -> Vec<f32> {
    let size = similarity(&print, &print).sqrt().max(f32::EPSILON);
    print.iter_mut().for_each(|value| *value /= size);
    print
}

fn similarity(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// Only the parts that are nearly as loud as the voice, without the pauses.
fn speech_in(audio: &[f32]) -> Vec<f32> {
    let (voice, background) = audio::voice_and_background(audio);
    let quietest = (voice - 25.0).max((background + 6.0).min(voice));
    audio
        .chunks(SECOND / 20)
        .filter(|part| audio::loudness(part) >= quietest)
        .flatten()
        .copied()
        .collect()
}

/// Where overlapping windows begin. The last one is moved back to fit.
fn starts(length: usize) -> impl Iterator<Item = usize> {
    let last = length.saturating_sub(WINDOW);
    (0..last).step_by(WINDOW / 2).chain([last])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_cover_everything() {
        let found: Vec<_> = starts(WINDOW * 2 + 100).collect();
        assert_eq!(found, [0, SECOND, SECOND * 2, SECOND * 2 + 100]);
        assert_eq!(starts(SECOND).collect::<Vec<_>>(), [0]);
    }

    #[test]
    fn pauses_are_left_out() {
        let tone = |size: f32| (0..SECOND).map(move |n| if n % 2 == 0 { size } else { -size });
        let audio: Vec<_> = tone(0.0001).chain(tone(0.1)).chain(tone(0.0001)).collect();
        assert_eq!(speech_in(&audio).len(), SECOND);
    }

    /// CLIVOICE_TEST_VOICES names a folder of WAV files called NAME-sr-N.wav, to
    /// learn from, and NAME-test-sr-N.wav, to recognise. The README says where
    /// to get them.
    #[test]
    #[ignore = "needs the downloaded models and recordings"]
    fn people_are_told_apart() {
        let folder = PathBuf::from(std::env::var("CLIVOICE_TEST_VOICES").unwrap());
        let read = |name: &str| {
            let path = folder.join(name);
            sherpa_onnx::Wave::read(path.to_str().unwrap()).map(|wave| wave.samples().to_vec())
        };
        let people = ["fangjun", "leijun", "liudehua"];
        let (mut right, mut wrong) = (Vec::new(), Vec::new());
        for person in people {
            let mut lesson: Vec<_> = (1..=3)
                .filter_map(|n| read(&format!("{person}-sr-{n}.wav")))
                .flatten()
                .collect();
            // Some of the recordings are shorter than the user's will be.
            while speech_in(&lesson).len() < ENOUGH {
                lesson.extend(lesson.clone());
            }
            let extractor = extractor().unwrap();
            let (user, _) = learn_from(&extractor, &lesson).unwrap();
            let stranger = read(&format!(
                "{}-test-sr-1.wav",
                people.iter().find(|name| **name != person).unwrap()
            ));
            let two = [lesson, stranger.unwrap().repeat(2)].concat();
            let refusal = learn_from(&extractor, &two).unwrap_err();
            println!("{person} with someone else: {refusal}");
            let who = Who { extractor, user };
            for other in people {
                for audio in (1..=3).filter_map(|n| read(&format!("{other}-test-sr-{n}.wav"))) {
                    let found = who.find_user(&audio);
                    let (score, is_user) = (found.best, found.part.is_some());
                    println!("{person} hears {other}: {score:.2} {is_user}");
                    let results = if person == other {
                        &mut right
                    } else {
                        &mut wrong
                    };
                    results.push(is_user);
                }
            }
            // The user speaks between two others.
            let clip = |name: &str| {
                let audio = read(&format!("{name}-test-sr-1.wav")).unwrap();
                speech_in(&audio)[..SECOND * 5 / 2].to_vec()
            };
            let others: Vec<_> = people.iter().filter(|name| **name != person).collect();
            let mut mixed = [clip(others[0]), clip(others[0])].concat();
            mixed.extend(clip(person));
            mixed.extend([clip(others[1]), clip(others[1])].concat());
            let part = who.find_user(&mixed).part.unwrap();
            println!(
                "{person} found in {:.1}-{:.1} s of 5.0-7.5 s",
                part.start as f32 / 16e3,
                part.end as f32 / 16e3
            );
            // At most one window that only touches the user, and the margin.
            let widest = WINDOW - SECOND / 2 + MARGIN;
            assert!((SECOND * 5 - widest..=SECOND * 5).contains(&part.start));
            assert!((SECOND * 15 / 2..=SECOND * 15 / 2 + widest).contains(&part.end));
        }
        assert!(!right.is_empty() && right.iter().all(|&is_user| is_user));
        assert!(!wrong.is_empty() && !wrong.iter().any(|&is_user| is_user));
    }
}
