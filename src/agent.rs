use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Map, Value};

use crate::agent_stream::{AgentEvent, AgentStream, EventSink};
use crate::error::Error;
use crate::middleware::{fire_post, fire_pre, set_event_error, Event, MiddlewareOp};
use crate::options::SendOptions;
use crate::providers::generated::providers::{provider_config, ProviderSpec};
use crate::providers::generated::request::{auth_scheme, AuthScheme};
use crate::providers::generated::stream::wire_shape_turn_rebuild;
use crate::request::{
    encode_chat, prepare_request, request_path, send_headers, send_url, ChatRequest,
};
use crate::response::{accumulate_usage, decode_response_raw};
use crate::structs::{Message, Part, ToolCall, ToolResult};
use crate::{Provider, Request, Response, Tool, Usage};

/// The agent's conversation. A stream shares it with the agent that started
/// it, so the stream's turns reach the agent's history when it completes.
#[derive(Default)]
struct Conversation {
    /// The conversation as public Messages (ADR-100): an assistant turn the
    /// loop received keeps the provider's own bytes in provider_turn (ADR-085)
    /// and is replayed verbatim on every later request in the run.
    history: Vec<Message>,
    /// The turns of the last call, when it failed or was stopped; empty
    /// after a call that succeeded (HANDOFF-105 F5, owner decision 2).
    unsaved: Vec<Message>,
}

fn lock(conversation: &Mutex<Conversation>) -> MutexGuard<'_, Conversation> {
    // A panic in a tool cannot leave the conversation half-written: every
    // write under the lock is one assignment.
    conversation.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One call of the loop: what every turn sends, and what the call made.
struct Run {
    config: &'static ProviderSpec,
    /// The prepared Request; its messages are the history. Each turn sends
    /// them with the call's turns so far.
    request: Request,
    /// The call's turns, the user turn first; they join the history only
    /// when the call succeeds.
    turns: Vec<Message>,
    /// Seeded from the first turn, not from a default: absorbing addition's
    /// identity is a REPORTED zero, and `Usage::default()` reports nothing,
    /// so an all-None seed would absorb every turn back to nothing
    /// (ADR-081 AVAIL-005).
    total_usage: Option<Usage>,
    conversation: Arc<Mutex<Conversation>>,
    saved: bool,
}

impl Run {
    /// The call succeeded: its turns join the history. The run is done with
    /// its request and turns after this; only the final event is left.
    fn save(&mut self) {
        let mut history = std::mem::take(&mut self.request.messages);
        history.append(&mut self.turns);
        lock(&self.conversation).history = history;
        self.saved = true;
    }
}

impl Drop for Run {
    /// A call that failed, or whose future was dropped, leaves the history
    /// as it was and keeps its complete turns for `unsaved_turns`
    /// (HANDOFF-105 F5, BUG-127). A dropped stream drops its run, so this is
    /// also where a stream stop sets the unsaved turns.
    fn drop(&mut self) {
        if !self.saved {
            lock(&self.conversation).unsaved = complete_turns(std::mem::take(&mut self.turns));
        }
    }
}

/// The turns up to the last complete one (BUG-127, owner 2026-11-28): a
/// trailing model turn whose tool calls do not all have a result is dropped
/// together with the results it has, so the unsaved turns are always valid to
/// send back. A tool that already ran is not undone.
fn complete_turns(mut turns: Vec<Message>) -> Vec<Message> {
    let Some(last) = turns.iter().rposition(|m| m.role == "assistant") else {
        return turns;
    };
    let answered: HashSet<&str> = turns[last + 1..]
        .iter()
        .flat_map(|m| &m.parts)
        .filter_map(|part| match part {
            Part::ToolResult(result) => Some(result.tool_use_id.as_str()),
            _ => None,
        })
        .collect();
    let complete = turns[last].parts.iter().all(|part| match part {
        Part::ToolCall(call) => answered.contains(call.id.as_str()),
        _ => true,
    });
    if !complete {
        turns.truncate(last);
    }
    turns
}

