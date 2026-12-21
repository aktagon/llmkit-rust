//! Music generation runtime — mirror of go/music.go (ADR-033).
//!
//! Pre-flight validation rejects image parts and unknown models before any
//! HTTP call; lyrics support is advisory (ADR-037 MUS-008), not gated —
//! lyrics fold into the prompt for the Predict shape. Dispatch branches on
//! the provider config's `wire_shape` — never on the provider name — which
//! fully determines the request body, the response audio path, AND the
//! byte encoding (base64 vs hex):
//!
//!   - MusicShapePredict (Vertex Lyria): instances/parameters envelope to
//!     :predict; audio at predictions[].audioContent (base64 WAV).
//!   - MusicShapeGenerateContent (Gemini Lyria 3): prompt + lyrics fold
//!     into contents[0].parts[].text with responseModalities=["AUDIO"];
//!     audio at candidates[0].content.parts[].inlineData.data (base64).
//!   - MusicShapeMinimax: top-level model/prompt/lyrics/audio_setting to
//!     the absolute gen endpoint; audio at data.audio (hex).

use base64::Engine;
use serde_json::{json, Value};

use crate::error::Error;
use crate::http::post_json_text;
use crate::image::Part;
use crate::json_text::write_json;
use crate::middleware::{fire_post, fire_pre, set_event_error, Event, MiddlewareFn, MiddlewareOp};
use crate::model_lookup::{fallback_mime, lookup_model};
use crate::part_kinds::check_part_kinds;
use crate::paths::extract_string_path;
use crate::providers::generated::music_gen::{music_gen_config, MusicGenDef, MusicModelDef};
use crate::providers::generated::providers::provider_config;
use crate::providers::generated::providers::ProviderSpec;
use crate::request::build_auth_headers;
use crate::response::opt_string;
use crate::structs::{AudioData, MusicResponse};
use crate::types::Provider;
use crate::AuthScheme;

// Wire-shape discriminators (mirror the generated string constants).
const SHAPE_PREDICT: &str = "MusicPredict";
const SHAPE_MINIMAX: &str = "MusicMinimax";
const SHAPE_GENERATE_CONTENT: &str = "MusicGenerateContent";

/// Music-generation request (ADR-033).
///
/// Model is required: music-generation models are explicit choices and the
/// text-generation default does not generate audio.
///
/// Input is provided in one of two mutually-exclusive forms:
///   - `prompt`: terse sugar for the prompt-only hot path. Internally
///     desugars to `parts: vec![Part::text(prompt)]` before serialisation.
///   - `parts`: canonical sequence of text and lyrics parts. A music
///     request never carries image parts; the runtime rejects them.
///
/// Pre-flight validation requires exactly one of `prompt` or `parts` to be
/// non-empty (XOR). Lyrics parts are rejected for instrumental-only models.
#[derive(Clone, Debug, Default)]
pub(crate) struct MusicRequest {
    pub model: String,
    pub prompt: String,
    pub parts: Vec<Part>,
}

/// Configures [`generate_music`].
#[derive(Clone, Default)]
pub(crate) struct MusicOptions {
    pub middleware: Vec<MiddlewareFn>,
    /// Opt-in: populate [`MusicResponse::raw`] with the parsed provider
    /// response body (ADR-014). Plumbed by the typed builder's `.raw()`.
    pub raw: bool,
}

impl std::fmt::Debug for MusicOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MusicOptions")
            .field("middleware", &format!("[{} fns]", self.middleware.len()))
            .field("raw", &self.raw)
            .finish()
    }
}

// AudioData and MusicResponse are declared in rust/src/structs.rs
// (ADR-018, API-PDS-002).

