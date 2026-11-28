//! llmkit — unified LLM client. One API, many providers, zero deps.
//!
//! The public surface is the typed builder reachable via
//! `llmkit::builders::Client` plus types + error + middleware
//! re-exports. The legacy free-function layer (`prompt`, `prompt_stream`,
//! `generate_image`, `upload_file`, batch trio, `Agent`) was deleted in
//! v1.0.0 (plan 019); the bodies live on as `pub(crate)` helpers
//! consumed by the typed-builder terminals.

mod agent;
mod agent_stream;
mod batch;
pub mod builders;
mod caching;
// The generated catalogue tables are crate-internal (ADR-104 PUB-007). Every
// SDK emits the same facts and the Rust runtime reads a subset, so an unread
// field is not dead code here (same rule as providers::generated).
#[allow(dead_code)]
mod catalogue;
mod clock;
mod error;
mod http;
mod image;
mod job;
mod json_text;
mod middleware;
mod model_cache;
mod model_lookup;
mod models;
mod models_parsers;
mod music;
mod options;
mod part_kinds;
mod paths;
mod provider_turn;
pub mod providers;
mod request;
mod request_decode;
mod request_variant;
mod response;
mod response_parts;
mod sigv4;
mod speech;
mod sse;
mod stream;
mod structs;
mod telemetry;
mod transforms;
mod types;
mod uploads;
mod video;
mod wire;
mod wire_version;

// === v1.0.0 public surface ===
//
//
// configs (BatchDef, CachingDef, OptionDef, *_config helpers, response
// path tables, AuthScheme, SystemPlacement, ProviderSpec, ...) are
// no longer re-exported at the crate root. They were never part of
// the user-facing API; their public exposure would have locked every
// generated struct field into the SemVer 1.0 contract.
//
// Internal call sites continue to import them via the full
// `crate::providers::generated::*` paths.

/// Common imports for typed-builder callers (ADR-064 AJU-010).
/// Glob-import (`use llmkit::prelude::*`) to bring the async-handle
/// extension traits into scope so `handle.wait()` / `handle.poll()` —
/// and the `submit(...).await?.await?` compose (AJU-007) — resolve
/// without naming each `…HandleExt` trait explicitly.
pub mod prelude {
    pub use crate::builders::{BatchHandleExt, TranscriptionHandleExt, VideoHandleExt};
}

/// Not part of the public API, and it may change in any release: the
/// stream-wire conformance suite's entry to the stream reader (ADR-111
/// TRB-008). An integration test reaches only public items, and the suite
/// compares the rebuilt body's bytes, which no public value carries.
#[doc(hidden)]
pub mod __stream_wire {
    /// The one-shot body a whole Chat Completions stream from `provider`
    /// rebuilds to, or the error its reader returns.
    pub fn rebuild(provider: crate::ProviderName, sse: &[u8]) -> Result<String, crate::Error> {
        crate::sse::reader::rebuild_bytes(&crate::Provider::new(provider, ""), sse)
    }
}

pub use agent_stream::{AgentEvent, AgentStream};
pub use batch::{wait_batch, BatchPoll};
pub use builders::transcription::{wait_transcription, TranscriptionPoll};
pub use error::{Error, StreamErrorKind};
pub use image::{ImageData, MediaRef, Part};
pub use job::{JobFailure, JobFailureCode, JobState, JobStatus};
pub use middleware::{Event, MiddlewareFn, MiddlewareOp, MiddlewarePhase, MiddlewareVeto};
pub use models::CatalogueError;
pub use request::{encode_request, RESPONSES};
pub use request_decode::decode_request;
pub use stream::TextStream;
pub use structs::{
    AudioData, BatchHandle, File, ImageHints, ImageResponse, LiveResult, Message, ModelInfo,
    MusicHints, MusicResponse, ProviderError, ProviderTurn, Request, Response, SafetySetting,
    SpeechHints, SpeechResponse, ToolCall, ToolDefinition, ToolResult, TranscriptSegment,
    TranscriptionHandle, TranscriptionResponse, VideoData, VideoHandle, VideoHints, VideoResponse,
    WireRequest,
};
pub use telemetry::{build_otlp_traces, http_export, Telemetry, TelemetryExport};
pub use types::Capability;
pub use video::{cancel_video, submit_video, wait_video, VideoPoll, VideoRequest};
pub use wire::{load_history, save_history, WireError};
pub use wire_version::WIRE_SCHEMA_VERSION;
// Symmetric response codec (ADR-076): keyless, IO-free and pure. Deliberately
// NOT on the Client — a translator handling 27 providers cannot fabricate a
// credentialed client per provider to do arithmetic on a byte string. Promoting
// the reader out of the private `response` module is purely additive: it was
// `pub` inside a private module with no crate-root re-export, so it was
// unreachable.
pub use providers::generated::provider_info::ProviderInfo;
pub use providers::generated::providers::{ProviderName, UnknownProviderError, ALL_PROVIDER_NAMES};
pub use providers::generated::response::FinishReason;
pub use response::{decode_response, encode_response};
pub use types::{
    Tool, Usage, HARM_BLOCK_THRESHOLD_HIGH_ONLY, HARM_BLOCK_THRESHOLD_LOW_AND_ABOVE,
    HARM_BLOCK_THRESHOLD_MEDIUM_AND_ABOVE, HARM_BLOCK_THRESHOLD_NONE,
    HARM_CATEGORY_CIVIC_INTEGRITY, HARM_CATEGORY_DANGEROUS_CONTENT, HARM_CATEGORY_HARASSMENT,
    HARM_CATEGORY_HATE_SPEECH, HARM_CATEGORY_SEXUALLY_EXPLICIT,
};

