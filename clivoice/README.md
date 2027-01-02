# CliVoice

Voice for the AI coding agent you already use. You talk, the agent says what it is going to do and starts doing it, tells you how it is going, and hears you while it works. The agent does all the thinking and the work; CliVoice is an MCP server that only gives it ears and a voice.

| Tool | What it does |
|---|---|
| `listen` | Returns the next thing the user says, as text. Can say something first (`say`). The first call opens the microphone, which stays open between calls |
| `speak` | Says text aloud while the agent carries on working |
| `voice_status` | Checks the microphone, speaker, voice and speech model without recording |
| `voice_log` | Enables or disables the local text development log in the running server |
| `voice_hook` | Lets Claude Code's hooks pass on speech during work. Agents call it with `WorkStarted` and `WorkFinished` around long work, so that the microphone can sleep. Other clients also call it with `Stop` when ending the conversation |

Everything runs on your computer: speech recognition with Qwen3-ASR 0.6B (30 languages, and mixtures such as Hinglish), and a natural voice with Supertonic 3 (31 languages, including English and Hindi). Audio is never uploaded or saved to disk. The transcript goes to your agent, as if you had typed it.

## Use

Double-click the program, or run:

```
clivoice install
```

It asks which languages you speak the first time (names such as `English, Hindi` are fine), copies itself to your user data folder when needed, and downloads about 1.2 GB of models. It verifies downloaded models on later setup runs and repairs files that fail verification. If an optional voice model cannot be installed, setup reports which feature is unavailable and the app can use the system voice. See the [model notices](../docs/Model_Notices.md). The installer connects the supported CLIs it finds, repairs stale executable paths, preserves existing options, and returns a failure status if agent registration fails. `clivoice install FOLDER` sets the installation folder. Run `clivoice status` to check devices and models.

| Agent | Start talking | Enable development logging |
|---|---|---|
| Claude Code | `/talk` | `/log` |
| Codex CLI | `$talk` or **talk** in `/skills` | `$log` or **log** in `/skills` |
| Gemini CLI and Qwen Code | `/talk` once the CliVoice MCP prompts are discovered | `/log` |
| Antigravity (terminal and desktop), GitHub Copilot CLI and OpenCode | `/talk` | `/log` |

During a voice conversation you can say "log" to save text diagnostics in the current voice server. CliVoice returns the file path. The window shows **Log on** or **Log off**, including inside its voice picker. `CLIVOICE_LOG` can enable logging automatically in each new server process. The **×** button ends capture even when the agent is busy. Voice status reports the conversation and microphone stream separately.

If OpenCode uses commented JSON or both global configuration files, the installer adds the talk command and asks you to register the server through OpenCode's MCP settings.

To remove CliVoice, remove the `clivoice` MCP server in each connected agent, remove the CliVoice talk skill or command installed for that agent, then delete the program folder.

The next two sections are for setting it up by hand. The speech models are kept in a `models` folder next to the program if there is one, and otherwise in your user data folder. `clivoice setup` downloads them.

### Claude Code

Register it, with the languages you speak:

```
claude mcp add --scope user clivoice -e CLIVOICE_LANGUAGES=en,hi -- /path/to/clivoice
```

Copy `agents/claude-code/talk` and `agents/log` into `~/.claude/skills/`. In a new session, type `/talk` to start a conversation or `/log` to enable development logging.

- **The microphone stays open while the agent works,** but sleeps after a quiet minute of long work (`Working · mic off`). Spoken updates continue, and you can click the microphone to talk. It opens again by itself when the agent has told you the result and waits for your answer. Mute and voice previews also pause capture. Say goodbye, cancel the waiting tool call in your terminal, or use the floating window's X to close capture. Capture also closes after about three minutes of silence or two minutes without a voice tool call.
- **With headphones or a headset you can interrupt** by speaking. With loudspeakers, interruption requires a saved voice print (see below). It passed a live test on Windows laptop speakers. The first word can still be misheard, especially amid other voices.
- What you say during work reaches the agent between its steps, so it can take several seconds before it reacts.
- Ask how the work is going in your own words. The agent uses the meaning of your question to answer with its latest result and what is still in progress. The talk instructions also ask the agent to say meaningful milestones, findings and blockers aloud as they happen.
- During a long stretch of continuous speech, CliVoice can send a marked partial transcript while it waits for a pause. The agent gets the complete turn when you finish speaking.
- The floating window’s X ends the voice session, stops listening and speaking, and releases the audio models. Use the talk command again when you want to reopen it. The connected agent remains available for a new conversation.
- On Windows, click the orb to open the controls. The plus shows conversation and logging status. The voice picker and the separate speaker and microphone mute buttons are in the same bar. Click the orb again or press Esc while the bar is focused to collapse it.