/// The agent loop. Cloning it shares the conversation.
#[derive(Clone)]
pub struct Agent {
    provider: Provider,
    /// The Request every turn sends, without its messages: the model, system,
    /// tool definitions and options (ADR-098 RQC-001). The history fills
    /// `messages` on each turn.
    request: Request,
    /// The functions that run the tools, kept beside the Request, which holds
    /// only their definitions (RQC-018).
    tools: Vec<Tool>,
    options: SendOptions,
    conversation: Arc<Mutex<Conversation>>,
    max_tool_iterations: usize,
}

impl Agent {
    pub(crate) fn new(
        provider: Provider,
        request: Request,
        tools: Vec<Tool>,
        options: SendOptions,
    ) -> Self {
        Self {
            provider,
            request,
            tools,
            options,
            conversation: Arc::default(),
            max_tool_iterations: 10,
        }
    }

    /// public_messages returns a copy of the agent's conversation history
    /// for the typed builder's `bot.messages()` reader (ADR-020 HIST-004).
    /// The provider_turn of each turn crosses too (ADR-085), so save_history
    /// serializes the turn the next request would replay.
    pub fn public_messages(&self) -> Vec<Message> {
        lock(&self.conversation).history.clone()
    }

    /// unsaved_turns returns a copy of the complete turns of the last call
    /// that failed or was stopped, for the typed builder's
    /// `bot.unsaved_turns()` reader.
    pub fn unsaved_turns(&self) -> Vec<Message> {
        lock(&self.conversation).unsaved.clone()
    }

    pub fn set_max_tool_iterations(&mut self, iterations: usize) {
        self.max_tool_iterations = iterations;
    }

    /// ADR-020 HIST-007: seed the agent's history from a public Message
    /// list. A turn restored from load_history carries its provider_turn back
    /// into the loop, which is what makes cross-process resume (ADR-023)
    /// replay rather than reconstruct.
    pub fn seed_history(&mut self, messages: Vec<Message>) {
        lock(&self.conversation).history = messages;
    }

    /// The request is prepared (validated, model resolved) with the user turn
    /// before the turn joins the history, so a rejected request leaves the
    /// history as it was (HANDOFF-105 F3). Every turn of the loop sends the
    /// same Request with a longer history, so one preparation holds for all
    /// of them.
    ///
    /// Once the call starts it is all-or-nothing (owner decision 4,
    /// HANDOFF-105 F4). The call builds its turns in a list of its own and
    /// adds them to the history only when it succeeds (HANDOFF-105 F5), so a
    /// dropped `chat` future leaves the history as it was. On any error the
    /// call returns the error that stopped it, and keeps the turns it made,
    /// tool results included, for `unsaved_turns` (owner decision 2, F5).
    /// Only complete turns are kept: a model turn whose tool calls do not
    /// all have a result is dropped with its results (BUG-127).
    pub async fn chat(&mut self, message: impl Into<String>) -> Result<Response, Error> {
        self.call(message.into(), None).await
    }

    /// The same call as [`Agent::chat`] with each turn's request streamed
    /// (ADR-111 AGS-001). The stream owns a clone of the agent; its turns
    /// join this agent's history when it completes. The call clears the
    /// unsaved turns of the call before at once, not when the stream is
    /// first read (BUG-127).
    pub(crate) fn stream(&self, message: String) -> AgentStream {
        lock(&self.conversation).unsaved.clear();
        let agent = self.clone();
        AgentStream::new(move |sink| async move { agent.call(message, Some(sink.as_ref())).await })
    }

    /// One Prompt or Stream call: `sink` receives the stream's events, and
    /// is `None` for Prompt.
    async fn call(&self, message: String, sink: Option<&EventSink>) -> Result<Response, Error> {
        lock(&self.conversation).unsaved.clear();
        let mut run = self.begin(message)?;
        if sink.is_some() && wire_shape_turn_rebuild(run.config.chat_wire_shape).is_none() {
            run.turns.clear();
            return Err(Error::Validation {
                field: "provider".into(),
                message: format!(
                    "Agent.stream does not support the {} wire shape",
                    run.config.chat_wire_shape
                ),
            });
        }
        // The last step saves the run before its final event (BUG-127).
        self.run_loop(&mut run, sink).await
    }

