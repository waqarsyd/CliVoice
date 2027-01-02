//! Working out when the user starts and finishes speaking.

use anyhow::{Context, Result};
use sherpa_onnx::{SileroVadModelConfig, VadModelConfig, VoiceActivityDetector};

use crate::{audio::SAMPLE_RATE, models, polish};

/// Sound has to be speech for this long before it counts. Longer would miss
/// words such as "stop".
const SPEECH: usize = samples(100);
/// Speech has to have stopped for this long before it is over.
const CERTAIN: usize = samples(200);
/// Audio kept from before speech was noticed, in case a short word was missed.
const LEAD: usize = samples(500);
/// After this pause, start transcribing in case the user has finished.
const PAUSE: usize = CERTAIN;
/// After this pause, the user has finished if their words sound complete.
const COMPLETE: usize = samples(700);
/// The same for someone who has been speaking for longer than `DICTATION`. They
/// are explaining something, and stop between sentences to think.
const COMPLETE_DICTATION: usize = samples(1_100);
const DICTATION: usize = samples(8_000);
/// After this pause, they have finished whatever they said. People giving
/// instructions stop to think, so this is longer than in small talk.
const FINISHED: usize = samples(1_400);
/// After this pause, they have finished even if they stopped at "and" or "the".
const HANGING: usize = samples(2_200);
/// Speech at least this long is transcribed up to a pause while the user is
/// still talking, so that long instructions do not take longer to answer.
const WORTHWHILE: usize = samples(8_000);
/// Keep a shorter piece only if recognition already found usable words.
/// A short pause alone should not cost the user the context for the next piece.
const READY_PIECE: usize = samples(5_000);
/// The recognizer keeps the memory needed by its longest inference. Smaller
/// pieces also let recognition finish more of a long turn while the user talks.
pub const LONGEST_PIECE: usize = samples(10_000);
/// Let the listener see what has been recognized during a long, ongoing turn.
const PARTIAL_INTERVAL: usize = samples(8_000);
/// Speech without a pause is cut at the quietest moment in this much of its end.
const CUT: usize = samples(2_000);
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
    /// A snapshot of recognized text. A finished turn still includes all of it.
    Partial(String),
    /// The user has finished. Holds what they said, if it meant anything.
    Finished(Option<String>),
}

