//! The one stream reader (ADR-111 TRB-001), shared by `Text::stream` and
//! `Agent::stream`. It reads the reply body with the vendored WHATWG parser,
//! keeps the 16 MiB limits, ends on the shape's done signal, turns an error
//! frame into an API error, and either rebuilds the turn into the one-shot
//! body (a shape with rebuild rows) or reads the stream locators.

use std::collections::VecDeque;

use serde_json::Value;

use crate::error::{Error, StreamErrorKind};
use crate::options::SendOptions;
use crate::paths::{extract_string_path, opt_int_path};
use crate::providers::generated::providers::{ProviderName, ProviderSpec};
use crate::providers::generated::request::{auth_scheme, AuthScheme};
use crate::providers::generated::stream::{
    stream_config, wire_shape_stream_config, wire_shape_stream_finish_reason_path,
    wire_shape_stream_response_id_path, wire_shape_stream_response_model_path,
    wire_shape_turn_rebuild, StreamDef,
};
use crate::request::{request_path, send_url};
use crate::response::{decode_finish_reason, decode_response_raw, opt_string};
use crate::sse::{RawSseParser, Rebuild};
use crate::structs::{Part, Response};
use crate::types::{Provider, Usage};

/// The most bytes fed to the parser with no event dispatched (llmkit-sse
/// ADR 0009 MEM-003).
pub(crate) const PENDING_LIMIT: usize = 16 * 1024 * 1024;

/// Sends a streamed chat request and checks the status. `body` is the
/// encoded request; the stream flags are added here. Returns the reader for
/// the reply body.
pub(crate) async fn open_stream(
    provider: &Provider,
    config: &ProviderSpec,
    model: &str,
    mut body: Value,
    headers: &[(String, String)],
    options: &SendOptions,
) -> Result<Reader, Error> {
    let frames = Frames::new(provider, config, options.raw)?;
    let stream = frames.stream;
    let url = build_stream_url(provider, config, stream, model);
    crate::caching::apply_caching(&mut body, provider, model, options, config).await?;
    if !stream.param.is_empty() {
        if let Some(object) = body.as_object_mut() {
            object.insert(stream.param.to_string(), Value::Bool(true));
        }
    }
    // BUG-028: opt into a streamed usage frame where the provider requires it.
    if stream.usage_opt_in {
        if let Some(object) = body.as_object_mut() {
            object.insert(
                "stream_options".to_string(),
                serde_json::json!({ "include_usage": true }),
            );
        }
    }

    let client = crate::http::client_for(provider.timeout)?;
    let request_builder =
        crate::http::with_headers(crate::http::json_post(&client, &url, &body)?, headers);
    let response = crate::http::within(provider.timeout, request_builder.send()).await?;
    let status = response.status();
    if !status.is_success() {
        let body = crate::http::read_text(response, provider.timeout).await?;
        return Err(crate::response::parse_api_error(
            provider,
            status.as_u16(),
            &body,
        ));
    }

    Ok(Reader {
        // Every target reads the body chunk by chunk, so each delta reaches
        // the caller as it arrives, and each read waits at most the idle
        // timeout.
        body: crate::http::Body::new(response, provider.timeout),
        frames,
    })
}

/// The reply body and everything read from it so far.
pub(crate) struct Reader {
    body: crate::http::Body,
    frames: Frames,
}

impl Reader {
    /// Reads one chunk and appends its text deltas to `deltas`. Returns true
    /// when the reply has ended with its done signal, or at the end of a body
    /// whose shape declares none.
    pub(crate) async fn read(&mut self, deltas: &mut VecDeque<String>) -> Result<bool, Error> {
        if self.frames.done {
            return Ok(true);
        }
        match self.body.next_chunk().await? {
            Some(chunk) => self.frames.chunk(&chunk, deltas),
            None => self.frames.end(),
        }
    }