    /// Prepares one call: the history plus the user turn, validated and with
    /// the model resolved. Nothing is sent.
    fn begin(&self, message: String) -> Result<Run, Error> {
        crate::request::validate_provider(&self.provider)?;
        let config = provider_config(self.provider.name);
        let mut messages = self.public_messages();
        let history_len = messages.len();
        // A user turn is llmkit's own, never a provider's.
        messages.push(Message::new("user", message));
        let mut request = prepare_request(
            &self.provider,
            config,
            &Request {
                messages,
                ..self.request.clone()
            },
        )?;
        let turns = request.messages.split_off(history_len);
        Ok(Run {
            config,
            request,
            turns,
            total_usage: None,
            conversation: self.conversation.clone(),
            saved: false,
        })
    }

    /// The agent loop: steps until a turn asks for no tool, or the iteration
    /// limit is reached.
    async fn run_loop(&self, run: &mut Run, sink: Option<&EventSink>) -> Result<Response, Error> {
        for _ in 0..self.max_tool_iterations {
            if let Some(response) = self.step(run, sink).await? {
                return Ok(response);
            }
        }
        Err(Error::Unsupported(format!(
            "max tool iterations ({}) reached",
            self.max_tool_iterations
        )))
    }

    /// One step of the loop (ADR-111 AGS-003, STEP-001..003): one provider
    /// round trip, then the tool runs that turn asks for. Returns the final
    /// Response when the turn asks for no tool, and `None` when the loop goes
    /// on. Errors are returned, never kept.
    ///
    /// With a `sink` the request is streamed, and the step emits each text
    /// delta as it arrives, each tool call before it runs, each tool result
    /// after it, and the turn's usage last.
    async fn step(
        &self,
        run: &mut Run,
        sink: Option<&EventSink>,
    ) -> Result<Option<Response>, Error> {
        let config = run.config;
        // The middleware fires around every LLM call (`MiddlewareOp::LlmRequest`)
        // and every tool invocation (`MiddlewareOp::ToolCall`).
        let middleware = self.options.middleware.clone();
        // Build the request through the shared encoder (ADR-026 PIPE-001,
        // ADR-098 RQC-001, RQC-017): the agent constructs no body of its
        // own. Its history becomes the Request's messages, and encode_chat
        // checks every turn before the pre hook fires, as on the
        // Text/batch path.
        let turn_request = Request {
            messages: run
                .request
                .messages
                .iter()
                .chain(run.turns.iter())
                .cloned()
                .collect(),
            ..run.request.clone()
        };
        let ChatRequest {
            request: turn_request,
            body,
            headers: content,
        } = encode_chat(&self.provider, config, &turn_request)?;
        let model = turn_request.model.clone();
        let headers = send_headers(&self.provider, config, &content);

        // Fire LlmRequest middleware around each turn of the agent loop.
        let llm_event = Event {
            op: MiddlewareOp::LlmRequest,
            provider: format!("{:?}", self.provider.name),
            model_unlisted: !crate::model_lookup::chat_model_listed(self.provider.name, &model),
            model: model.clone(),
            ..Event::default()
        };
        let llm_start = crate::clock::Instant::now();
        fire_pre(&middleware, &llm_event)?;

        let llm_outcome: Result<Response, Error> = match sink {
            None => self.post_turn(config, &model, body, &headers).await,
            Some(sink) => self.stream_turn(config, &model, body, &headers, sink).await,
        };

        let mut llm_post = llm_event.clone();
        llm_post.duration = Some(llm_start.elapsed());
        match &llm_outcome {
            // Per-TURN usage, not the running total: a middleware observing
            // one request should see what that request consumed.
            Ok(resp) => llm_post.usage = Some(resp.usage),
            Err(err) => set_event_error(&mut llm_post, err),
        }
        fire_post(&middleware, &llm_post);

        let parsed_response = llm_outcome?;
        run.total_usage = Some(match run.total_usage {
            Some(total) => accumulate_usage(total, parsed_response.usage),
            None => parsed_response.usage,
        });

        // Record the assistant turn as the response's parts: its text and
        // its tool calls, in the order the provider sent them (owner
        // decision 1, HANDOFF-105 F4). provider_turn is the same turn as
        // the provider wrote it, and is what the NEXT request sends
        // (ADR-085). Before F4 the loop kept only the tool calls of a tool
        // turn, which dropped the model's text beside them.
        run.turns.push(Message {
            role: "assistant".into(),
            parts: parsed_response.parts.clone(),
            provider_turn: parsed_response.provider_turn.clone(),
        });
        let calls = parsed_response.tool_calls();
        if calls.is_empty() {
            // The call is complete: it joins the history BEFORE the final
            // event, so a caller that has taken the last turn end finds the
            // history saved even if it stops there (BUG-127).
            run.save();
            emit(sink, AgentEvent::TurnEnd(parsed_response.usage)).await;
            // The terminal Response is the decoder's, with the loop's
            // usage total (ADR-076 SYM-004: one reader).
            return Ok(Some(Response {
                usage: run.total_usage.unwrap_or_default(),
                ..parsed_response
            }));
        }

        for call in calls {
            // The tool runs only once the caller has taken this event: a
            // stop here means it never runs (BUG-127).
            emit(sink, AgentEvent::ToolCall(call.clone())).await;
            // One ToolResult per call: the history turn and the streamed
            // event carry the same value, error flag included (ADR-088
            // STEP-020).
            let result = self.run_tool(&model, call)?;
            // One tool turn per result (ADR-100 MSG-009).
            run.turns.push(Message {
                role: "tool".into(),
                parts: vec![Part::ToolResult(result.clone())],
                provider_turn: None,
            });
            emit(sink, AgentEvent::ToolResult(result)).await;
        }
        emit(sink, AgentEvent::TurnEnd(parsed_response.usage)).await;
        Ok(None)
    }

