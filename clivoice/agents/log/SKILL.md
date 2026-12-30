---
name: log
description: Enable or disable the local CliVoice development log when the user explicitly asks.
disable-model-invocation: true
allowed-tools: mcp__clivoice__voice_log
---

<!-- Managed by CliVoice -->

Invoking this command explicitly asks to enable the CliVoice development log for the current voice server. Call the CliVoice MCP tool `voice_log` with `enabled` set to `true`. If the user asks to stop logging or passes `off`, set `enabled` to `false`.

Report the tool result and the local log path when enabled. The log records voice diagnostics and transcripts as text, starting when logging is enabled. The command does not start or stop the microphone. If the user asked you to investigate a voice issue, read the relevant log entries locally.
