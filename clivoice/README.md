# CliVoice

Voice for the AI coding agent you already use. You talk, the agent says what it is going to do and starts doing it, tells you how it is going, and hears you while it works. The agent does all the thinking and the work; CliVoice is an MCP server that only gives it ears and a voice.

| Tool | What it does |
|---|---|
| `listen` | Returns the next thing the user says, as text. Can say something first (`say`). The first call opens the microphone, which stays open between calls |
| `speak` | Says text aloud while the agent carries on working |
| `voice_status` | Checks the microphone, speaker, voice and speech model without recording |
| `voice_log` | Enables or disables the local text development log in the running server |
| `voice_hook` | Lets Claude Code's hooks pass on speech during work. Other clients call it with `Stop` when ending the conversation |

Everything runs on your computer: speech recognition with Qwen3-ASR 0.6B (30 languages, and mixtures such as Hinglish), and a natural voice with Supertonic 3 (31 languages, including English and Hindi). Audio is never uploaded or saved to disk. The transcript goes to your agent, as if you had typed it.

## Use

Double-click the program, or run:

```
clivoice install
```

It asks which languages you speak the first time (names such as `English, Hindi` are fine), copies itself to your user data folder when needed, and downloads the speech models once (about 1.2 GB). It connects supported CLIs on your PATH and prints the command to use in a new session. Rerun it after installing another CLI. Existing MCP entries and unrelated talk commands are kept, but if the program has been moved, they are pointed to where it is now. If Codex has no CliVoice tool timeout, the installer adds one for the longer listens. `clivoice install FOLDER` puts the program somewhere else. `clivoice status` checks that the audio devices and models are ready.

| Agent | Start talking | Enable development logging |
|---|---|---|
| Claude Code | `/talk` | `/log` |
| Codex CLI | `$talk` or **talk** in `/skills` | `$log` or **log** in `/skills` |
| Gemini CLI and Qwen Code | `/talk` once the CliVoice MCP prompts are discovered | `/log` |
| Antigravity (terminal and desktop), GitHub Copilot CLI and OpenCode | `/talk` | `/log` |

During a voice conversation you can say "log" to start recording text diagnostics in the current voice server. CliVoice returns the file path. The floating window shows **Log on** or **Log off**. Ask the agent to turn CliVoice logging off when you are done. `CLIVOICE_LOG` can still enable logging automatically in each new server process.

If OpenCode uses commented JSON or both global configuration files, the installer adds the talk command and asks you to register the server through OpenCode's MCP settings.

To remove CliVoice, remove the `clivoice` MCP server in each connected agent, remove the CliVoice talk skill or command installed for that agent, then delete the program folder.

The next two sections are for setting it up by hand. The speech models are kept in a `models` folder next to the program if there is one, and otherwise in your user data folder. `clivoice setup` downloads them.

### Claude Code

Register it, with the languages you speak:

```
claude mcp add --scope user clivoice -e CLIVOICE_LANGUAGES=en,hi -- /path/to/clivoice
```

Copy `agents/claude-code/talk` and `agents/log` into `~/.claude/skills/`. In a new session, type `/talk` to start a conversation or `/log` to enable development logging.

- **The microphone is open during the whole conversation,** also while the agent works. It closes when you say goodbye, when you press Esc while the agent is waiting for you, when nobody has spoken for about three minutes, or two minutes after the agent last used a tool.
- **With headphones or a headset you can interrupt** by speaking. With loudspeakers you can do so once it has learned your voice (see below), but your first word may be misheard, and this has only been tested by simulation. Before that, the microphone is ignored while the agent speaks; press Esc instead.
- What you say during work reaches the agent between its steps, so it can take several seconds before it reacts.

### If other people talk near you

```
clivoice learn
```

This shows some text to read aloud and records you once, for 25 seconds. From the next conversation on, only your voice counts: other people are ignored, and do not interrupt the agent. It keeps a voice print, which is a list of numbers in `my-voice.txt` next to the models. The recording is thrown away, and nothing leaves your computer. `clivoice forget` deletes the voice print, and then everyone is heard again. If it ignores you, run `learn` again with the microphone you normally use. It is a filter, not a lock: do not rely on it for security.

### Other agents

Register the executable as a local stdio MCP server named `clivoice`. If your client exposes MCP prompts as slash commands, use its `talk` prompt from the command picker. If it supports global custom commands or Agent Skills, use the [portable talk skill](agents/talk/SKILL.md) as the template. In a tool-only MCP client, type "Start a CliVoice conversation." Set the client's tool timeout to at least 130 seconds if it has a shorter default. The client handles approvals for calling its tools.

### Settings

These are environment variables:

- `CLIVOICE_LANGUAGES`: the languages you speak, such as `en,hi`. Text in the script of any other language is then taken for background noise and ignored. By default any language is accepted.
- `CLIVOICE_HEADPHONES`: `1` if you use headphones, `0` if you use loudspeakers. Only needed if your device describes itself wrongly.
- `CLIVOICE_WORDS` replaces the default spelling hints `CLI Voice,Codex` with a list such as `Kubernetes,FastAPI,Asha`. An empty list disables hints.
- `CLIVOICE_MICROPHONE`: part of the name of the microphone to use, such as `Webcam`, instead of the default one. Bluetooth earbuds sound like a telephone while their own microphone is open. With another microphone they keep their full quality.
- `CLIVOICE_INPUT`: set to `verbatim` to keep hesitations and repeated words.
- `CLIVOICE_LOG`: a folder for a log of what was heard, ignored and said, with times. Setting it enables logging when the server starts. If the variable is unset, `/log` or `$log` starts logging in the `logs` folder of the installation. The log stays on your computer and holds your words as text.
- `CLIVOICE_OVERLAY`: set to `0` to hide the floating voice window. It opens with the microphone during a conversation and closes when the microphone closes.
- `CLIVOICE_MODELS`: another folder for the speech models.

`clivoice listen` and `clivoice speak "Hello"` try the microphone and speakers without an agent.

## Build

Needs [Rust](https://rustup.rs) 1.91 or later and a C++ compiler.

- **Windows:** Visual Studio Build Tools with the C++ workload.
- **Linux:** the ALSA development package (`libasound2-dev` on Debian and Ubuntu). `speak` also needs `espeak-ng` installed.
- **macOS:** the Xcode command line tools. The terminal app needs microphone permission.

```
cargo build --release
```

The program is `target/release/clivoice`. Only Windows has been built and run so far, and the code for the others only checked by the compiler; see `AGENTS.md` for what has been tested.

## Test

```
cargo test
```

Six tests need the downloaded models or a speaker: `cargo test --release -- --ignored`. One of them also needs recordings of three people: put the WAV files from the [sherpa-onnx speaker model release](https://github.com/k2-fsa/sherpa-onnx/releases/tag/speaker-recongition-models) in a folder, and name it in `CLIVOICE_TEST_VOICES`. Set `CLIVOICE_MODELS` if they are not in your user data folder.

To test whole conversations without recording anyone, set `CLIVOICE_FAKE_MICROPHONE` to a WAV file. It is heard once, from the moment the microphone would have opened, and then silence. Leave quiet at the start for the greeting. Nothing is played aloud then. `CLIVOICE_FAKE_ECHO=0.3`, with `CLIVOICE_HEADPHONES=0`, lets it also hear the agent, as over loudspeakers. `clivoice learn` then reads that file too, and keeps the voice print next to it instead of replacing yours.
