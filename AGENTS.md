# CliVoice: decisions and progress

Goal: give existing AI coding agents a voice through a small set of tools, without changing the agents. `docs/Voice_Bridge_V1_Handover.docx` has the full mission, constraints and acceptance tests.

## Decisions

- **2026-12-30: Rust, not Python.** CliVoice should be for everyone, on Windows, macOS and Linux, and simple to install. This replaces the handover's Windows-first Python plan. `old-prototypes/voice-mcp-poc/` stays as a reference.
- **2026-12-30: talking and working at the same time, ahead of the handover's V2.** The aim is what ChatGPT, Claude and Gemini do in their voice modes: "okay, I'll create it", and the work starts. It is built from their public documentation, not by taking their apps apart. So `speak` returns at once, and the microphone stays open from the first `listen` until the conversation ends.
- **The agent runs the conversation,** by calling `listen` again after each turn. In Claude Code the `/talk` skill tells it how, and allows only the three voice tools without asking. Every other approval stays as it was.
- **The talk startup uses the client's own command interface.** Claude Code, Gemini CLI, Qwen Code, Antigravity CLI, GitHub Copilot CLI and OpenCode use `/talk`. Current Codex CLI uses the `$talk` skill, also listed under `/skills`. The Rust server exposes an MCP `talk` prompt for clients that support MCP prompts. Fresh registration, reruns, and preservation of existing Codex settings and unrelated talk skills passed with temporary files. The live Windows Codex test is recorded in Audit remediation.
- **Starting a conversation is the consent to keep the microphone open,** also during work. It closes at goodbye, on Esc during `listen`, after about three minutes in which nobody speaks, or two minutes after the last sign of life from the agent.
- **A fourth tool, `voice_hook`, was necessary.** Claude Code can only be told something in the middle of its work by a hook, and hooks can call an MCP tool. The `/talk` skill defines two: after each tool, to pass on what the user said, and at the end of the turn, to close the microphone. Other agents get the same news in the result of `speak`. Claude Code's channels were not used: they are a preview, and wait for the next turn.
- **Interruption by voice needs headphones or a learned voice.** Over loudspeakers, WebRTC's echo canceller (`sonora`, BSD, plain Rust) removes most of the agent's voice, and only the user's learned voice may interrupt, so that the rest cannot. Without a learned voice, the microphone is ignored while the agent speaks. If no voice is learned, speech pauses when anyone makes a sound, and goes on if it was not words.
- **One command installs everything,** and an already connected agent keeps its settings.
- **One `listen` stays under two minutes,** because Claude Code moves longer tool calls to the background.
- **A turn ends after 0.7 s of silence if the words sound complete, or 1.1 s once the user has spoken for 8 s, otherwise after 1.4 s, and after 2.2 s at a word such as "and" or "the".** Recognition starts as soon as the detector reports silence, after about 0.2 s.
- **The agent judges whether a transcript makes sense.** CliVoice only drops sounds such as "hmm", text in the script of a language that the user does not speak, and what the speech model makes up from noise: its own list of hints, "language Chinese", and the same phrase five times or more.
- **Speech recognition is Qwen3-ASR 0.6B, not Whisper `small`.** On the same generated clips it was as fast and got Hindi almost perfectly right, where Whisper made spelling mistakes. Parakeet v3 was twice as fast but has no Hindi. Licence: Apache 2.0. It also needs no CMake or libclang to build.
- **The speech model is downloaded by `clivoice setup`,** not by the first `listen`. Agents limit how long a tool call may take, and a 1 GB download could exceed that.
- **`voice_status` reports problems as text** for each part, instead of failing at the first.
- **The natural voice is Supertonic 3, through sherpa-onnx.** It covers Hindi, needs no GPL code, and has static libraries for all three systems. The code is MIT; the model has an OpenRAIL licence, whose use restrictions must be passed on to users. The system voice is the fallback.
- **The Windows build includes the C++ runtime,** so it runs on PCs that do not have it installed.
- **2026-12-31: tidy up speech the way Google Rambler does, but without a second AI.** `polish.rs` removes hesitations, words and phrases said twice, and full stops in the middle of a sentence. It leaves "very very", numbers, "no, no" and anything quoted alone. Which correction wins is left to the agent, which the talk instructions now explain.
- **2026-12-31: never tell the speech model the language from the start.** Told that it is English, it wrote "The system." for plain noise. It is told only for a second try, when Hindi came out in Urdu script, or a loud voice in a language that the user does not speak.
- **2026-12-31: the program opts out of Windows' power saving for programs without a window.** That made recognition and speech two to three times slower. Both now use 4 threads, because more were slower.
- **2026-12-31: a gap is worse than a less polished sentence.** `speech.rs` measures how fast the computer is, and gives each part 12, 8 or 5 steps and one or more sentences, so that it is ready in time.
- **2026-12-31: "okay" and "yeah" do not stop the agent.** They reach it once it has finished speaking. Without a voice print, the agent also speaks on if a sound turns out not to be words, instead of staying silent for as long as a television is on.
- **2026-12-31: only one window, by the user's wish.** The voice picker is inside the floating window, also outside a conversation, and its own larger window is gone. Child processes open no console.
- **2026-12-31: the floating window shows whether the log is on, and can be made smaller,** both by the user's wish. The size it had is the largest; the smallest is half of it, and it remembers the choice.
- **2026-12-31: the floating window keeps its look, by the user's choice,** after comparing it with the designs in `docs/Floating_Window_Designs.html` and `docs/Floating_Window_Waves.html`. Only the voice became a small button beside the microphone, and the status the large text.
- **2026-12-31: only the newest `listen` gets what the user says.** Claude Code moves a running call to the background when the user types, and a second `listen` then waited beside it. The old one took the user's words, and Claude read them 80 s later. An older call now ends as soon as a newer one starts.
- **2026-12-31: the user must see and hear at once that they were heard.** The window says "Got it" when the agent has been told, and the talk instructions ask for `speak` before anything else and for short tool calls, because a correction only arrives between them.
- **2026-12-31: speech is recognised in pieces of at most 14 s, not 28 s,** cut at the quietest moment if there is no pause. The recognition library keeps the memory that its longest piece needed. `max_total_len` made almost no difference.
- **2026-12-31: `/voices` in every supported CLI,** as an MCP prompt for Gemini CLI and Qwen Code, and as a command file for OpenCode.
- **2026-12-31: Antigravity's own time limit is kept.** Its documentation gives three minutes for each tool call, so the 130 s that `install` used to write made it shorter. The terminal and desktop versions share the settings in `~/.gemini/config`, so `install` also looks for that folder and for `agy` outside `PATH`.
- **2026-12-31: one setup for every agent.** `app/Set up CliVoice.bat` runs `install`, and replaces the shortcut that only connected Codex. `install` asks for languages by name and only the first time, keeps a program where it is if an agent already uses it, and corrects the path of an entry whose program is gone.
- **2026-12-31: one key for every CLI, in the terminal and not in CliVoice.** On the user's PC, Alt+Shift+S in Windows Terminal (`settings.json`, action `User.startCliVoice`) types `Start a CliVoice conversation`, then End (`\u001b[F`), then Enter. The End key matters: without it Codex, Gemini CLI and Qwen Code take the fast text for a paste and do not send it. Tested with the same characters in a simulated terminal, not with the key itself: sent in Claude Code 2.1.358, Codex 0.180.0, Qwen Code 0.35.1, OpenCode 1.19.6 and Copilot CLI 1.0.129; Gemini CLI 0.74.1 needs one more Enter. Claude Code and Codex then called CliVoice; the other four were tested without it. `install` does not set this key up. The user also has Alt+S for `/talk` in Claude Code (`~/.claude/keybindings.json`) and Alt+S, then 1, for `$talk` in Codex (`~/.codex/config.toml`).
- **2026-12-31: the models are released two minutes after a conversation.** They kept about 2 GB for as long as the agent was open.
- **2026-12-31: `speak` also accepts `say`, and `listen` accepts `text`.** Codex mixed them up, and ended the conversation at the error. The documented names have not changed.
- **2026-12-31: speech follows the user's language, and the screen stays in English,** by the user's wish. They speak Hinglish, and want code, answers and quotes in English. The talk instructions say so in all three places, and it can be changed by asking.
- **The development log is off by default and holds text, not sound.** The user asked for it, to find mistakes and gaps in real use, and only for developing this tool. Each line has a time and an event, such as `RECOGNISED` with the loudness of the voice and of the background, `NO WORDS` for a false alarm, or `GAP` when the microphone delivered nothing.
- **Push each verified batch to GitHub as it finishes.** The user resumes work from this repository when switching coding agents. Use the configured GitHub author identity for Waqar. Claude Code's project settings turn off its automatic commit co-author trailer.