### If other people talk near you

First-time interactive setup offers voice learning after the speech models are ready. Choose **Yes** and press Enter when you are ready to speak. You can skip it and choose the reply voice from the floating window, or run voice learning later. Unattended installs skip the recording prompt.

```
clivoice learn
```

From a terminal, press Enter to start the 25-second recording. CliVoice discards the audio and saves a numeric voice print in the user data directory. It also recognizes a print saved next to the models by older versions. The filter applies from the next conversation and can miss your voice or admit background speech. `clivoice forget` removes the print from both locations.

### Other agents

Register the executable as a local stdio MCP server named `clivoice`. If your client exposes MCP prompts as slash commands, use its `talk` prompt from the command picker. If it supports global custom commands or Agent Skills, use the [portable talk skill](agents/talk/SKILL.md) as the template. In a tool-only MCP client, type "Start a CliVoice conversation." Set the client's tool timeout to at least 130 seconds if it has a shorter default. The client handles approvals for calling its tools.

### Settings

These are environment variables:

- `CLIVOICE_LANGUAGES`: the languages you speak, such as `en,hi`. Text in the script of any other language is then taken for background noise and ignored. By default any language is accepted.
- `CLIVOICE_HEADPHONES`: `1` if you use headphones, `0` if you use loudspeakers. Only needed if your device describes itself wrongly.
- `CLIVOICE_WORDS` replaces the default spelling hints `CLI Voice,Codex` with a list such as `Kubernetes,FastAPI,Asha`. An empty list disables hints.
- `CLIVOICE_MICROPHONE`: an exact or unique partial input name, such as `Webcam`. If that device is unavailable or the name is ambiguous, CliVoice reports the problem and keeps capture closed. Using a separate microphone can keep Bluetooth earbuds in high-quality playback mode.
- `CLIVOICE_INPUT`: set to `verbatim` to keep hesitations and repeated words.
- `CLIVOICE_LOG`: a folder for a log of what was heard, ignored and said, with times. Setting it enables logging when the server starts. If the variable is unset, `/log` or `$log` starts logging in the `logs` folder of the installation. The log stays on your computer and holds your words as text.
- `CLIVOICE_OVERLAY`: set to `0` to hide the floating voice window. It opens with the microphone during a conversation and closes when the microphone closes.
- `CLIVOICE_MODELS`: another folder for the speech models.
- `CLIVOICE_DATA_DIR`: use a separate directory for voice settings and session locks. Useful for isolated testing.

`clivoice listen` and `clivoice speak "Hello"` try the microphone and speakers without an agent.

## Build

Needs [Rust](https://rustup.rs) 1.91 or later and a C++ compiler.

- **Windows:** Visual Studio Build Tools with the C++ workload.
- **Linux:** the ALSA development package (`libasound2-dev` on Debian and Ubuntu). `speak` also needs `espeak-ng` installed.
- **macOS:** the Xcode command line tools. The terminal app needs microphone permission.

```
cargo build --locked --release
```

The executable is `target/release/clivoice.exe` on Windows and `target/release/clivoice` on macOS and Linux. Run it with `install` after building. The Windows packaging script builds a remapped binary and writes a ZIP plus a SHA-256 checksum. Specify a local code-signing certificate and timestamp server for a signed package. [Windows packaging script](scripts/package-windows.ps1)

The CI workflow runs a locked release build, tests, and Clippy on Windows, Ubuntu, and macOS. See [AGENTS.md](../AGENTS.md) for the platform and client checks that have actually run.

## Test

```
cargo test --locked --release
```

The model and device tests are ignored by default. To run the model tests, use `cargo test --locked --release speech::tests -- --ignored` with `CLIVOICE_MODELS` pointing to the downloaded files. Set `CLIVOICE_FAKE_MICROPHONE` to a silent WAV and run `cargo test --locked --release capture_stays_closed -- --ignored` to verify capture, preview, mute and window stop together. The separate speaker identification test needs the WAV fixtures under `CLIVOICE_TEST_VOICES`. [Sherpa ONNX fixture release](https://github.com/k2-fsa/sherpa-onnx/releases/tag/speaker-recongition-models)

To test whole conversations without recording anyone, set `CLIVOICE_FAKE_MICROPHONE` to a WAV file. It is heard once, from the moment the microphone would have opened, and then silence. Leave quiet at the start for the greeting. Nothing is played aloud then. `CLIVOICE_FAKE_ECHO=0.3`, with `CLIVOICE_HEADPHONES=0`, lets it also hear the agent, as over loudspeakers. `clivoice learn` then reads that file too, and keeps the voice print next to it instead of replacing yours.