    /// The reply's Response ([`Frames::into_response`]).
    pub(crate) fn into_response(self) -> Result<Response, Error> {
        self.frames.into_response()
    }
}

/// Rebuilds the one-shot body a whole Chat Completions stream stands for,
/// fed as one chunk: the stream-wire suite's entry to the reader
/// (ADR-111 TRB-008).
pub(crate) fn rebuild_bytes(provider: &Provider, sse: &[u8]) -> Result<String, Error> {
    let config = crate::providers::generated::providers::provider_config(provider.name);
    let mut frames = Frames::new(provider, config, false)?;
    let mut deltas = VecDeque::new();
    if !frames.chunk(sse, &mut deltas)? {
        frames.end()?;
    }
    match frames.rebuild.take() {
        Some(rebuild) => rebuild.finish(),
        None => Err(Error::Validation {
            field: "provider".into(),
            message: format!(
                "the {} wire shape has no rebuild rows",
                config.chat_wire_shape
            ),
        }),
    }
}

/// The stream reader's state: the parser, the limits, and what the events
/// read so far hold. It reads bytes; [`Reader`] fetches them.
pub(crate) struct Frames {
    parser: RawSseParser,
    /// Bytes fed to the parser since it last dispatched an event.
    pending: usize,
    /// The shape's done signal or done event arrived.
    done: bool,
    stream: &'static StreamDef,
    provider: ProviderName,
    provider_slug: &'static str,
    chat_wire_shape: &'static str,
    raw: bool,
    /// The turn being rebuilt, for a shape with rebuild rows (TRB-004).
    rebuild: Option<Rebuild>,
    finish_loc: (&'static str, &'static str),
    id_loc: (&'static str, &'static str),
    model_loc: (&'static str, &'static str),
    usage: Usage,
    full_text: String,
    fields: StreamFields,
}

impl Drop for Frames {
    /// An early stop: the parser stops, and dropping the body cancels the
    /// request.
    fn drop(&mut self) {
        self.parser.abort();
    }
}

impl Frames {
    fn new(provider: &Provider, config: &ProviderSpec, raw: bool) -> Result<Frames, Error> {
        let (stream, locators) =
            stream_settings(provider, config).ok_or_else(|| Error::Validation {
                field: "provider".into(),
                message: format!("streaming not supported: {:?}", provider.name),
            })?;
        Ok(Frames {
            parser: RawSseParser::new(),
            pending: 0,
            done: false,
            stream,
            provider: provider.name,
            provider_slug: config.slug,
            chat_wire_shape: config.chat_wire_shape,
            raw,
            rebuild: wire_shape_turn_rebuild(config.chat_wire_shape).map(Rebuild::new),
            finish_loc: parse_stream_finish_path(locators.finish_reason),
            id_loc: parse_stream_finish_path(locators.id),
            model_loc: parse_stream_finish_path(locators.model),
            usage: Usage::default(),
            full_text: String::new(),
            fields: StreamFields::default(),
        })
    }

    /// The end of the body. A trailing event with no blank line after it is
    /// discarded (TRB-005); a shape that declares a done signal and never
    /// sent it is `incomplete`. Returns true: the reply has ended.
    fn end(&mut self) -> Result<bool, Error> {
        self.parser.finish();
        if self.declares_done() {
            return Err(Error::stream(
                StreamErrorKind::Incomplete,
                format!(
                    "the reply ended before its done signal {:?}",
                    self.done_name()
                ),
            ));
        }
        Ok(true)
    }

