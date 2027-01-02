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
    overlay::{Activity, PreviewStatus, Shown},
    speech::Voice,
    transcribe::Transcriber,
    turn::{self, SpeechDetector, Step, Turns},
    who::Who,
};

/// The microphone closes if the agent shows no sign of life for this long, in
/// case the conversation ended without it saying so.
const SIGN_OF_LIFE: Duration = Duration::from_secs(120);
const NO_VOICE: Duration = Duration::from_secs(180);
/// During active background work, auto-close the OS microphone after this much
/// quiet time since the last accepted user turn or explicit resume, while
/// keeping the session, orb, and speaker alive for progress updates.
const MIC_IDLE_SLEEP: Duration = Duration::from_secs(60);
/// What `listen` returns while the microphone sleeps.
const ASLEEP: &str = "[The microphone is sleeping during work. If the work is done, call voice_hook with WorkFinished and then listen again, which opens the microphone. Otherwise carry on and use speak for updates. The user can tap the mic to talk now.]";
/// Generous safety cap for active background work with no heartbeat, so an
/// abandoned/crashed task cannot leave a zombie orb open indefinitely.
const WORK_HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(900);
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
const WINDOW_ENDED: &str = "[Voice conversation ended from the floating window. When the user explicitly starts a new conversation, call listen with start set to true.]";

#[derive(Default)]
struct State {
    /// Text waiting to be spoken, each with its language.
    speech: VecDeque<(String, Option<String>)>,
    /// Stops what is being said now.
    saying: Option<CancellationToken>,
    /// What the user did not hear because they interrupted.
    unsaid: String,
    speech_error: Option<String>,
    preview: Option<u8>,
    previewing: Option<CancellationToken>,
    preview_error: bool,

    /// Whether the listening thread is running.
    is_open: bool,
    mute_requested: bool,
    /// True when CliVoice automatically released the OS microphone during
    /// quiet background work. Distinct from manual `mute_requested`.
    mic_sleeping: bool,
    /// True while the agent has confirmed long-running background work in progress.
    work_active: bool,
    speaker_muted: bool,
    capture: CaptureState,
    /// Whether the microphone and recognition models are ready for audio.
    is_ready: bool,
    /// When the agent last showed that the conversation goes on. `None` once it
    /// has ended.
    sign_of_life: Option<Instant>,
    /// Last accepted user speech or finished playback (for legacy idle exit).
    last_voice: Option<Instant>,
    /// Last accepted user utterance or explicit mic resume (drives `MIC_IDLE_SLEEP`).
    /// Never refreshed by playback or agent activity.
    last_user_turn: Option<Instant>,
    /// Last work lifecycle/checkpoint signal (`WorkStarted`, `PostToolUse`, `speak`).
    last_work_heartbeat: Option<Instant>,
    /// Whether the agent is waiting for the user to say something.
    is_waiting: bool,
    /// The number of the last `listen`. Only that one gets what the user says.
    listener: u64,
    session: u64,
    /// A window close requires a new conversation explicitly started by the user.
    window_closed: bool,
    /// When the agent was told something that it has not reacted to yet.
    told: Option<Instant>,
    is_user_speaking: bool,
    /// What the user has said that the agent has not been told yet.
    heard: Vec<String>,
    /// The latest unfinished transcript, available to `listen` only.
    partial: Option<String>,
    first_transcript_ready: Option<Instant>,
    /// The loudest sound since the agent began to wait, in decibels.
    loudest: Option<f32>,
    input_level: u8,
    microphone_error: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum CaptureState {
    #[default]
    Closed,
    Opening,
    Open,
    Muting,
    Muted,
    Closing,
    Unavailable,
    PreviewPaused,
    Sleeping,
}

impl CaptureState {
    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Closed => "The microphone is closed now.",
            Self::Opening => "The microphone is opening.",
            Self::Open => "The microphone is open now.",
            Self::Muting => "The microphone is muting.",
            Self::Muted => "The microphone is muted. The input stream is closed.",
            Self::Closing => "The microphone is closing.",
            Self::Unavailable => "The microphone is unavailable. The input stream is closed.",
            Self::PreviewPaused => "The microphone is paused while a voice preview plays.",
            Self::Sleeping => "The microphone is sleeping during work. Tap the mic to resume.",
        }
    }

    pub(crate) fn from_byte(value: u8) -> Self {
        match value {
            1 => Self::Opening,
            2 => Self::Open,
            3 => Self::Muting,
            4 => Self::Muted,
            5 => Self::Closing,
            6 => Self::Unavailable,
            7 => Self::PreviewPaused,
            8 => Self::Sleeping,
            _ => Self::Closed,
        }
    }
}