## Verified on Windows 11, 2026-12-30

"Simulated" means computer-generated speech in place of the microphone (`CLIVOICE_FAKE_MICROPHONE`), on an i7-14700.

| Check | Result |
|---|---|
| Release build, 33 tests, Clippy | Passed |
| English and Hindi recognition of the natural voice | Passed: 1.1 s and 2.2 s for 3.3 s of speech |
| Reply time, from the end of speech to the text reaching the agent | 1.1 to 1.3 s, simulated, English |
| `speak` returns at once and is heard while other calls run | Passed |
| One-word turns ("Yes.", "Stop."), a pause in mid-sentence, speech while the models load | Passed, simulated |
| Interrupting speech; "mm" does not interrupt; ignored with loudspeakers | Passed, simulated |
| Microphone closes at the end of the turn, when `listen` is cancelled, and after two minutes without the agent | Passed, simulated |
| Clean exit when the agent disconnects during speech | Passed |
| `/talk` in Claude Code 2.1.358: builds a small website while talking, and changes its colour when asked during the work | Passed three times, simulated. In the two runs where the request came through the hook, Claude acted on it one step late, 12 to 16 s after it was delivered; why is not known |
| Fresh `setup` | Passed |
| Bluetooth earbuds are recognised as headphones | Passed with Noise Buds VS104 |