/// Produces audio from a text prompt, optionally conditioned on lyrics.
/// Input is either `prompt` (sugar) or `parts` (canonical sequence) —
/// exactly one must be set. Pre-flight validation rejects image parts and
/// unknown models before any HTTP call; lyrics support is advisory (ADR-037),
/// not gated. Fires the `MusicGeneration` middleware op pre + post.
pub async fn generate_music(
    provider: &Provider,
    request: &MusicRequest,
    options: &MusicOptions,
) -> Result<MusicResponse, Error> {
    let prepared = prepare_music(provider, request)?;

    let base_event = Event {
        op: MiddlewareOp::MusicGeneration,
        provider: format!("{:?}", provider.name),
        model: request.model.clone(),
        model_unlisted: !prepared.listed,
        ..Event::default()
    };
    let start = crate::clock::Instant::now();
    fire_pre(&options.middleware, &base_event)?;

    let result = (async {
        let wire = prepared.wire_request()?;
        let (status, response_body) =
            post_json_text(&wire.url, provider.timeout, wire.body, &wire.headers).await?;
        if !status.is_success() {
            return Err(Error::Api {
                hint: None,
                provider: format!("{:?}", provider.name),
                status_code: status.as_u16(),
                reason: crate::response::api_error_reason(provider.name, &response_body),
                message: response_body,
                retryable: crate::error::retryable_status(status.as_u16()),
            });
        }
        let raw: Value = serde_json::from_str(&response_body)?;
        let mut parsed = parse_music_response(
            prepared.mg_cfg.wire_shape,
            fallback_mime(prepared.mg_cfg.models, prepared.model, |m| m.output_mime),
            prepared.cfg,
            &raw,
        )?;
        if options.raw {
            parsed.raw = Some(raw);
        }
        Ok(parsed)
    })
    .await;

    let mut post_event = base_event.clone();
    post_event.duration = Some(start.elapsed());
    match &result {
        Ok(resp) => post_event.usage = Some(resp.usage),
        Err(err) => set_event_error(&mut post_event, err),
    }
    fire_post(&options.middleware, &post_event);
    result
}

/// The JSON body `generate_music` would send, built by the same
/// [`prepare_music`] and [`PreparedMusic::wire_request`] (ADR-106). Opens no
/// connection and fires no middleware.
pub(crate) fn preview_music_request(
    provider: &Provider,
    request: &MusicRequest,
) -> Result<String, Error> {
    Ok(prepare_music(provider, request)?.wire_request()?.body)
}

/// A music request that passed the pre-flight checks. `generate_music` fires
/// the pre middleware between [`prepare_music`] and
/// [`PreparedMusic::wire_request`], so a build error still reaches the post
/// middleware.
struct PreparedMusic<'a> {
    provider: &'a Provider,
    request: &'a MusicRequest,
    parts: Vec<Part>,
    cfg: &'static ProviderSpec,
    mg_cfg: &'static MusicGenDef,
    model: Option<&'static MusicModelDef>,
    listed: bool,
}

/// The URL, headers and JSON text of a music request. The URL and headers can
/// carry the key, so only the body leaves through `preview_request`.
struct MusicWireRequest {
    url: String,
    headers: Vec<(String, String)>,
    body: String,
}

/// Runs every pre-flight check `generate_music` runs, in the same order.
fn prepare_music<'a>(
    provider: &'a Provider,
    request: &'a MusicRequest,
) -> Result<PreparedMusic<'a>, Error> {
    if provider.api_key.is_empty() {
        return Err(Error::Validation {
            field: "api_key".into(),
            message: "required".into(),
        });
    }
    if request.model.is_empty() {
        return Err(Error::Validation {
            field: "model".into(),
            message: "required for music generation".into(),
        });
    }

    let parts = normalize_music_parts(request)?;
    check_part_kinds("music_generation", &parts)?;

    let mg_cfg = music_gen_config(provider.name).ok_or_else(|| Error::Validation {
        field: "provider".into(),
        message: format!("{:?} does not support music generation", provider.name),
    })?;
    // ADR-102 MPT-001: an unlisted model (None) is sent as given.
    let (model, listed) = lookup_model(mg_cfg.models, &request.model, |m| m.model_id);
    // ADR-037 (MUS-008): supports_lyrics is advisory metadata, not a gate.
    // Lyrics on an instrumental-only model fold into the prompt (for the
    // single-prompt Predict shape) and the model ignores or honors them.

    Ok(PreparedMusic {
        provider,
        request,
        parts,
        cfg: provider_config(provider.name),
        mg_cfg,
        model,
        listed,
    })
}

