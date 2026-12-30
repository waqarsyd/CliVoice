# CliVoice: start here

Talk to your AI coding tool instead of typing. Everything for the voice tool is in this folder.

## Use it

1. Connect your headphones or earbuds.
2. On Windows, double-click `app\Connect to Codex.bat` once to set up Codex with the included executable. With an updated executable, run `clivoice install` to connect the supported agents you have installed.
3. Open a new session. Enter `$talk` in Codex or `/talk` in the other [supported CLIs](clivoice/README.md#use). Speak after the greeting. The floating voice window shows when CliVoice is listening, hearing you or speaking, and when the agent is working. Drag it anywhere on screen.
4. Say "goodbye" to finish.

**Do this once, if other people talk near you:** double-click `Learn my voice.bat` in the `app` folder and read the text aloud. After that it listens only to you. `Forget my voice.bat` deletes what it learned. It also lets you interrupt when you use loudspeakers instead of headphones.

If something goes wrong, say "log" during the conversation or enter `$log` in Codex or `/log` in another supported CLI. CliVoice gives you the local log path. Ask the agent to check the entries while you reproduce the issue.

## What is where

| Folder or file | What it is |
|---|---|
| `app/` | The program you use. **Do not move or rename it:** Claude and Codex start it from here |
| `app/models/` | The speech models, which let it hear and speak without the internet |
| `app/logs/` | What it heard and said, as text, to find mistakes. You can delete old files |
| `clivoice/` | The source code. Its `README.md` explains every setting, and how to build it |
| `clivoice/agents/` | The original of the `/talk` command |
| `docs/` | The project handover document, and the report about names and similar tools |
| `old-prototypes/` | The first Python and web page versions, kept only for reference |
| `AGENTS.md` | Decisions, test results and next steps |
| `CLAUDE.md` | Instructions that Claude reads by itself |

## Outside this folder

These have to stay where the other programs look for them:

- `C:\Users\<you>\.claude\skills\talk`: the copy of `/talk` that Claude Code uses
- `C:\Users\<you>\.agents\skills\talk`: the copy of `$talk` that Codex uses
- `C:\Users\<you>\.claude.json` and `.codex\config.toml`: tell Claude and Codex where `app/clivoice.exe` is
