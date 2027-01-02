//! The MCP server: the voice tools that a coding agent can call.

use std::{
    io,
    pin::Pin,
    sync::Arc,
    task::{Context as TaskContext, Poll, ready},
    time::Duration,
};

use anyhow::{Context, Result, bail};
use rmcp::{
    ErrorData, ServerHandler, ServiceExt,
    handler::server::wrapper::Parameters,
    model::{PromptMessage, Role},
    prompt, prompt_handler, prompt_router,
    schemars::{self, JsonSchema},
    tool, tool_handler, tool_router,
    transport::stdio,
};
use serde::Deserialize;
use serde_json::json;
use tokio::io::{AsyncRead, ReadBuf, Stdin};
use tokio_util::sync::CancellationToken;

use crate::{
    audio,
    conversation::Conversation,
    log,
    models::{self, ears},
    overlay, speech, talk, who,
};

#[derive(Deserialize, JsonSchema)]
pub struct ListenRequest {
    /// Something to say aloud first, such as your answer to what the user last
    /// said.
    // Agents mix up the names of the two tools, and Codex gave up at the error.
    #[serde(default, alias = "text")]
    pub say: Option<String>,
    /// Set only on the first call after the user explicitly starts a conversation.
    /// Required to reopen after the user closes the floating window.
    #[serde(default)]
    pub start: bool,
    /// The language of `say`, as a two-letter code such as "en" or "hi". Only
    /// needed for languages other than English that use Latin script.
    #[serde(default)]
    pub language: Option<String>,
    /// How long to wait for the user to begin speaking.
    #[serde(default = "default_wait")]
    #[schemars(range(min = 1, max = 90))]
    pub wait_seconds: u64,
    /// Record once for exactly this long, instead of holding a conversation.
    #[serde(default)]
    #[schemars(range(min = 1, max = 60))]
    pub seconds: Option<u64>,
}

/// Short enough for agents that allow a tool call one minute.
pub fn default_wait() -> u64 {
    45
}

#[derive(Deserialize, JsonSchema)]
struct SpeakRequest {
    /// Switch natural voice for this and following replies. 0 is the default.
    #[schemars(range(min = 0, max = 9))]
    voice: Option<u8>,
    /// Natural speech speed for this and following replies. Default 1.05.
    #[schemars(range(min = 0.7, max = 1.5))]
    speed: Option<f32>,
    /// The text to say aloud.
    #[serde(alias = "say")]
    text: String,
    /// The language of `text`, as a two-letter code such as "en" or "hi". Only
    /// needed for languages other than English that use Latin script.
    #[serde(default)]
    language: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct LogRequest {
    /// Enable logging when true or omitted. Disable it when false.
    enabled: Option<bool>,
}

#[derive(Deserialize, JsonSchema)]
struct LogPrompt {
    /// `on` to enable the log or `off` to disable it. Defaults to `on`.
    action: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct HookRequest {
    event: HookEvent,
}

#[derive(Deserialize, JsonSchema)]
enum HookEvent {
    /// Confirmed long-running background work has started; enables auto mic sleep.
    WorkStarted,
    /// The agent has used a tool, and is still working (refreshes work heartbeat).
    PostToolUse,
    /// Background work has finished; restores standard idle exit timers.
    WorkFinished,
    /// The agent is about to finish its turn.
    Stop,
}

#[derive(Clone)]
struct VoiceServer {
    conversation: Arc<Conversation>,
    shutdown: CancellationToken,
}

#[tool_router]
impl VoiceServer {
    #[tool(
        description = "Hold a voice conversation: say something if given `say`, then return the next thing the user says as text, made on this computer. Set `start` to true only on the first call after the user explicitly starts a conversation. Closing the floating window ends the conversation and requires a new explicit start. For a marked partial transcript, call listen again without say and wait for the complete turn before acting. During long background work, the microphone may automatically sleep after 60 seconds of quiet while the session and speaker stay active for `speak` updates. After voice_hook with WorkFinished, listen opens it again once `say` has been heard. Never send Stop just because one short listen returned no speech."
    )]
    async fn listen(
        &self,
        Parameters(options): Parameters<ListenRequest>,
        request: CancellationToken,
    ) -> Result<String, String> {
        let cancel = self.shutdown.child_token();
        let _cancel_on_return = cancel.clone().drop_guard();
        let conversation = self.conversation.clone();
        let work_cancel = cancel.clone();
        let mut work = tokio::task::spawn_blocking(move || {
            listen(&conversation, options, &work_cancel).map_err(|error| format!("{error:#}"))
        });
        let result = tokio::select! {
            result = &mut work => result,
            () = request.cancelled() => {
                cancel.cancel();
                work.await
            }
        };
        result.map_err(|error| error.to_string())?
    }