/// A piece of what the user is saying.
#[derive(Default)]
struct Piece {
    number: usize,
    forced_cut: bool,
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
    /// The number of a piece that was only transcribed to see whether anyone is
    /// saying anything.
    probe: Option<usize>,
    /// The number of pieces before this turn.
    before: usize,
    has_words: Option<bool>,
    speaking: bool,
    in_turn: bool,
    silence: usize,
    length: usize,
    last_partial: Option<(usize, usize)>,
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
                && (end >= WORTHWHILE || end >= READY_PIECE && matches!(piece.text, Some(Some(_))))
            {
                self.done.push(piece);
                self.audio.drain(..end);
            }
        } else if self.speaking {
            self.speaking = false;
            self.silence = CERTAIN;
        } else {
            self.silence += audio.len();
        }
        if self.latest.is_none() && self.audio.len() >= LONGEST_PIECE {
            self.probe = None;
            let end = quietest(&self.audio[..LONGEST_PIECE]);
            let audio = self.audio.drain(..end).collect();
            let number = self.next_number();
            self.done.push(Piece {
                number,
                forced_cut: true,
                text: None,
            });
            return Step::Transcribe(number, audio);
        }
        if self.latest.is_none() && self.silence >= PAUSE {
            self.probe = None;
            let number = self.next_number();
            self.latest = Some((
                Piece {
                    number,
                    ..Piece::default()
                },
                self.audio.len(),
            ));
            return Step::Transcribe(number, self.audio.clone());
        }
        if is_speech {
            self.partial()
        } else {
            self.finish()
        }
    }

    fn next_number(&mut self) -> usize {
        self.pieces += 1;
        self.pieces
    }

    /// Audio to transcribe now, if someone has been speaking without a pause, to
    /// find out whether they are saying anything.
    pub fn probe(&mut self) -> Option<(usize, Vec<f32>)> {
        const ENOUGH: usize = samples(5_000);
        if !self.speaking || !self.wanted().is_empty() {
            return None;
        }
        let number = self.next_number();
        self.probe = Some(number);
        let start = self.audio.len().saturating_sub(ENOUGH);
        Some((number, self.audio[start..].to_vec()))
    }

    /// Whether this turn has any words in it so far. `None` if not known yet.
    pub fn has_words(&self) -> Option<bool> {
        self.has_words
    }

    /// Take the text of the piece with this number.
    pub fn transcribed(&mut self, number: usize, text: Option<String>) {
        if number > self.before {
            self.has_words = Some(self.has_words == Some(true) || text.is_some());
        }
        self.probe = self.probe.filter(|&probe| probe != number);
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
            .chain(self.probe)
            .collect()
    }

    fn partial(&mut self) -> Step {
        let (last_at, last_count) = self.last_partial.unwrap_or_default();
        if self.length - last_at < PARTIAL_INTERVAL {
            return Step::Nothing;
        }
        let ready_count = self
            .done
            .iter()
            .take_while(|piece| piece.text.is_some())
            .count();
        let ready = &self.done[..ready_count];
        if !ready[last_count..]
            .iter()
            .any(|piece| matches!(piece.text, Some(Some(_))))
        {
            return Step::Nothing;
        }
        let text = polish::join_pieces(ready.iter().filter_map(|piece| {
            piece
                .text
                .as_ref()?
                .as_deref()
                .map(|text| (text, piece.forced_cut))
        }));
        self.last_partial = Some((self.length, ready.len()));
        Step::Partial(text)
    }

    fn finish(&mut self) -> Step {
        let too_long = self.length >= LONGEST_TURN;
        let Some((latest, _)) = &self.latest else {
            return Step::Nothing;
        };
        let pieces = self.done.iter().chain([latest]);
        let Some(texts) = pieces
            .map(|piece| {
                piece
                    .text
                    .as_ref()
                    .map(|text| text.as_deref().map(|text| (text, piece.forced_cut)))
            })
            .collect::<Option<Vec<_>>>()
        else {
            return Step::Nothing;
        };
        let text = polish::join_pieces(texts.into_iter().flatten());
        let pause = if polish::is_hanging(&text) {
            HANGING
        } else if is_complete(&text) {
            if self.length - self.silence.min(self.length) > DICTATION {
                COMPLETE_DICTATION
            } else {
                COMPLETE
            }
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
            before: self.pieces,
            ..Self::default()
        };
    }
}

/// Where to cut audio that has no pause, so as not to split a word: in the
/// middle of the quietest tenth of a second near its end.
fn quietest(audio: &[f32]) -> usize {
    const MOMENT: usize = samples(100);
    let start = audio.len().saturating_sub(CUT);
    let energy = |moment: &[f32]| moment.iter().map(|sample| sample * sample).sum::<f32>();
    audio[start..]
        .as_chunks::<MOMENT>()
        .0
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| energy(*a).total_cmp(&energy(*b)))
        .map_or(audio.len(), |(n, _)| start + n * MOMENT + MOMENT / 2)
}

/// Divide a complete recording into pieces that the recognition model can take.
pub fn pieces(mut audio: &[f32]) -> impl Iterator<Item = &[f32]> {
    std::iter::from_fn(move || {
        let end = match audio.len() {
            0 => return None,
            length if length > LONGEST_PIECE => quietest(&audio[..LONGEST_PIECE]),
            length => length,
        };
        let (piece, rest) = audio.split_at(end);
        audio = rest;
        Some(piece)
    })
}

