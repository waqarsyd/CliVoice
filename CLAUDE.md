# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## What this is

CliVoice: a voice capability layer for existing terminal coding agents. The developer speaks an instruction, the agent works normally with its usual text output, and the agent speaks a concise reply. It is meant for all users on Windows, macOS and Linux. `clivoice install` connects Claude Code, Codex, Gemini CLI, Qwen Code, Antigravity, GitHub Copilot CLI and OpenCode, but only Claude Code and Codex have been used in real conversations; see `AGENTS.md`.

## Current state

- `README.md`: a simple start page for the user, with a map of this folder. Keep it true when files move.
- `clivoice/`: the product, an MCP server in Rust.
- `app/`: the installed copy that Claude Code and Codex run, with its logs and double-click `.bat` files. Not source code. The models are in `app/models` if that folder exists, and otherwise in the user data folder (`%LOCALAPPDATA%\clivoice\data\models` on Windows).
- `AGENTS.md`: decisions, what has and has not been tested, and next steps. Read it first, and keep it and `clivoice/README.md` up to date.
- `docs/Voice_Bridge_V1_Handover.docx`: mission, constraints, roadmap and acceptance tests. Its Windows-first Python plan has been replaced by the Rust version; the rest still applies.
- `docs/CliVoice_Audit_2026-12-31.md`: the evidence behind the dated audit entries in `AGENTS.md`.
- `website/`: the static product page, in plain HTML, CSS and JavaScript with no build step. Its demo is simulated and silent. `orb.js` repeats the drawing in `overlay/compact.rs`, and `voice-widget.js` its controls, so change them together. What the page claims must match the tests in `AGENTS.md`. Every push to `master` that changes this folder puts it online at https://waqarsyd.github.io/CliVoice/ (`.github/workflows/website.yml`), so keep only public files in it.
- `old-prototypes/voice-mcp-poc/`: the original Python scaffold, kept only as a reference.
- `old-prototypes/voice-web-prototype/voice-prototype.html`: a browser demo with a **simulated** agent. A UI reference, not an integration.

To read the handover without Word, run from the repo root in Git Bash:

```bash
python -I -c "
import zipfile,re,sys,html
sys.stdout.reconfigure(encoding='utf-8')
x=zipfile.ZipFile(sys.argv[1]).read('word/document.xml').decode('utf8')
x=re.sub(r'</w:p>|<w:br/>','\n',x)
print(html.unescape(re.sub(r'<[^>]+>','',x)))" docs/Voice_Bridge_V1_Handover.docx
```

## Non-negotiable constraints

- The existing agent makes every decision, including when to listen and speak. Do not add another LLM, orchestrator, decision engine or replacement CLI, even to save tokens.
- Do not modify vendor CLIs. Integrate only through interfaces they support (MCP).
- Get explicit permission before recording from the microphone.
- Speech never approves destructive actions or bypasses the CLI's normal approvals.
- The CLI's text output is the source of truth; speech is a second channel.
- Do not claim continuous listening, barge-in or concurrent operation unless tested on real Windows hardware. Report passed, failed and untested checks separately.

## Architecture

**MCP server (`clivoice/src`).** One binary: with no arguments it serves MCP over stdio, and its subcommands (`install`, `setup`, `status`, `voices`, `learn`, `forget`, `listen`, `speak`) call the same code. Keep the tool contracts, `listen(say, language, wait_seconds, seconds, start)`, `speak(text, language, voice, speed)`, `voice_status()`, `voice_log(enabled)` and `voice_hook(event)`, unless a change is necessary and documented. Set `start` only when the user explicitly starts a voice conversation. `voice_hook` takes `WorkStarted`, `PostToolUse`, `WorkFinished` or `Stop`. Claude Code's hooks send `PostToolUse` and `Stop`, and its agent calls the other two; other clients call all four themselves.

