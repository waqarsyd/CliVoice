# CliVoice: start here

Talk to your AI coding tool instead of typing. Everything for the voice tool is in this folder.

## Use it

1. Connect your headphones or earbuds.
2. On Windows, double-click `app\Set up CliVoice.bat` once. It connects every supported coding tool on this computer. Do it again after installing another one, or after moving this folder. On other systems, run `clivoice install`.
3. Open a new session. Enter `$talk` in Codex or `/talk` in the other [supported CLIs](clivoice/README.md#use). Speak after the greeting. The floating voice window shows when CliVoice is listening, hearing you or speaking, and when the agent is working. Drag it anywhere on screen. If it is in the way, drag its bottom right corner to make it smaller, down to half its size. On Windows it comes back by itself if you leave it partly outside the screen or behind the taskbar. **Got it** means that your words have reached the agent. On this PC you can press **Alt+Shift+S** in Windows Terminal instead, in any of these CLIs (in Gemini CLI, press Enter once more).
4. Say "goodbye" to finish.

Click the microphone at the top left of the floating window to mute CliVoice. A red crossed-out mic and **Microphone muted** confirm the input stream has closed. Spoken replies continue. Click again to resume in the same conversation. While muted, voice commands cannot reach CliVoice. Other apps may still use your microphone.

Click the small person next to the microphone to choose a voice in the floating window. Arrows and dots play samples. **Use voice** saves your choice. **Back** or Esc cancels. Already generated audio finishes in its original voice. The glow moves faster when CliVoice hears speech or speaks.

You can also enter `$voices` in Codex or `/voices` in the other supported CLIs, open **Choose a voice.bat** in `app`, or run `clivoice voices`. The voices always appear in the same floating window. CliVoice opens no other windows.

To try another natural voice, say “Switch to voice 5 and speak at speed 1.2.” The agent can set `voice` (0–9) and `speed` (0.7–1.5) on `speak`. These settings carry over to spoken replies until the voice server exits. The defaults are voice 0 and speed 1.05. The system fallback voice keeps its own settings.

**Do this once, if other people talk near you:** double-click `Learn my voice.bat` in the `app` folder and read the text aloud. After that it listens only to you. `Forget my voice.bat` deletes what it learned. It also lets you interrupt when you use loudspeakers instead of headphones.

If something goes wrong, say "log" during the conversation or enter `$log` in Codex or `/log` in another supported CLI. CliVoice gives you the local log path. The top of the floating window always shows **Log on**, with an orange dot, or **Log off**. Ask the agent to check the entries while you reproduce the issue.

## Talk in Hindi, read in English

Speak Hindi, English or Hinglish, as you like. The spoken answer comes in the same mixture, and everything on screen stays in English. To change that, just say so, for example “write it in Hindi too.”

## For the clearest sound

Bluetooth earbuds switch to telephone quality while their own microphone is on. If you have another microphone, such as in a webcam or laptop, set `CLIVOICE_MICROPHONE` to part of its name. Your earbuds then keep their full sound. The [settings](clivoice/README.md#settings) explain how.

## Voice input and dictation

CliVoice waits for a complete turn before sending text. Ramble as much as you like: it removes “um” and “uh”, words said twice such as “on the, on the”, and full stops where you only paused to think. If you correct yourself, the agent follows the last thing you said. Saying “okay” or “yeah” while the agent talks does not stop it, but anything else does. Set `CLIVOICE_INPUT=verbatim` before starting the agent to skip this cleanup. Recognition and speech filtering still apply. The optional development log includes the original recognition results.

Say “Draft a message saying I can meet on Monday, actually Tuesday” and follow up with “Make it shorter.” The coding agent interprets edits in context. CliVoice does not send audio to a second model. Check the draft before asking the agent to send it.

## What is where

| Folder or file | What it is |
|---|---|
| `app/` | The program you use. **Do not move or rename it:** Claude and Codex start it from here |
| `app/models/` | The speech models, which let it hear and speak without the internet |
| `app/logs/` | What it heard and said, as text, to find mistakes. You can delete old files |
| `clivoice/` | The source code. Its `README.md` explains every setting, and how to build it |
| `clivoice/agents/` | The original of the `/talk` command |
| `docs/` | The project handover document, the report about names and similar tools, and designs for the floating window to choose from |
| `old-prototypes/` | The first Python and web page versions, kept only for reference |
| `AGENTS.md` | Decisions, test results and next steps |
| `CLAUDE.md` | Instructions that Claude reads by itself |

## Outside this folder

These have to stay where the other programs look for them:

- `C:\Users\<you>\.claude\skills\talk`: the copy of `/talk` that Claude Code uses
- `C:\Users\<you>\.agents\skills\talk`: the copy of `$talk` that Codex uses
- `C:\Users\<you>\.claude.json` and `.codex\config.toml`: tell Claude and Codex where `app/clivoice.exe` is