    /// Feeds one chunk and appends its text deltas to `deltas`. Returns true
    /// on the done signal.
    fn chunk(&mut self, chunk: &[u8], deltas: &mut VecDeque<String>) -> Result<bool, Error> {
        self.pending += chunk.len();
        let events = self.parser.feed(chunk);
        if !events.is_empty() {
            self.pending = 0;
        }
        for event in events {
            // The parser names an event with no `event:` line "message";
            // the stream facts name it "" (TRB-004).
            let name = if event.event == "message" {
                ""
            } else {
                event.event.as_str()
            };
            if self.event(name, &event.data, deltas)? {
                self.done = true;
                self.parser.abort();
                return Ok(true);
            }
        }
        if self.pending > PENDING_LIMIT {
            self.parser.abort();
            return Err(Error::stream(
                StreamErrorKind::TooLarge,
                format!("{PENDING_LIMIT} bytes arrived with no complete event"),
            ));
        }
        Ok(false)
    }

    fn declares_done(&self) -> bool {
        !self.stream.done_signal.is_empty()
            || (self.stream.uses_event_types && !self.stream.done_event.is_empty())
    }

    fn done_name(&self) -> &'static str {
        if self.stream.done_signal.is_empty() {
            self.stream.done_event
        } else {
            self.stream.done_signal
        }
    }

    /// Reads one dispatched event. Returns true for the done signal.
    fn event(
        &mut self,
        name: &str,
        data: &str,
        deltas: &mut VecDeque<String>,
    ) -> Result<bool, Error> {
        let stream = self.stream;
        // Data-level done sentinel (e.g., OpenAI [DONE]) is literal, not JSON.
        if !stream.done_signal.is_empty() && data == stream.done_signal {
            return Ok(true);
        }

        let parsed: Option<Value> = serde_json::from_str(data).ok();

        // An error event ends the stream with an API error and no Response.
        if let Some(parsed_value) = parsed.as_ref() {
            if let Some(err) =
                stream_error_event(stream, self.provider_slug, parsed_value, name, data)
            {
                return Err(err);
            }
        }

        if let Some(rebuild) = self.rebuild.as_mut() {
            if matches!(parsed, Some(Value::Object(_))) {
                rebuild.frame(name, data)?;
            }
        } else if !stream.final_events.is_empty() {
            // The final event's body holds usage, finish reason, id and
            // model; no other frame is read for them.
            if let Some(ref parsed_value) = parsed {
                if stream.final_events.contains(&name) {
                    self.read_final_body(parsed_value);
                }
            }
        } else if let Some(ref parsed_value) = parsed {
            // ADR-013: capture stream-time finish-reason BEFORE the
            // event-level done return, so a finish locator that names the
            // done event still sees its body. (Anthropic's is
            // message_delta:delta.stop_reason.)
            let value = read_locator(self.finish_loc, parsed_value, name);
            if !value.is_empty() && value != "FINISH_REASON_UNSPECIFIED" {
                self.fields.finish_reason = Some(value);
            }
            let value = read_locator(self.id_loc, parsed_value, name);
            if !value.is_empty() {
                self.fields.id = Some(value);
            }
            let value = read_locator(self.model_loc, parsed_value, name);
            if !value.is_empty() {
                self.fields.model = Some(value);
            }
        }

        if stream.uses_event_types && !stream.done_event.is_empty() && name == stream.done_event {
            return Ok(true);
        }

        let Some(parsed) = parsed else {
            return Ok(false);
        };

        if stream.uses_event_types {
            if name == stream.content_event {
                self.delta(extract_string_path(&parsed, stream.delta_text_path), deltas);
            }
            if self.rebuild.is_none()
                && !stream.usage_event.is_empty()
                && name == stream.usage_event
            {
                self.usage.output = opt_int_path(&parsed, stream.usage_output_path);
                self.usage.input = opt_int_path(&parsed, stream.usage_input_path);
            }
        } else {
            self.delta(extract_string_path(&parsed, stream.delta_text_path), deltas);
            // Usage arrives in ONE late frame; every earlier frame carries
            // none. The gate is therefore "did this frame report it", not
            // "is the number big enough" — the old `> 0` test also threw
            // away a genuinely reported zero (ADR-081 AVAIL-001).
            if self.rebuild.is_none() {
                if let Some(value) = opt_int_path(&parsed, stream.usage_input_path) {
                    self.usage.input = Some(value);
                }
                if let Some(value) = opt_int_path(&parsed, stream.usage_output_path) {
                    self.usage.output = Some(value);
                }
            }
        }
        Ok(false)
    }

    fn delta(&mut self, text: String, deltas: &mut VecDeque<String>) {
        if text.is_empty() {
            return;
        }
        if self.rebuild.is_none() {
            self.full_text.push_str(&text);
        }
        deltas.push_back(text);
    }

    /// Reads usage and the bare stream locators in the response a final event
    /// carries, and keeps the body for finish-reason decoding.
    fn read_final_body(&mut self, parsed: &Value) {
        let stream = self.stream;
        let final_body = if stream.final_body_path.is_empty() {
            parsed
        } else {
            match parsed.get(stream.final_body_path) {
                Some(body) if body.is_object() => body,
                _ => return,
            }
        };
        if let Some(value) = opt_int_path(final_body, stream.usage_input_path) {
            self.usage.input = Some(value);
        }
        if let Some(value) = opt_int_path(final_body, stream.usage_output_path) {
            self.usage.output = Some(value);
        }
        let value = read_locator(("", self.finish_loc.1), final_body, "");
        if !value.is_empty() {
            self.fields.finish_reason = Some(value);
        }
        let value = read_locator(("", self.id_loc.1), final_body, "");
        if !value.is_empty() {
            self.fields.id = Some(value);
        }
        let value = read_locator(("", self.model_loc.1), final_body, "");
        if !value.is_empty() {
            self.fields.model = Some(value);
        }
        self.fields.body = Some(final_body.clone());
    }

    /// The reply's Response. A rebuilt turn is decoded by the one-shot
    /// decoder, so it reads what `Prompt` reads (TRB-004); any other shape
    /// keeps what the stream locators read.
    pub(crate) fn into_response(mut self) -> Result<Response, Error> {
        if let Some(rebuild) = self.rebuild.take() {
            let body = rebuild.finish()?;
            return decode_response_raw(self.provider, self.chat_wire_shape, &body, self.raw);
        }
        let fields = std::mem::take(&mut self.fields);
        let text = std::mem::take(&mut self.full_text);
        Ok(fields.into_response(self.chat_wire_shape, text, self.usage))
    }
}

