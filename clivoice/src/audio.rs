//! The microphone, delivered as 16 kHz mono samples, and the speaker.

use std::{
    collections::VecDeque,
    f64::consts::PI,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow, bail};
use cpal::{
    Device, DeviceType, ErrorKind, FromSample, Sample, SampleFormat, SizedSample, Stream,
    SupportedStreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use tokio_util::sync::CancellationToken;

use crate::echo::{self, EchoCanceller, Recorder};

pub const SAMPLE_RATE: u32 = 16_000;

/// How long a device may do nothing before it counts as broken. Bluetooth ones
/// are slow to start.
const STALL: Duration = Duration::from_secs(5);

/// How long to keep trying to reopen a device. Bluetooth headsets disappear for
/// a moment whenever they switch between listening and playing.
const RECOVERY: Duration = Duration::from_secs(4);

/// Put this thread in the mode that Windows needs for opening audio devices.
/// The audio library would otherwise choose another, and opening a device has
/// failed with "Cannot change thread mode" after a Bluetooth headset
/// reconnected. It lasts until the thread ends.
pub fn prepare_thread() {
    #[cfg(windows)]
    {
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        thread_local!(static READY: () = {
            // Failure means that the thread already has a mode, which cannot be changed.
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        });
        READY.with(|()| ());
    }
}

/// Whether a device was lost in a way that reopening it can fix.
fn is_recoverable(error: &cpal::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::StreamInvalidated | ErrorKind::DeviceNotAvailable | ErrorKind::DeviceBusy
    )
}

/// Try to open a device until it works, `RECOVERY` has passed or `cancel` fires.
fn keep_trying<T>(cancel: &CancellationToken, open: impl Fn() -> Result<T>) -> Result<T> {
    keep_trying_while(cancel, || true, open)?.context("Opening the audio device was cancelled")
}

fn keep_trying_while<T>(
    cancel: &CancellationToken,
    wanted: impl Fn() -> bool,
    open: impl Fn() -> Result<T>,
) -> Result<Option<T>> {
    let deadline = Instant::now() + RECOVERY;
    while !cancel.is_cancelled() && wanted() {
        match open() {
            Err(_) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(200));
            }
            result => return result.map(Some),
        }
    }
    Ok(None)
}

fn chosen_input(host: &cpal::Host, wanted: &str) -> Result<Device> {
    let keyword = wanted.to_lowercase();
    let matches = host.input_devices()?.filter_map(|device| {
        let description = device.description().ok()?;
        let name = description.name();
        name.to_lowercase()
            .contains(&keyword)
            .then(|| (device, name.to_owned()))
    });
    let mut matches: Vec<_> = matches.collect();
    if matches
        .iter()
        .any(|(_, name)| name.to_lowercase() == keyword)
    {
        matches.retain(|(_, name)| name.to_lowercase() == keyword);
    }
    match matches.len() {
        0 => bail!(
            "The microphone selected by CLIVOICE_MICROPHONE ({wanted}) is unavailable. Reconnect it or change the setting"
        ),
        1 => Ok(matches.pop().unwrap().0),
        _ => {
            let names: Vec<_> = matches.into_iter().map(|(_, name)| name).collect();
            bail!(
                "CLIVOICE_MICROPHONE ({wanted}) matches more than one input: {}. Use a unique device name",
                names.join(", ")
            );
        }
    }
}

/// Whether listening makes everything sound like a telephone. A Bluetooth
/// headset has to do so while its own microphone is open.
pub fn has_call_quality() -> bool {
    if fake_microphone().is_some() {
        return false;
    }
    let Ok((input, config)) = default_input() else {
        return false;
    };
    let product = |device: &Device| {
        let name = device.description().ok()?.name().to_owned();
        Some(name.rsplit_once('(')?.1.to_owned())
    };
    config.sample_rate() <= 16_000
        && product(&input).is_some_and(|input| {
            default_output().is_ok_and(|output| product(&output) == Some(input))
        })
}

fn default_input() -> Result<(Device, SupportedStreamConfig)> {
    prepare_thread();
    let host = cpal::default_host();
    let choice = std::env::var("CLIVOICE_MICROPHONE").unwrap_or_default();
    let device = match choice.trim() {
        "" => host.default_input_device().context(
            "No microphone found. Connect one and make it the default input device in the system sound settings",
        )?,
        wanted => chosen_input(&host, wanted)?,
    };
    let config = device
        .default_input_config()
        .context("The selected microphone could not be opened")?;
    Ok((device, config))
}

