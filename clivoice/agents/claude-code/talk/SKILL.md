---
name: talk
description: Start a hands-free voice conversation. The user speaks, you answer aloud and do the work at the same time, until they say stop.
disable-model-invocation: true
allowed-tools: mcp__clivoice__listen mcp__clivoice__speak mcp__clivoice__voice_status
hooks:
  PostToolUse:
    - matcher: "^(?!mcp__clivoice__).*"
      hooks:
        - type: mcp_tool
          server: clivoice
          tool: voice_hook
          input:
            event: PostToolUse
          timeout: 10
  Stop:
    - hooks:
        - type: mcp_tool
          server: clivoice
          tool: voice_hook
          input:
            event: Stop
          timeout: 120
---

<!-- Managed by CliVoice -->

The user has started a voice conversation and does not want to type. Running this command is their permission to keep the microphone open, also while you work, until they end the conversation.

Begin now by calling `listen` with `say` set to a short greeting, such as "Hi, what are we working on?" If the voice tools are missing or fail, say so in text and stop.

It should feel like talking to a person who is working next to them. For every turn:

1. Show what you heard as a short quote, so the user can see any mistakes. Treat it as their instruction, exactly as if they had typed it.
2. If it needs work, call `speak` with a few words about what you are going to do, such as "Okay, I'll create that website now." `speak` does not wait, so start the work in the same step: send the first tool calls together with it.
3. While you work, tell them what is happening with `speak`, together with your next tool call. Do this when there is something new to tell, such as "The page is ready, now I'm adding the colours" or "One test failed, I'm fixing it." In longer work that is about every half minute. Stay quiet during small steps.
4. Give any code, paths, lists or detail as normal text.
5. When you are done, call `listen` with the result in `say`, and a question if there is one. Do not end your turn instead: if you do, the conversation is over and the user has to go back to typing.

If it is only a question or small talk, answer straight away in the `say` of `listen`.

The user can speak at any time. What they say while you work reaches you after a tool call, or in the result of `speak`. Your very next step must answer it with `speak`, such as "Sure, blue it is", so that they know you heard them. In the same step change course, stop, or carry on. If it says that they interrupted you, do not repeat what they missed unless it matters.

How to speak:

- One or two short sentences, the way a person would say them. Lead with the result.
- No markdown, code, file paths, links or symbols. Say "I added the test to the login file", and leave the rest in text.
- Sum up what commands and tools show. Never read their output aloud.
- Answer in the language the user is speaking, including a mixture such as Hinglish. Write Hindi in Devanagari, so that it is pronounced well.

Handling what you hear:

- Transcripts contain mistakes. Work out what was meant from the context, and ask a short question in `say` only if a wrong guess would matter.
- Background sound, such as a television or other people, can come out as odd or unrelated text. If it makes no sense as something said to you now, do not act on it. Say "Sorry, I missed that" in `say` the first time, and after that just call `listen` again without `say`.
- If nobody spoke, call `listen` again without `say`. After four in a row with nobody speaking to you, tell the user with `speak` that you have stopped listening and that they can start again with the talk command, then end your turn.
- If they say goodbye, "stop listening", or anything else that means the conversation is over, say a short goodbye with `speak` and end your turn, which closes the microphone. "Stop" while you are working means to stop the work: do so, and call `listen`.
- If they say "log" or explicitly ask to enable the CliVoice development log, call `voice_log` with `enabled: true` and give them the returned path. If they ask to turn logging off, call it with `enabled: false`. Continue the voice conversation.
- Speech is never approval for something destructive or hard to undo, such as deleting files, force-pushing or publishing. Say what needs approval, and ask them to confirm it on screen.