- `conversation.rs` is the centre. One thread speaks from a queue and one listens for as long as the conversation lasts, sharing one `State` behind a mutex; the tools in `server.rs` only add to it or take from it. So `speak` returns at once, and what the user says during work waits for the next `listen`, `speak` or hook. Do not hold the lock while doing slow work. The models take about 2 GB, more after long pieces of speech (`LONGEST_PIECE`), and are released two minutes after a conversation ends.
- Between `WorkStarted` and `WorkFinished`, the microphone sleeps after 60 quiet seconds (`MIC_IDLE_SLEEP`) while the window and speaker stay open, and the session lasts 15 minutes without a heartbeat instead of two. Sleeping is separate from muting, and a manual mute wins. During the work only the user wakes it, with the microphone button. After `WorkFinished`, the next `listen` wakes it once its `say` has been heard (`wake_mic`), by the user's choice; `speak` and the hook events never do. Without `WorkStarted` none of this applies.
- The listening thread runs `audio.rs` (record at the device's own format, resampled to 16 kHz mono as it arrives), then `turn.rs` (when the user starts and has finished; it transcribes at pauses, before it is certain), with `transcribe.rs` (Qwen3-ASR) on a third thread. `polish.rs` joins the pieces and removes hesitations and repeated words from the finished turn, and tells a nod ("okay") from an instruction; it must never guess what a correction means, because that is the agent's job.
- A disconnected agent cancels the `shutdown` token, which recording and playback poll, so any new blocking work must poll it too. `Conversation::stop` then waits for the threads, because the speech library fails if the program ends while it works.
- The conversation loop is not in this code. The agent runs it, guided by text in three places that must agree: the server instructions in `server.rs`; `agents/claude-code/talk/SKILL.md`, which also defines the hooks that call `voice_hook`; and `agents/talk/SKILL.md`, for every other agent, which is also the MCP `talk` prompt and OpenCode's command. The skills are compiled into the program, so a change needs a rebuild, and reaches the installed copies (`~/.claude/skills`, `~/.agents/skills`) only through `install`. It replaces only files that contain the `Managed by CliVoice` line, so keep that line.
- `speech.rs` uses the natural voice if it is downloaded, prepared while the part before it plays, in as many steps as the time allows (`next_part`), and otherwise one system voice per platform: SAPI on Windows; `say` on macOS; `espeak-ng` on Linux. The natural voice is the one last chosen, either in the picker or with `speak(voice)`; the picker saves its choice in `voice-id.txt` in the user data folder, which running servers read before each sentence.
- `overlay.rs` runs the floating window as a child process (`--voice-overlay`). Its two-byte status updates contain activity and sound level, plus log, preview, capture and speaker mute states; all 16 bits are in use. The window sends one-byte commands back over stdout to mute or unmute the microphone or speaker, end the session, or request a preview. On Windows it is a fixed-size orb docked to a screen edge, drawn in `overlay/compact.rs`. On macOS and Linux it is a card in `overlay.rs`, whose resize grip uses the dominant drag axis and keeps it at 50–100% of `SIZE`. A change to one look does not reach the other. The server holds the window lease while its child is running. `clivoice voices` routes to the current owner or opens the same window on its own. `overlay::without_console` keeps background child processes out of the terminal. The server serializes live previews with its replies and pauses capture for each sample.
- `who.rs` applies the learned voice filter. New prints use an atomic user-private file named `my-voice.txt` in the data directory. Builds still read a legacy print beside the models, and `forget` removes both. A voice print is biometric data. Keep it on the computer and run real `learn` only after explicit consent.
- `echo.rs` removes the agent's own voice for people with loudspeakers: every output stream notes what it plays on a shared tape, and WebRTC's canceller (`sonora`) subtracts it in `Microphone::next`. It is off with headphones. Over loudspeakers only a learned voice may interrupt, because some echo always remains. The system voices do not pass through it.
- `install.rs` is the one-command setup. It uses the `mcp` commands of Claude Code and Codex, and edits the JSON settings of the others; existing entries must survive. It sets up every agent it finds on `PATH`, so a careless test changes the user's real settings. Give it a folder, and set `CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `GEMINI_CLI_HOME`, `QWEN_HOME`, `COPILOT_HOME` and `XDG_CONFIG_HOME` to temporary folders. Codex's skills (`~/.agents`) and all of Antigravity's settings (`~/.gemini/config`) cannot be redirected on Windows, so keep `codex` and `agy` off `PATH` there. Antigravity is also set up if `~/.gemini/config` or its own program folder exists.
- `log.rs` writes the development log, which is off unless `CLIVOICE_LOG` names a folder or the user turns it on with `voice_log`. It is on for this user, in `app/logs`: read the newest file first when they report a problem with listening or speaking. It holds their words, so never send it anywhere.
- `models.rs` pins model downloads by commit and SHA-256. Setup serializes writes per model, verifies cached files, and reports optional voice failures. `CLIVOICE_DATA_DIR` opens an isolated settings and lock directory for testing. `CLIVOICE_FAKE_MICROPHONE` also derives a separate capture lock next to its fixture.

To install a new release build, copy it to `app/clivoice.exe`. While a session is using that file it cannot be overwritten, but it can be renamed first. The user wants only current files in this folder: when no session uses it any more, delete the renamed copy (`app/clivoice-previous*.exe`), and run `cargo clean` when you have finished building. The program's full path is registered in `~/.claude.json` and `~/.codex/config.toml`, so moving or renaming this folder disconnects the agents until `install` (`app/Set up CliVoice.bat`) is run from the new place. It changes the path of an existing entry only if that program is gone.

Things that are easy to break:

- `run_at_full_speed` in `main.rs` must stay the first thing that runs. Without it, Windows slows the program down to about a third. A benchmark in a test has to call it too.
- Standard output carries MCP messages. Never print to it in server mode, including from child processes.
- Call `audio::prepare_thread` before any other audio or speech call on a thread. Without it, `cpal` sets another Windows COM mode, which is thought to be why opening a device failed after a headset reconnected.
- Bluetooth headsets invalidate audio streams when they switch between listening and playing. `Speaker` and `Microphone` reopen themselves; keep that working.
- `.cargo/config.toml` links the C++ runtime statically on Windows. Setting `RUSTFLAGS` overrides it.
- `/talk` and `listen` open the real microphone. To test without recording anyone, set `CLIVOICE_FAKE_MICROPHONE` to a WAV file, which also silences the speakers, and `CLIVOICE_OVERLAY=0` to keep the window away; for Claude Code, use `--strict-mcp-config` with a separate configuration that sets it.

**Web prototype.** One HTML file using the browser's `SpeechRecognition` and `speechSynthesis`. `submit()` returns a canned reply where a real agent would go. `reset()` increments `generation`, and pending reply and speech callbacks compare against it so that stale ones are dropped after an interrupt; preserve that check when changing the flow. Recognition stays on during playback, so the demo can hear its own voice and interrupt itself.

## Commands

Run from `clivoice/`. Build prerequisites are in its README.

```
cargo build --locked --release
cargo test --locked --release   # what users run; always time release builds
cargo test resampling_removes      # one test, by name
cargo test --release switch_voices -- --ignored --nocapture   # one that needs the models
cargo clippy --locked --release --all-targets -- -D warnings
cargo fmt --check
```

CI (`.github/workflows/check.yml`) runs these on Windows, Ubuntu and macOS with Rust 1.91.1. A newer local toolchain can report warnings that CI does not.

`scripts/package-windows.ps1` builds the ZIP for other people. Use it for anything that is shared: it removes this PC's paths and user name from the program, which a plain `cargo build` leaves in, and turns on Control Flow Guard.

The tests that need the downloaded models are ignored by default; the README says how to run them. Microphone and speaker behaviour has to be checked by hand, against section 5 of the handover.

Web prototype: open `old-prototypes/voice-web-prototype/voice-prototype.html` in Chrome or Edge.