### First conversation by a person with this version, 2026-12-30

About 14 turns with Noise Buds VS104, in Claude Code, in English and Hindi. There was no log yet, so this is from the transcripts.

- **Worked:** it heard the user's real voice, spoke, worked and was interrupted, and Codex CLI was installed during it.
- **Failed: background voices.** About five turns were other people or a video, some of them in Chinese or Portuguese, and at least two of them interrupted the agent. The user reports that voice detection is not correct. Silero VAD finds any speech, not only the user's.
- **Failed: wrong words.** the old name "Voice Bridge" became "oil bridge", and "Codex" became "core text".
- **Failed: a turn ended too early,** at "give me briefing for."

### Second conversation, with the log, 2026-12-30

- **Loudness cannot tell the user from others.** What the user says they said came in at -8, -9, -23 and -34 dB, and other voices, many recognised as Chinese, at -20 to -51 dB. A filter that learned the user's loudness was built, worked in simulation, and was removed the same day, because it would have ignored the user. It is uncertain who spoke in some turns, since others may have answered questions meant for the user.
- **Other voices interrupted the agent several times,** and kept the user from hearing its greeting.
- **CliVoice was mispronounced by the voice,** so `speech.rs` now spells it out, for every agent. The recogniser is given names such as Codex and CLI Voice (`WORDS` in `transcribe.rs`).

### Recognising the user's voice, 2026-12-30

The user agreed, by typing, to a voice print kept on their computer. Built in `who.rs` with the CAM++ model from 3D-Speaker (Apache 2.0, 28 MB). It was the best of three models compared on public recordings of three people.

- Passed: it told those three people apart in 21 of 21 comparisons, but the limit was chosen on the same recordings, so this is not independent proof. It refused to learn from a recording of two people.
- Passed, simulated: with other people talking before, after and between the user's sentences, only the user was transcribed and only the user interrupted the agent.
- **Not tested: any real voice through a real microphone,** a similar voice, and people talking at the same moment as the user.

### Weak points from the market report, 2026-12-30

All simulated, with no real microphone or loudspeaker.

- Passed: over a simulated loudspeaker at 0.3 of the volume, the agent did not interrupt itself in 14 s of speech, and the user could interrupt it. With the canceller switched off, the agent's words were mixed into the user's sentence.
- **Failed in part:** the first word of that interruption was heard as "Up" instead of "Stop".
- Passed: `CLIVOICE_WORDS` corrected an invented name with two computer voices, and the list put no wrong words into four other sentences. Those voices already got "Codex" right without the list, so whether it helps the user is not known.
- Passed: `install` into an empty folder with separate Claude Code and Codex settings, including the download, and a second time without changing anything. The double-click path was not tested.
- Passed: Clippy for `aarch64-apple-darwin` and `x86_64-unknown-linux-gnu`. Nothing was linked or run there.