impl PreparedMusic<'_> {
    /// Builds the URL, headers and body for the config's wire shape.
    fn wire_request(&self) -> Result<MusicWireRequest, Error> {
        let (provider, cfg, mg_cfg) = (self.provider, self.cfg, self.mg_cfg);
        let headers = build_auth_headers(provider, cfg);

        // Explicit override > the provider's distinct music base > the chat
        // base. Mirrors the video base resolution; mg_cfg.base_url is "" for
        // every provider whose music API shares the chat host.
        let base_url = provider
            .base_url_override()
            .map(str::to_string)
            .unwrap_or_else(|| {
                if mg_cfg.base_url.is_empty() {
                    cfg.base_url.to_string()
                } else {
                    mg_cfg.base_url.to_string()
                }
            });

        let (body, url) = build_music_request(
            provider,
            cfg,
            mg_cfg,
            &base_url,
            &self.request.model,
            &self.parts,
        )?;
        Ok(MusicWireRequest {
            url,
            headers,
            body: write_json(&body)?,
        })
    }
}

/// Selects the request body and URL by wire shape (never by provider name).
fn build_music_request(
    provider: &Provider,
    cfg: &crate::ProviderSpec,
    mg_cfg: &MusicGenDef,
    base_url: &str,
    request_model: &str,
    parts: &[Part],
) -> Result<(Value, String), Error> {
    Ok(match mg_cfg.wire_shape {
        SHAPE_PREDICT => {
            let endpoint = if mg_cfg.gen_endpoint.is_empty() {
                cfg.endpoint
            } else {
                mg_cfg.gen_endpoint
            };
            let endpoint = endpoint.replace("{model}", request_model);
            (
                build_vertex_music_body(parts),
                format!("{base_url}{endpoint}"),
            )
        }
        SHAPE_MINIMAX => (
            build_minimax_music_body(parts, request_model),
            format!("{base_url}{}", mg_cfg.gen_endpoint),
        ),
        SHAPE_GENERATE_CONTENT => (
            build_gemini_music_body(parts),
            build_music_url(provider, cfg, mg_cfg, request_model),
        ),
        other => {
            return Err(Error::Unsupported(format!(
                "music: unsupported wire shape {other:?}"
            )))
        }
    })
}

/// Enforce the XOR rule and produce the canonical `Vec<Part>`. When only
/// `prompt` is set, synthesise `vec![Part::text(prompt)]`. Both empty or
/// both set returns Error::Validation.
fn normalize_music_parts(request: &MusicRequest) -> Result<Vec<Part>, Error> {
    let has_prompt = !request.prompt.is_empty();
    let has_parts = !request.parts.is_empty();
    match (has_prompt, has_parts) {
        (true, true) => Err(Error::Validation {
            field: "parts".into(),
            message: "set prompt or parts, not both".into(),
        }),
        (false, false) => Err(Error::Validation {
            field: "prompt".into(),
            message: "set either prompt or parts".into(),
        }),
        (true, false) => Ok(vec![Part::text(request.prompt.clone())]),
        (false, true) => Ok(request.parts.clone()),
    }
}

/// Vertex AI Lyria :predict body. Lyria 2 has no lyrics wire-slot, so any
/// lyrics parts fold into the prompt text (ADR-037 MUS-008); the instrumental
/// model ignores vocal content. instances/parameters envelope mirrors Imagen.
fn build_vertex_music_body(parts: &[Part]) -> Value {
    let mut prompt = join_prompt_text(parts);
    let lyrics = join_lyrics_text(parts);
    if !lyrics.is_empty() {
        prompt = if prompt.is_empty() {
            lyrics
        } else {
            format!("{prompt}\n{lyrics}")
        };
    }
    json!({
        "instances": [{ "prompt": prompt }],
        "parameters": { "sampleCount": 1 },
    })
}

/// Gemini generateContent body for Lyria 3. Text and lyrics parts both
/// serialise as {text} parts in caller order (Gemini takes custom lyrics
/// inline in the prompt text). responseModalities requests AUDIO output.
fn build_gemini_music_body(parts: &[Part]) -> Value {
    let wire: Vec<Value> = parts
        .iter()
        .map(|p| match p {
            Part::Lyrics(s) => json!({ "text": s }),
            Part::Text(s) => json!({ "text": s }),
            // check_part_kinds rejected every other kind before the body is
            // built; fold to empty text so the match stays total.
            _ => json!({ "text": "" }),
        })
        .collect();
    json!({
        "contents": [{ "parts": wire }],
        "generationConfig": { "responseModalities": ["AUDIO"] },
    })
}