/// The API error an error event reports, or `None` when the frame is not
/// one. On an event-typed stream the event name selects it. On a stream
/// without event types an error event named "" matches a data frame whose
/// message path holds a value (TRB-007). The status is 200: the HTTP reply
/// succeeded and the failure arrived in it. Retryable only for a code the
/// stream lists; every other code, an unknown one included, is not.
fn stream_error_event(
    stream: &StreamDef,
    provider_slug: &str,
    parsed: &Value,
    current_event: &str,
    data: &str,
) -> Option<Error> {
    let event = stream
        .error_events
        .iter()
        .find(|e| e.event == current_event)?;
    let mut message = extract_string_path(parsed, event.message_path);
    if !stream.uses_event_types && message.is_empty() {
        return None;
    }
    if message.is_empty() {
        message = data.to_string();
    }
    let code = extract_string_path(parsed, event.code_path);
    let retryable = !code.is_empty() && stream.retryable_error_codes.contains(&code.as_str());
    let mut err = Error::api(provider_slug, 200, message).retryable(retryable);
    if !code.is_empty() {
        err = err.reason(code);
    }
    Some(err)
}

/// The ADR-013 locators a stream reads its finish reason, response id and
/// model from (ADR-099 CRF-014). Empty disables a capture.
struct StreamLocators {
    finish_reason: &'static str,
    id: &'static str,
    model: &'static str,
}