    /// Prompt's round trip: one POST, one JSON reply.
    async fn post_turn(
        &self,
        config: &'static ProviderSpec,
        model: &str,
        mut body: Value,
        headers: &[(String, String)],
    ) -> Result<Response, Error> {
        // Caching is a shared request-construction step (ADR-026): applied
        // on every send path by construction, like the Text path. Before
        // this, a .caching() agent silently paid full input price every turn
        // (BUG-004). apply_caching no-ops when caching is off. It runs inside
        // the outcome, so a caching error reaches the post hook.
        crate::caching::apply_caching(&mut body, &self.provider, model, &self.options, config)
            .await?;
        let url = send_url(&self.provider, config, &request_path(config, model));
        let reply = if matches!(auth_scheme(self.provider.name), AuthScheme::SigV4) {
            // ADR-052: caller custom headers ride alongside the signed
            // Bedrock request (added post-signing).
            let caller_headers: Vec<(String, String)> = self
                .provider
                .headers
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect();
            let region = std::env::var(config.region_env_var).map_err(|_| Error::Validation {
                field: "provider".into(),
                message: format!("missing env var {}", config.region_env_var),
            })?;
            let secret_key =
                std::env::var(config.secret_key_env_var).map_err(|_| Error::Validation {
                    field: "provider".into(),
                    message: format!("missing env var {}", config.secret_key_env_var),
                })?;
            let session_token = if config.session_token_env_var.is_empty() {
                String::new()
            } else {
                std::env::var(config.session_token_env_var).unwrap_or_default()
            };
            crate::http::post_json_sigv4(
                &url,
                &self.provider.transport(),
                body,
                &crate::http::SigV4Credentials {
                    access_key: &self.provider.api_key,
                    secret_key: &secret_key,
                    session_token: &session_token,
                    region: &region,
                    service: config.service_name,
                },
                &caller_headers,
            )
            .await?
        } else {
            crate::http::post_json(&url, &self.provider.transport(), body, headers).await?
        };
        let response_body = reply.success(self.provider.name)?;
        decode_response_raw(
            self.provider.name,
            config.chat_wire_shape,
            &response_body,
            self.options.raw,
        )
    }