/// MiniMax /v1/music_generation body. Prompt parts join into `prompt`;
/// lyrics parts join into `lyrics`. output_format=hex returns hex-encoded
/// audio at data.audio.
fn build_minimax_music_body(parts: &[Part], model: &str) -> Value {
    let mut body = json!({
        "model": model,
        "prompt": join_prompt_text(parts),
        "output_format": "hex",
        "audio_setting": {
            "sample_rate": 44100,
            "bitrate": 128000,
            "format": "mp3",
        },
    });
    let lyrics = join_lyrics_text(parts);
    if !lyrics.is_empty() {
        body.as_object_mut()
            .unwrap()
            .insert("lyrics".into(), Value::String(lyrics));
    }
    body
}

fn join_prompt_text(parts: &[Part]) -> String {
    let mut texts: Vec<&str> = Vec::new();
    for p in parts {
        if let Part::Text(s) = p {
            if !s.is_empty() {
                texts.push(s);
            }
        }
    }
    texts.join("\n")
}

fn join_lyrics_text(parts: &[Part]) -> String {
    let mut texts: Vec<&str> = Vec::new();
    for p in parts {
        if let Part::Lyrics(s) = p {
            if !s.is_empty() {
                texts.push(s);
            }
        }
    }
    texts.join("\n")
}

/// Substitute the per-call model into the provider's endpoint template
/// (Gemini reuses the main generateContent endpoint) and append the query
/// auth key for a query-param provider.
fn build_music_url(
    provider: &Provider,
    cfg: &crate::ProviderSpec,
    mg_cfg: &MusicGenDef,
    model: &str,
) -> String {
    let base = provider
        .base_url_override()
        .map(str::to_string)
        .unwrap_or_else(|| cfg.base_url.to_string());
    let mut endpoint = if mg_cfg.gen_endpoint.is_empty() {
        cfg.endpoint.to_string()
    } else {
        mg_cfg.gen_endpoint.to_string()
    };
    endpoint = endpoint.replace("{model}", model);
    endpoint = endpoint.replace("{apiKey}", &provider.api_key);
    if matches!(crate::auth_scheme(provider.name), AuthScheme::QueryParamKey) {
        let separator = if endpoint.contains('?') { "&" } else { "?" };
        endpoint.push_str(separator);
        endpoint.push_str(cfg.auth_query_param);
        endpoint.push('=');
        endpoint.push_str(&provider.api_key);
    }
    format!("{base}{endpoint}")
}

/// Decode audio payloads per wire shape. Each shape's response diverges
/// enough (predictions[] vs candidates[] vs data.audio, base64 vs hex)
/// that a match is clearer than a generic walker.
fn parse_music_response(
    wire_shape: &str,
    fallback_mime: &str,
    cfg: &ProviderSpec,
    raw: &Value,
) -> Result<MusicResponse, Error> {
    Ok(match wire_shape {
        SHAPE_PREDICT => parse_vertex_music_response(raw, fallback_mime, cfg),
        SHAPE_MINIMAX => parse_minimax_music_response(raw, fallback_mime),
        SHAPE_GENERATE_CONTENT => parse_gemini_music_response(raw, fallback_mime, cfg),
        other => {
            return Err(Error::Unsupported(format!(
                "music: unsupported wire shape {other:?}"
            )))
        }
    })
}