The first conversation by a person, with an earlier version, was far too slow: release builds had no compiler optimisation, and the tests had only timed debug builds. Always time release builds. One of that person's turns came out as "and we'll see you in the next video", for a reason that is not known.

### Audit and improvements, 2026-12-31

The log of real conversations showed the problems: about a dozen turns in the longest one were the speech model repeating its own hints, the agent was silent for up to 114 s because of background voices, and sentences were cut at "and" or "the". All results below are simulated with computer voices, on the i7-14700. Nobody was recorded.

| Check | Before | After |
|---|---|---|
| Recognising 1.7 s of speech, in a benchmark | 2.5 s | 0.4 s |
| Preparing the first spoken sentence, in a benchmark | 1.5 s | 0.4 s |
| Silence between spoken parts, in a benchmark | not measured | none, also with power saving on |
| End of speech to the text reaching the agent, short sentence | 1.1 s | 0.9 s, of which 0.7 s is waiting |
| The same for a long one | 1.95 s | 1.6 s |
| A foreign television while the agent speaks for about 27 s | 46.5 s, silent for 13.5 s | 27.9 s, silent for 1.6 s |
| "Okay." while the agent speaks | stopped the agent | the agent went on |
| "Stop, make it blue instead." while the agent speaks | worked | worked |

- Passed: 46 tests, and the model tests for the voice, for switching voices, for quiet phrases, for gaps and for opening speakers. Clippy gives one warning, in `picker.rs`.
- Passed: the turns in the log were run through the new code. All the made-up ones were dropped, except one in Indonesian, which uses Latin letters and so cannot be told apart by script.
- Passed: "CliVoice" was understood 8 times out of 8 when spelled "See ell eye", and 6 of 8 as "C L I".
- Passed, simulated, once: `/talk` in Claude Code with the installed program and the new instructions. It showed a rambling request as a clean quote, asked which colour, and acted on "Stop! Make it blue instead." with "Blue it is." The end of the conversation after silence was cut off by the time limit of the test.
- **Found: the program contains paths of the PC that built it,** with its Windows user name. REA reports ASLR and DEP on, no Control Flow Guard and no signature. REA's exposure audit could not run (`artifact_changed`).
- **Failed: a sentence cut by a pause can keep a capital letter in the middle,** as in "a message and Close the window."
- Passed: telling three people apart, with the public recordings.
- Passed, simulated, once: a request in Hinglish to Claude Code. The quote and the work were in English, and the spoken answer in Hinglish. "Save" was heard as "सेब" (apple), and Claude understood it from the context.
- Passed, simulated: memory use was 1,747 MB during a conversation and 31 MB two minutes after it. The next `listen` worked again.
- Passed, simulated, once: a whole conversation in Codex CLI 0.180.0, with `$talk`. It changed course when told "No wait, make it green" during the work, answered aloud, and closed the microphone at goodbye.
- Passed, simulated: when nobody speaks, Claude Code said so after four listens and closed the conversation.
- Passed: `install` with separate Claude Code settings whose program was gone. It corrected the path and kept the languages, the log folder and another server; a second run changed nothing. For Codex and the other agents this has only been tested by unit tests.
- Passed: 54 tests and Clippy without warnings, after the changes to the floating window and to Antigravity's setup.
- Passed, in the real window with simulated mouse messages at 100% screen scale: the grip made it 70% and 50% of its size, not smaller, and back to the full size, not larger; it kept its size when opened again; and it showed "Log on", "Log off" and the muted microphone. A unit test does the same at 150%.
- Passed, simulated, with a script in place of the agent: a second `listen` ended the first at once and got the request. A correction spoken 2.5 s after the request arrived through the hook 0.2 s after its turn ended.
- Passed, in the real window: moved behind the taskbar or partly off the screen, it came back within 1.5 s. Tested with one screen only.
- Measured: memory of the recognition alone, after several pieces of up to 8 s, 1.9 GB; 14 s, 2.2 GB; 28 s, 3.4 GB. It does not grow further. In a simulated conversation with 20 s of speech without a pause, the program used 1.7 GB instead of 2.0 GB, and the agent was told 3.3 s sooner. Of 712 real pieces in the logs, 10 were longer than 14 s.
- Measured: 6 MB and 0.02 s to start when no conversation is open.
- Passed: `install` twice for Gemini CLI, Qwen Code, Copilot and OpenCode, with stand-in programs and temporary settings. An existing server and setting were kept. The real CLIs were not used.
- **Failed in part: a piece that is cut without a pause can get a full stop in the middle of the sentence,** as in "the total. Price at the top".
- **Found: Norton's HTTPS scanning stops the build,** because the build script of `sherpa-onnx-sys` does not trust Norton's certificate. Download the archive that it names with `curl`, compare its SHA-256 with the one on GitHub, and set `SHERPA_ONNX_ARCHIVE_DIR` to its folder.
- **Not checked by a person: whether the voice sounds more natural.** The pauses, loudness and quality steps are measured, but nobody has listened yet. The same goes for `<laugh>`, `<breath>` and `<sigh>`: they are not read out as words.

