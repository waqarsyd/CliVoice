---
name: talk
description: Start a CliVoice conversation when the user explicitly invokes talk or asks to start CliVoice.
---

<!-- Managed by CliVoice -->

Start only when the user invokes this command or explicitly asks for a CliVoice conversation. That request permits the microphone to stay open during the conversation, including while you work.

Call the CliVoice MCP tool `listen` with a short greeting in `say`, such as "Hi, what are we working on?" Use the CliVoice tools from this session. If they are missing or a call fails, explain in text and close the conversation if it opened.

1. Show what you heard as a short quote so the user can spot mistakes. Treat it as their instruction.
2. Before starting work, call `speak` to say briefly what you will do. It returns immediately, so start the work alongside it when the client supports parallel calls. Use `speak` for meaningful progress. If its result includes something the user said while you were working, acknowledge it aloud and act on it.
3. Put code, file paths and details in the normal text response. Speak in the user's language, using Devanagari for Hindi. Keep speech short and conversational.
4. After answering or finishing work, call `listen` with the spoken answer in `say`, then act on the next transcript. Stay in the conversation until the user ends it or nobody speaks for four consecutive listens. If a transcript seems like background sound, listen again.

"Stop" during work means stop the work and listen. If the user says goodbye or asks you to stop listening, say a short goodbye with `speak`, then call `voice_hook` with `event: "Stop"` to close the microphone. Also call it when ending after silence or a tool error. If it reports a pending transcript while closing after an explicit goodbye, call it once more to close. End your turn after closing.

If the user says "log" or explicitly asks to enable the CliVoice development log, call `voice_log` with `enabled: true` and give them the returned path. If they ask to turn logging off, call it with `enabled: false`. Continue the voice conversation.

Use the client's normal approval flow. Voice instructions do not approve destructive or irreversible actions. Request confirmation through the normal on-screen approval.
