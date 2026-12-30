//! Removing the agent's own voice from what the microphone hears, for people
//! who use loudspeakers.
//!
//! Everything that is played is noted on a tape, at the time it was handed to
//! the device. The echo of it reaches the microphone a little later. WebRTC's
//! echo canceller finds out how much later, and takes it away.

use std::{
    collections::VecDeque,
    sync::{LazyLock, Mutex},
    time::Instant,
};

use sonora::{AudioProcessing, Config, StreamConfig, config};

use crate::audio::{Resampler, SAMPLE_RATE};

/// The canceller takes audio in pieces of 10 ms.
const FRAME: usize = SAMPLE_RATE as usize / 100;
/// Longer than the microphone is ever left unread, such as while models load.
const TAPE: usize = SAMPLE_RATE as usize * 30;
/// Audio devices keep their own time. When one is this far from the clock, set
/// it right.
const DRIFT: usize = SAMPLE_RATE as usize / 5;

static PLAYED: LazyLock<Mutex<Tape>> = LazyLock::new(|| Mutex::new(Tape::default()));
static STARTED: LazyLock<Instant> = LazyLock::new(Instant::now);

fn now() -> usize {
    (STARTED.elapsed().as_secs_f64() * f64::from(SAMPLE_RATE)) as usize
}

/// What was played, by its time in samples since the program started. Sounds
/// that are played at the same time are added up.
#[derive(Default)]
struct Tape {
    start: usize,
    samples: VecDeque<f32>,
}

impl Tape {
    fn add(&mut self, at: usize, sound: &[f32]) {
        let end = at + sound.len();
        if end > self.start + self.samples.len() + TAPE {
            // Nothing was played for a long time.
            self.samples.clear();
            self.start = at;
        }
        if end > self.start + self.samples.len() {
            self.samples.resize(end - self.start, 0.0);
        }
        for (n, sample) in sound.iter().enumerate() {
            if let Some(index) = (at + n).checked_sub(self.start) {
                self.samples[index] += sample;
            }
        }
        let extra = self.samples.len().saturating_sub(TAPE);
        self.samples.drain(..extra);
        self.start += extra;
    }

    fn get(&self, at: usize) -> f32 {
        at.checked_sub(self.start)
            .and_then(|index| self.samples.get(index))
            .copied()
            .unwrap_or(0.0)
    }
}

/// Follows a device that handles `length` samples at a time, ending now.
#[derive(Default)]
struct Position(Option<usize>);

impl Position {
    /// Where these samples start.
    fn advance(&mut self, length: usize, now: usize) -> usize {
        let start = match self.0 {
            Some(position) if position.abs_diff(now) <= DRIFT => position,
            _ => now,
        };
        self.0 = Some(start + length);
        start
    }
}

/// Notes what one stream plays.
pub struct Recorder {
    resampler: Resampler,
    position: Position,
}

impl Recorder {
    pub fn new(rate: u32) -> Self {
        Self {
            resampler: Resampler::new(rate, SAMPLE_RATE),
            position: Position::default(),
        }
    }

    /// `sound` was just handed to the device.
    pub fn note(&mut self, sound: &[f32]) {
        let sound = self.resampler.push(sound);
        let at = self.position.advance(sound.len(), now());
        PLAYED.lock().unwrap().add(at, &sound);
    }
}

/// What the tape holds, for a microphone in tests that hears `gain` of it.
pub fn echo_of_played(length: usize, gain: f32) -> Vec<f32> {
    // The way from the speaker to the microphone, directly and off two walls.
    const PATHS: [(usize, f32); 3] = [(960, 1.0), (1_130, 0.5), (1_510, 0.25)];
    let start = now().saturating_sub(length);
    let tape = PLAYED.lock().unwrap();
    (start..start + length)
        .map(|at| {
            let heard = |(delay, part)| at.checked_sub(delay).map_or(0.0, |at| tape.get(at) * part);
            gain * PATHS.into_iter().map(heard).sum::<f32>()
        })
        .collect()
}

pub struct EchoCanceller {
    processing: AudioProcessing,
    position: Position,
    /// Heard, but less than a frame.
    pending: Vec<f32>,
}

