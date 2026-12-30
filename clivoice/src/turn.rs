//! Working out when the user starts and finishes speaking.

use anyhow::{Context, Result};
use sherpa_onnx::{SileroVadModelConfig, VadModelConfig, VoiceActivityDetector};

use crate::{audio::SAMPLE_RATE, models};

/// Sound has to be speech for this long before it counts. Longer would miss
/// words such as "stop".
const SPEECH: usize = samples(100);
/// Speech has to have stopped for this long before it is over.
const CERTAIN: usize = samples(200);
/// Audio kept from before speech was noticed, in case a short word was missed.
const LEAD: usize = samples(1_000);
/// After this pause, start transcribing in case the user has finished.
const PAUSE: usize = samples(400);
/// After this pause, the user has finished if their words sound complete.
const COMPLETE: usize = samples(700);
/// After this pause, they have finished whatever they said. People giving
/// instructions stop to think, so this is longer than in small talk.
const FINISHED: usize = samples(1_400);
/// Speech at least this long is transcribed up to a pause while the user is
/// still talking, so that long instructions do not take longer to answer.
const WORTHWHILE: usize = samples(8_000);
/// The recognition model takes no more than this at once.
pub const LONGEST_PIECE: usize = samples(28_000);
/// A turn this long is probably a television.
const LONGEST_TURN: usize = samples(180_000);

const fn samples(milliseconds: usize) -> usize {
    SAMPLE_RATE as usize / 1_000 * milliseconds
}

/// Tells speech from other sound, with Silero VAD.
pub struct SpeechDetector(VoiceActivityDetector);

impl SpeechDetector {
    pub fn load() -> Result<Self> {
        let path = models::VAD.path()?;
        let seconds = |samples| samples as f32 / SAMPLE_RATE as f32;
        let config = VadModelConfig {
            silero_vad: SileroVadModelConfig {
                model: Some(models::utf8(&path)?.to_owned()),
                threshold: 0.5,
                min_silence_duration: seconds(CERTAIN),
                min_speech_duration: seconds(SPEECH),
                window_size: 512,
                max_speech_duration: 1e6,
            },
            sample_rate: SAMPLE_RATE as i32,
            num_threads: 1,
            ..Default::default()
        };
        VoiceActivityDetector::create(&config, 60.0)
            .map(Self)
            .context("The voice detection model could not be loaded")
    }

    /// Take in more audio and return whether the user is speaking.
    pub fn is_speech(&self, audio: &[f32]) -> bool {
        self.0.accept_waveform(audio);
        // It collects finished speech, which `Turns` already does.
        self.0.clear();
        self.0.detected()
    }

    pub fn reset(&self) {
        self.0.reset();
    }
}

/// What to do after hearing some more audio.
#[derive(Debug, PartialEq)]
pub enum Step {
    Nothing,
    /// The user has begun to speak.
    Started,
    /// Transcribe this audio and give the text to `transcribed`, with its number.
    Transcribe(usize, Vec<f32>),
    /// The user has finished. Holds what they said, if it meant anything.
    Finished(Option<String>),
}

/// A piece of what the user is saying.
#[derive(Default)]
struct Piece {
    number: usize,
    /// `None` until it has been transcribed.
    text: Option<Option<String>>,
}

/// Follows what the user says, from when they start until they have finished.
#[derive(Default)]
pub struct Turns {
    /// Audio that is not part of any piece yet.
    audio: Vec<f32>,
    /// Pieces that later speech cannot change.
    done: Vec<Piece>,
    /// Everything since `done`, up to the latest pause.
    latest: Option<(Piece, usize)>,
    pieces: usize,
    speaking: bool,
    in_turn: bool,
    silence: usize,
    length: usize,
}

impl Turns {
    /// Take in more audio, and whether it is speech.
    pub fn hear(&mut self, audio: &[f32], is_speech: bool) -> Step {
        self.audio.extend(audio);
        if !self.in_turn {
            if is_speech {
                self.in_turn = true;
                self.speaking = true;
                return Step::Started;
            }
            let extra = self.audio.len().saturating_sub(LEAD);
            self.audio.drain(..extra);
            return Step::Nothing;
        }
        self.length += audio.len();
        if is_speech {
            self.speaking = true;
            self.silence = 0;
            // The user went on after a pause.
            if let Some((piece, end)) = self.latest.take()
                && end >= WORTHWHILE
            {
                self.done.push(piece);
                self.audio.drain(..end);
            }
            if self.audio.len() >= LONGEST_PIECE {
                let (number, audio) = (self.next_number(), std::mem::take(&mut self.audio));
                self.done.push(Piece { number, text: None });
                return Step::Transcribe(number, audio);
            }
        } else if self.speaking {
            self.speaking = false;
            self.silence = CERTAIN;
        } else {
            self.silence += audio.len();
        }
        if self.latest.is_none() && self.silence >= PAUSE {
            let number = self.next_number();
            self.latest = Some((Piece { number, text: None }, self.audio.len()));
            return Step::Transcribe(number, self.audio.clone());
        }
        self.finish()
    }

    fn next_number(&mut self) -> usize {
        self.pieces += 1;
        self.pieces
    }

    /// Take the text of the piece with this number.
    pub fn transcribed(&mut self, number: usize, text: Option<String>) {
        let latest = self.latest.iter_mut().map(|(piece, _)| piece);
        if let Some(piece) = self
            .done
            .iter_mut()
            .chain(latest)
            .find(|piece| piece.number == number)
        {
            piece.text = Some(text);
        }
    }