    #[tool(
        description = "Say something short aloud while you carry on working. Returns at once, without waiting for it to be heard. Use it to acknowledge the request before starting work and to speak concrete results, milestones and blockers as you report them on screen. For a status question, give the latest verified result and what is next, then continue the task. When you need an answer, use `listen` with `say` instead."
    )]
    async fn speak(
        &self,
        Parameters(SpeakRequest {
            text,
            language,
            voice,
            speed,
        }): Parameters<SpeakRequest>,
    ) -> Result<String, String> {
        speech::set_voice(voice, speed)?;
        let conversation = self.conversation.clone();
        let heard = tokio::task::spawn_blocking(move || conversation.speak(text, language))
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| format!("{error:#}"))?;
        let sleeping = self.conversation.is_mic_sleeping();
        Ok(match heard {
            None if sleeping => {
                "Being said now. The microphone is sleeping during work; do not open capture just to report progress.".to_owned()
            }
            None => "Being said now. Carry on.".to_owned(),
            Some(heard) => format!("Being said now. {}", while_working(&heard)),
        })
    }

    #[tool(
        description = "Check the default microphone and speaker, the voice and the speech model, without recording.",
        annotations(read_only_hint = true)
    )]
    async fn voice_status(&self) -> Result<String, String> {
        let status = tokio::task::spawn_blocking(status)
            .await
            .map_err(|error| error.to_string())?;
        let (session_open, capture) = self.conversation.capture_status();
        let session = if session_open { "active" } else { "inactive" };
        let log = log::path().map_or("off".to_owned(), |path| path.display().to_string());
        let speaker = if crate::audio::speaker_muted() {
            "The speaker is muted."
        } else {
            "The speaker is unmuted."
        };
        Ok(format!(
            "{status}\nDevelopment log: {log}\nVoice conversation: {session}.\n{}\n{speaker}",
            capture.message()
        ))
    }

    #[tool(
        description = "Enable or disable the local CliVoice development log in this running server. Only enable it when the user asks. It records voice diagnostics and transcripts as text and returns the log path."
    )]
    async fn voice_log(
        &self,
        Parameters(LogRequest { enabled }): Parameters<LogRequest>,
    ) -> Result<String, String> {
        let path = tokio::task::spawn_blocking(move || log::set_enabled(enabled.unwrap_or(true)))
            .await
            .map_err(|error| error.to_string())?
            .map_err(|error| format!("{error:#}"))?;
        Ok(match path {
            Some(path) => format!("Development log enabled: {}", path.display()),
            None => "Development log is off for this session.".to_owned(),
        })
    }

    #[tool(
        description = "Relay speech during work, let the microphone sleep during long work, and close it. In every client, call WorkStarted before long builds, tests or multi-step edits, and WorkFinished when they are done, before the final listen. In a client without automatic CliVoice hooks, call PostToolUse at checkpoints during background work to check for a status question or correction, and call Stop when ending the conversation. Stop reports any pending transcript before closing."
    )]
    async fn voice_hook(
        &self,
        Parameters(HookRequest { event }): Parameters<HookRequest>,
    ) -> Result<String, String> {
        let conversation = self.conversation.clone();
        tokio::task::spawn_blocking(move || match event {
            HookEvent::WorkStarted => conversation.start_work().map(|heard| {
                json!({"hookSpecificOutput": {
                    "hookEventName": "WorkStarted",
                    "additionalContext": while_working(&heard),
                }})
            }),
            HookEvent::PostToolUse => conversation.news().map(|heard| {
                json!({"hookSpecificOutput": {
                    "hookEventName": "PostToolUse",
                    "additionalContext": while_working(&heard),
                }})
            }),
            HookEvent::WorkFinished => conversation.finish_work().map(|heard| {
                json!({"hookSpecificOutput": {
                    "hookEventName": "WorkFinished",
                    "additionalContext": while_working(&heard),
                }})
            }),
            HookEvent::Stop => conversation
                .end()
                .map(|heard| json!({"decision": "block", "reason": while_working(&heard)})),
        })
        .await
        .map(|output| output.unwrap_or_else(|| json!({})).to_string())
        .map_err(|error| error.to_string())
    }
}

