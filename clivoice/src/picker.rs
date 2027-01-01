use crate::{models, speech};
use anyhow::Result;
use std::{
    fs,
    sync::{Arc, mpsc},
    thread,
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Selection {
    pub id: u8,
    pub changed: Option<std::time::SystemTime>,
}

pub fn saved() -> Selection {
    models::home().map(|home| read(&home)).unwrap_or_default()
}

pub(crate) fn read(home: &std::path::Path) -> Selection {
    use std::io::Read;
    let Ok(mut file) = fs::File::open(home.join("voice-id.txt")) else {
        return Selection::default();
    };
    let mut value = String::new();
    let id = file
        .read_to_string(&mut value)
        .ok()
        .and_then(|_| value.trim().parse().ok())
        .filter(|&n| n < 10)
        .unwrap_or(0);
    Selection {
        id,
        changed: file.metadata().and_then(|m| m.modified()).ok(),
    }
}

pub(crate) fn save(home: &std::path::Path, id: u8) -> Result<()> {
    anyhow::ensure!(id < 10, "Invalid voice");
    models::write_private(&home.join("voice-id.txt"), id.to_string().as_bytes())
}

pub(crate) struct Picker {
    pub(crate) browsing: u8,
    message: String,
    jobs: Option<mpsc::Sender<(u8, u64, CancellationToken)>>,
    results: mpsc::Receiver<(u64, String)>,
    playing: Option<CancellationToken>,
    request: u64,
}

impl Picker {
    pub(crate) fn new(standalone: bool) -> Self {
        let (jobs, input) = mpsc::channel::<(u8, u64, CancellationToken)>();
        let (output, results) = mpsc::channel();
        let jobs = standalone.then(|| {
            thread::spawn(move || {
                let mut voice = None;
                for (id, request, cancel) in input {
                    if cancel.is_cancelled() {
                        continue;
                    }
                    let result = (|| -> Result<()> {
                        let _lease = crate::audio::claim_input()?;
                        if voice.is_none() {
                            voice = Some(speech::Voice::load()?);
                        }
                        voice
                            .as_ref()
                            .unwrap()
                            .preview(id, &mut None, &Arc::default(), &cancel)
                    })();
                    let _ = output.send((
                        request,
                        result.err().map(|e| format!("{e:#}")).unwrap_or_default(),
                    ));
                }
            });
            jobs
        });
        Self {
            browsing: saved().id,
            jobs,
            results,
            message: String::new(),
            playing: None,
            request: 0,
        }
    }
    pub(crate) fn audition(&mut self, id: u8) {
        self.stop();
        self.browsing = id;
        let Some(jobs) = &self.jobs else {
            return;
        };
        let token = CancellationToken::new();
        self.message.clear();
        self.request += 1;
        if jobs.send((id, self.request, token.clone())).is_ok() {
            self.playing = Some(token);
        } else {
            self.message = "Preview unavailable".into();
        }
    }
    pub(crate) fn stop(&mut self) {
        if let Some(token) = self.playing.take() {
            token.cancel();
        }
    }
    pub(crate) fn status(&mut self) -> &'static str {
        while let Ok((request, message)) = self.results.try_recv() {
            if request == self.request {
                self.message = message;
                self.playing = None;
            }
        }
        if !self.message.is_empty() {
            "Preview unavailable"
        } else if self.playing.is_some() {
            "Playing preview"
        } else {
            "Choose a voice"
        }
    }
}

impl Drop for Picker {
    fn drop(&mut self) {
        self.stop();
    }
}

// Give an existing conversation first chance to show its own controls.
pub(crate) fn request_path() -> Result<std::path::PathBuf> {
    Ok(models::home()?.join("show-voice-picker"))
}

/// Open the picker in the floating window: in the one of a running conversation,
/// or else in one of its own. There is never a second kind of window.
pub fn run() -> Result<()> {
    if crate::overlay::window_lease()?.is_none() {
        fs::write(request_path()?, b"show")?;
        return Ok(());
    }
    let mut command = std::process::Command::new(std::env::current_exe()?);
    command
        .arg("--voice-picker")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    crate::overlay::without_console(&mut command);
    command.spawn()?;
    Ok(())
}