/// Vertex Lyria :predict responses. Shape:
/// `{"predictions": [{"audioContent": "<base64>", "mimeType": "audio/wav"}]}`.
/// A filtered prediction carries raiFilteredReason instead of audio; the
///
/// request sends sampleCount 1, so the reply has one prediction.
fn parse_vertex_music_response(
    raw: &Value,
    fallback_mime: &str,
    cfg: &ProviderSpec,
) -> MusicResponse {
    let engine = base64::engine::general_purpose::STANDARD;
    let mut audio = Vec::new();
    if let Some(preds) = raw.get("predictions").and_then(|v| v.as_array()) {
        for entry in preds {
            let b64 = entry
                .get("audioContent")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    entry
                        .get("bytesBase64Encoded")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                });
            let Some(b64) = b64 else { continue };
            let mime = entry
                .get("mimeType")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .unwrap_or(fallback_mime)
                .to_string();
            if let Ok(decoded) = engine.decode(b64) {
                audio.push(AudioData {
                    mime_type: mime,
                    bytes: decoded,
                });
            }
        }
    }
    MusicResponse {
        audio,
        provider_finish_reason: opt_string(extract_string_path(raw, cfg.finish_reason_path)),
        ..MusicResponse::default()
    }
}

/// Gemini responses. Walks candidates[0].content.parts, decoding each
/// inlineData audio part and concatenating text parts (generated lyrics).
fn parse_gemini_music_response(
    raw: &Value,
    fallback_mime: &str,
    cfg: &ProviderSpec,
) -> MusicResponse {
    let engine = base64::engine::general_purpose::STANDARD;
    let candidates = match raw.get("candidates").and_then(|v| v.as_array()) {
        Some(a) if !a.is_empty() => a,
        _ => return MusicResponse::default(),
    };
    let first = &candidates[0];
    // Read at the provider's declared paths (ADR-099 CRF-003). A filtered call
    // has no content; the finish message is the only explanation.
    let finish_reason = extract_string_path(raw, cfg.finish_reason_path);
    let finish_message = extract_string_path(raw, cfg.finish_message_path);
    let parts = first
        .get("content")
        .and_then(|c| c.get("parts"))
        .and_then(|p| p.as_array());

    let mut audio = Vec::new();
    let mut text_parts: Vec<String> = Vec::new();
    if let Some(parts) = parts {
        for part in parts {
            if let Some(inline) = part.get("inlineData") {
                let data = inline.get("data").and_then(|v| v.as_str()).unwrap_or("");
                let mime = inline
                    .get("mimeType")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(fallback_mime)
                    .to_string();
                if !data.is_empty() {
                    if let Ok(decoded) = engine.decode(data) {
                        audio.push(AudioData {
                            mime_type: mime,
                            bytes: decoded,
                        });
                    }
                }
            }
            if let Some(text) = part.get("text").and_then(|v| v.as_str()) {
                if !text.is_empty() {
                    text_parts.push(text.to_string());
                }
            }
        }
    }
    MusicResponse {
        audio,
        text: text_parts.join(""),
        provider_finish_reason: opt_string(finish_reason),
        finish_message: opt_string(finish_message),
        ..MusicResponse::default()
    }
}

/// MiniMax responses. Shape:
/// `{"data": {"audio": "<hex>"}, "base_resp": {"status_msg": "..."}}`.
fn parse_minimax_music_response(raw: &Value, fallback_mime: &str) -> MusicResponse {
    let mut audio = Vec::new();
    if let Some(h) = raw
        .get("data")
        .and_then(|d| d.get("audio"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        if let Some(decoded) = hex_decode(h) {
            audio.push(AudioData {
                mime_type: fallback_mime.to_string(),
                bytes: decoded,
            });
        }
    }
    let mut finish_message = String::new();
    if let Some(msg) = raw
        .get("base_resp")
        .and_then(|b| b.get("status_msg"))
        .and_then(|v| v.as_str())
    {
        if !msg.is_empty() && msg != "success" {
            finish_message = msg.to_string();
        }
    }
    MusicResponse {
        audio,
        finish_message: opt_string(finish_message),
        ..MusicResponse::default()
    }
}

/// Decode a hex string to bytes. Returns None on odd length or any
/// non-hex digit (matching Go's hex.DecodeString error → no audio).
/// Hand-rolled to avoid a `hex` crate dependency.
pub(crate) fn hex_decode(s: &str) -> Option<Vec<u8>> {
    let bytes = s.as_bytes();
    if bytes.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

fn hex_nibble(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        b'A'..=b'F' => Some(c - b'A' + 10),
        _ => None,
    }
}


































































































































































