/// A recording that stands in for the microphone, to test whole conversations
/// without recording anyone. Nothing is heard from the speakers then, either.
pub fn fake_microphone() -> Option<PathBuf> {
    std::env::var_os("CLIVOICE_FAKE_MICROPHONE").map(PathBuf::from)
}

pub(crate) fn claim_input() -> Result<std::fs::File> {
    let path = match fake_microphone() {
        Some(path) => path.with_extension("microphone.lock"),
        None => crate::models::home()?.join("microphone.lock"),
    };
    crate::models::try_lock(&path)?.context("Another CliVoice session is using the microphone. End that conversation before starting a new one")
}

/// Describe the default microphone without recording from it.
pub fn describe_input() -> Result<String> {
    if let Some(path) = fake_microphone() {
        return Ok(format!("the recording {}", path.display()));
    }
    let (device, config) = default_input()?;
    Ok(format!(
        "{} ({} Hz, {} channel(s))",
        device.description()?.name(),
        config.sample_rate(),
        config.channels()
    ))
}

/// Name the device that the system plays sound through.
pub fn describe_output() -> Result<String> {
    Ok(default_output()?.description()?.name().to_owned())
}

fn default_output() -> Result<Device> {
    prepare_thread();
    cpal::default_host().default_output_device().context(
        "No speakers or headphones found. Connect some and make them the default output device in the system sound settings",
    )
}

/// Whether only the user hears the sound, through headphones or a headset. If
/// not, the microphone hears it too, and it cannot be told from the user.
/// CLIVOICE_HEADPHONES=1 or 0 corrects a device that describes itself wrongly.
pub fn output_is_private() -> bool {
    if let Some(value) = std::env::var_os("CLIVOICE_HEADPHONES") {
        return value == "1";
    }
    default_output()
        .and_then(|device| Ok(device.description()?.device_type()))
        .is_ok_and(|kind| {
            matches!(
                kind,
                DeviceType::Headphones
                    | DeviceType::Headset
                    | DeviceType::Earpiece
                    | DeviceType::Handset
                    | DeviceType::HearingAid
            )
        })
}

#[derive(Default)]
struct Capture {
    mono: Vec<f32>,
    error: Option<cpal::Error>,
}

/// The default microphone, recording from when it is opened until it is dropped.
pub struct Microphone {
    /// `None` if a recording stands in for the microphone.
    _stream: Option<Stream>,
    capture: Arc<Mutex<Capture>>,
    resampler: Resampler,
    /// `None` while the user has headphones on.
    echo: Option<EchoCanceller>,
}

impl Microphone {
    pub fn open(cancel: &CancellationToken) -> Result<Self> {
        keep_trying(cancel, Self::try_open)
    }

    pub fn open_while(
        cancel: &CancellationToken,
        wanted: impl Fn() -> bool,
    ) -> Result<Option<Self>> {
        keep_trying_while(cancel, wanted, Self::try_open)
    }

    fn try_open() -> Result<Self> {
        if let Some(path) = fake_microphone() {
            return Self::play_recording(path.to_str().context("The path is not Unicode")?);
        }
        let (device, config) = default_input()?;
        let capture = Arc::default();
        let stream = match config.sample_format() {
            SampleFormat::I8 => open_input::<i8>(&device, &config, &capture),
            SampleFormat::I16 => open_input::<i16>(&device, &config, &capture),
            SampleFormat::I32 => open_input::<i32>(&device, &config, &capture),
            SampleFormat::U8 => open_input::<u8>(&device, &config, &capture),
            SampleFormat::U16 => open_input::<u16>(&device, &config, &capture),
            SampleFormat::F32 => open_input::<f32>(&device, &config, &capture),
            SampleFormat::F64 => open_input::<f64>(&device, &config, &capture),
            other => bail!("The microphone uses an unsupported sample format ({other})"),
        }?;
        stream.play().context("Recording could not be started")?;
        Ok(Self {
            _stream: Some(stream),
            capture,
            resampler: Resampler::new(config.sample_rate(), SAMPLE_RATE),
            echo: None,
        })
    }

