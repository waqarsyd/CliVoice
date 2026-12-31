//! Speaking and listening at the same time as the agent works.
//!
//! One thread speaks and another listens. The agent's calls only put things in
//! the queues between them, or take things out, so they do not hold it up.

use std::{
    collections::VecDeque,
    sync::{
        Arc, Condvar, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

use anyhow::{Result, bail};
use tokio_util::sync::CancellationToken;

use crate::{
    audio::{self, Chime, Microphone},
    log::log,
    overlay::{Activity, Shown},
    speech::Voice,
    transcribe::Transcriber,
    turn::{self, SpeechDetector, Step, Turns},
    who::Who,
};

/// The microphone closes if the agent shows no sign of life for this long, in
/// case the conversation ended without it saying so.
const SIGN_OF_LIFE: Duration = Duration::from_secs(120);
/// The longest that one call may wait. Claude Code moves calls of two minutes
/// to the background.
const LONGEST_CALL: Duration = Duration::from_secs(110);
/// How long the speaker stays open for more. Bluetooth is slow to start again.
const IDLE: Duration = Duration::from_secs(10);
/// Audio is looked at in pieces of this many samples, a tenth of a second, even
/// if more has built up.
const STEP: usize = audio::SAMPLE_RATE as usize / 10;
/// How much speech to check for the user's voice while they are still speaking.
const JUDGED: usize = audio::SAMPLE_RATE as usize * 3 / 2;
/// If someone makes a sound while the agent speaks, find out after this long
/// whether it is words, even if they have not paused.
const DOUBT: Duration = Duration::from_millis(1_200);
/// The agent goes on speaking if it is still not known by then.
const LONGEST_DOUBT: Duration = Duration::from_secs(5);
/// The speech models take about 2 GB of memory, and agents stay open for days.
/// They are loaded again in a few seconds.
const KEEP_MODELS: Duration = Duration::from_secs(120);
/// Once it does, look for words again this often.
const RECHECK: Duration = Duration::from_millis(2_500);
/// The microphone normally delivers sound many times in this long.
const STALL: Duration = Duration::from_millis(500);
/// How long the window shows that the agent has been told, if the agent does not
/// react sooner.
const GOT_IT: Duration = Duration::from_secs(5);
/// How often to look for changes that are not signalled.
const TICK: Duration = Duration::from_millis(100);

#[derive(Default)]
struct State {
    /// Text waiting to be spoken, each with its language.
    speech: VecDeque<(String, Option<String>)>,
    /// Stops what is being said now.
    saying: Option<CancellationToken>,
    /// What the user did not hear because they interrupted.
    unsaid: String,
    speech_error: Option<String>,

    /// Whether the listening thread is running.
    is_open: bool,
    mute_requested: bool,
    muted: bool,
    /// Whether the microphone and recognition models are ready for audio.
    is_ready: bool,
    /// When the agent last showed that the conversation goes on. `None` once it
    /// has ended.
    sign_of_life: Option<Instant>,
    /// Whether the agent is waiting for the user to say something.
    is_waiting: bool,
    /// The number of the last `listen`. Only that one gets what the user says.
    listener: u64,
    /// When the agent was told something that it has not reacted to yet.
    told: Option<Instant>,
    is_user_speaking: bool,
    /// What the user has said that the agent has not been told yet.
    heard: Vec<String>,
    /// The loudest sound since the agent began to wait, in decibels.
    loudest: Option<f32>,
    input_level: u8,
    microphone_error: Option<String>,
}

impl State {
    fn activity(&self) -> Option<Activity> {
        if !self.is_open {
            return None;
        }
        Some(if self.muted {
            Activity::Muted
        } else if self.is_user_speaking {
            Activity::Hearing
        } else if self
            .saying
            .as_ref()
            .is_some_and(|saying| !saying.is_cancelled())
        {
            Activity::Speaking
        } else if !self.is_ready {
            Activity::Starting
        } else if self.is_waiting {
            Activity::Listening
        } else if self.told.is_some_and(|told| told.elapsed() < GOT_IT) {
            Activity::Understood
        } else {
            Activity::Working
        })
    }

    /// Keep the conversation going, if there is one.
    fn show_life(&mut self) {
        if let Some(last) = &mut self.sign_of_life {
            *last = Instant::now();
        }
    }

    fn is_speaking(&self) -> bool {
        self.saying.is_some() || !self.speech.is_empty()
    }

    fn was_interrupted(&self) -> bool {
        self.saying.as_ref().is_some_and(|s| s.is_cancelled())
    }

    /// Stop speaking, and remember what was left to say.
    fn interrupt(&mut self) {
        if let Some(saying) = &self.saying {
            saying.cancel();
        }
        for (text, _) in self.speech.drain(..) {
            self.unsaid = join(&self.unsaid, &text);
        }
    }

    /// The same as `take_heard`, for the log.
    fn tell_agent(&mut self, through: &str) -> Option<String> {
        let text = self.take_heard();
        if let Some(text) = &text {
            log!("TOLD AGENT", "through {through}: \"{text}\"");
            self.told = Some(Instant::now());
        }
        text
    }

    /// Take what the user has said, for the agent.
    fn take_heard(&mut self) -> Option<String> {
        if self.heard.is_empty() || self.is_user_speaking || self.was_interrupted() {
            return None;
        }
        // An "okay" over the agent's voice can wait until it has finished.
        // Otherwise the agent would answer it, and talk over itself.
        if self.is_speaking() && self.heard.iter().all(|text| crate::polish::is_nod(text)) {
            return None;
        }
        let mut text = std::mem::take(&mut self.heard).join("\n");
        let unsaid = std::mem::take(&mut self.unsaid);
        if !unsaid.is_empty() {
            text += &format!("\n\n[They interrupted you, and did not hear: \"{unsaid}\"]");
        }
        Some(text)
    }
}

fn join(first: &str, second: &str) -> String {
    format!("{first} {second}").trim().to_owned()
}

pub struct Conversation {
    state: Mutex<State>,
    changed: Condvar,
    /// Silences speech while the user talks, until it is clear what they want.
    paused: Arc<AtomicBool>,
    transcriber: Mutex<Option<Arc<Transcriber>>>,
    shutdown: CancellationToken,
    /// Each thread holds a copy of this while it runs.
    threads: Arc<()>,
}

impl Conversation {
    pub(crate) fn request_mute(&self, muted: bool) {
        let mut state = self.state();
        if state.is_open {
            state.mute_requested = muted;
            self.changed.notify_all();
        }
    }

    /// Everything stops when `shutdown` fires.
    pub fn new(shutdown: CancellationToken) -> Arc<Self> {
        let conversation = Arc::new(Self {
            state: Mutex::default(),
            changed: Condvar::new(),
            paused: Arc::default(),
            transcriber: Mutex::default(),
            shutdown,
            threads: Arc::default(),
        });
        let mouth = conversation.clone();
        conversation.spawn(move || mouth.speak_queue());
        conversation
    }

    fn spawn(&self, work: impl FnOnce() + Send + 'static) {
        let running = self.threads.clone();
        std::thread::spawn(move || {
            work();
            drop(running);
        });
    }

    /// Stop everything. The speech library reports errors, or could crash, if
    /// the program ends while it is still at work.
    pub fn stop(&self) {
        self.shutdown.cancel();
        let started = Instant::now();
        while Arc::strong_count(&self.threads) > 1 && started.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed.wait_timeout(state, TICK).unwrap().0
    }

    /// Say something without waiting until it has been heard. Returns what the
    /// user has said in the meantime.
    pub fn speak(&self, text: String, language: Option<String>) -> Result<Option<String>> {
        if text.trim().is_empty() {
            bail!("There is no text to speak");
        }
        audio::describe_output()?;
        let mut state = self.state();
        if let Some(error) = state.speech_error.take() {
            bail!("Speech is not working: {error}");
        }
        state.show_life();
        state.told = None;
        log!("AGENT", "speak \"{text}\"");
        state.speech.push_back((text, language));
        self.changed.notify_all();
        Ok(state.tell_agent("speak"))
    }

    /// Wait until everything has been said.
    pub fn finish_speaking(&self) -> Result<()> {
        let mut state = self.state();
        while state.is_speaking() {
            state = self.wait(state);
        }
        match state.speech_error.take() {
            Some(error) => bail!(error),
            None => Ok(()),
        }
    }

    /// Whether the microphone is open.
    pub fn is_open(&self) -> bool {
        self.state().is_open
    }

    /// The next change to show in the floating window. An outer `None` means
    /// that the server has shut down. An inner `None` means the mic is closed.
    pub(crate) fn next_shown(&self, previous: Option<Shown>) -> Option<Option<Shown>> {
        let mut state = self.state();
        while !self.shutdown.is_cancelled() {
            let shown = state.activity().map(|activity| {
                let output = if state.saying.is_some() {
                    audio::output_level()
                } else {
                    0
                };
                let input = if activity == Activity::Hearing {
                    state.input_level
                } else {
                    0
                };
                Shown {
                    activity,
                    level: output.max(input),
                    log: crate::log::enabled(),
                }
            });
            if shown != previous {
                return Some(shown);
            }
            state = self
                .changed
                .wait_timeout(state, Duration::from_millis(30))
                .unwrap()
                .0;
        }
        None
    }

    /// Record for exactly `length` and return what was said, outside of any
    /// conversation. `Err` holds the loudest sound if that was nothing.
    pub fn record(
        &self,
        length: Duration,
        cancel: &CancellationToken,
    ) -> Result<std::result::Result<String, f32>> {
        if self.is_open() {
            bail!("The microphone is already open for a conversation. Leave out `seconds`");
        }
        let mut microphone = Microphone::open(cancel)?;
        let transcriber = self.transcriber()?;
        self.finish_speaking()?;
        microphone.next(cancel)?;
        let _chime = Chime::Listening.play();
        microphone.clear();
        let wanted = length.as_secs() as usize * audio::SAMPLE_RATE as usize;
        let mut samples = Vec::with_capacity(wanted);
        while samples.len() < wanted {
            samples.extend(microphone.next(cancel)?);
        }
        drop(microphone);
        let texts: Vec<_> = turn::pieces(&samples)
            .filter_map(|piece| transcriber.transcribe(piece))
            .collect();
        Ok(if texts.is_empty() {
            Err(audio::loudness(&samples))
        } else {
            let text = crate::polish::join(texts.iter().map(String::as_str));
            Ok(crate::polish::turn(text))
        })
    }

    /// Start or continue the conversation, saying `say` first, and return the
    /// next thing that the user says. `Err` holds the loudest sound if they say nothing for `wait`.
    pub fn listen(
        self: &Arc<Self>,
        say: Option<(String, Option<String>)>,
        wait: Duration,
        cancel: &CancellationToken,
    ) -> Result<std::result::Result<String, f32>> {
        // Report a missing device now, rather than after loading the models.
        audio::describe_input()?;
        if say.is_some() {
            audio::describe_output()?;
        }
        let started = Instant::now();
        let mut quiet_since = Instant::now();
        let mut state = self.state();
        state.microphone_error = None;
        state.loudest = None;
        state.sign_of_life = Some(Instant::now());
        state.is_waiting = true;
        state.told = None;
        state.listener += 1;
        let listener = state.listener;
        log!(
            "AGENT",
            "listen, saying \"{}\"",
            say.as_ref().map_or("", |(text, _)| text)
        );
        state.speech.extend(say);
        self.changed.notify_all();
        if !state.is_open {
            state.is_open = true;
            state.mute_requested = false;
            state.muted = false;
            state.is_ready = false;
            let ear = self.clone();
            self.spawn(move || ear.keep_listening());
        }
        let result = loop {
            // The agent has stopped waiting for this call, for example because
            // it was moved to the background. What the user says would arrive
            // late there, and ending it must not end the conversation.
            if state.listener != listener {
                return Ok(Ok(
                    "[A newer call of listen has taken over. Ignore this one.]".to_owned(),
                ));
            }
            if cancel.is_cancelled() || self.shutdown.is_cancelled() {
                state.sign_of_life = None;
                state.interrupt();
                break Err("Listening was cancelled".to_owned());
            }
            state.show_life();
            if let Some(error) = state.microphone_error.take() {
                break Err(error);
            }
            if let Some(error) = state.speech_error.take() {
                break Err(format!("Speech is not working: {error}"));
            }
            if let Some(text) = state.tell_agent("listen") {
                break Ok(Ok(text));
            }
            // Nobody answers before they have heard the question.
            if state.muted
                || state.is_speaking()
                || state.is_user_speaking
                || state.loudest.is_none()
            {
                quiet_since = Instant::now();
            }
            if quiet_since.elapsed() >= wait {
                break Ok(Err(state.loudest.unwrap_or(f32::NEG_INFINITY)));
            }
            if started.elapsed() >= LONGEST_CALL {
                break Ok(if state.muted {
                    Ok("[Microphone muted. Wait silently with listen until unmuted.]".to_owned())
                } else if state.is_user_speaking {
                    Ok("[The user is still speaking. Call listen again to hear them.]".to_owned())
                } else {
                    Err(state.loudest.unwrap_or(f32::NEG_INFINITY))
                });
            }
            state = self.wait(state);
        };
        state.is_waiting = false;
        self.changed.notify_all();
        match &result {
            Ok(Ok(_)) => {}
            Ok(Err(loudest)) => log!("NOBODY SPOKE", "loudest sound {loudest:.0} dB"),
            Err(error) => log!("STOPPED", "{error}"),
        }
        result.map_err(anyhow::Error::msg)
    }

    /// What the user has said while the agent was working, if anything.
    pub fn news(&self) -> Option<String> {
        let mut state = self.state();
        state.show_life();
        state.tell_agent("the hook after a tool")
    }

    /// End the conversation and close the microphone, unless the user has just
    /// said something, which is returned.
    pub fn end(&self) -> Option<String> {
        let started = Instant::now();
        let mut state = self.state();
        while state.is_open && state.is_user_speaking && started.elapsed() < LONGEST_CALL {
            state.show_life();
            state = self.wait(state);
        }
        let heard = state.tell_agent("the hook at the end of its turn");
        if heard.is_none() {
            state.sign_of_life = None;
        }
        heard
    }

    /// The speaking thread.
    fn speak_queue(&self) {
        audio::prepare_thread();
        let mut voice = None;
        let mut speaker = None;
        let mut idle_since = Instant::now();
        let mut in_use = Instant::now();
        loop {
            let mut state = self.state();
            if self.shutdown.is_cancelled() {
                return;
            }
            let next = if state.is_user_speaking {
                None
            } else {
                state.speech.pop_front()
            };
            let Some((text, language)) = next else {
                if speaker.is_some() && idle_since.elapsed() > IDLE {
                    speaker = None;
                }
                if state.is_open || state.is_speaking() {
                    in_use = Instant::now();
                } else if voice.is_some() && in_use.elapsed() > KEEP_MODELS {
                    drop(state);
                    voice = None;
                    *self.transcriber.lock().unwrap() = None;
                    log!(
                        "MEMORY",
                        "speech models released until the next conversation"
                    );
                    continue;
                }
                drop(self.wait(state));
                continue;
            };
            let cancel = self.shutdown.child_token();
            state.saying = Some(cancel.clone());
            self.paused.store(false, Ordering::Relaxed);
            self.changed.notify_all();
            drop(state);

            let started = Instant::now();
            log!("SPEAKING", "\"{text}\"");
            let result = (|| {
                let voice = match &mut voice {
                    Some(voice) => voice,
                    None => voice.insert(Voice::load()?),
                };
                voice.speak(
                    &text,
                    language.as_deref(),
                    &mut speaker,
                    &self.paused,
                    &cancel,
                )
            })();

            idle_since = Instant::now();
            let mut state = self.state();
            state.saying = None;
            let seconds = started.elapsed().as_secs_f32();
            match result {
                Ok(None) => log!("SPOKEN", "all of it, in {seconds:.1} s"),
                Ok(Some(rest)) => {
                    log!("INTERRUPTED", "after {seconds:.1} s, before \"{rest}\"");
                    state.unsaid = join(&rest, &state.unsaid);
                }
                Err(error) => {
                    log!("ERROR", "speech: {error:#}");
                    state.speech_error = Some(format!("{error:#}"));
                    speaker = None;
                }
            }
            self.changed.notify_all();
        }
    }

    /// The listening thread, which runs until the conversation ends.
    fn keep_listening(&self) {
        let result = self.hear_user();
        let mut state = self.state();
        if let Err(error) = result {
            log!("ERROR", "microphone: {error:#}");
            state.microphone_error = Some(format!("{error:#}"));
            state.is_open = false;
        }
        state.is_user_speaking = false;
        self.paused.store(false, Ordering::Relaxed);
        self.changed.notify_all();
    }

    pub fn transcriber(&self) -> Result<Arc<Transcriber>> {
        let mut loaded = self.transcriber.lock().unwrap();
        if loaded.is_none() {
            *loaded = Some(Arc::new(Transcriber::load()?));
        }
        Ok(loaded.clone().unwrap())
    }

    fn hear_user(&self) -> Result<()> {
        let opened = Instant::now();
        // Find a missing microphone before spending time on loading the model.
        let mut microphone = Microphone::open(&self.shutdown)?;
        let detector = SpeechDetector::load()?;
        let transcriber = self.transcriber()?;
        let who = Who::load()?.map(Arc::new);
        let judge = who.clone();
        let (audio_out, audio_in) = mpsc::channel::<(usize, Vec<f32>)>();
        let (text_out, text_in) = mpsc::channel();
        let wanted = Arc::new(Mutex::new(Vec::new()));
        let still_wanted = wanted.clone();
        self.spawn(move || {
            for (number, audio) in audio_in {
                // The user may have gone on speaking, so that a longer piece
                // has replaced this one.
                if !still_wanted.lock().unwrap().contains(&number) {
                    continue;
                }
                let mut part = Some(0..audio.len());
                if let Some(who) = &judge {
                    let found = who.find_user(&audio);
                    let seconds = |samples| samples as f32 / audio::SAMPLE_RATE as f32;
                    match &found.part {
                        Some(part) => log!(
                            "WHO",
                            "the user, from {:.1} s to {:.1} s of {:.1} s (similarity {:.2})",
                            seconds(part.start),
                            seconds(part.end),
                            seconds(audio.len()),
                            found.best
                        ),
                        None => log!(
                            "WHO",
                            "ignored, someone else for {:.1} s (similarity {:.2})",
                            seconds(audio.len()),
                            found.best
                        ),
                    }
                    part = found.part;
                }
                let text = part.and_then(|part| transcriber.transcribe(&audio[part]));
                let _ = text_out.send((number, text));
            }
        });

        let mut turns = Turns::default();
        // Beep when it is the user's turn for the first time, and after every
        // time that the microphone had to be ignored.
        let mut invite = true;
        let mut chime = None;
        let mut was_speaking = false;
        // Over loudspeakers, only the user's own voice may interrupt. Some of
        // the agent's voice always remains, and must not interrupt itself.
        let can_interrupt = |is_private| is_private || who.is_some();
        let mut is_private = audio::output_is_private();
        microphone.remove_echo(!is_private);
        let mut deaf_until = Instant::now();
        if !can_interrupt(is_private) {
            // It has heard the agent's greeting. Otherwise, keep what the user
            // may have said while the models were loading.
            microphone.clear();
        }
        log!(
            "MIC OPEN",
            "{} | {} | can be interrupted: {} | knows the user's voice: {} | ready after {:.1} s",
            audio::describe_input().unwrap_or_default(),
            audio::describe_output().unwrap_or_default(),
            can_interrupt(is_private),
            who.is_some(),
            opened.elapsed().as_secs_f32()
        );
        self.state().is_ready = true;
        self.changed.notify_all();
        let mut waiting = VecDeque::new();
        let mut speech_started = Instant::now();
        let mut is_deaf = false;
        // Whether the user's own voice has been noticed in this turn.
        let mut is_recognised = false;
        // Whether the agent has gone on speaking because this is not words.
        let mut is_noise = false;
        let mut checked = Instant::now();
        let mut steps = 0_usize;
        loop {
            while waiting.len() < STEP {
                let asked = Instant::now();
                waiting.extend(microphone.next(&self.shutdown)?);
                if asked.elapsed() > STALL {
                    log!(
                        "GAP",
                        "no sound arrived for {:.1} s",
                        asked.elapsed().as_secs_f32()
                    );
                }
            }
            let audio: Vec<f32> = waiting.drain(..STEP).collect();
            // If it knows the user's voice, the agent goes quiet only for them.
            // Checking twice a second is enough.
            steps += 1;
            let is_noticed = !is_recognised
                && steps.is_multiple_of(5)
                && who
                    .as_ref()
                    .zip(turns.recent(JUDGED))
                    .is_some_and(|(who, recent)| who.is_certain(recent));
            let mut state = self.state();
            if state
                .sign_of_life
                .is_none_or(|last| last.elapsed() > SIGN_OF_LIFE)
            {
                let why = match state.sign_of_life {
                    None => "the conversation ended",
                    Some(_) => "the agent was silent for too long",
                };
                log!("MIC CLOSED", "{why}");
                state.is_open = false;
                return Ok(());
            }
            if state.mute_requested {
                drop(microphone);
                waiting.clear();
                turns.reset();
                detector.reset();
                wanted.lock().unwrap().clear();
                is_recognised = false;
                state.is_user_speaking = false;
                state.loudest = None;
                self.paused.store(false, Ordering::Relaxed);
                state.muted = true;
                log!("MIC", "muted, input stream closed");
                self.changed.notify_all();
                loop {
                    if self.shutdown.is_cancelled()
                        || state
                            .sign_of_life
                            .is_none_or(|last| last.elapsed() > SIGN_OF_LIFE)
                    {
                        state.is_open = false;
                        return Ok(());
                    }
                    if !state.mute_requested {
                        break;
                    }
                    state = self.wait(state);
                }
                drop(state);
                microphone = Microphone::open(&self.shutdown)?;
                is_private = audio::output_is_private();
                microphone.remove_echo(!is_private);
                deaf_until = Instant::now();
                was_speaking = false;
                invite = true;
                self.state().muted = false;
                log!("MIC", "unmuted");
                self.changed.notify_all();
                continue;
            }
            let is_speaking = state.saying.is_some();
            if is_speaking && !was_speaking {
                is_private = audio::output_is_private();
                microphone.remove_echo(!is_private);
            }
            was_speaking = is_speaking;
            if is_speaking && !can_interrupt(is_private) && !state.is_user_speaking {
                // The microphone would hear the agent and take it for the user.
                deaf_until = Instant::now() + Duration::from_millis(400);
            }
            if is_deaf != (Instant::now() < deaf_until) {
                is_deaf = !is_deaf;
                let state = if is_deaf { "ignored" } else { "heard again" };
                log!("MIC", "{state}, because of the loudspeaker");
            }
            if is_deaf {
                turns.reset();
                detector.reset();
                invite = true;
                continue;
            }
            let level = audio::loudness(&audio);
            state.input_level = audio::energy(&audio);
            state.loudest = Some(state.loudest.map_or(level, |loudest| loudest.max(level)));
            if invite && state.is_waiting && !state.is_speaking() {
                invite = false;
                drop(state);
                chime = Chime::Listening.play().ok();
                state = self.state();
            }

            while let Ok((number, text)) = text_in.try_recv() {
                turns.transcribed(number, text);
            }
            if is_noticed {
                log!("WHO", "the user is speaking");
                is_recognised = true;
                state.is_user_speaking = true;
                self.paused.store(true, Ordering::Relaxed);
                self.changed.notify_all();
            }
            // Without a voice print, anything that sounds like speech silences
            // the agent. It must not stay silent for a television.
            if who.is_none() && state.is_user_speaking {
                let doubt = speech_started.elapsed();
                let has_words = turns.has_words();
                if has_words == Some(false) || has_words.is_none() && doubt > LONGEST_DOUBT {
                    log!("GO ON", "no words after {:.1} s", doubt.as_secs_f32());
                    is_noise = true;
                    state.is_user_speaking = false;
                    self.paused.store(false, Ordering::Relaxed);
                    self.changed.notify_all();
                } else if has_words.is_none()
                    && doubt > DOUBT
                    && state.is_speaking()
                    && let Some(probe) = turns.probe()
                {
                    checked = Instant::now();
                    let _ = audio_out.send(probe);
                }
            } else if is_noise && turns.has_words() == Some(true) {
                is_noise = false;
                state.is_user_speaking = true;
                self.paused.store(true, Ordering::Relaxed);
                self.changed.notify_all();
            } else if is_noise
                && state.is_speaking()
                && checked.elapsed() > RECHECK
                && let Some(probe) = turns.probe()
            {
                // The user may have started to speak after the noise.
                checked = Instant::now();
                let _ = audio_out.send(probe);
            }
            let step = turns.hear(&audio, detector.is_speech(&audio));
            *wanted.lock().unwrap() = turns.wanted();
            match step {
                Step::Nothing => continue,
                Step::Transcribe(number, audio) => {
                    let _ = audio_out.send((number, audio));
                }
                Step::Started => {
                    speech_started = Instant::now();
                    is_recognised = false;
                    is_noise = false;
                    let when = if is_speaking {
                        ", while the agent speaks"
                    } else {
                        ""
                    };
                    log!("VOICE", "started{when}");
                    invite = false;
                    if who.is_none() {
                        state.is_user_speaking = true;
                        self.paused.store(true, Ordering::Relaxed);
                    }
                }
                Step::Finished(None) => {
                    let seconds = speech_started.elapsed().as_secs_f32();
                    log!("NO WORDS", "false alarm of {seconds:.1} s");
                    is_noise = false;
                    state.is_user_speaking = false;
                    self.paused.store(false, Ordering::Relaxed);
                }
                Step::Finished(Some(text)) => {
                    let seconds = speech_started.elapsed().as_secs_f32();
                    log!("TURN", "\"{text}\", after {seconds:.1} s");
                    let text = crate::polish::turn(text);
                    if state.is_speaking() && crate::polish::is_nod(&text) {
                        log!("NOD", "the agent goes on speaking");
                        self.paused.store(false, Ordering::Relaxed);
                    } else {
                        // `speak_queue` ends the pause, once it has stopped.
                        state.interrupt();
                    }
                    is_noise = false;
                    state.heard.push(text);
                    state.is_user_speaking = false;
                    drop(state);
                    chime = Chime::Heard.play().ok();
                }
            }
            self.changed.notify_all();
            let _ = &chime;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_interruption_is_reported_with_what_was_missed() {
        let mut state = State {
            speech: [("Second.".to_owned(), None)].into(),
            saying: Some(CancellationToken::new()),
            ..State::default()
        };
        state.interrupt();
        state.heard.push("Stop.".to_owned());
        // The speaking thread has not reported what it left out yet.
        assert_eq!(state.take_heard(), None);
        state.saying = None;
        state.unsaid = join("First.", &state.unsaid);
        assert_eq!(
            state.take_heard().unwrap(),
            "Stop.\n\n[They interrupted you, and did not hear: \"First. Second.\"]"
        );
        assert_eq!(state.take_heard(), None);
    }

    #[test]
    fn the_agent_is_not_told_half_a_sentence() {
        let mut state = State {
            heard: vec!["Create a page.".to_owned()],
            is_user_speaking: true,
            ..State::default()
        };
        assert_eq!(state.take_heard(), None);
        state.is_user_speaking = false;
        state.speech.push_back(("One more thing.".to_owned(), None));
        state.heard = vec!["Okay.".to_owned()];
        assert_eq!(state.take_heard(), None, "the agent has not finished");
        state.speech.clear();
        assert_eq!(state.take_heard().unwrap(), "Okay.");
        state.heard.push("Create a page.".to_owned());
        state.heard.push("Make it blue.".to_owned());
        assert_eq!(state.take_heard().unwrap(), "Create a page.\nMake it blue.");
    }
}