    /// Stream's round trip: the request streamed, each text delta emitted as
    /// it arrives, and the turn rebuilt into the Response Prompt would get
    /// (ADR-111 TRB-004).
    async fn stream_turn(
        &self,
        config: &'static ProviderSpec,
        model: &str,
        body: Value,
        headers: &[(String, String)],
        sink: &EventSink,
    ) -> Result<Response, Error> {
        let mut reader = crate::sse::reader::open_stream(
            &self.provider,
            config,
            model,
            body,
            headers,
            &self.options,
        )
        .await?;
        let mut deltas = VecDeque::new();
        loop {
            let ended = reader.read(&mut deltas).await?;
            while let Some(delta) = deltas.pop_front() {
                emit(Some(sink), AgentEvent::TextDelta(delta)).await;
            }
            if ended {
                return reader.into_response();
            }
        }
    }

    /// Runs one tool call between its tool_call middleware events and
    /// returns its result (ADR-088 Amendment 1). It is the one place the
    /// loop builds a ToolResult (STEP-020).
    ///
    /// A tool that returns `Err` and a tool nobody registered both give an
    /// error result the model reads: the text starts with "error: " and
    /// `is_error` is set. Both fire the pre and the post event, and the post
    /// event carries the error (STEP-018). A panic in a tool is not caught:
    /// it unwinds to the caller (STEP-017). Only a middleware veto is an
    /// `Err` here.
    fn run_tool(&self, model: &str, call: ToolCall) -> Result<ToolResult, Error> {
        // ToolCall.input is the argument JSON text (HANDOFF-105 F6). A
        // tool's run() callback takes a Map, so parse the text into one
        // (defaulting to {} when input is absent, null or not an object).
        let input: Map<String, Value> = call
            .input
            .as_deref()
            .and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or_default();
        let tool_event = Event {
            op: MiddlewareOp::ToolCall,
            provider: format!("{:?}", self.provider.name),
            model: model.to_string(),
            tool: call.name.clone(),
            args: input.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
            ..Event::default()
        };
        let tool_start = crate::clock::Instant::now();
        fire_pre(&self.options.middleware, &tool_event)?;

        let outcome = match self.find_tool(&call.name) {
            Some(tool) => tool.run(input),
            // The name is written as the model sent it, the same bytes in
            // every SDK; {:?} would escape it.
            None => Err(format!("unknown tool \"{}\"", call.name)),
        };
        let (content, error) = match outcome {
            Ok(content) => (content, None),
            Err(error) => (format!("error: {error}"), Some(error)),
        };

        let mut tool_post = tool_event;
        tool_post.result = content.clone();
        tool_post.duration = Some(tool_start.elapsed());
        let is_error = error.is_some();
        // The error reaches middleware and telemetry, as in Go and
        // TypeScript (BUG-069). It is untyped, so its kind is the catch-all
        // "error" (ADR-071).
        if let Some(error) = error {
            tool_post.err = Some(error);
            tool_post.err_type = "error".to_string();
        }
        fire_post(&self.options.middleware, &tool_post);

        Ok(ToolResult {
            tool_use_id: call.id,
            content,
            is_error,
        })
    }

    fn find_tool(&self, name: &str) -> Option<&Tool> {
        self.tools.iter().find(|tool| tool.name == name)
    }
}

/// Hands `event` to the stream and waits until its reader has taken it, so
/// the loop runs no further than the caller reads. Prompt has no sink.
async fn emit(sink: Option<&EventSink>, event: AgentEvent) {
    if let Some(sink) = sink {
        sink.emit(event).await;
    }
}















































































































































































