    /// Hear a WAV file, once and then silence, instead of the microphone. For
    /// testing whole conversations without recording anyone.
    fn play_recording(path: &str) -> Result<Self> {
        let wave = sherpa_onnx::Wave::read(path).context("The recording could not be read")?;
        let samples = resample(wave.samples(), wave.sample_rate() as u32, SAMPLE_RATE);
        let capture: Arc<Mutex<Capture>> = Arc::default();
        let listener = Arc::downgrade(&capture);
        // How much of what is played this microphone hears, such as 0.3.
        let echo: f32 = std::env::var("CLIVOICE_FAKE_ECHO")
            .ok()
            .and_then(|gain| gain.parse().ok())
            .unwrap_or(0.0);
        std::thread::spawn(move || {
            let (started, mut sent) = (Instant::now(), 0);
            while let Some(capture) = listener.upgrade() {
                let due = (started.elapsed().as_secs_f64() * f64::from(SAMPLE_RATE)) as usize;
                let echo = echo::echo_of_played(due - sent, echo);
                let heard = (sent..due)
                    .zip(echo)
                    .map(|(n, echo)| samples.get(n).copied().unwrap_or(0.0) + echo);
                capture.lock().unwrap().mono.extend(heard);
                sent = due;
                drop(capture);
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        Ok(Self {
            _stream: None,
            capture,
            resampler: Resampler::new(SAMPLE_RATE, SAMPLE_RATE),
            echo: None,
        })
    }

    /// Wait for more audio and return it as 16 kHz mono.
    pub fn next(&mut self, cancel: &CancellationToken) -> Result<Vec<f32>> {
        self.next_while(cancel, || true)?
            .context("Recording was cancelled")
    }

    pub fn next_while(
        &mut self,
        cancel: &CancellationToken,
        wanted: impl Fn() -> bool,
    ) -> Result<Option<Vec<f32>>> {
        let deadline = Instant::now() + STALL;
        while !cancel.is_cancelled() && wanted() {
            let mut capture = self.capture.lock().unwrap();
            if let Some(error) = capture.error.take() {
                drop(capture);
                if !is_recoverable(&error) || Instant::now() > deadline {
                    return Err(anyhow!(error).context("The microphone stopped working"));
                }
                let had_echo = self.echo.is_some();
                let Some(reopened) = Self::open_while(cancel, &wanted)? else {
                    return Ok(None);
                };
                *self = reopened;
                self.remove_echo(had_echo);
                continue;
            }
            if !capture.mono.is_empty() {
                let mono = std::mem::take(&mut capture.mono);
                drop(capture);
                let heard = self.resampler.push(&mono);
                return Ok(Some(match &mut self.echo {
                    Some(echo) => echo.clean(&heard),
                    None => heard,
                }));
            }
            if Instant::now() > deadline {
                bail!("The microphone is not delivering any audio. Check that it is connected");
            }
            drop(capture);
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(None)
    }

    /// Whether to remove the sound of the speakers. Without any echo, it could
    /// only do harm.
    pub fn remove_echo(&mut self, remove: bool) {
        if remove != self.echo.is_some() {
            self.echo = remove.then(EchoCanceller::new);
        }
    }

    /// Forget audio that was recorded but not yet returned.
    pub fn clear(&mut self) {
        self.capture.lock().unwrap().mono.clear();
    }
}

fn open_input<T>(
    device: &Device,
    config: &SupportedStreamConfig,
    capture: &Arc<Mutex<Capture>>,
) -> Result<Stream>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels());
    let (on_data, on_error) = (capture.clone(), capture.clone());
    device
        .build_input_stream(
            (*config).into(),
            move |data: &[T], _: &_| {
                let frames = data.chunks_exact(channels).map(|frame| {
                    frame.iter().map(|&s| f32::from_sample(s)).sum::<f32>() / channels as f32
                });
                on_data.lock().unwrap().mono.extend(frames);
            },
            move |error: cpal::Error| {
                if !is_notice(&error) {
                    on_error.lock().unwrap().error = Some(error);
                }
            },
            None,
        )
        .context("The microphone could not be opened")
}

/// The loudest moment in `samples`, in decibels below the maximum possible.
/// Digital silence is negative infinity.
pub fn loudness(samples: &[f32]) -> f32 {
    20.0 * samples
        .iter()
        .fold(0.0_f32, |max, s| max.max(s.abs()))
        .log10()
}

// Only the energy of the buffer handed to the device, never queued speech.
static OUTPUT_LEVEL: AtomicU8 = AtomicU8::new(0);
static SPEAKER_MUTED: AtomicBool = AtomicBool::new(false);

pub(crate) fn output_level() -> u8 {
    if speaker_muted() {
        0
    } else {
        OUTPUT_LEVEL.load(Ordering::Relaxed)
    }
}

pub(crate) fn set_speaker_muted(muted: bool) {
    SPEAKER_MUTED.store(muted, Ordering::Relaxed);
    if muted {
        OUTPUT_LEVEL.store(0, Ordering::Relaxed);
    }
}

pub(crate) fn speaker_muted() -> bool {
    SPEAKER_MUTED.load(Ordering::Relaxed)
}

pub(crate) fn energy(samples: &[f32]) -> u8 {
    let power = samples.iter().map(|s| s * s).sum::<f32>() / samples.len().max(1) as f32;
    ((power.log10() * 10. + 56.) * (31. / 44.))
        .round()
        .clamp(0., 31.) as u8
}

/// How loud the voice in `samples` is, and the quiet around it, in decibels. A
/// voice close to the microphone stands out more than one across the room.
pub fn voice_and_background(samples: &[f32]) -> (f32, f32) {
    let mut levels: Vec<_> = samples
        .as_chunks::<{ SAMPLE_RATE as usize / 20 }>()
        .0
        .iter()
        .map(|part| {
            let power = part.iter().map(|s| s * s).sum::<f32>() / part.len() as f32;
            10.0 * power.log10()
        })
        .collect();
    levels.sort_by(f32::total_cmp);
    let at = |tenths| {
        let index = levels.len() * tenths / 10;
        levels.get(index).copied().unwrap_or(f32::NEG_INFINITY)
    };
    (at(9), at(1))
}

/// The default speakers or headphones. Sound stops when this is dropped.
pub struct Speaker {
    _stream: Stream,
    playback: Arc<Mutex<Playback>>,
    rate: u32,
    /// Plays silence while set, and then carries on where it was.
    paused: Arc<AtomicBool>,
}

#[derive(Default)]
struct Playback {
    queue: VecDeque<f32>,
    error: Option<cpal::Error>,
}

impl Speaker {
    /// Sound fades out and in over this long, because a sudden stop clicks.
    const FADE: f32 = 0.03;
    /// Sound that has left the queue takes this long to be heard.
    const LATENCY: Duration = Duration::from_millis(250);

    pub fn open(paused: &Arc<AtomicBool>, cancel: &CancellationToken) -> Result<Self> {
        keep_trying(cancel, || Self::try_open(paused))
    }

    fn try_open(paused: &Arc<AtomicBool>) -> Result<Self> {
        let device = default_output()?;
        let config = device
            .default_output_config()
            .context("The speaker could not be opened")?;
        let playback = Arc::default();
        let stream = match config.sample_format() {
            SampleFormat::I16 => open_output::<i16>(&device, &config, &playback, paused),
            SampleFormat::I32 => open_output::<i32>(&device, &config, &playback, paused),
            SampleFormat::U8 => open_output::<u8>(&device, &config, &playback, paused),
            SampleFormat::U16 => open_output::<u16>(&device, &config, &playback, paused),
            SampleFormat::F32 => open_output::<f32>(&device, &config, &playback, paused),
            other => bail!("The speaker uses an unsupported sample format ({other})"),
        }?;
        stream.play().context("Playback could not be started")?;
        Ok(Self {
            _stream: stream,
            playback,
            rate: config.sample_rate(),
            paused: paused.clone(),
        })
    }

    /// Queue mono sound to be played after anything already queued.
    pub fn play(&self, samples: &[f32], rate: u32) {
        let samples = resample(samples, rate, self.rate);
        self.playback.lock().unwrap().queue.extend(samples);
    }

    /// How many seconds of sound are still to be played.
    pub fn seconds_left(&self) -> f32 {
        self.playback.lock().unwrap().queue.len() as f32 / self.rate as f32
    }

    /// Wait until everything queued has been heard, or until `cancel` fires,
    /// which discards the rest. Returns how many seconds were not heard. If the
    /// device changes, carry on from the same point on the new one.
    pub fn finish(&mut self, cancel: &CancellationToken) -> Result<f32> {
        let mut remaining = usize::MAX;
        let mut progress = Instant::now();
        loop {
            let (length, error) = {
                let mut playback = self.playback.lock().unwrap();
                if cancel.is_cancelled() {
                    let unheard = playback.queue.len() as f32 / self.rate as f32;
                    let fade = (self.rate as f32 * Self::FADE) as usize;
                    // Sound that is paused has faded out already.
                    let is_paused = self.paused.load(Ordering::Relaxed);
                    playback.queue.truncate(if is_paused { 0 } else { fade });
                    for (n, sample) in playback.queue.iter_mut().enumerate() {
                        *sample *= 1.0 - n as f32 / fade as f32;
                    }
                    return Ok(unheard);
                }
                (playback.queue.len(), playback.error.take())
            };
            if let Some(error) = error {
                if !is_recoverable(&error) || progress.elapsed() > STALL {
                    return Err(anyhow!(error).context("The speaker stopped working"));
                }
                let next = Self::open(&self.paused, cancel)?;
                let unheard = std::mem::take(&mut self.playback.lock().unwrap().queue);
                next.play(&Vec::from(unheard), self.rate);
                *self = next;
                remaining = usize::MAX;
                continue;
            }
            if length == 0 {
                break;
            }
            if length < remaining || self.paused.load(Ordering::Relaxed) {
                remaining = length;
                progress = Instant::now();
            }
            if progress.elapsed() > STALL {
                bail!("The speaker is not playing anything. Check that it is connected");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        std::thread::sleep(Self::LATENCY);
        Ok(0.0)
    }
}

fn open_output<T>(
    device: &Device,
    config: &SupportedStreamConfig,
    playback: &Arc<Mutex<Playback>>,
    paused: &Arc<AtomicBool>,
) -> Result<Stream>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels());
    let (on_data, on_error, paused) = (playback.clone(), playback.clone(), paused.clone());
    let mut recorder = Recorder::new(config.sample_rate());
    let mut played = Vec::new();
    let is_silent = fake_microphone().is_some();
    let fade = 1.0 / (config.sample_rate() as f32 * Speaker::FADE);
    let mut volume = 1.0_f32;
    let mut mute_gain = if speaker_muted() { 0.0_f32 } else { 1.0_f32 };
    device
        .build_output_stream(
            (*config).into(),
            move |data: &mut [T], _: &_| {
                played.clear();
                let is_paused = paused.load(Ordering::Relaxed);
                let is_muted = speaker_muted();
                if is_paused && volume == 0.0 {
                    data.fill(T::from_sample(0.0));
                    played.resize(data.len() / channels, 0.0);
                } else {
                    let mut playback = on_data.lock().unwrap();
                    for frame in data.chunks_mut(channels) {
                        volume = if is_paused {
                            (volume - fade).max(0.0)
                        } else {
                            (volume + fade).min(1.0)
                        };
                        mute_gain = if is_muted {
                            (mute_gain - fade).max(0.0)
                        } else {
                            (mute_gain + fade).min(1.0)
                        };
                        let sample = playback.queue.pop_front().unwrap_or(0.0) * volume * mute_gain;
                        frame.fill(T::from_sample(if is_silent { 0.0 } else { sample }));
                        played.push(sample);
                    }
                }
                OUTPUT_LEVEL.store(
                    if is_muted && mute_gain == 0.0 {
                        0
                    } else {
                        energy(&played)
                    },
                    Ordering::Relaxed,
                );
                recorder.note(&played);
            },
            move |error: cpal::Error| {
                if !is_notice(&error) {
                    on_error.lock().unwrap().error = Some(error);
                }
            },
            None,
        )
        .context("The speaker could not be opened")
}

/// Whether the stream carries on after this error.
fn is_notice(error: &cpal::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::DeviceChanged | ErrorKind::Xrun | ErrorKind::RealtimeDenied
    )
}

/// A short sound that tells the user what the microphone is doing.
#[derive(Clone, Copy)]
pub enum Chime {
    /// Rising: start talking.
    Listening,
    /// Falling: that was heard.
    Heard,
}

impl Chime {
    const LENGTH: Duration = Duration::from_millis(240);
    const RATE: u32 = 24_000;