/// The values the locators found; each `None` when no frame matched.
#[derive(Default)]
struct StreamFields {
    finish_reason: Option<String>,
    id: Option<String>,
    model: Option<String>,
    /// The response a final event carried; `None` when the stream declares
    /// no final events. The finish reason is decoded with it, as a one-shot
    /// body is (ADR-099 CRF-007).
    body: Option<Value>,
}

impl StreamFields {
    /// The stream reads the same table as the one-shot body (ADR-099 CRF-008).
    /// A stream with final events keeps the final body, so a fused value
    /// (CRF-007) such as Responses `incomplete` keeps its detail; any other
    /// stream keeps no body, and a fused value decodes to `Other`.
    fn into_response(self, chat_wire_shape: &str, text: String, usage: Usage) -> Response {
        Response {
            parts: if text.is_empty() {
                Vec::new()
            } else {
                vec![Part::Text(text)]
            },
            usage,
            finish_reason: decode_finish_reason(
                chat_wire_shape,
                self.finish_reason.as_deref(),
                self.body.as_ref(),
            ),
            provider_finish_reason: self.finish_reason,
            id: self.id,
            model: self.model,
            chat_wire_shape: opt_string(chat_wire_shape.to_owned()),
            ..Response::default()
        }
    }
}

/// The string at a split locator's path in a frame of its event, or "" when
/// the frame does not match or carries no value there.
fn read_locator((event, path): (&str, &str), parsed: &Value, current_event: &str) -> String {
    if path.is_empty() || (!event.is_empty() && event != current_event) {
        return String::new();
    }
    extract_string_path(parsed, path)
}

// ADR-013: split `event_name:json.path` into its event-name prefix and
// the JSON path. Bare paths return ("", path); empty returns ("", "").
fn parse_stream_finish_path(p: &str) -> (&str, &str) {
    if p.is_empty() {
        return ("", "");
    }
    if let Some(idx) = p.find(':') {
        return (&p[..idx], &p[idx + 1..]);
    }
    ("", p)
}

/// The stream facts and stream locators for the effective wire shape. A shape
/// that declares its own (OpenAI Responses: event-typed SSE) outranks the
/// provider's, which describe the provider's default protocol (HANDOFF-087).
fn stream_settings(
    provider: &Provider,
    config: &ProviderSpec,
) -> Option<(&'static StreamDef, StreamLocators)> {
    let shape = config.chat_wire_shape;
    if let Some(stream) = wire_shape_stream_config(shape) {
        return Some((
            stream,
            StreamLocators {
                finish_reason: wire_shape_stream_finish_reason_path(shape),
                id: wire_shape_stream_response_id_path(shape),
                model: wire_shape_stream_response_model_path(shape),
            },
        ));
    }
    stream_config(provider.name).map(|stream| {
        (
            stream,
            StreamLocators {
                finish_reason: config.stream_finish_reason_path,
                id: config.stream_response_id_path,
                model: config.stream_response_model_path,
            },
        )
    })
}

fn build_stream_url(
    provider: &Provider,
    config: &ProviderSpec,
    stream: &StreamDef,
    model: &str,
) -> String {
    if stream.endpoint.is_empty() {
        return send_url(provider, config, &request_path(config, model));
    }

    let mut base = provider
        .base_url
        .clone()
        .unwrap_or_else(|| config.base_url.to_string());
    if !config.region_env_var.is_empty() {
        if let Ok(region) = std::env::var(config.region_env_var) {
            base = base.replace("{region}", &region);
        }
    }

    let mut endpoint = stream.endpoint.replace("{model}", model);
    endpoint = endpoint.replace("{apiKey}", &provider.api_key);

    if matches!(auth_scheme(provider.name), AuthScheme::QueryParamKey) {
        let separator = if endpoint.contains('?') { "&" } else { "?" };
        endpoint.push_str(separator);
        endpoint.push_str(config.auth_query_param);
        endpoint.push('=');
        endpoint.push_str(&provider.api_key);
    }

    format!("{base}{endpoint}")
}