## Not tested

- A full conversation using a separate physical microphone and Bluetooth earbuds kept in high-quality playback mode
- A Hindi-only coding task and recognition quality across more real speakers. A Hinglish correction passed in the Windows Codex test below.
- Linux and macOS. Nothing has been built or run there
- The changes of 2026-12-31 with a real voice, microphone and headset, including `CLIVOICE_MICROPHONE`
- Antigravity. It is not on this PC; the paths come from its documentation, which does not say whether `/talk` works in the desktop version
- Muting and previews through physical clicks in an active conversation. Capture state transitions passed with a generated WAV.

V1 is not complete until the acceptance tests in section 5 of the handover pass.

## Audit remediation, 2026-12-31

- The floating window tracks horizontal, vertical and diagonal resize gestures. The grip has a size slider and keyboard adjustment. The close button ends capture, and the log indicator stays visible in the picker. One window lease keeps the picker with the active session. Recorded voice previews play through the speech queue and pause capture while they play.
- Capture state is reported separately from session state. A microphone explicitly chosen through `CLIVOICE_MICROPHONE` must match an available input. Muting and ending capture also work while recognition models are loading. CliVoice serializes microphone ownership across conversations.
- Setup repairs stale Copilot paths, preserves Codex comments when changing a path, checks for concurrent settings edits, stages replacement executables and returns an error for failed client registrations. Model setup checks the contents of cached files and can continue using the system voice when optional model downloads fail.
- CliVoice's source is MIT licensed. Third-party model terms are in `docs/Model_Notices.md`. The [CI workflow](.github/workflows/check.yml) covers release build and tests on Windows, Ubuntu and macOS. The Windows packaging script can use a local signing certificate and produces a SHA-256 checksum.
- With explicit consent, Codex CLI 0.180.0 registered the local Windows build through temporary command overrides. On the first run the user heard the greeting and stayed silent. Codex reported silence and closed capture. On the next run, a real English request created a scratch file with `blue`, a real Hinglish correction changed it to `green`, and a spoken goodbye ended the conversation. The file content and closed microphone were verified. The transcript dropped the opening words of the Hinglish correction, but Codex understood the rest. Development logging was off. This test used Codex's real CLI and the laptop audio devices. A live loudspeaker barge-in, Windows multi-monitor resize and macOS/Linux runtime checks remain unverified.

## Audit continuation, 2027-01-01