/// Whether these words could be all that the user wanted to say.
fn is_complete(text: &str) -> bool {
    // Some sentences end with these, but often there is more to come.
    const OFTEN_UNFINISHED: [&str; 6] = ["to", "with", "then", "on", "about", "for"];
    let words = text.trim_end_matches(['.', '!', '?', '।', '…', ' ']);
    let last = words.rsplit(' ').next().unwrap_or_default().to_lowercase();
    text.ends_with(['.', '!', '?', '।'])
        && !text.ends_with("..")
        && !text.ends_with('…')
        && !OFTEN_UNFINISHED.contains(&last.as_str())
        && !polish::is_hanging(text)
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
                    Step::Nothing | Step::Started | Step::Partial(_) => {}
                }
            }
        }
        (heard, transcribed)
    }

    fn said(text: &str) -> Option<String> {
        Some(text.to_owned())
    }

    #[test]
    fn recognition_overlaps_the_wait_for_silence() {
        let (heard, _) = run(&[(true, 2_000), (false, 3_000)], 800, "Yes.");
        assert_eq!(heard, vec![(2_820, said("Yes."))]);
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
    fn a_long_explanation_gets_more_time() {
        let (heard, _) = run(&[(true, 9_000), (false, 5_000)], 200, "Stop.");
        assert!((9_880..9_960).contains(&heard[0].0), "at {} ms", heard[0].0);
    }

    #[test]
    fn an_incomplete_sentence_gets_more_time() {
        let (heard, _) = run(&[(true, 2_000), (false, 5_000)], 200, "Write a file and");
        assert!((3_980..4_060).contains(&heard[0].0), "at {} ms", heard[0].0);
        let (heard, _) = run(&[(true, 2_000), (false, 5_000)], 200, "Write a file");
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

        for prompt in ["फ़ाइल खोलो लेकिन।", "Open the file kyunki."] {
            let (heard, _) = run(
                &[(true, 2_000), (false, 1_250), (true, 2_000), (false, 5_000)],
                300,
                prompt,
            );
            assert_eq!(heard.len(), 1, "{heard:?}");
            assert_eq!(heard[0].1, said(prompt));
            assert!((7_220..7_300).contains(&heard[0].0), "{heard:?}");
        }
    }

    #[test]
    fn long_instructions_are_transcribed_along_the_way() {
        let talk = [(true, 6_000), (false, 400)];
        let timeline = [&talk[..], &talk, &talk, &[(false, 5_000)]].concat();
        let (heard, transcribed) = run(&timeline, 200, "Do this.");
        assert_eq!(heard.len(), 1);
        assert_eq!(heard[0].1, said("Do this. Do this. Do this."));
        assert!(transcribed < 21_000, "transcribed {transcribed} ms");
    }

    #[test]
    fn a_short_piece_without_words_keeps_its_audio_for_more_context() {
        let mut turns = Turns::default();
        let speech = vec![1.0; samples(6_000)];
        let pause = vec![0.0; samples(100)];
        let more = vec![0.5; samples(1_000)];
        assert_eq!(turns.hear(&speech, true), Step::Started);
        let Step::Transcribe(first, _) = turns.hear(&pause, false) else {
            panic!("the first pause should start recognition");
        };
        turns.transcribed(first, None);
        assert_eq!(turns.hear(&more, true), Step::Nothing);
        let Step::Transcribe(_, audio) = turns.hear(&pause, false) else {
            panic!("the second pause should reprocess the audio together");
        };
        assert_eq!(audio, [&speech[..], &pause, &more, &pause].concat());
    }

    #[test]
    fn it_can_be_asked_whether_there_are_words() {
        let mut turns = Turns::default();
        let sound = vec![0.0; samples(100)];
        assert!(turns.probe().is_none());
        for _ in 0..15 {
            turns.hear(&sound, true);
        }
        let (number, audio) = turns.probe().unwrap();
        assert_eq!(audio.len(), samples(1_500));
        assert_eq!(turns.wanted(), [number]);
        assert!(turns.probe().is_none(), "one at a time");
        turns.transcribed(number, None);
        assert_eq!((turns.has_words(), turns.wanted()), (Some(false), vec![]));
        // It says nothing about the next turn.
        turns.reset();
        turns.transcribed(number, said("Late."));
        assert_eq!(turns.has_words(), None);
    }

    #[test]
    fn the_full_transcript_supersedes_a_pending_speech_probe() {
        let mut turns = Turns::default();
        let audio = vec![0.0; samples(100)];
        for _ in 0..15 {
            turns.hear(&audio, true);
        }
        let (probe, _) = turns.probe().unwrap();
        assert_eq!(turns.wanted(), [probe]);
        let Step::Transcribe(piece, _) = turns.hear(&audio, false) else {
            panic!("the pause must request a transcript");
        };
        assert_eq!(turns.wanted(), [piece]);
        assert!(turns.probe().is_none());
    }

    #[test]
    fn speech_without_pauses_is_cut_into_pieces() {
        let (heard, _) = run(&[(true, 60_000), (false, 5_000)], 500, "More.");
        assert_eq!(heard.len(), 1);
        assert_eq!(heard[0].1, said("More More More More More More More More."));
    }

    #[test]
    fn a_pause_at_the_piece_limit_cannot_create_an_oversized_job() {
        let mut turns = Turns::default();
        let speech = vec![1.0; LONGEST_PIECE - samples(50)];
        let pause = vec![0.0; samples(100)];
        assert_eq!(turns.hear(&speech, true), Step::Started);
        let Step::Transcribe(first, audio) = turns.hear(&pause, false) else {
            panic!("audio reached the piece limit");
        };
        assert!(audio.len() <= LONGEST_PIECE);
        turns.transcribed(first, said("First part."));
        let Step::Transcribe(last, rest) = turns.hear(&pause, false) else {
            panic!("the remaining audio needs recognition");
        };
        assert_eq!(
            [audio, rest].concat(),
            [&speech[..], &pause, &pause].concat()
        );
        turns.transcribed(last, said("Last part."));
        assert!(matches!(
            turns.hear(&vec![0.0; COMPLETE_DICTATION], false),
            Step::Finished(Some(_))
        ));
    }

    #[test]
    fn continuous_speech_provides_snapshots_before_the_complete_turn() {
        let mut turns = Turns::default();
        let sound = vec![0.0; samples(100)];
        let mut snapshots = Vec::new();
        for elapsed in (100..=65_000).step_by(100) {
            match turns.hear(&sound, true) {
                Step::Transcribe(number, _) => turns.transcribed(number, said("More.")),
                Step::Partial(text) => snapshots.push((elapsed, text)),
                Step::Finished(_) => panic!("the user is still speaking"),
                Step::Nothing | Step::Started => {}
            }
        }
        assert_eq!(snapshots[0], (10_100, "More.".to_owned()));
        assert!(snapshots.len() >= 6);
        assert!(
            snapshots.windows(2).all(|pair| {
                pair[1].0 - pair[0].0 >= 8_000 && pair[1].1.len() > pair[0].1.len()
            })
        );
        let mut finished = None;
        for _ in 0..22 {
            match turns.hear(&sound, false) {
                Step::Transcribe(number, _) => turns.transcribed(number, said("Done.")),
                Step::Finished(text) => finished = text,
                Step::Partial(_) => panic!("a pause should deliver the full turn"),
                _ => {}
            }
        }
        assert_eq!(finished, said("More More More More More More More Done."));
    }

    #[test]
    fn long_speech_is_cut_where_it_is_quietest() {
        let mut audio = vec![0.5; samples(40_000)];
        let quiet = samples(8_500)..samples(8_700);
        audio[quiet.clone()].fill(0.01);
        let cut: Vec<_> = pieces(&audio).collect();
        assert!(quiet.contains(&cut[0].len()));
        assert!(cut.iter().all(|piece| piece.len() <= LONGEST_PIECE));
        assert_eq!(cut.concat(), audio);
        assert_eq!(pieces(&audio[..LONGEST_PIECE]).count(), 1);
        assert_eq!(pieces(&[]).count(), 0);
    }

    #[test]
    fn a_slow_computer_still_finishes_the_turn() {
        let (heard, _) = run(&[(true, 2_000), (false, 9_000)], 4_000, "Stop.");
        assert_eq!(heard.len(), 1);
        assert!(heard[0].0 >= 6_000);
    }
}