impl State {
    fn activity(&self) -> Option<Activity> {
        if !self.is_open || self.window_closed {
            return None;
        }
        Some(if self.capture == CaptureState::Muted {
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

    fn session_alive(&self) -> bool {
        if self.sign_of_life.is_none() {
            return false;
        }
        // Active background work stays alive on heartbeats even while the mic sleeps.
        if self.work_active {
            return self.is_user_speaking
                || self.is_speaking()
                || self
                    .last_work_heartbeat
                    .is_some_and(|last| last.elapsed() < WORK_HEARTBEAT_TIMEOUT);
        }
        self.sign_of_life
            .is_some_and(|last| last.elapsed() < SIGN_OF_LIFE)
            && (self.is_user_speaking
                || self.is_speaking()
                || self.last_voice.is_none_or(|last| last.elapsed() < NO_VOICE))
    }

    fn should_sleep_mic(&self) -> bool {
        self.work_active
            && !self.mute_requested
            && !self.mic_sleeping
            && !self.is_user_speaking
            && self
                .last_user_turn
                .is_some_and(|last| last.elapsed() >= MIC_IDLE_SLEEP)
    }

    fn sleep_mic(&mut self) {
        if !self.mic_sleeping {
            self.mic_sleeping = true;
            self.partial = None;
            self.loudest = None;
            if self.is_open && !self.mute_requested && self.previewing.is_none() {
                self.capture = CaptureState::Sleeping;
            }
        }
    }

    /// Listen again once the work is finished and the user has heard the result.
    /// Only `listen` may do this, and a manual mute stays.
    fn wake_mic(&mut self) -> bool {
        if !self.mic_sleeping || self.work_active || self.is_speaking() {
            return false;
        }
        let now = Instant::now();
        self.mic_sleeping = false;
        self.last_user_turn = Some(now);
        self.last_voice = Some(now);
        if self.capture == CaptureState::Sleeping {
            self.capture = CaptureState::Opening;
        }
        true
    }

    fn touch_work_heartbeat(&mut self) {
        if self.sign_of_life.is_some() {
            let now = Instant::now();
            self.sign_of_life = Some(now);
            self.last_work_heartbeat = Some(now);
        }
    }

    fn close_capture(&mut self) {
        self.sign_of_life = None;
        self.work_active = false;
        self.mic_sleeping = false;
        self.last_work_heartbeat = None;
        self.partial = None;
        self.preview = None;
        if let Some(preview) = &self.previewing {
            preview.cancel();
        }
        if self.is_open {
            self.capture = CaptureState::Closing;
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
            let latency = self
                .first_transcript_ready
                .take()
                .map_or(0., |ready| ready.elapsed().as_secs_f64() * 1000.);
            log!(
                "TOLD AGENT",
                "through {through}, ready for {latency:.0} ms: \"{text}\""
            );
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
    pub(crate) fn request_preview(&self, session: u64, id: Option<u8>) {
        let mut state = self.state();
        if state.session == session && state.is_open && state.session_alive() {
            state.preview = id;
            state.preview_error = false;
            if let Some(preview) = &state.previewing {
                preview.cancel();
            }
            self.changed.notify_all();
        }
    }

    pub(crate) fn end_from_window(&self, session: u64) {
        let mut state = self.state();
        if state.session != session || !state.is_open || state.window_closed {
            return;
        }
        state.window_closed = true;
        state.close_capture();
        state.interrupt();
        state.heard.clear();
        state.first_transcript_ready = None;
        state.unsaid.clear();
        self.changed.notify_all();
    }

    pub(crate) fn request_mute(&self, session: u64, muted: bool) {
        let mut state = self.state();
        if state.session != session || !state.is_open || !state.session_alive() {
            return;
        }
        // Unmuting also explicitly wakes a sleeping microphone in the same session.
        let waking_sleep = !muted && state.mic_sleeping;
        if state.mute_requested != muted || waking_sleep {
            state.mute_requested = muted;
            if !muted {
                state.mic_sleeping = false;
                state.last_user_turn = Some(Instant::now());
            }
            state.capture = if muted {
                CaptureState::Muting
            } else {
                CaptureState::Opening
            };
            self.changed.notify_all();
        }
    }

    pub(crate) fn request_speaker_mute(&self, session: u64, muted: bool) {
        let mut state = self.state();
        if state.session == session
            && state.is_open
            && state.session_alive()
            && state.speaker_muted != muted
        {
            state.speaker_muted = muted;
            audio::set_speaker_muted(muted);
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
        if state.window_closed {
            bail!(WINDOW_ENDED);
        }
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

    pub(crate) fn capture_status(&self) -> (bool, CaptureState) {
        let state = self.state();
        (state.is_open && state.session_alive(), state.capture)
    }

    /// The next change to show in the floating window. An outer `None` means
    /// that the server has shut down. An inner `None` means the mic is closed.
    pub(crate) fn next_shown(
        &self,
        previous: Option<(u64, Shown)>,
    ) -> Option<Option<(u64, Shown)>> {
        let mut state = self.state();
        let heartbeat = Instant::now() + Duration::from_millis(500);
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
                let shown = Shown {
                    activity,
                    level: output.max(input),
                    log: crate::log::enabled(),
                    speaker_muted: state.speaker_muted,
                    capture: state.capture,
                    preview: if state.preview.is_some() {
                        PreviewStatus::Queued
                    } else if state.previewing.is_some() {
                        PreviewStatus::Playing
                    } else if state.preview_error {
                        PreviewStatus::Unavailable
                    } else {
                        PreviewStatus::Idle
                    },
                };
                (state.session, shown)
            });
            if shown != previous || shown.is_some() && Instant::now() >= heartbeat {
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
        let mut state = self.state();
        if state.window_closed {
            bail!(WINDOW_ENDED);
        }
        if state.is_open {
            bail!("The microphone is already open for a conversation. Leave out `seconds`");
        }
        let _capture = audio::claim_input()?;
        state.capture = CaptureState::Opening;
        drop(state);
        let recording = (|| -> Result<_> {
            let transcriber = self.transcriber()?;
            self.finish_speaking()?;
            let mut microphone = Microphone::open(cancel)?;
            self.state().capture = CaptureState::Open;
            microphone.next(cancel)?;
            let _chime = Chime::Listening.play();
            microphone.clear();
            let wanted = length.as_secs() as usize * audio::SAMPLE_RATE as usize;
            let mut samples = Vec::with_capacity(wanted);
            while samples.len() < wanted {
                samples.extend(microphone.next(cancel)?);
            }
            Ok((samples, transcriber))
        })();
        self.state().capture = if recording.is_err() && !cancel.is_cancelled() {
            CaptureState::Unavailable
        } else {
            CaptureState::Closed
        };
        drop(_capture);
        let (samples, transcriber) = recording?;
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
        start: bool,
        cancel: &CancellationToken,
    ) -> Result<std::result::Result<String, f32>> {
        let started = Instant::now();
        let mut quiet_since = Instant::now();
        let state = self.state();
        if state.window_closed && !start {
            return Ok(Ok(WINDOW_ENDED.to_owned()));
        }
        let reopen = state.window_closed;
        drop(state);
        // Check devices before waiting for the previous capture to finish.
        audio::describe_input()?;
        if say.is_some() {
            audio::describe_output()?;
        }
        let mut state = self.state();
        loop {
            if state.window_closed && !reopen {
                return Ok(Ok(WINDOW_ENDED.to_owned()));
            }
            if cancel.is_cancelled() || self.shutdown.is_cancelled() {
                bail!("Listening was cancelled");
            }
            if !state.is_open || state.session_alive() {
                break;
            }
            state = self.wait(state);
        }
        let capture_lease = if state.is_open {
            None
        } else {
            Some(audio::claim_input()?)
        };
        state.microphone_error = None;
        state.loudest = None;
        state.window_closed = false;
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
        if let Some(capture_lease) = capture_lease {
            state.is_open = true;
            state.session += 1;
            let now = Instant::now();
            state.last_voice = Some(now);
            state.last_user_turn = Some(now);
            state.last_work_heartbeat = None;
            state.work_active = false;
            state.mic_sleeping = false;
            state.mute_requested = false;
            state.capture = CaptureState::Opening;
            state.is_ready = false;
            let ear = self.clone();
            self.spawn(move || ear.keep_listening(capture_lease));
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
                state.close_capture();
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
            if state.sign_of_life.is_none() {
                break Ok(Ok(if state.window_closed {
                    WINDOW_ENDED.to_owned()
                } else {
                    "[Voice conversation ended. Do not listen again unless the user starts a new conversation.]".to_owned()
                }));
            }
            if let Some(text) = state.tell_agent("listen") {
                break Ok(Ok(text));
            }
            if state.heard.is_empty()
                && state.capture == CaptureState::Open
                && !state.mute_requested
                && let Some(text) = state.partial.take()
            {
                break Ok(Ok(format!(
                    "[Partial transcript. The user is still speaking. Call listen again without say and wait for the complete turn before acting.]\n{text}"
                )));
            }
            if state.wake_mic() {
                self.changed.notify_all();
            }
            if state.capture == CaptureState::Sleeping && state.work_active {
                break Ok(Ok(ASLEEP.to_owned()));
            }
            // Nobody answers before they have heard the question.
            if state.capture != CaptureState::Open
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
                break Ok(if state.mute_requested {
                    Ok("[Microphone muted. Wait silently with listen until unmuted.]".to_owned())
                } else if state.mic_sleeping && state.work_active {
                    Ok(ASLEEP.to_owned())
                } else if state.mic_sleeping {
                    Ok("[CliVoice is still speaking. Call listen again without say to hear the user.]".to_owned())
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

    /// Signal that confirmed long-running background work has started.
    pub fn start_work(&self) -> Option<String> {
        let mut state = self.state();
        state.work_active = true;
        state.touch_work_heartbeat();
        self.changed.notify_all();
        state.tell_agent("work started")
    }

    /// Signal that background work has finished; transitions back to idle exit timers.
    pub fn finish_work(&self) -> Option<String> {
        let mut state = self.state();
        state.work_active = false;
        state.last_work_heartbeat = None;
        state.show_life();
        state.last_voice = Some(Instant::now());
        self.changed.notify_all();
        state.tell_agent("work finished")
    }

    /// What the user has said while the agent was working, if anything.
    pub fn news(&self) -> Option<String> {
        let mut state = self.state();
        state.touch_work_heartbeat();
        if state.should_sleep_mic() {
            state.sleep_mic();
            self.changed.notify_all();
        }
        state.tell_agent("the hook after a tool")
    }

    /// Whether the OS microphone is currently sleeping automatically during work.
    pub fn is_mic_sleeping(&self) -> bool {
        self.state().capture == CaptureState::Sleeping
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
            state.close_capture();
            self.changed.notify_all();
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
        let mut released_models = true;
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
                if !state.is_user_speaking
                    && state.session_alive()
                    && let Some(id) = state.preview.take()
                {
                    let cancel = self.shutdown.child_token();
                    state.previewing = Some(cancel.clone());
                    self.changed.notify_all();
                    while !matches!(
                        state.capture,
                        CaptureState::Muted | CaptureState::PreviewPaused | CaptureState::Sleeping
                    ) && state.session_alive()
                        && !cancel.is_cancelled()
                    {
                        state = self.wait(state);
                    }
                    drop(state);
                    let result = (|| -> Result<()> {
                        if !cancel.is_cancelled() {
                            let voice = match &mut voice {
                                Some(voice) => voice,
                                None => voice.insert(Voice::load()?),
                            };
                            voice.preview(id, &mut speaker, &self.paused, &cancel)?;
                        }
                        Ok(())
                    })();
                    idle_since = Instant::now();
                    let mut state = self.state();
                    state.previewing = None;
                    if !cancel.is_cancelled()
                        && let Err(error) = result
                    {
                        state.preview_error = true;
                        log!("PREVIEW", "{error:#}");
                    }
                    self.changed.notify_all();
                    continue;
                }
                if state.window_closed || speaker.is_some() && idle_since.elapsed() > IDLE {
                    speaker = None;
                }
                if state.is_open
                    || state.is_speaking()
                    || matches!(state.capture, CaptureState::Opening | CaptureState::Open)
                {
                    in_use = Instant::now();
                    released_models = false;
                } else if (!released_models || voice.is_some())
                    && (state.window_closed || in_use.elapsed() > KEEP_MODELS)
                {
                    drop(state);
                    voice = None;
                    *self.transcriber.lock().unwrap() = None;
                    released_models = true;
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
            let session = state.session;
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
            if state.is_open && result.is_ok() {
                // Playback refreshes legacy idle timer & work heartbeat, never `last_user_turn`
                // and never wakes a sleeping/muted microphone.
                let now = Instant::now();
                state.last_voice = Some(now);
                if state.work_active {
                    state.last_work_heartbeat = Some(now);
                }
            }
            let seconds = started.elapsed().as_secs_f32();
            match result {
                Ok(None) => log!("SPOKEN", "all of it, in {seconds:.1} s"),
                Ok(Some(rest)) => {
                    log!("INTERRUPTED", "after {seconds:.1} s, before \"{rest}\"");
                    if state.session == session && state.sign_of_life.is_some() {
                        state.unsaid = join(&rest, &state.unsaid);
                    }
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
    fn keep_listening(self: &Arc<Self>, capture_lease: std::fs::File) {
        let result = self.hear_user();
        let mut state = self.state();
        drop(capture_lease);
        state.capture = if let Err(error) = result {
            log!("ERROR", "microphone: {error:#}");
            state.microphone_error = Some(format!("{error:#}"));
            CaptureState::Unavailable
        } else {
            log!("MIC CLOSED", "the conversation ended");
            CaptureState::Closed
        };
        state.is_open = false;
        state.close_capture();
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

    fn capture_wanted(&self) -> bool {
        let state = self.state();
        state.session_alive()
            && !state.mute_requested
            && !state.mic_sleeping
            && state.previewing.is_none()
    }

    /// Keep stream ownership here so mute and stop can drop it even while the
    /// recognition models load or a device supplies no audio.
    fn sync_capture(&self, microphone: &mut Option<Microphone>) -> Result<bool> {
        let mut state = self.state();
        loop {
            if self.shutdown.is_cancelled() || !state.session_alive() {
                microphone.take();
                return Ok(false);
            }
            if state.should_sleep_mic() {
                state.sleep_mic();
            }
            if state.mute_requested || state.mic_sleeping || state.previewing.is_some() {
                microphone.take();
                let next = if state.mute_requested {
                    CaptureState::Muted
                } else if state.previewing.is_some() {
                    CaptureState::PreviewPaused
                } else {
                    CaptureState::Sleeping
                };
                if state.capture != next {
                    state.capture = next;
                    state.is_user_speaking = false;
                    state.partial = None;
                    state.loudest = None;
                    self.paused.store(false, Ordering::Relaxed);
                    log!("MIC", "{}", next.message());
                    self.changed.notify_all();
                }
                state = self.wait(state);
            } else if microphone.is_some() {
                state.capture = CaptureState::Open;
                return Ok(true);
            } else {
                state.capture = CaptureState::Opening;
                drop(state);
                *microphone = Microphone::open_while(&self.shutdown, || self.capture_wanted())?;
                state = self.state();
            }
        }
    }

    fn hear_user(self: &Arc<Self>) -> Result<()> {
        let opened = Instant::now();
        // Find a missing microphone before spending time on loading the model.
        let mut microphone = None;
        if !self.sync_capture(&mut microphone)? {
            return Ok(());
        }
        let (loaded, models) = mpsc::sync_channel(1);
        let conversation = self.clone();
        self.spawn(move || {
            let result = (|| -> Result<_> {
                Ok((
                    SpeechDetector::load()?,
                    conversation.transcriber()?,
                    Who::load()?.map(Arc::new),
                ))
            })();
            let _ = loaded.send(result);
        });
        let (detector, transcriber, who) = loop {
            if !self.sync_capture(&mut microphone)? {
                return Ok(());
            }
            match models.recv_timeout(TICK) {
                Ok(result) => break result?,
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    bail!("Recognition model loading ended unexpectedly")
                }
            }
        };
        let judge = who.clone();
        let (audio_out, audio_in) = mpsc::channel::<(usize, Vec<f32>, Instant)>();
        let (text_out, text_in) = mpsc::channel();
        let wanted = Arc::new(Mutex::new(Vec::new()));
        let still_wanted = wanted.clone();
        self.spawn(move || {
            for (number, audio, queued) in audio_in {
                // The user may have gone on speaking, so that a longer piece
                // has replaced this one.
                if !still_wanted.lock().unwrap().contains(&number) {
                    continue;
                }
                log!(
                    "ASR START",
                    "piece {number}, queued for {} ms",
                    queued.elapsed().as_millis()
                );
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
        microphone.as_mut().unwrap().remove_echo(!is_private);
        let mut deaf_until = Instant::now();
        if !can_interrupt(is_private) {
            // It has heard the agent's greeting. Otherwise, keep what the user
            // may have said while the models were loading.
            microphone.as_mut().unwrap().clear();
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
        'capture: loop {
            if !self.capture_wanted() {
                microphone.take();
                waiting.clear();
                turns.reset();
                detector.reset();
                wanted.lock().unwrap().clear();
                is_recognised = false;
                is_noise = false;
                if !self.sync_capture(&mut microphone)? {
                    return Ok(());
                }
                is_private = audio::output_is_private();
                microphone.as_mut().unwrap().remove_echo(!is_private);
                deaf_until = Instant::now();
                was_speaking = false;
                invite = true;
            }
            while waiting.len() < STEP {
                let asked = Instant::now();
                let Some(audio) = microphone
                    .as_mut()
                    .unwrap()
                    .next_while(&self.shutdown, || self.capture_wanted())?
                else {
                    if self.shutdown.is_cancelled() {
                        return Ok(());
                    }
                    continue 'capture;
                };
                waiting.extend(audio);
                if asked.elapsed() > STALL {
                    log!(
                        "GAP",
                        "no sound arrived for {:.1} s",
                        asked.elapsed().as_secs_f32()
                    );
                }
            }
            let mut audio = [0.0; STEP];
            for (sample, heard) in audio.iter_mut().zip(waiting.drain(..STEP)) {
                *sample = heard;
            }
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
            if state.should_sleep_mic() {
                state.sleep_mic();
            }
            if !state.session_alive()
                || state.mute_requested
                || state.mic_sleeping
                || state.previewing.is_some()
            {
                continue;
            }
            let is_speaking = state.saying.is_some();
            if is_speaking && !was_speaking {
                is_private = audio::output_is_private();
                microphone.as_mut().unwrap().remove_echo(!is_private);
            }
            was_speaking = is_speaking;
            if is_speaking
                && !state.speaker_muted
                && !can_interrupt(is_private)
                && !state.is_user_speaking
            {
                // The microphone would hear the agent and take it for the user.
                deaf_until = Instant::now() + Duration::from_millis(400);
            }
            if is_deaf != (Instant::now() < deaf_until) {
                is_deaf = !is_deaf;
                if is_deaf {
                    wanted.lock().unwrap().clear();
                }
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
            let mut check_for_words = false;
            if who.is_none() && state.is_user_speaking {
                let doubt = speech_started.elapsed();
                let has_words = turns.has_words();
                if has_words == Some(false) || has_words.is_none() && doubt > LONGEST_DOUBT {
                    log!("GO ON", "no words after {:.1} s", doubt.as_secs_f32());
                    is_noise = true;
                    state.is_user_speaking = false;
                    self.paused.store(false, Ordering::Relaxed);
                    self.changed.notify_all();
                } else if has_words.is_none() && doubt > DOUBT && state.is_speaking() {
                    check_for_words = true;
                }
            } else if is_noise && turns.has_words() == Some(true) {
                is_noise = false;
                state.is_user_speaking = true;
                self.paused.store(true, Ordering::Relaxed);
                self.changed.notify_all();
            } else if is_noise && state.is_speaking() && checked.elapsed() > RECHECK {
                // The user may have started to speak after the noise.
                check_for_words = true;
            }
            let step = turns.hear(&audio, detector.is_speech(&audio));
            let probe = if check_for_words { turns.probe() } else { None };
            // Publish the wanted pieces before the recognition thread can see them.
            *wanted.lock().unwrap() = turns.wanted();
            if let Some((number, audio)) = probe {
                checked = Instant::now();
                let _ = audio_out.send((number, audio, checked));
            }
            match step {
                Step::Nothing => continue,
                Step::Transcribe(number, audio) => {
                    let _ = audio_out.send((number, audio, Instant::now()));
                }
                Step::Partial(text) => {
                    log!("PARTIAL TURN", "recognized part of an ongoing turn");
                    state.partial = Some(text);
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
                    state.partial = None;
                    state.is_user_speaking = false;
                    self.paused.store(false, Ordering::Relaxed);
                }
                Step::Finished(Some(text)) => {
                    let seconds = speech_started.elapsed().as_secs_f32();
                    log!("TURN", "\"{text}\", after {seconds:.1} s");
                    let text = crate::polish::turn(text);
                    state.partial = None;
                    if state.is_speaking() && crate::polish::is_nod(&text) {
                        log!("NOD", "the agent goes on speaking");
                        self.paused.store(false, Ordering::Relaxed);
                    } else {
                        // `speak_queue` ends the pause, once it has stopped.
                        state.interrupt();
                    }
                    is_noise = false;
                    state
                        .first_transcript_ready
                        .get_or_insert_with(Instant::now);
                    let now = Instant::now();
                    state.last_voice = Some(now);
                    state.last_user_turn = Some(now);
                    state.heard.push(text);
                    state.is_user_speaking = false;
                    self.changed.notify_all();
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

    #[test]
    fn a_window_controls_only_its_own_session() {
        let speaking = CancellationToken::new();
        let preview = CancellationToken::new();
        let conversation = Arc::new(Conversation {
            state: Mutex::new(State {
                session: 2,
                is_open: true,
                capture: CaptureState::Open,
                sign_of_life: Some(Instant::now()),
                speech: [("Queued speech".to_owned(), None)].into(),
                saying: Some(speaking.clone()),
                previewing: Some(preview.clone()),
                partial: Some("Partial speech".to_owned()),
                ..State::default()
            }),
            changed: Condvar::new(),
            paused: Arc::default(),
            transcriber: Mutex::default(),
            shutdown: CancellationToken::new(),
            threads: Arc::default(),
        });
        conversation.request_mute(1, true);
        conversation.request_preview(1, Some(3));
        conversation.request_preview(1, None);
        conversation.end_from_window(1);
        assert_eq!(conversation.capture_status(), (true, CaptureState::Open));
        assert!(conversation.state().preview.is_none());
        assert!(!preview.is_cancelled());
        conversation.end_from_window(2);
        let state = conversation.state();
        assert_eq!(state.activity(), None);
        assert_eq!(state.capture, CaptureState::Closing);
        assert!(state.speech.is_empty() && state.partial.is_none());
        assert!(speaking.is_cancelled() && preview.is_cancelled());
        drop(state);
        assert_eq!(
            conversation
                .listen(
                    None,
                    Duration::from_secs(1),
                    false,
                    &CancellationToken::new()
                )
                .unwrap()
                .unwrap(),
            WINDOW_ENDED
        );
    }

    #[test]
    #[ignore = "needs downloaded models, an output device and a silent CLIVOICE_FAKE_MICROPHONE WAV"]
    fn capture_stays_closed_during_preview_and_window_stop() {
        assert!(
            audio::fake_microphone().is_some(),
            "This test must use a WAV fixture"
        );
        let cancel = CancellationToken::new();
        let conversation = Conversation::new(cancel.clone());
        let ear = conversation.clone();
        let listening =
            std::thread::spawn(move || ear.listen(None, Duration::from_secs(45), true, &cancel));
        let wait_for = |check: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !check() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(
                check(),
                "capture status: {:?}",
                conversation.capture_status()
            );
        };
        wait_for(&|| conversation.capture_status() == (true, CaptureState::Open));
        assert!(
            audio::claim_input().is_err(),
            "a second microphone owner must be refused"
        );
        let session = conversation.state().session;
        conversation.request_preview(session, Some(3));
        wait_for(&|| conversation.capture_status() == (true, CaptureState::PreviewPaused));
        conversation.request_mute(session, true);
        wait_for(&|| conversation.capture_status() == (true, CaptureState::Muted));
        conversation.request_preview(session, None);
        wait_for(&|| conversation.state().previewing.is_none());
        assert_eq!(conversation.capture_status(), (true, CaptureState::Muted));
        conversation.request_mute(session, false);
        wait_for(&|| conversation.capture_status() == (true, CaptureState::Open));
        conversation.end_from_window(session);
        assert!(
            listening
                .join()
                .unwrap()
                .unwrap()
                .unwrap()
                .contains("Voice conversation ended")
        );
        wait_for(&|| conversation.capture_status() == (false, CaptureState::Closed));
        conversation.stop();
    }

    #[test]
    fn idle_work_sleeps_mic_without_killing_session() {
        let now = Instant::now();
        let mut state = State {
            session: 1,
            is_open: true,
            work_active: true,
            capture: CaptureState::Open,
            sign_of_life: Some(now - SIGN_OF_LIFE - Duration::from_secs(5)),
            last_voice: Some(now),
            last_user_turn: Some(now - MIC_IDLE_SLEEP - Duration::from_secs(1)),
            last_work_heartbeat: Some(now),
            ..State::default()
        };
        assert!(state.session_alive());
        assert!(state.should_sleep_mic());
        state.sleep_mic();
        assert_eq!(state.capture, CaptureState::Sleeping);
        assert!(state.session_alive());
        assert!(state.is_open);
    }

    #[test]
    fn a_sleeping_mic_wakes_after_the_work_and_the_result() {
        let now = Instant::now();
        let mut state = State {
            is_open: true,
            work_active: true,
            mic_sleeping: true,
            capture: CaptureState::Sleeping,
            sign_of_life: Some(now),
            last_work_heartbeat: Some(now),
            last_user_turn: Some(now - MIC_IDLE_SLEEP),
            ..State::default()
        };
        assert!(!state.wake_mic(), "the work is not finished");
        state.work_active = false;
        state.speech.push_back(("It is done.".to_owned(), None));
        assert!(!state.wake_mic(), "the result has not been heard");
        state.speech.clear();
        assert!(state.wake_mic());
        assert_eq!(state.capture, CaptureState::Opening);
        // The next work gets its full quiet minute again.
        state.work_active = true;
        assert!(!state.should_sleep_mic());
    }

    #[test]
    fn the_end_of_work_does_not_undo_a_manual_mute() {
        let mut state = State {
            is_open: true,
            mic_sleeping: true,
            mute_requested: true,
            capture: CaptureState::Muted,
            sign_of_life: Some(Instant::now()),
            ..State::default()
        };
        assert!(state.wake_mic());
        assert!(state.mute_requested);
        assert_eq!(state.capture, CaptureState::Muted);
    }

    #[test]
    fn manual_mute_wins_over_sleep_and_explicit_resume_wakes() {
        let conversation = Arc::new(Conversation {
            state: Mutex::new(State {
                session: 3,
                is_open: true,
                work_active: true,
                mic_sleeping: true,
                capture: CaptureState::Sleeping,
                sign_of_life: Some(Instant::now()),
                last_work_heartbeat: Some(Instant::now()),
                ..State::default()
            }),
            changed: Condvar::new(),
            paused: Arc::default(),
            transcriber: Mutex::default(),
            shutdown: CancellationToken::new(),
            threads: Arc::default(),
        });
        // Explicit mute overrides auto-sleep.
        conversation.request_mute(3, true);
        assert_eq!(conversation.state().capture, CaptureState::Muting);
        assert!(conversation.state().mute_requested);
        // Explicit unmute clears both manual mute and auto-sleep.
        conversation.request_mute(3, false);
        let state = conversation.state();
        assert!(!state.mute_requested && !state.mic_sleeping);
        assert_eq!(state.capture, CaptureState::Opening);
        assert!(state.last_user_turn.is_some());
    }
}