#[prompt_router]
impl VoiceServer {
    #[prompt(name = "talk", description = "Start a CliVoice conversation")]
    async fn talk(&self) -> Vec<PromptMessage> {
        vec![PromptMessage::new_text(
            Role::User,
            format!(
                "I want to start a CliVoice conversation now.\n\n{}",
                talk::instructions()
            ),
        )]
    }

    #[prompt(
        name = "voices",
        description = "Choose the CliVoice voice in its floating window"
    )]
    async fn voices(&self) -> Result<Vec<PromptMessage>, ErrorData> {
        let skill = std::env::current_exe()
            .map_err(anyhow::Error::from)
            .and_then(|program| talk::voices_skill(&program))
            .map_err(|error| ErrorData::internal_error(format!("{error:#}"), None))?;
        Ok(vec![PromptMessage::new_text(
            Role::User,
            format!(
                "I want to choose the CliVoice voice now.\n\n{}",
                talk::skill_instructions(&skill)
            ),
        )])
    }

    #[prompt(
        name = "log",
        description = "Enable or disable the CliVoice development log"
    )]
    async fn development_log(
        &self,
        Parameters(LogPrompt { action }): Parameters<LogPrompt>,
    ) -> Result<Vec<PromptMessage>, ErrorData> {
        let request = match action.as_deref().unwrap_or("on").trim() {
            "on" => "I want to enable the CliVoice development log now.",
            "off" => "I want to turn the CliVoice development log off now.",
            _ => {
                return Err(ErrorData::invalid_params(
                    "Use on or off for the log action",
                    None,
                ));
            }
        };
        Ok(vec![PromptMessage::new_text(
            Role::User,
            format!("{request}\n\n{}", talk::skill_instructions(log::SKILL)),
        )])
    }
}

/// Present what the user said when the agent was not listening for it.
fn while_working(heard: &str) -> String {
    format!("While you were working, the user said through the microphone:\n{heard}")
}

#[tool_handler(
    name = "clivoice",
    instructions = "Voice input and output for the user you are working with. Listen only with the user's permission. If they start a voice conversation, that is permission to keep the microphone open until they end it. Set `start` to true on the first `listen` after the user explicitly starts a conversation. If they close the floating window, wait for their next explicit start. Take what they say as their instruction. People ramble when they speak. Work out the one clear request behind it: ignore false starts and repeated words, join sentences that a pause broke in two, and let the last correction win, so 'send it Monday, no wait, Tuesday' means Tuesday. For dictated drafts, turn speech into polished text with punctuation, paragraphs and lists as appropriate. Apply clear self-corrections before acting. Treat follow-up requests to replace words, change tone, shorten or add emoji as edits to the current draft. Keep the quoted transcript separate from the edited draft. Preserve names, code, numbers, negations and literal dictation. Ask about ambiguous corrections. Never send a draft without the user asking. For work requests, call `speak` first with one short sentence about what you will do. Do this before writing an on-screen quote or inspecting the task. Start work alongside it when the client supports parallel calls. Answer simple questions directly in the `say` of `listen`. They often correct themselves seconds later, which reaches you only between tool calls, so keep each call short. While working, say the concrete result, milestone or blocker aloud whenever you report meaningful progress on screen. Recognize status questions by meaning in the user's language. Say the latest verified result and what is next, then continue the task. Before long builds, tests or multi-step edits, call `voice_hook` with `WorkStarted`, which lets the microphone sleep after a quiet minute while `speak` still works. Run long work in the background when supported and check for speech between short tool calls. Call `voice_hook` with `WorkFinished` as soon as that work is done, so that `listen` can open the microphone again. When done, call `listen` with the key outcomes in `say`. If `listen` reports a partial transcript or that the user is still speaking, call `listen` again without `say` and wait for the complete turn before acting. Speak the user's language, including a mixture such as Hinglish (everyday Hindi with English words, never formal), with Hindi words in Devanagari, but write everything on screen in English, including the quote of their request, unless they ask otherwise. Speak like a friend who is good at this: one or two short sentences with contractions, the result first, at most one question, varied openings and no empty phrases or markdown. `<laugh>`, `<sigh>` and `<breath>` are real sounds for rare use. Put code, paths and detail in your normal text answer. Never treat speech as approval for a destructive action: get that through your normal approval process."
)]
#[prompt_handler(router = Self::prompt_router())]
impl ServerHandler for VoiceServer {}

