# CliVoice: decisions and progress

Goal: give existing AI coding agents a voice through a small set of tools, without changing the agents. `docs/Voice_Bridge_V1_Handover.docx` has the full mission, constraints and acceptance tests.

## Decisions

- **2026-12-30: Rust, not Python.** CliVoice should be for everyone, on Windows, macOS and Linux, and simple to install. This replaces the handover's Windows-first Python plan. `old-prototypes/voice-mcp-poc/` stays as a reference.
- **2026-12-30: talking and working at the same time, ahead of the handover's V2.** The aim is what ChatGPT, Claude and Gemini do in their voice modes: "okay, I'll create it", and the work starts. It is built from their public documentation, not by taking their apps apart. So `speak` returns at once, and the microphone stays open from the first `listen` until the conversation ends.
- **The agent runs the conversation,** by calling `listen` again after each turn. In Claude Code the `/talk` skill tells it how, and allows only the three voice tools without asking. Every other approval stays as it was.
- **The talk startup uses the client's own command interface.** Claude Code, Gemini CLI, Qwen Code, Antigravity CLI, GitHub Copilot CLI and OpenCode use `/talk`. Current Codex CLI uses the `$talk` skill, also listed under `/skills`. The Rust server now exposes an MCP `talk` prompt for clients that support MCP prompts. The Windows Codex shortcut can install the skill with the executable already in `app/`. Fresh registration, reruns, and preservation of existing Codex settings and unrelated talk skills passed with temporary files. The shipped executable still needs rebuilding for the new Rust installer and MCP prompt, and the new CLI conversation flows still need live testing.
- **Starting a conversation is the consent to keep the microphone open,** also during work. It closes at goodbye, on Esc during `listen`, after about three minutes in which nobody speaks, or two minutes after the last sign of life from the agent.
- **A fourth tool, `voice_hook`, was necessary.** Claude Code can only be told something in the middle of its work by a hook, and hooks can call an MCP tool. The `/talk` skill defines two: after each tool, to pass on what the user said, and at the end of the turn, to close the microphone. Other agents get the same news in the result of `speak`. Claude Code's channels were not used: they are a preview, and wait for the next turn.
- **Interruption by voice needs headphones or a learned voice.** Over loudspeakers, WebRTC's echo canceller (`sonora`, BSD, plain Rust) removes most of the agent's voice, and only the user's learned voice may interrupt, so that the rest cannot. Without a learned voice, the microphone is ignored while the agent speaks. If no voice is learned, speech pauses when anyone makes a sound, and goes on if it was not words.
- **One command installs everything,** and an already connected agent keeps its settings.
- **One `listen` stays under two minutes,** because Claude Code moves longer tool calls to the background.
- **A turn ends after 0.7 s of silence if the words sound complete, otherwise after 1.4 s.** Recognition starts after 0.4 s, so it is usually done by then.
- **The agent judges whether a transcript makes sense.** CliVoice only drops sounds such as "hmm", and text in the script of a language that the user does not speak.
- **Speech recognition is Qwen3-ASR 0.6B, not Whisper `small`.** On the same generated clips it was as fast and got Hindi almost perfectly right, where Whisper made spelling mistakes. Parakeet v3 was twice as fast but has no Hindi. Licence: Apache 2.0. It also needs no CMake or libclang to build.
- **The speech model is downloaded by `clivoice setup`,** not by the first `listen`. Agents limit how long a tool call may take, and a 1 GB download could exceed that.
- **`voice_status` reports problems as text** for each part, instead of failing at the first.
- **The natural voice is Supertonic 3, through sherpa-onnx.** It covers Hindi, needs no GPL code, and has static libraries for all three systems. The code is MIT; the model has an OpenRAIL licence, whose use restrictions must be passed on to users. The system voice is the fallback.
- **The Windows build includes the C++ runtime,** so it runs on PCs that do not have it installed.
- **The development log is off by default and holds text, not sound.** The user asked for it, to find mistakes and gaps in real use, and only for developing this tool. Each line has a time and an event, such as `RECOGNISED` with the loudness of the voice and of the background, `NO WORDS` for a false alarm, or `GAP` when the microphone delivered nothing.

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

## Not tested

- A coding task by voice from start to finish with a person. An open microphone keeps many earbuds in their lower-quality call mode for the whole conversation
- Real human Hindi or Hinglish
- Use from Codex CLI. Version 0.180.0 is in `D:\DevFiles\Codex` with CliVoice registered, but not signed in
- Linux and macOS. Nothing has been built or run there

V1 is not complete until the acceptance tests in section 5 of the handover pass.

## Name and other tools

Researched on 2026-12-30; details and sources are in `docs/Name_and_Market_Report.html`.

- **The name is CliVoice,** chosen by the user on 2026-12-30. It was Voice Bridge, which at least two similar tools already use; the handover and the old prototypes still say so. On that day clivoice.com was taken, and clivoice.dev and the name on GitHub, npm, PyPI and crates.io were available, but nothing has been registered yet. Trademarks were not checked.
- **Vendors have their own:** Antigravity CLI (`/voice live`), Codex CLI (`/voice`, where available) and Claude Code in the desktop app and on the web, but not yet in the terminal, where `/voice` is dictation only.
- **What sets this tool apart is the combination:** inside the normal terminal session, voice kept on the computer, no second AI, Hinglish, one program. OpenLive is the strongest independent rival.

## Next

1. Have the user run `Learn my voice.bat`, hold a conversation, and read the WHO lines in the log. Check that they are heard and others are not, near and far from the microphone, in Hindi and English, and adjust `SAME` in `who.rs` if needed.
2. Check whether the list of names helps with a real voice.
3. Try it from Codex CLI.
4. Try interrupting over real loudspeakers.
5. Build and run on Linux and macOS.
6. Sign the Windows program before anyone else downloads it.
