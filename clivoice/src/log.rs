//! A log for developing CliVoice: what it heard, what it made of it, what it
//! said, and when. It holds the user's words, so it starts off unless
//! CLIVOICE_LOG names a folder. The user can also turn it on during a session.

use std::{
    fmt,
    fs::File,
    io::Write,
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

use anyhow::{Context, Result};

use crate::models;

/// The open log, if enabled. It can change while the voice server is running.
static LOG: OnceLock<Mutex<Option<(PathBuf, File)>>> = OnceLock::new();

pub(crate) const DESCRIPTION: &str = "Enable or disable the CliVoice development log";
pub(crate) const SKILL: &str = include_str!("../agents/log/SKILL.md");
pub(crate) const CODEX_POLICY: &str = include_str!("../agents/log/agents/openai.yaml");

/// Add a line to the log, if it is on.
macro_rules! log {
    ($event:literal, $($detail:tt)*) => {
        if crate::log::enabled() {
            crate::log::write($event, format_args!($($detail)*));
        }
    };
}
pub(crate) use log;

fn configured_folder() -> Option<PathBuf> {
    std::env::var_os("CLIVOICE_LOG")
        .filter(|folder| !folder.is_empty())
        .map(PathBuf::from)
}

fn state() -> &'static Mutex<Option<(PathBuf, File)>> {
    LOG.get_or_init(|| {
        let log = configured_folder().and_then(|folder| match create(&folder) {
            Ok(log) => Some(log),
            Err(error) => {
                // Standard output belongs to MCP.
                eprintln!("The development log could not be created: {error}");
                None
            }
        });
        Mutex::new(log)
    })
}

pub(crate) fn enabled() -> bool {
    state().lock().unwrap().is_some()
}

pub(crate) fn path() -> Option<PathBuf> {
    state()
        .lock()
        .unwrap()
        .as_ref()
        .map(|(path, _)| path.clone())
}

pub(crate) fn set_enabled(enable: bool) -> Result<Option<PathBuf>> {
    let mut log = state().lock().unwrap();
    if !enable {
        if let Some((_, mut file)) = log.take() {
            write_line(&mut file, "LOG OFF", format_args!("disabled by the user"));
        }
        return Ok(None);
    }
    if log.is_none() {
        let folder = if let Some(folder) = configured_folder() {
            folder
        } else {
            let executable = std::env::current_exe()?;
            if executable.with_file_name("models").is_dir() {
                executable.with_file_name("logs")
            } else {
                models::home()?.join("logs")
            }
        };
        let (path, mut file) = create(&folder).with_context(|| {
            format!("Could not open the development log in {}", folder.display())
        })?;
        write_line(&mut file, "LOG ON", format_args!("enabled by the user"));
        *log = Some((path, file));
    }
    Ok(log.as_ref().map(|(path, _)| path.clone()))
}

fn create(folder: &Path) -> std::io::Result<(PathBuf, File)> {
    let folder = std::path::absolute(folder)?;
    std::fs::create_dir_all(&folder)?;
    let time = jiff::ZonedDateTime::now().strftime("%Y-%m-%d_%H-%M-%S");
    let path = folder.join(format!("voice_{time}_{}.txt", std::process::id()));
    let mut options = File::options();
    options.append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options.open(&path)?;
    Ok((path, file))
}

pub fn write(event: &str, detail: fmt::Arguments) {
    if let Some((_, file)) = state().lock().unwrap().as_mut() {
        write_line(file, event, detail);
    }
}

fn write_line(file: &mut File, event: &str, detail: fmt::Arguments) {
    let time = jiff::ZonedDateTime::now().strftime("%H:%M:%S%.3f");
    // One line for each event, whatever was said. A full disk must not stop
    // the conversation.
    let detail = detail.to_string().replace(['\r', '\n'], " / ");
    let _ = file.write_all(line(&time, event, &detail).as_bytes());
}

fn line(time: &dyn fmt::Display, event: &str, detail: &str) -> String {
    format!("{time}  {event:<12} {detail}\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_line_up() {
        assert_eq!(
            line(&"10:00:00.000", "TURN", "Stop."),
            "10:00:00.000  TURN         Stop.\r\n"
        );
    }
}
