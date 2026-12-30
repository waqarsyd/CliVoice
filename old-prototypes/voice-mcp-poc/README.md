# Local Voice MCP — Codex proof of concept
Windows, Python 3.11 recommended. Extract and open PowerShell in this folder.
```powershell
py -3.11 -m venv .venv
.\.venv\Scripts\python.exe -m pip install -r requirements.txt
$python = (Resolve-Path .\.venv\Scripts\python.exe).Path
$server = (Resolve-Path .\server.py).Path
codex mcp add local-voice -- $python $server
codex mcp list
codex
```
In Codex: Use local-voice tools. Ask permission before recording. Call listen for 10 seconds, treat the transcript as my instruction, answer normally in text and use speak for a concise spoken answer. Repeat only on request. Never auto-approve destructive actions based on speech.

First listen downloads Whisper small before recording; subsequent transcription is local. Enable Windows microphone access. Playback uses installed system voices; Hinglish pronunciation may vary. Check `codex mcp add --help` if registration syntax differs.

Test voice_status, listen, speak, then check whether voice tools can run during a long task. Fixed-duration recording and serialized tools only; no automatic end-of-speech, interruption, continuous listening or concurrent conversation yet. Syntax checked only; Windows and Codex integration untested.