    /// Start playing. The sound stops if the returned speaker is dropped.
    pub fn play(self) -> Result<Speaker> {
        // Without retrying: a missed chime is better than a long delay.
        let speaker = Speaker::try_open(&Arc::default())?;
        speaker.play(&self.samples(), Self::RATE);
        Ok(speaker)
    }

    fn samples(self) -> Vec<f32> {
        let notes = match self {
            Self::Listening => [660.0, 880.0],
            Self::Heard => [880.0, 660.0],
        };
        let length = (Self::LENGTH.as_secs_f64() / 2.0 * f64::from(Self::RATE)) as u32;
        notes
            .into_iter()
            .flat_map(|hz| {
                (0..length).map(move |n| {
                    // Fade each note in and out, because abrupt edges click.
                    let envelope = (PI * f64::from(n) / f64::from(length)).sin();
                    let wave = (2.0 * PI * hz * f64::from(n) / f64::from(Self::RATE)).sin();
                    (0.2 * envelope * wave) as f32
                })
            })
            .collect()
    }
}

/// Convert a complete recording between sample rates.
pub fn resample(input: &[f32], from: u32, to: u32) -> Vec<f32> {
    let mut resampler = Resampler::new(from, to);
    let mut output = resampler.push(input);
    // Push out what the filter is still holding back.
    output.extend(resampler.push(&vec![0.0; resampler.kernels[0].len() / 2]));
    output
}

/// Converts between sample rates, piece by piece, with a windowed-sinc filter.
/// The filter also removes frequencies that the lower rate cannot represent.
pub struct Resampler {
    /// Output sample `n` sits at input position `n * step / phases`, so only
    /// `phases` distinct sets of filter weights are ever needed.
    kernels: Vec<Vec<f32>>,
    step: usize,
    /// Input that later output still depends on.
    pending: Vec<f32>,
    /// Where in `pending` the next output starts, in units of `1 / phases`.
    position: usize,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        let divisor = gcd(from, to);
        let (step, phases) = ((from / divisor) as usize, (to / divisor) as usize);
        if step == phases {
            return Self {
                kernels: vec![vec![1.0]],
                step,
                pending: Vec::new(),
                position: 0,
            };
        }
        let cutoff = 0.95 * (f64::from(to) / f64::from(from)).min(1.0);
        let half = (16.0 / cutoff).ceil() as i32;
        let kernels = (0..phases)
            .map(|phase| {
                let fraction = phase as f64 / phases as f64;
                let weights: Vec<f64> = (1 - half..=half)
                    .map(|tap| {
                        let x = f64::from(tap) - fraction;
                        let window = 0.5 + 0.5 * (PI * x / f64::from(half + 1)).cos();
                        sinc(cutoff * x) * window
                    })
                    .collect();
                let total: f64 = weights.iter().sum();
                weights.iter().map(|w| (w / total) as f32).collect()
            })
            .collect();
        Self {
            kernels,
            step,
            // Silence before the start, so that the first output lines up with the first input.
            pending: vec![0.0; half as usize - 1],
            position: 0,
        }
    }