- Verified the Windows 0.1.0 ZIP and SHA-256. The extracted executable starts and has ASLR, DEP and CFG enabled. The package scanner checks long and short local build paths in UTF-8 and UTF-16. Installed this executable at `app/clivoice.exe` and confirmed device and model readiness. Kept the previous executable for rollback. The ZIP remains unsigned because no available Windows code-signing certificate was found.
- The standalone voice picker restored a reduced 440 × 233 pixel window at 150% DPI and processed a duplicate launch in the same window. Two simultaneous isolated installers produced one successful install and one lock error. Replacing a running executable left the old MCP process responsive.
- The user enrolled their voice locally and spoke over a CliVoice reply through the laptop loudspeakers. The packaged build recognized the command, interrupted playback and closed the microphone after `Stop`. Logging was off. This check did not test other people speaking near the user.
- The OSV check of 437 locked crates found one informational maintenance advisory for `ttf-parser`, pulled in by eframe. RustSec offers no patched version. [Audit report](docs/CliVoice_Audit_2026-12-31.md#remediation-and-continuation-2027-01-01)
- The speech-gap benchmark reproduced a gap after a short opening sentence. The player now buffers the opening when its estimated playback duration cannot cover synthesis of the next part. The isolated benchmark passed after that change. Single-part acknowledgements still play as soon as they are ready.
- First-time interactive setup offers local voice learning after the speech models and client registration are ready. The user must opt in and press Enter before recording. Setup remembers a completed or skipped choice and keeps existing prints. Unattended setup records nothing. Fresh Windows terminals passed the skip, synthetic enrollment and rerun checks. The user also completed the welcome flow with a real microphone in an isolated Windows profile, and `clivoice status` validated that profile's print. The final installed executable includes this welcome flow and the speech startup buffer.
- The talk skills and MCP instructions now tell agents to voice the findings and milestones they report on screen and to answer natural status questions by meaning while continuing the task. The portable skill uses `voice_hook` at short checkpoints when there is no automatic hook. During continuous speech, `listen` can return a marked interim transcript after about 20 seconds and sends the full transcript after a pause. The Windows release tests and packaged MCP replay passed. `app/clivoice.exe` and the managed Codex skill were updated. An MCP process already running keeps its original executable until its client reconnects. [Hands-free audit](docs/CliVoice_Audit_2026-12-31.md#hands-free-progress-and-long-turns-2027-01-01)
- The installed build passed a fresh Codex CLI test with generated speech. A natural status question reached Codex through `speak` during work, and Codex spoke the verified interim result and later closed capture. Claude Code 2.1.220 discovered the skill, and its signed-out state blocked the live test. [Hands-free audit](docs/CliVoice_Audit_2026-12-31.md#hands-free-progress-and-long-turns-2027-01-01)
- Closing the floating window ends the session, exits the popup process, stops audio and releases the models. A late agent request cannot reopen it. The user can start a fresh conversation through the existing idle MCP connection. The top-right X and native Windows close both passed packaged tests with generated audio. All 57 release tests and strict Clippy passed. [Popup shutdown audit](docs/CliVoice_Audit_2026-12-31.md#popup-shutdown-2027-01-01)
- Recent live replies took about 4–5 seconds for local recognition and another 5–6 seconds from transcript delivery to the agent's next speech request. Talk instructions now put the short spoken acknowledgement first. The recognition worker skips superseded queued probes. Opt-in logs mark recognition queue delay and first natural audio queued. All 58 Windows release tests, strict Clippy, and a packaged timing replay passed. The first native Ubuntu CI run passed, and the cancelled macOS job's retired runner was replaced with `macos-15`. [Reply timing audit](docs/CliVoice_Audit_2026-12-31.md#checkpoint-review-and-reply-timing-2027-01-01)

## Audit continuation, 2027-01-02

- In the Windows conversation window, **−** minimizes to a draggable orb. The person button in its controls opens the live voice picker. Native desktop input at 150% display scaling verified drag and edge snap, capture mute and unmute, restoring the card, saving a voice choice and closing the conversation. The Windows archive was verified and installed. All 59 default release tests and strict Clippy passed. [Minimized window audit](docs/CliVoice_Audit_2026-12-31.md#minimized-windows-voice-window-2027-01-02)
- Windows now opens directly as a fixed-size orb, superseding the minimize button and full card. **+** shows status and log state. The picker, mute and close stay in the same floating window. The package passed native dock, voice selection, capture, playback, focus and reopening checks at 150% display scaling. All 56 default Windows release tests and strict Clippy passed. [Orb-first window audit](docs/CliVoice_Audit_2026-12-31.md#orb-first-windows-interface-2027-01-02)
- The installed Windows release passed fresh-profile setup, enrollment and skip checks, and its first-run launcher passed. A fresh Codex 0.180.0 process passed the generated-audio conversation, including a status question during work. The orb also passed Esc and active-session voice picker checks. Windows, Ubuntu and macOS passed the GitHub release checks for `791f7d7`. [Fresh Windows release recheck](docs/CliVoice_Audit_2026-12-31.md#fresh-windows-release-recheck-2027-01-02)
- The Windows orb uses the destination monitor's work area after a drag. Simulated mixed-DPI crossings and monitor removal passed, as did the native popup replay at 150% on one monitor. A physical mixed-DPI test still needs a second display. The installed build migrated the existing voice print to protected per-user storage and verified the same enrollment after removing the old copy. All 57 default Windows release tests and strict Clippy passed. [Monitor and voice print audit](docs/CliVoice_Audit_2026-12-31.md#mixed-dpi-docking-and-legacy-voice-print-migration-2027-01-02)
- Recognition now uses pieces of at most 10 seconds and offers additional marked previews every eight seconds as text becomes ready. The final transcript still gates agent action. On Windows, packaged replay of the same 55-second Hinglish input gave five previews instead of two. Final delivery stayed at about 5.3 seconds after speech. Idle threads dropped from 24 to 6. A warmed short English turn took 1.46 seconds after speech. Tests passed with a four-logical-processor affinity limit, and older physical hardware still needs measurement. All 59 Windows release tests, strict Clippy, and the generated English and Hindi model test passed. [Recognition latency audit](docs/CliVoice_Audit_2026-12-31.md#recognition-latency-and-long-turns-2027-01-02)
- The Windows orb keeps the voice-reactive glow and shows a red slashed microphone when capture is muted. The white waveform was removed at the user's request. Native replay at 150% verified mute, unmute, glow during playback, and capture closure. The verified package was installed, and all 59 release tests and strict Clippy passed. [Orb mute indicator audit](docs/CliVoice_Audit_2026-12-31.md#orb-mute-indicator-2027-01-02)
- The Windows orb now uses a pale surface with a soft blue lower cloud, based on Google's Gemini Live preview. The cloud rests during silence and moves with the audio level during speech. Native replay at 150% verified the idle and playback visuals, mute, unmute and close. All 59 release tests and strict Clippy passed. [Orb light palette audit](docs/CliVoice_Audit_2026-12-31.md#orb-light-palette-2027-01-02)
- The Windows orb now spreads blue across the full lower edge and uses a slower response to speech levels. A stronger red outline and slashed microphone show when mute is pending or active. Native rendering and capture transitions passed at 150% scaling. All 59 release tests and strict Clippy passed. [Full-width orb glow audit](docs/CliVoice_Audit_2026-12-31.md#full-width-orb-glow-2027-01-02)
- Removed the outer border, orb hover/focus ring, and control button blue focus ring from the Windows orb at the user's request so the light-to-blue surface sits cleanly without an outer blue stroke. Focused control buttons brighten slightly without drawing a border, and the red slashed microphone badge stays visible when muted. All 59 Windows release tests, strict Clippy, local-path scan, and archive checksum checks passed, and the verified binary was installed at `app/clivoice.exe`. [Borderless orb audit](docs/CliVoice_Audit_2026-12-31.md#borderless-windows-orb-2027-01-02)
- Completed Antigravity's refinement of the Windows orb. The rounded surface has smoother edges and adds independent speaker mute with a red slashed speaker indicator. Fixed the mixed-DPI test fixture for the wider controls. The packaged native replay at 150% with generated audio passed both mute controls and capture closure. All 60 default release tests, strict Clippy, checksums and the isolated preview test passed. The verified build was installed at `app/clivoice.exe`. [Speaker mute audit](docs/CliVoice_Audit_2026-12-31.md#refined-windows-orb-and-speaker-mute-2027-01-02)
- The Windows orb stays visible beside the expanded controls and keeps its audio-reactive glow. Native replay at 150% scaling verified both dock sides, collapse, status, voice selection panel, independent mute controls and capture closure. All 60 default release tests and strict Clippy passed. The verified build was installed at `app/clivoice.exe`. [Expanded orb audit](docs/CliVoice_Audit_2026-12-31.md#visible-orb-beside-expanded-controls-2027-01-02)
- The fresh Windows audit measured about 87% lower idle orb CPU in two paired samples. The status panel describes capture transitions, stale popup commands stay with their own session, and pauses after common Hinglish conjunctions keep the turn open. Native replay at 150% passed keyboard controls, both dock sides, independent mute, the picker and capture closure. All 60 default release tests, strict Clippy and seven audio and model checks passed. The checksum-verified build was installed at `app/clivoice.exe`. Long Hinglish accuracy and latency and physical mixed-DPI behavior remain open. [Fresh Windows audit](docs/CliVoice_Audit_2026-12-31.md#fresh-windows-audit-2027-01-02)
- Research for long tasks is ready for review. The proposal keeps spoken updates and the orb available while releasing the mic during quiet work, with an explicit resume in the same task. It includes vendor and open-source comparisons and a test plan. The user asked to review the proposal before implementation. [Long-task voice proposal](docs/CliVoice_Long_Task_Voice_Proposal.md)

## Microphone sleep fix, 2027-01-02

- **After long work, the next `listen` opens a sleeping microphone again,** once the user has heard the result. The user chose this over the proposal's rule that only a tap may open it. During the work, and after a manual mute, it still takes a click.
- Fixed: Claude Code's talk skill and the server instructions did not mention `WorkStarted`, so the microphone never slept there. After `WorkFinished`, `listen` returned at once and said that the microphone was asleep, so the user could not answer.
- Passed: 64 default Windows release tests. Clippy gives three warnings about `f32` literals with Rust 1.101, which were there before; it was not run with CI's 1.91.1.
- Passed, simulated, with a script in place of the agent: the microphone slept 60 s after the request. A spoken update, a `listen` during the work and `WorkFinished` did not wake it. The last `listen` spoke the result, then heard the user again.
- **Not tested:** a real microphone, the window's button in this flow, and whether Claude Code and Codex call `WorkStarted` and `WorkFinished` as told.

## Website redesign, 2027-01-02

- The user asked for a site in the style of antigravity.google, built around the orb. Only layout ideas were taken: a sky background, a centred first screen, pill buttons and pale cards. The code, text and pictures are our own.
- The orb on the page uses the formula of the Windows orb. It can be dragged to either side, opened, muted and closed, and shows the voice picker. The page makes no sound and never asks for the microphone.
- Passed in Chrome on Windows, simulated input: widths from 320 to 1920 px without overflow, the whole demo, dragging, keyboard use, reduced motion, and no script errors. The page was also looked at without JavaScript.
- Checked again the same day with Playwright in Chrome, simulated input. Corrected: the page said that a click on the orb wakes a resting microphone, but that takes the microphone button; and that the orb shows whether the microphone is open, but it marks only a mute. Small text now has a contrast of at least 4.5 to 1 in the places measured, and the dots fade around text. All checks then passed, the copy buttons included.
- The name at the end of the page follows an idea from antigravity.google, at the user's request: its last letters rise as the page ends, and come down again on the way up. Ours has the orb as the dot of the last "i". Passed in Chrome with simulated scrolling in both directions, from 320 to 1920 px. The same checks found that "Back to top" and the logo did nothing, because they pointed to the sticky header; corrected.
- The page stays still if the system asks for reduced motion. Windows animation effects are off on the user's PC, so there the letters are shown raised and do not move.
- Open: the closed Windows orb looks the same while the microphone sleeps and while it listens. Only the hover text and the open controls say "mic off".
- Published on 2027-01-02 with GitHub Pages, at https://waqarsyd.github.io/CliVoice/, at the user's request.
- **Not tested:** Firefox, Safari, a real phone and a screen reader.

## Costs

- **The project stays free,** decided by the user on 2027-01-02: nothing in it may cost money, now or later. So the site uses GitHub Pages and its free address. There is no paid domain, signing certificate or speech service.

## Name and other tools

Researched on 2026-12-30; details and sources are in `docs/Name_and_Market_Report.html`.

- **The name is CliVoice,** chosen by the user on 2026-12-30. It was Voice Bridge, which at least two similar tools already use; the handover and the old prototypes still say so. On that day clivoice.com was taken, and clivoice.dev and the name on GitHub, npm, PyPI and crates.io were available, but nothing has been registered yet. Trademarks were not checked.
- **Vendors have their own:** Antigravity CLI (`/voice live`), Codex CLI (`/voice`, where available) and Claude Code in the desktop app and on the web, but not yet in the terminal, where `/voice` is dictation only.
- **What sets this tool apart is the combination:** inside the normal terminal session, voice kept on the computer, no second AI, Hinglish, one program. OpenLive is the strongest independent rival.

## Next

1. Test the enrolled voice filter with other people nearby and with overlapping speech. Compare quiet, near and far speech in Hindi and English before changing `SAME` in `who.rs`.
2. Have the user try a separate microphone with `CLIVOICE_MICROPHONE`, so that the earbuds stay in their high-quality mode, and compare the sound.
3. Check whether the list of names helps with a real voice.
4. Test corrections during long-running work across the supported CLIs.
5. Check loudspeaker interruption in a noisier room and with a different microphone and speaker setup.
6. Build and run on Linux and macOS.
7. Sign the remapped Windows package before distributing it.
