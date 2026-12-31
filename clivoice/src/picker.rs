use crate::{models, speech};
use anyhow::Result;
use std::{fs, sync::mpsc, thread};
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
    fs::create_dir_all(home)?;
    let temp = home.join(format!("voice-id-{}.tmp", std::process::id()));
    fs::write(&temp, id.to_string())?;
    fs::rename(temp, home.join("voice-id.txt"))?;
    Ok(())
}

pub(crate) struct Picker {
    pub(crate) browsing: u8,
    message: String,
    jobs: mpsc::Sender<(u8, CancellationToken)>,
    results: mpsc::Receiver<String>,
    playing: Option<(u8, CancellationToken)>,
}

impl Picker {
    pub(crate) fn new() -> Self {
        let (jobs, input) = mpsc::channel::<(u8, CancellationToken)>();
        let (output, results) = mpsc::channel();
        thread::spawn(move || {
            let mut voice = None;
            for (id, cancel) in input {
                if cancel.is_cancelled() {
                    continue;
                }
                let result = (|| -> Result<()> {
                    if voice.is_none() {
                        voice = Some(speech::Voice::load()?);
                    }
                    speech::set_voice(Some(id), None).map_err(anyhow::Error::msg)?;
                    voice.as_ref().unwrap().preview(&cancel)
                })();
                let _ = output.send(result.err().map(|e| format!("{e:#}")).unwrap_or_default());
            }
        });
        Self {
            browsing: saved().id,
            jobs,
            results,
            message: String::new(),
            playing: None,
        }
    }
    pub(crate) fn audition(&mut self, id: u8) {
        self.stop();
        self.browsing = id;
        let token = CancellationToken::new();
        self.message.clear();
        if self.jobs.send((id, token.clone())).is_ok() {
            self.playing = Some((id, token));
        } else {
            self.message = "Preview unavailable".into();
        }
    }
    pub(crate) fn stop(&mut self) {
        if let Some((_, token)) = self.playing.take() {
            token.cancel();
        }
    }
    pub(crate) fn status(&mut self) -> &'static str {
        while let Ok(message) = self.results.try_recv() {
            self.message = message;
        }
        if !self.message.is_empty() {
            "Preview unavailable"
        } else {
            "Choose a voice"
        }
    }
}

// Give an existing conversation first chance to show its own controls.
pub(crate) fn request_path() -> Option<std::path::PathBuf> {
    Some(models::home().ok()?.join("show-voice-picker"))
}

/// Open the picker in the floating window: in the one of a running conversation,
/// or else in one of its own. There is never a second kind of window.
pub fn run() -> Result<()> {
    if let Some(path) = request_path()
        && fs::write(&path, b"show").is_ok()
    {
        for _ in 0..20 {
            thread::sleep(std::time::Duration::from_millis(40));
            if !path.exists() {
                return Ok(());
            }
        }
        if fs::remove_file(&path).is_err() && !path.exists() {
            return Ok(());
        }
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