impl EchoCanceller {
    pub fn new() -> Self {
        let config = Config {
            echo_canceller: Some(config::EchoCanceller::default()),
            ..Default::default()
        };
        let mono = StreamConfig::new(SAMPLE_RATE, 1);
        Self {
            processing: AudioProcessing::builder()
                .config(config)
                .capture_config(mono)
                .render_config(mono)
                .build(),
            position: Position::default(),
            pending: Vec::new(),
        }
    }

    /// Take away what was played from what the microphone has just heard.
    pub fn clean(&mut self, heard: &[f32]) -> Vec<f32> {
        // Unlike playback, this sound ends now instead of starting now.
        let start = now().saturating_sub(heard.len());
        let at = self.position.advance(heard.len(), start);
        let played: Vec<f32> = {
            let tape = PLAYED.lock().unwrap();
            let first = at.saturating_sub(self.pending.len());
            (first..at + heard.len()).map(|at| tape.get(at)).collect()
        };
        self.remove(heard, &played)
    }

    /// `played` also covers the samples that are still pending.
    fn remove(&mut self, heard: &[f32], played: &[f32]) -> Vec<f32> {
        self.pending.extend(heard);
        let mut cleaned = Vec::with_capacity(self.pending.len());
        let frames = self.pending.len() / FRAME;
        for (heard, played) in self
            .pending
            .as_chunks::<FRAME>()
            .0
            .iter()
            .zip(played.chunks(FRAME))
        {
            let (mut unused, mut output) = ([0.0; FRAME], [0.0; FRAME]);
            // These only fail for unsupported formats, which these are not.
            let _ = self
                .processing
                .process_render_f32(&[played], &mut [&mut unused]);
            let _ = self
                .processing
                .process_capture_f32(&[heard], &mut [&mut output]);
            cleaned.extend(output);
        }
        self.pending.drain(..frames * FRAME);
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sounds_played_together_are_added_up() {
        let mut tape = Tape::default();
        tape.add(100, &[0.5; 10]);
        tape.add(105, &[0.25; 10]);
        assert_eq!(tape.get(99), 0.0);
        assert_eq!(tape.get(104), 0.5);
        assert_eq!(tape.get(107), 0.75);
        assert_eq!(tape.get(114), 0.25);
        assert_eq!(tape.get(115), 0.0);
        tape.add(TAPE * 3, &[1.0; 10]);
        assert_eq!(tape.get(107), 0.0);
        assert_eq!(tape.get(TAPE * 3), 1.0);
        assert!(tape.samples.len() <= TAPE);
    }

    #[test]
    fn a_device_is_followed_until_it_drifts() {
        let mut position = Position::default();
        assert_eq!(position.advance(100, 1_000), 1_000);
        assert_eq!(position.advance(100, 1_250), 1_100, "late, but near enough");
        assert_eq!(position.advance(100, 50_000), 50_000);
    }

    #[test]
    fn the_echo_is_removed() {
        let mut random = 1_u32;
        let mut noise = || {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (random >> 16) as f32 / 65_536.0 - 0.5
        };
        // Noise in bursts, a little like syllables.
        let played: Vec<f32> = (0..SAMPLE_RATE as usize * 6)
            .map(|n| noise() * 0.4 * (n as f32 / 2_500.0).sin().max(0.0))
            .collect();
        let echo: Vec<f32> = (0..played.len())
            .map(|n| if n < 900 { 0.0 } else { played[n - 900] * 0.4 })
            .collect();
        let mut canceller = EchoCanceller::new();
        let cleaned: Vec<f32> = echo
            .chunks(FRAME)
            .zip(played.chunks(FRAME))
            .flat_map(|(heard, played)| canceller.remove(heard, played))
            .collect();
        let power = |sound: &[f32]| sound.iter().map(|s| s * s).sum::<f32>();
        let last = SAMPLE_RATE as usize * 3..;
        let decibels = 10.0 * (power(&echo[last.clone()]) / power(&cleaned[last])).log10();
        assert!(decibels > 20.0, "only {decibels:.0} dB less");
    }
}