    /// The pieces whose text is still needed.
    pub fn wanted(&self) -> Vec<usize> {
        let latest = self.latest.iter().map(|(piece, _)| piece);
        let pieces = self.done.iter().chain(latest);
        pieces
            .filter(|piece| piece.text.is_none())
            .map(|piece| piece.number)
            .collect()
    }

    fn finish(&mut self) -> Step {
        let too_long = self.length >= LONGEST_TURN;
        let Some((latest, _)) = &self.latest else {
            return Step::Nothing;
        };
        let pieces = self.done.iter().chain([latest]);
        let Some(texts) = pieces
            .map(|piece| piece.text.as_ref())
            .collect::<Option<Vec<_>>>()
        else {
            return Step::Nothing;
        };
        let text = texts
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" ");
        let pause = if is_complete(&text) {
            COMPLETE
        } else {
            FINISHED
        };
        if self.silence < pause && !too_long {
            return Step::Nothing;
        }
        self.reset();
        Step::Finished((!text.is_empty()).then_some(text))
    }

    /// The last `length` samples, if someone is speaking and has been for that
    /// long.
    pub fn recent(&self, length: usize) -> Option<&[f32]> {
        let start = self.audio.len().checked_sub(length)?;
        (self.speaking && self.length >= length).then(|| &self.audio[start..])
    }

    /// Forget everything heard so far.
    pub fn reset(&mut self) {
        *self = Self {
            pieces: self.pieces,
            ..Self::default()
        };
    }
}

/// Whether these words could be all that the user wanted to say.
fn is_complete(text: &str) -> bool {
    const UNFINISHED: [&str; 12] = [
        "and", "or", "but", "so", "the", "a", "to", "with", "because", "then", "और", "कि",
    ];
    let words = text.trim_end_matches(['.', '!', '?', '।', '…', ' ']);
    let last = words.rsplit(' ').next().unwrap_or_default().to_lowercase();
    text.ends_with(['.', '!', '?', '।'])
        && !text.ends_with("..")
        && !UNFINISHED.contains(&last.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Play a timeline of (is speech, milliseconds). Each piece is transcribed
    /// after `delay` milliseconds, as `text`. Returns what was heard and when.
    fn run(
        timeline: &[(bool, usize)],
        delay: usize,
        text: &str,
    ) -> (Vec<(usize, Option<String>)>, usize) {
        let mut turns = Turns::default();
        let (mut heard, mut waiting) = (Vec::new(), Vec::new());
        let (mut now, mut transcribed) = (0, 0);
        for &(speech, length) in timeline {
            for _ in 0..length / 20 {
                now += 20;
                waiting.retain(|&(ready, number)| {
                    if ready <= now && turns.wanted().contains(&number) {
                        turns.transcribed(number, Some(text.to_owned()));
                    }
                    ready > now
                });
                match turns.hear(&vec![0.0; samples(20)], speech) {
                    Step::Transcribe(number, audio) => {
                        assert!(audio.len() <= LONGEST_PIECE);
                        transcribed += audio.len() / samples(1);
                        waiting.push((now + delay, number));
                    }
                    Step::Finished(text) => heard.push((now, text)),
                    Step::Nothing | Step::Started => {}
                }
            }
        }
        (heard, transcribed)
    }

    fn said(text: &str) -> Option<String> {
        Some(text.to_owned())
    }

    #[test]
    fn a_complete_sentence_is_answered_quickly() {
        // The detector reports silence 200 ms late, so speech really ended at 2800.
        let (heard, _) = run(
            &[(false, 1_000), (true, 2_000), (false, 5_000)],
            200,
            "Stop.",
        );
        assert_eq!(heard.len(), 1);
        assert_eq!(heard[0].1, said("Stop."));
        assert!((3_480..3_560).contains(&heard[0].0), "at {} ms", heard[0].0);
    }

    #[test]
    fn an_incomplete_sentence_gets_more_time() {
        let (heard, _) = run(&[(true, 2_000), (false, 5_000)], 200, "Write a file and");
        assert!((3_180..3_260).contains(&heard[0].0), "at {} ms", heard[0].0);
        assert!(!is_complete("Create a page with..."));
        assert!(!is_complete("Create a page and."));
        assert!(is_complete("फ़ाइल बनाओ।"));
    }

    #[test]
    fn a_pause_to_think_does_not_split_an_instruction() {
        let (heard, _) = run(
            &[(true, 2_000), (false, 900), (true, 2_000), (false, 5_000)],
            300,
            "Create a page with",
        );
        assert_eq!(heard.len(), 1);
        assert_eq!(heard[0].1, said("Create a page with"));
    }

    #[test]
    fn long_instructions_are_transcribed_along_the_way() {
        let talk = [(true, 10_000), (false, 400)];
        let timeline = [&talk[..], &talk, &talk, &[(false, 5_000)]].concat();
        let (heard, transcribed) = run(&timeline, 500, "Do this.");
        assert_eq!(heard.len(), 1);
        assert_eq!(heard[0].1, said("Do this. Do this. Do this."));
        assert!(transcribed < 33_000, "transcribed {transcribed} ms");
    }

    #[test]
    fn speech_without_pauses_is_cut_into_pieces() {
        let (heard, _) = run(&[(true, 60_000), (false, 5_000)], 500, "More.");
        assert_eq!(heard.len(), 1);
        assert_eq!(heard[0].1, said("More. More. More."));
    }

    #[test]
    fn a_slow_computer_still_finishes_the_turn() {
        let (heard, _) = run(&[(true, 2_000), (false, 9_000)], 4_000, "Stop.");
        assert_eq!(heard.len(), 1);
        assert!(heard[0].0 >= 6_000);
    }
}