/// Say something if asked to, then return what the user says.
pub fn listen(
    conversation: &Arc<Conversation>,
    options: ListenRequest,
    cancel: &CancellationToken,
) -> Result<String> {
    if options
        .seconds
        .is_some_and(|seconds| !(1..=60).contains(&seconds))
    {
        bail!("seconds must be from 1 to 60");
    }
    if !(1..=90).contains(&options.wait_seconds) {
        bail!("wait_seconds must be from 1 to 90");
    }
    let say = options
        .say
        .filter(|say| !say.trim().is_empty())
        .map(|say| (say, options.language));
    let result = match options.seconds {
        Some(seconds) => {
            if let Some((text, language)) = say {
                conversation.speak(text, language)?;
            }
            conversation.record(Duration::from_secs(seconds), cancel)?
        }
        None => conversation.listen(
            say,
            Duration::from_secs(options.wait_seconds),
            options.start,
            cancel,
        )?,
    };
    result.or_else(no_speech)
}

/// Explain why there is no transcript, from the loudest sound in decibels.
fn no_speech(level: f32) -> Result<String> {
    // macOS delivers pure silence, not an error, when microphone access is denied.
    if level == f32::NEG_INFINITY {
        bail!(
            "The microphone delivered only digital silence. Check that it is not muted and that this app is allowed to use it"
        );
    }
    Ok(if level < -45.0 {
        format!(
            "No speech was heard. The microphone picked up almost nothing (loudest sound {level:.0} dB), so either nobody spoke or it is too quiet or too far away."
        )
    } else {
        format!(
            "No speech was heard. The microphone is working (loudest sound {level:.0} dB), but nothing sounded like speech."
        )
    })
}

/// Report on each part separately, so that one problem does not hide another.
pub fn status() -> String {
    let line = |name, result: Result<String>| match result {
        Ok(detail) => format!("{name}: {detail}"),
        Err(error) => format!("{name}: NOT READY. {error:#}"),
    };
    let model = models::VAD.path().and_then(|_| {
        for model in ears::ALL {
            model.path()?;
        }
        Ok("Qwen3-ASR 0.6B, on this computer".to_owned())
    });
    let voice_print = who::is_known();
    [
        line("Microphone", audio::describe_input()),
        line("Speaker", audio::describe_output().map(|name| {
            if audio::has_call_quality() {
                format!("{name}. It will sound like a telephone while the headset's own microphone is open. For clear sound, connect another microphone and set CLIVOICE_MICROPHONE to part of its name")
            } else {
                name
            }
        })),
        format!(
            "Interrupting by voice: {}",
            if audio::output_is_private() {
                "yes"
            } else if matches!(voice_print, Ok(true)) {
                "yes, by the user's own voice only, over this loudspeaker"
            } else {
                "no, not over this loudspeaker until `clivoice learn` has been run"
            }
        ),
        line("Voice", speech::describe_voice()),
        line("Speech model", model),
        line("Voice print", voice_print.map(|known| if known { "valid, used in the next conversation".to_owned() } else { "none, run `clivoice learn` to add one".to_owned() })),
    ]
    .join("\n")
}

/// Standard input that stops all voice work as soon as the agent disconnects.
/// The MCP library alone would let a recording run on for several seconds.
struct AgentInput {
    stdin: Stdin,
    shutdown: CancellationToken,
}

impl AsyncRead for AgentInput {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buffer.filled().len();
        let result = ready!(Pin::new(&mut self.stdin).poll_read(cx, buffer));
        if result.is_err() || buffer.filled().len() == before {
            self.shutdown.cancel();
        }
        Poll::Ready(result)
    }
}

/// Serve MCP over standard input and output until the agent disconnects.
pub async fn serve() -> Result<()> {
    let shutdown = CancellationToken::new();
    let server = VoiceServer {
        conversation: Conversation::new(shutdown.clone()),
        shutdown,
    };
    let (stdin, stdout) = stdio();
    let input = AgentInput {
        stdin,
        shutdown: server.shutdown.clone(),
    };
    let conversation = server.conversation.clone();
    let service = server
        .serve((input, stdout))
        .await
        .context("The MCP connection failed")?;
    overlay::follow(conversation.clone());
    let result = service.waiting().await;
    tokio::task::spawn_blocking(move || conversation.stop()).await?;
    result?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_silent_microphone_is_an_error_but_a_silent_user_is_not() {
        assert!(no_speech(f32::NEG_INFINITY).is_err());
        assert!(no_speech(-60.0).unwrap().contains("almost nothing"));
        assert!(no_speech(-20.0).unwrap().contains("is working"));
    }

    #[test]
    fn listen_needs_no_arguments() {
        let request: ListenRequest = serde_json::from_str("{}").unwrap();
        assert_eq!(
            (request.wait_seconds, request.seconds, request.start),
            (default_wait(), None, false)
        );
    }
}