    pub fn push(&mut self, input: &[f32]) -> Vec<f32> {
        self.pending.extend_from_slice(input);
        let phases = self.kernels.len();
        let mut output = Vec::with_capacity(input.len() * phases / self.step + 1);
        loop {
            let kernel = &self.kernels[self.position % phases];
            let start = self.position / phases;
            let Some(samples) = self.pending.get(start..start + kernel.len()) else {
                break;
            };
            output.push(kernel.iter().zip(samples).map(|(w, s)| w * s).sum());
            self.position += self.step;
        }
        self.pending.drain(..self.position / phases);
        self.position %= phases;
        output
    }
}

fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        1.0
    } else {
        (PI * x).sin() / (PI * x)
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn meter_tracks_quiet_and_loud_speech() {
        use super::energy;
        assert_eq!(energy(&[0.; 256]), 0);
        assert_eq!(energy(&[]), 0);
        assert!(energy(&[0.01, -0.01]) > 0);
        assert!(energy(&[0.1, -0.1]) > energy(&[0.01, -0.01]));
        assert_eq!(energy(&[1.]), 31);
    }
    use super::*;

    fn tone(hz: f64, rate: u32, seconds: f64) -> Vec<f32> {
        (0..(seconds * f64::from(rate)) as usize)
            .map(|n| (2.0 * PI * hz * n as f64 / f64::from(rate)).sin() as f32)
            .collect()
    }

    /// Peak level, ignoring the edges where the filter has no input to work with.
    fn peak(samples: &[f32]) -> f32 {
        let edge = samples.len() / 10;
        samples[edge..samples.len() - edge]
            .iter()
            .fold(0.0, |max, s| max.max(s.abs()))
    }

    #[test]
    fn resampling_keeps_speech_frequencies() {
        for rate in [8_000, 16_000, 44_100, 48_000, 96_000] {
            let output = resample(&tone(1_000.0, rate, 0.5), rate, SAMPLE_RATE);
            let expected = tone(1_000.0, SAMPLE_RATE, 0.5);
            assert_eq!(output.len(), expected.len(), "{rate} Hz");
            let difference: Vec<f32> = output.iter().zip(&expected).map(|(a, b)| a - b).collect();
            assert!(
                peak(&difference) < 0.01,
                "{rate} Hz: off by {}",
                peak(&difference)
            );
        }
    }

    #[test]
    fn resampling_in_pieces_gives_the_same_result() {
        let input = tone(440.0, 44_100, 0.5);
        let whole = Resampler::new(44_100, SAMPLE_RATE).push(&input);
        let mut resampler = Resampler::new(44_100, SAMPLE_RATE);
        let pieces: Vec<f32> = input
            .chunks(101)
            .flat_map(|piece| resampler.push(piece))
            .collect();
        assert_eq!(pieces, whole);
    }

    #[test]
    fn resampling_removes_frequencies_that_would_alias() {
        let output = resample(&tone(12_000.0, 48_000, 0.5), 48_000, SAMPLE_RATE);
        assert!(peak(&output) < 0.01, "leaked {}", peak(&output));
    }

    #[test]
    fn resampling_empty_input_is_empty() {
        assert!(resample(&[], 48_000, SAMPLE_RATE).is_empty());
    }

    #[test]
    fn a_voice_stands_out_from_the_background() {
        let part = |level: f32| (0..16_000).map(move |n| if n % 2 == 0 { level } else { -level });
        let samples: Vec<_> = part(0.001).chain(part(0.1)).collect();
        let (voice, background) = voice_and_background(&samples);
        assert!((voice + 20.0).abs() < 0.1 && (background + 60.0).abs() < 0.1);
        assert_eq!(voice_and_background(&[]).0, f32::NEG_INFINITY);
    }

    #[test]
    fn loudness_is_in_decibels() {
        assert_eq!(loudness(&[0.0, -1.0, 0.5]), 0.0);
        assert!((loudness(&[0.1]) + 20.0).abs() < 0.01);
        assert_eq!(loudness(&[0.0; 4]), f32::NEG_INFINITY);
    }

    #[test]
    fn chimes_are_quiet_and_fade_at_both_ends() {
        for chime in [Chime::Listening, Chime::Heard] {
            let samples = chime.samples();
            assert_eq!(samples.len(), 5_760);
            assert!(samples[0].abs() < 0.001 && samples[5_759].abs() < 0.001);
            let loudest = samples.iter().fold(0.0_f32, |max, s| max.max(s.abs()));
            assert!((0.15..=0.2).contains(&loudest));
        }
    }

    /// Plays only silence.
    #[test]
    #[ignore = "needs speakers or headphones"]
    fn speakers_open_on_any_thread_and_survive_device_changes() {
        let live = CancellationToken::new();
        let silence = vec![0.0; 4_800];
        for round in 0..4 {
            std::thread::scope(|scope| {
                let work = || {
                    for _ in 0..4 {
                        describe_output().unwrap();
                        let mut speaker = Speaker::open(&Arc::default(), &live).unwrap();
                        speaker.play(&silence, 48_000);
                        speaker.finish(&live).unwrap();
                    }
                };
                // One thread on its own, then several together.
                (0..=round).for_each(|_| drop(scope.spawn(work)));
            });
        }

        let mut speaker = Speaker::open(&Arc::default(), &live).unwrap();
        speaker.play(&vec![0.0; 48_000], 48_000);
        speaker.playback.lock().unwrap().error = Some(ErrorKind::StreamInvalidated.into());
        let started = Instant::now();
        speaker.finish(&live).unwrap();
        assert!(
            started.elapsed() > Duration::from_millis(900),
            "the rest was not played"
        );
    }
}
