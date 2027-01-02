mod audio;
mod conversation;
mod echo;
mod install;
mod log;
mod models;
mod overlay;
mod picker;
mod polish;
mod server;
mod speech;
mod talk;
mod transcribe;
mod turn;
mod who;

use std::{
    io::{IsTerminal, stdin},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use tokio_util::sync::CancellationToken;

use conversation::Conversation;

const USAGE: &str = "\
Voice tools for AI coding agents.

Usage: clivoice [COMMAND]

With no command, runs as an MCP server for a coding agent.

Commands:
  install [FOLDER]  Set up the speech models and connect installed coding agents
  setup             Only download the speech models (about 1.2 GB, once)
  status            Check the microphone, speaker, voice and speech model
  voices            Preview and choose a natural voice
  learn             Learn your voice, to ignore other people. Records you once
  forget            Delete what it learned about your voice
  listen [SECONDS]  Print what you say. Stops when you do, or after SECONDS
  speak TEXT        Say TEXT aloud
  help              Show this message";

/// Windows saves power on programs without a window of their own, by keeping them
/// on its slowest cores. That made everything here take three times as long.
#[cfg(windows)]
fn run_at_full_speed() {
    use windows::Win32::System::Threading::{
        GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
        ProcessPowerThrottling, SetProcessInformation,
    };
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    // SAFETY: the pointer and the size describe `state`, which outlives the call.
    let result = unsafe {
        SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&raw const state).cast(),
            size_of_val(&state) as u32,
        )
    };
    // Older versions of Windows do not have this, and work without it.
    if let Err(error) = result {
        crate::log::log!("SPEED", "Windows may save power on this program: {error}");
    }
}

#[cfg(not(windows))]
fn run_at_full_speed() {}

fn main() -> Result<()> {
    run_at_full_speed();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let never = CancellationToken::new();
    match args[..] {
        // An agent connects through a pipe, so a terminal means that a person
        // opened the program, perhaps by double-clicking it.
        [] if stdin().is_terminal() => {
            if models::are_installed() {
                println!(
                    "CliVoice lets you talk to coding agents.\n\nPress Enter to connect your installed agents and add their talk commands, or close this window."
                );
            } else {
                println!(
                    "CliVoice lets you talk to coding agents.\n\nPress Enter to install it (about 1.2 GB), or close this window."
                );
            }
            let mut answer = String::new();
            let result = if stdin().read_line(&mut answer)? == 0 {
                Ok(())
            } else {
                install::install(None)
            };
            if let Err(error) = &result {
                println!("\nNot finished: {error:#}");
            }
            println!("\nPress Enter to close.");
            stdin().read_line(&mut String::new())?;
            result
        }
        // MCP dispatch is asynchronous. Audio, inference and blocking tool
        // work already run on their own threads.
        [] => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(server::serve()),
        ["--voice-overlay"] => overlay::run(),
        ["--voice-picker"] => overlay::run_picker(),
        ["voices"] => picker::run(),
        ["install"] => install::install(None),
        ["install", folder] => install::install(Some(folder)),
        ["setup"] => models::install_all(),
        ["status"] => {
            println!("{}", server::status());
            Ok(())
        }
        ["learn"] => learn(&never),
        ["forget"] => {
            println!(
                "{}",
                if who::forget()? {
                    "Your voice print is deleted. Everyone will be heard again."
                } else {
                    "There is no voice print."
                }
            );
            Ok(())
        }
        ["listen"] => listen(None, never),
        ["listen", seconds] => {
            let seconds = seconds.parse().context("SECONDS must be a whole number")?;
            listen(Some(seconds), never)
        }
        ["speak", ref words @ ..] if !words.is_empty() => {
            eprintln!("Speaking through {}...", audio::describe_output()?);
            let conversation = Conversation::new(never);
            conversation.speak(words.join(" "), None)?;
            let result = conversation.finish_speaking();
            conversation.stop();
            result
        }
        ["help" | "--help" | "-h"] => {
            println!("{USAGE}");
            Ok(())
        }
        ["version" | "--version" | "-V"] => {
            println!("CliVoice {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        _ => bail!("Unknown command.\n\n{USAGE}"),
    }
}

const LESSON: Duration = Duration::from_secs(25);

fn learn(never: &CancellationToken) -> Result<()> {
    models::SPEAKER
        .path()
        .context("Voice learning needs the optional speaker model")?;
    audio::describe_input()?;
    println!(
        "\
Use the microphone you normally use. Speak in your own language or read the
passage below. If you finish early, read it again. Choose a quiet room where
you are the only person speaking.

  Hello, this is my voice. I want to talk to my computer while I work.
  Please create a small website, and tell me when it is ready.
  Stop, that is not what I wanted. Change the colour to blue.
  Now run the tests and explain what went wrong.
  नमस्ते, यह मेरी आवाज़ है। मुझे एक नया फ़ोल्डर बनाना है।
  अब यह फ़ाइल खोलो और मुझे बताओ कि इसमें क्या लिखा है।

It records for {} seconds, keeps a voice print on this computer, and throws the
recording away. `clivoice forget` deletes the voice print.
",
        LESSON.as_secs()
    );
    if stdin().is_terminal() {
        println!("Press Enter when you are ready, or type skip to go back.");
        let mut ready = String::new();
        anyhow::ensure!(
            stdin().read_line(&mut ready)? != 0 && ready.trim().is_empty(),
            "Voice learning was cancelled"
        );
    } else if audio::fake_microphone().is_none() {
        bail!("Run `clivoice learn` in an interactive terminal to confirm microphone recording");
    }
    audio::prepare_thread();
    let _capture = audio::claim_input()?;
    let mut microphone = audio::Microphone::open(never)?;
    println!("Recording. Read aloud now.");
    let wanted = LESSON.as_secs() as usize * audio::SAMPLE_RATE as usize;
    let mut samples = Vec::with_capacity(wanted);
    while samples.len() < wanted {
        samples.extend(microphone.next(never)?);
    }
    drop(microphone);
    let agreement = who::learn(&samples)?;
    println!(
        "Done. Your voice is saved ({:.0}% of it sounded like one person). It is used from the next conversation.",
        agreement * 100.0
    );
    Ok(())
}

fn listen(seconds: Option<u64>, never: CancellationToken) -> Result<()> {
    let options = server::ListenRequest {
        say: None,
        start: true,
        language: None,
        wait_seconds: server::default_wait(),
        seconds,
    };
    eprintln!("Speak after the beep.");
    let conversation = Conversation::new(never.clone());
    let result = server::listen(&conversation, options, &never);
    conversation.stop();
    println!("{}", result?);
    Ok(())
}