// Internal re-exports — only the names actually reached via
// `crate::*` shortcuts. Other generated symbols (BatchDef, CachingDef,
// ToolCallDef, ...) are imported by their owning module via the full
// `crate::providers::generated::*` path on demand.
pub(crate) use middleware::{fire_post, fire_pre};
pub(crate) use providers::generated::caching::ResourceLifecycleDef;
pub(crate) use providers::generated::options::SupportedOptionDef;
pub(crate) use providers::generated::providers::{provider_config, ProviderSpec};
pub(crate) use providers::generated::request::{auth_scheme, AuthScheme};
pub(crate) use providers::generated::response::{
    response_text_config, response_text_path, usage_paths,
};
pub use types::Provider;

/// The Text send path. `protocol` is the ADR-055 chat-protocol token ("" keeps
/// the provider's default); it selects the wire shape (RQC-003).
pub(crate) async fn prompt(
    provider: &Provider,
    request: &Request,
    protocol: &str,
    options: options::SendOptions,
) -> Result<Response, Error> {
    crate::request::validate_provider(provider)?;
    let config = provider_config(provider.name);
    // ADR-055: resolve the effective chat protocol (Protocol(...) opt-in) so the
    // URL targets the protocol's endpoint (e.g. /v1/responses), the body takes
    // its envelope and the response is parsed with its wire shape. An
    // unknown/unsupported protocol errors here, before any network call.
    let effective = crate::request::resolve_chat_protocol(config, protocol)?;
    let chat = crate::request::encode_chat(provider, &effective, request)?;

    let base_event = Event {
        op: MiddlewareOp::LlmRequest,
        provider: format!("{:?}", provider.name),
        model: chat.request.model.clone(),
        model_unlisted: !crate::model_lookup::chat_model_listed(provider.name, &chat.request.model),
        ..Event::default()
    };
    let start = crate::clock::Instant::now();
    fire_pre(&options.middleware, &base_event)?;

    let mws = options.middleware.clone();
    let result = prompt_inner(provider, chat, &effective, options).await;

    let mut post_event = base_event.clone();
    post_event.duration = Some(start.elapsed());
    match &result {
        Ok(resp) => post_event.usage = Some(resp.usage),
        Err(err) => middleware::set_event_error(&mut post_event, err),
    }
    fire_post(&mws, &post_event);
    result
}

/// Posts an encoded request with the effective wire shape.
async fn prompt_inner(
    provider: &Provider,
    chat: crate::request::ChatRequest,
    effective: &ProviderSpec,
    options: options::SendOptions,
) -> Result<Response, Error> {
    let config = provider_config(provider.name);
    let crate::request::ChatRequest {
        request,
        mut body,
        headers: content,
    } = chat;
    let request = &request;
    let url = crate::request::send_url(
        provider,
        effective,
        &crate::request::request_path(effective, &request.model),
    );
    let headers = crate::request::send_headers(provider, effective, &content);
    crate::caching::apply_caching(&mut body, provider, &request.model, &options, effective).await?;

    let (status, response_body) =
        if matches!(crate::auth_scheme(provider.name), crate::AuthScheme::SigV4) {
            // ADR-052: caller custom headers ride alongside the signed
            // Bedrock request (added post-signing).
            let caller_headers: Vec<(String, String)> = provider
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
                provider.timeout,
                body,
                &crate::http::SigV4Credentials {
                    access_key: &provider.api_key,
                    secret_key: &secret_key,
                    session_token: &session_token,
                    region: &region,
                    service: config.service_name,
                },
                &caller_headers,
            )
            .await?
        } else {
            crate::http::post_json(&url, provider.timeout, body, &headers).await?
        };
    if !status.is_success() {
        return Err(crate::response::parse_api_error(
            provider,
            status.as_u16(),
            &response_body,
        ));
    }

    crate::response::decode_response_raw(
        provider.name,
        effective.chat_wire_shape,
        &response_body,
        options.raw,
    )
}
