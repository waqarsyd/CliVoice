# CliVoice: start here

Talk to your AI coding tool instead of typing. Everything for the voice tool is in this folder.

Website: https://waqarsyd.github.io/CliVoice/

## Use it

1. Connect your headphones or earbuds.
2. With an extracted Windows package or a local installation in `app`, double-click **Set up CliVoice.bat**. For a fresh source checkout, [build CliVoice](clivoice/README.md#build) and run the new executable with `install`. On first interactive setup, you can teach CliVoice your voice or skip and start right away. Setup connects the supported coding tools it finds and prints a result for each one. Rerun it after installing another CLI or moving CliVoice.
3. Open a new session. Enter `$talk` in Codex or `/talk` in the other [supported CLIs](clivoice/README.md#use). Speak after the greeting. **Got it** means that your words reached the agent. A configured Windows Terminal shortcut can also start a conversation.
4. Say “goodbye” or click **×** to end the voice conversation and close its microphone.

On Windows, CliVoice opens as a floating orb. Its glow and waveform follow the conversation. Drag it to either screen edge or click it to open the controls. Click **+** for the current status and development log indicator. Clicking outside the controls or pressing Esc collapses them. On macOS and Linux, drag the status area to move the window and drag or right-click the bottom-right corner to resize it.

Click the microphone to mute CliVoice. A red crossed-out microphone confirms the input stream has closed. Spoken replies continue. Click again to resume in the same conversation. While muted, voice commands cannot reach CliVoice. Other apps may still use your microphone.

Click the small person next to the microphone to choose a voice in the floating window. Arrows and dots play samples. During a live preview, CliVoice pauses capture and plays the sample between spoken replies. **Use voice** saves your choice. **Back** or Esc cancels. Already generated audio finishes in its original voice.

You can also enter `$voices` in Codex or `/voices` in the other supported CLIs, open **Choose a voice.bat** in `app`, or run `clivoice voices`. The voices always appear in the same floating window. CliVoice opens no other windows.

To try another natural voice, say “Switch to voice 5 and speak at speed 1.2.” The agent can set `voice` (0–9) and `speed` (0.7–1.5) on `speak`. These settings carry over to spoken replies until the voice server exits. The defaults are voice 0 and speed 1.05. The system fallback voice keeps its own settings.

To set up or refresh voice learning later, run **Learn my voice.bat** and speak for 25 seconds. CliVoice applies the learned voice filter from the next conversation. **Forget my voice.bat** removes the saved print.

If something goes wrong, say "log" during the conversation or enter `$log` in Codex or `/log` in another supported CLI. CliVoice gives you the local log path. An orange dot shows that the log is on. On Windows, click **+** or hover over the orb to read the log status. Ask the agent to check the entries while you reproduce the issue.

## Talk in Hindi, read in English

Speak Hindi, English or Hinglish, as you like. The spoken answer comes in the same mixture, and everything on screen stays in English. To change that, just say so, for example “write it in Hindi too.”

## For the clearest sound

Bluetooth earbuds switch to telephone quality while their own microphone is on. If you have another microphone, such as in a webcam or laptop, set `CLIVOICE_MICROPHONE` to part of its name. Your earbuds then keep their full sound. The [settings](clivoice/README.md#settings) explain how.

## Voice input and dictation

CliVoice transcribes long requests while you talk and can send a marked preview as text becomes ready. The agent waits for the complete turn before acting, so it can follow the last correction you make. CliVoice removes “um” and “uh”, words said twice such as “on the, on the”, and full stops where you only paused to think. Saying “okay” or “yeah” while the agent talks does not stop it, but anything else does. Set `CLIVOICE_INPUT=verbatim` before starting the agent to skip this cleanup. Recognition and speech filtering still apply. The optional development log includes the original recognition results.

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
| `website/` | The public website. A push to `master` publishes it |
| `old-prototypes/` | The first Python and web page versions, kept only for reference |
| `AGENTS.md` | Decisions, test results and next steps |
| `CLAUDE.md` | Instructions that Claude reads by itself |

## Outside this folder

These have to stay where the other programs look for them:

- `C:\Users\<you>\.claude\skills\talk`: the copy of `/talk` that Claude Code uses
- `C:\Users\<you>\.agents\skills\talk`: the copy of `$talk` that Codex uses
- `C:\Users\<you>\.claude.json` and `.codex\config.toml`: tell Claude and Codex where `app/clivoice.exe` is

## License

CliVoice source code is released under the [MIT License](LICENSE). Speech models and bundled third-party libraries retain their own terms. [Model and dependency notices](docs/Model_Notices.md)
