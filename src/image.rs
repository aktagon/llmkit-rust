//! Image generation runtime — mirror of go/image.go.
//!
//! Pre-flight validation rejects unsupported aspect ratios, sizes, and
//! reference-image counts before any HTTP call. The request's parts select
//! a request variant (ADR-096: text only or with reference images), and
//! dispatch branches on that variant's request shape, never on provider
//! name.

use base64::Engine;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

use crate::error::Error;
use crate::http::{post_json_text, post_multipart};
use crate::json_text::write_json;
use crate::middleware::{fire_post, fire_pre, set_event_error, Event, MiddlewareFn, MiddlewareOp};
use crate::model_lookup::{catalogue_hint, lookup_model, off_list, stated_false_blocks, with_hint};
use crate::part_kinds::check_part_kinds;
use crate::paths::opt_int_path;
use crate::providers::generated::image_formats::{ImageSignaturePart, IMAGE_FORMATS};
use crate::providers::generated::image_gen::{
    image_gen_config, ImageGenDef, ImageModelDef, RequestVariant, INLINE_PARTS, JSON_GENERATIONS,
    JSON_GENERATIONS_INPUT_REFS, JSON_GENERATIONS_OPENAI, JSON_INLINE_REFS, MULTIPART_FORM,
    WITH_REFERENCE_IMAGES,
};
use crate::providers::generated::providers::{provider_config, ProviderName};
use crate::request::build_auth_headers;
use crate::request_variant::{parts_carry, select_request_variant};
use crate::response::{decode_cost, opt_string};
use crate::structs::ImageResponse;
pub use crate::structs::MediaRef;
use crate::structs::SafetySetting;
use crate::types::{Provider, Usage};
use crate::AuthScheme;

// Part is declared in rust/src/structs.rs (ADR-100 MSG-005). Its
// constructors stay here, beside the runtime that consumes them.
pub use crate::structs::Part;

impl Part {
    /// Construct a text Part.
    pub fn text(s: impl Into<String>) -> Self {
        Part::Text(s.into())
    }

    /// Construct an image Part. `mime` is the IANA media type
    /// (e.g., "image/png"); `bytes` is raw (not base64-encoded).
    pub fn image(mime: impl Into<String>, bytes: impl Into<Vec<u8>>) -> Self {
        Part::Image(MediaRef {
            mime_type: mime.into(),
            bytes: bytes.into(),
        })
    }

    /// Construct a lyrics Part for music generation (ADR-033).
    pub fn lyrics(s: impl Into<String>) -> Self {
        Part::Lyrics(s.into())
    }

    /// Construct an audio Part from a public URL, for transcription (ADR-048).
    /// The URL is submitted to the provider directly as the audio source.
    /// Mirror of Go parts.Audio.
    pub fn audio(url: impl Into<String>) -> Self {
        Part::AudioUrl(url.into())
    }

    /// Construct an audio Part from local bytes, for transcription (ADR-048).
    /// `mime` is the IANA media type (e.g. "audio/mp3"); `bytes` is raw (not
    /// base64-encoded). The runtime uploads them to the provider first to
    /// obtain a URL, then submits that. Mirror of Go parts.AudioBytes.
    pub fn audio_bytes(mime: impl Into<String>, bytes: impl Into<Vec<u8>>) -> Self {
        Part::Audio(MediaRef {
            mime_type: mime.into(),
            bytes: bytes.into(),
        })
    }

    /// True when this Part carries an image MediaRef.
    pub fn is_image(&self) -> bool {
        matches!(self, Part::Image(_))
    }
}

pub use crate::structs::ImageData;

/// Image-generation request.
///
/// Input is provided in one of two mutually-exclusive forms:
///   - `prompt`: terse sugar for the text-only hot path. Internally
///     desugars to `parts: vec![Part::text(prompt)]` before serialisation.
///   - `parts`: canonical multimodal sequence; required for editing and
///     compositional generation where caller-controlled ordering matters.
///
/// Pre-flight validation requires exactly one of `prompt` or `parts` to
/// be non-empty (XOR). Image-typed parts respect the model's
/// `supports_image_input` and `max_input_images`.
#[derive(Clone, Debug, Default)]
pub(crate) struct ImageRequest {
    pub model: String,
    pub prompt: String,
    pub parts: Vec<Part>,
}

#[derive(Clone, Default)]
pub(crate) struct ImageOptions {
    pub aspect_ratio: Option<String>,
    pub image_size: Option<String>,
    pub include_text: bool,
    /// OpenAI gpt-image-* quality enum (low|medium|high|auto).
    pub quality: Option<String>,
    /// OpenAI gpt-image-* output MIME format (png|webp|jpeg).
    pub output_format: Option<String>,
    /// Background treatment, in the provider's own spelling: OpenAI
    /// gpt-image-* takes transparent|opaque|auto; Google generateContent
    /// takes AUTO|TRANSPARENT|OPAQUE as imageConfig.background (documented
    /// for gemini-nano-banana-3).
    pub background: Option<String>,
    /// Number of images to generate; wire field `n`. OpenAI + xAI Grok.
    pub count: Option<u32>,
    /// PNG mask indicating which pixels to edit (transparent regions
    /// replaced). OpenAI gpt-image-* /v1/images/edits only.
    pub mask: Option<MediaRef>,
    /// Per-category safety thresholds for Google image generation (safetySettings[]).
    /// Same wire field as text-gen. ValidationError on non-Google image-gen providers.
    pub safety_settings: Vec<SafetySetting>,
    /// Free-form extras spread into the wire body. Reserved for provider
    /// knobs that don't yet have typed chain methods (OpenAI:
    /// output_compression, moderation). Knobs covered by typed methods
    /// (quality, output_format, background, count) are validated per
    /// provider; extra_fields is not.
    pub extra_fields: HashMap<String, Value>,
    pub middleware: Vec<MiddlewareFn>,
    /// Opt-in: populate `ImageResponse.raw` with the parsed provider
    /// response body (ADR-014). Plumbed by the typed builder's
    /// `.raw()` chain method.
    pub raw: bool,
}

impl std::fmt::Debug for ImageOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageOptions")
            .field("aspect_ratio", &self.aspect_ratio)
            .field("image_size", &self.image_size)
            .field("include_text", &self.include_text)
            .field("quality", &self.quality)
            .field("output_format", &self.output_format)
            .field("background", &self.background)
            .field("count", &self.count)
            .field("mask", &self.mask)
            .field("safety_settings", &self.safety_settings)
            .field("extra_fields", &self.extra_fields)
            .field("middleware", &format!("[{} fns]", self.middleware.len()))
            .field("raw", &self.raw)
            .finish()
    }
}

// ImageResponse is declared in rust/src/structs.rs (ADR-018, API-PDS-002).

pub async fn generate_image(
    provider: &Provider,
    request: &ImageRequest,
    options: &ImageOptions,
) -> Result<ImageResponse, Error> {
    let prepared = prepare_image(provider, request, options)?;

    let base_event = Event {
        op: MiddlewareOp::ImageGeneration,
        provider: format!("{:?}", provider.name),
        model: request.model.clone(),
        model_unlisted: !prepared.listed,
        ..Event::default()
    };
    let start = crate::clock::Instant::now();
    fire_pre(&options.middleware, &base_event)?;

    let result = (async {
        let wire = prepared.wire_request()?;
        let (status, response_body) = match wire.body {
            ImageBody::Multipart => {
                let form = build_openai_edit_form(
                    &prepared.parts,
                    prepared.mask.as_ref(),
                    &request.model,
                    options,
                )?;
                post_multipart(&wire.url, provider.timeout, form, &wire.headers).await?
            }
            ImageBody::Json(body) => {
                post_json_text(&wire.url, provider.timeout, body, &wire.headers).await?
            }
        };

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
        let mut parsed = parse_image_response(prepared.img_cfg, provider.name, &raw)?;
        if options.raw {
            parsed.raw = Some(raw);
        }
        Ok(parsed)
    })
    .await
    .map_err(|err| {
        with_hint(
            err,
            image_hint(prepared.model, options, prepared.image_count),
        )
    });

    let mut post_event = base_event.clone();
    post_event.duration = Some(start.elapsed());
    match &result {
        Ok(resp) => post_event.usage = Some(resp.usage),
        Err(err) => set_event_error(&mut post_event, err),
    }
    fire_post(&options.middleware, &post_event);
    result
}

/// The JSON body `generate_image` would send, built by the same
/// [`prepare_image`] and [`PreparedImage::wire_request`] (ADR-106). Opens no
/// connection and fires no middleware. A multipart request has no
/// previewable body (PRV-005).
pub(crate) fn preview_image_request(
    provider: &Provider,
    request: &ImageRequest,
    options: &ImageOptions,
) -> Result<String, Error> {
    match prepare_image(provider, request, options)?
        .wire_request()?
        .body
    {
        ImageBody::Json(body) => Ok(body),
        ImageBody::Multipart => Err(Error::Validation {
            field: "preview".into(),
            message: "not available for a multipart request body".into(),
        }),
    }
}

/// An image request that passed the pre-flight checks. `generate_image`
/// fires the pre middleware between [`prepare_image`] and
/// [`PreparedImage::wire_request`], so a build error still reaches the post
/// middleware and carries the catalogue hint.
struct PreparedImage<'a> {
    provider: &'a Provider,
    request: &'a ImageRequest,
    options: &'a ImageOptions,
    /// The request's parts, every image part typed ([`typed_image_parts`]).
    parts: Vec<Part>,
    /// The mask, typed ([`typed_image`]). Request builders read this one,
    /// not `options.mask`.
    mask: Option<MediaRef>,
    img_cfg: &'static ImageGenDef,
    model: Option<&'static ImageModelDef>,
    listed: bool,
    image_count: usize,
    variant: &'static RequestVariant,
}

/// The URL, headers and body of an image request. The URL and headers can
/// carry the key, so only the body leaves through `preview_request`.
struct ImageWireRequest {
    url: String,
    headers: Vec<(String, String)>,
    body: ImageBody,
}

enum ImageBody {
    /// The JSON text, written once: the preview returns it, the send posts it.
    Json(String),
    /// OpenAI edits: the form is built at send time from the parts.
    Multipart,
}

/// Runs every pre-flight check `generate_image` runs, in the same order.
fn prepare_image<'a>(
    provider: &'a Provider,
    request: &'a ImageRequest,
    options: &'a ImageOptions,
) -> Result<PreparedImage<'a>, Error> {
    if provider.api_key.is_empty() {
        return Err(Error::Validation {
            field: "api_key".into(),
            message: "required".into(),
        });
    }
    if request.model.is_empty() {
        return Err(Error::Validation {
            field: "model".into(),
            message: "required for image generation".into(),
        });
    }

    let parts = normalize_image_parts(request)?;
    check_part_kinds("image_generation", &parts)?;

    let img_cfg = image_gen_config(provider.name).ok_or_else(|| Error::Validation {
        field: "provider".into(),
        message: format!("{:?} does not support image generation", provider.name),
    })?;
    // ADR-102 MPT-001: an unlisted model (None) skips the per-model checks.
    let (model, listed) = lookup_model(img_cfg.models, &request.model, |m| m.model_id);

    // ADR-102 MPT-006 G5: a listed model's aspect ratios and sizes are
    // hints, not blocks. The provider answers an off-list value.
    let image_count = parts.iter().filter(|p| p.is_image()).count();
    validate_image_arity(img_cfg, model, image_count)?;

    // ADR-096: the request's parts pick the wire request; a config with no
    // variant for those inputs cannot send it.
    let variant = select_request_variant(
        provider.name,
        img_cfg.variants,
        &parts_carry(image_count, WITH_REFERENCE_IMAGES),
    )?;

    validate_image_options(provider.name, variant.shape, options)?;

    // The last check: every image the request carries has a type from here
    // on, so no request builder falls back to one (HANDOFF-127).
    let parts = typed_image_parts(parts)?;
    let mask = options
        .mask
        .as_ref()
        .map(|mask| typed_image(mask, "mask"))
        .transpose()?;

    Ok(PreparedImage {
        provider,
        request,
        options,
        parts,
        mask,
        img_cfg,
        model,
        listed,
        image_count,
        variant,
    })
}

impl PreparedImage<'_> {
    /// Builds the URL, headers and body for the selected request variant.
    fn wire_request(&self) -> Result<ImageWireRequest, Error> {
        let (provider, request, options) = (self.provider, self.request, self.options);
        let (parts, variant) = (&self.parts, self.variant);
        let cfg = provider_config(provider.name);
        let auth_headers = build_auth_headers(provider, cfg);
        let base_url = provider
            .base_url_override()
            .map(str::to_string)
            .unwrap_or_else(|| cfg.base_url.to_string());

        // ADR-096: send the request variant the parts selected, switching
        // on its request shape, never on provider name. The URL is the base
        // plus the variant's endpoint, or the provider's main endpoint
        // template (with {model} substituted) when the endpoint is empty.
        let url = if variant.endpoint.is_empty() {
            build_image_url(provider, cfg, &request.model)
        } else {
            format!("{}{}", base_url, variant.endpoint)
        };
        if variant.shape == MULTIPART_FORM {
            return Ok(ImageWireRequest {
                url,
                headers: auth_headers,
                body: ImageBody::Multipart,
            });
        }
        let body = match variant.shape {
            JSON_GENERATIONS_OPENAI => build_openai_gen_body(parts, &request.model, options),
            JSON_INLINE_REFS => build_xai_body(parts, &request.model, options),
            JSON_GENERATIONS => build_recraft_gen_body(parts, &request.model, options),
            JSON_GENERATIONS_INPUT_REFS => {
                let mut body = build_recraft_gen_body(parts, &request.model, options);
                body["input_references"] = Value::Array(image_url_content_parts(parts));
                body
            }
            INLINE_PARTS => build_image_body(parts, options),
            other => {
                return Err(Error::Unsupported(format!(
                    "image request shape {other:?} has no body builder"
                )))
            }
        };
        Ok(ImageWireRequest {
            url,
            headers: auth_headers,
            body: ImageBody::Json(write_json(&body)?),
        })
    }
}

/// Per-request-shape knob validation. Quality/output_format are OpenAI-only
/// on the wire; background is OpenAI + Google; count (n) is OpenAI + xAI +
/// Recraft; mask rides
/// only the OpenAI multipart edits body. Mirrors go/image.go.
fn validate_image_options(
    provider_name: ProviderName,
    shape: &str,
    options: &ImageOptions,
) -> Result<(), Error> {
    if options.mask.is_some() && shape != MULTIPART_FORM {
        return Err(Error::Validation {
            field: "mask".into(),
            message: if shape == JSON_GENERATIONS_OPENAI {
                "requires at least one image part (edits branch only)".into()
            } else {
                format!("not supported by {:?}", provider_name)
            },
        });
    }
    if shape == INLINE_PARTS {
        if options.quality.is_some() {
            return Err(Error::Validation {
                field: "quality".into(),
                message: format!("not supported by {:?}", provider_name),
            });
        }
        if options.output_format.is_some() {
            return Err(Error::Validation {
                field: "output_format".into(),
                message: format!("not supported by {:?}", provider_name),
            });
        }
        // background is valid for InlineParts (Google); wired in
        // build_image_body.
        if options.count.is_some() {
            return Err(Error::Validation {
                field: "count".into(),
                message: format!("not supported by {:?}", provider_name),
            });
        }
        // safety_settings valid for InlineParts (Google); wired in build_image_body
    } else if shape == JSON_INLINE_REFS {
        if options.quality.is_some() {
            return Err(Error::Validation {
                field: "quality".into(),
                message: format!("not supported by {:?}", provider_name),
            });
        }
        if options.output_format.is_some() {
            return Err(Error::Validation {
                field: "output_format".into(),
                message: format!("not supported by {:?}", provider_name),
            });
        }
        if options.background.is_some() {
            return Err(Error::Validation {
                field: "background".into(),
                message: format!("not supported by {:?}", provider_name),
            });
        }
        if !options.safety_settings.is_empty() {
            return Err(Error::Validation {
                field: "safety_settings".into(),
                message: format!("not supported by {:?}", provider_name),
            });
        }
    } else if shape == JSON_GENERATIONS_OPENAI || shape == MULTIPART_FORM {
        if !options.safety_settings.is_empty() {
            return Err(Error::Validation {
                field: "safety_settings".into(),
                message: format!("not supported by {:?}", provider_name),
            });
        }
    } else if shape == JSON_GENERATIONS || shape == JSON_GENERATIONS_INPUT_REFS {
        // Recraft, OpenRouter. The flat generations body carries
        // only size (-> `size`) and count (-> `n`); aspect_ratio is not a
        // Recraft wire field (it sizes by an explicit WxH `size`), and the
        // gpt-image / safety knobs are OpenAI / Google only.
        // JSON_GENERATIONS_INPUT_REFS is the same body plus input_references,
        // so the same knobs apply.
        if options.aspect_ratio.is_some() {
            return Err(Error::Validation {
                field: "aspect_ratio".into(),
                message: format!(
                    "not supported by {:?}; use image_size (Recraft sizes by WxH)",
                    provider_name
                ),
            });
        }
        if options.quality.is_some() {
            return Err(Error::Validation {
                field: "quality".into(),
                message: format!("not supported by {:?}", provider_name),
            });
        }
        if options.output_format.is_some() {
            return Err(Error::Validation {
                field: "output_format".into(),
                message: format!("not supported by {:?}", provider_name),
            });
        }
        if options.background.is_some() {
            return Err(Error::Validation {
                field: "background".into(),
                message: format!("not supported by {:?}", provider_name),
            });
        }
        if !options.safety_settings.is_empty() {
            return Err(Error::Validation {
                field: "safety_settings".into(),
                message: format!("not supported by {:?}", provider_name),
            });
        }
    } else {
        return Err(Error::Unsupported(format!(
            "image: unsupported request shape {shape:?}"
        )));
    }
    Ok(())
}

/// Response parser selected by config shape, never by provider name
/// (BUG-024). Usage is read by [`image_usage`] for every shape.
fn parse_image_response(
    img_cfg: &ImageGenDef,
    provider: ProviderName,
    raw: &Value,
) -> Result<ImageResponse, Error> {
    Ok(match img_cfg.response_shape {
        // OpenAI/xAI/OpenRouter/Recraft data[].b64_json shape. SVG bytes
        // (Recraft vector models) are typed from their bytes inside the
        // parser.
        "DataArrayB64Json" => ImageResponse {
            usage: image_usage(raw, img_cfg, provider),
            ..parse_image_response_data_array(raw, img_cfg.mime_type_field)
        },
        // GoogleParts: candidates[].content.parts inline data.
        "GoogleParts" => {
            let (images, text, finish_reason, finish_message) = extract_google_image_parts(raw);
            ImageResponse {
                images,
                text,
                usage: image_usage(raw, img_cfg, provider),
                provider_finish_reason: opt_string(finish_reason),
                finish_message: opt_string(finish_message),
                raw: None,
            }
        }
        other => {
            return Err(Error::Unsupported(format!(
                "image: unsupported response shape {other:?}"
            )))
        }
    })
}

/// Rejects image parts the model does not take. BUG-096: both limits are
/// llmkit wire facts per model; max_input_images 0 means no llmkit limit,
/// the provider decides volume. A stated-false `supports_image_input` blocks
/// only on a config that ignores Image (ADR-102 MPT-006 G6). An unlisted model
/// (`None`) has no limits, so the caller's image parts are sent (decision 009).
fn validate_image_arity(
    cfg: &ImageGenDef,
    model: Option<&ImageModelDef>,
    image_count: usize,
) -> Result<(), Error> {
    let Some(model) = model else {
        return Ok(());
    };
    if image_count > 0
        && stated_false_blocks(cfg.ignores_unsupported, "Image", model.supports_image_input)
    {
        return Err(Error::Validation {
            field: "parts".into(),
            message: format!("{} takes no image parts", model.model_id),
        });
    }
    if model.max_input_images > 0 && image_count as i64 > model.max_input_images {
        return Err(Error::Validation {
            field: "parts".into(),
            message: format!(
                "{} image parts exceeds maximum {} for {}",
                image_count, model.max_input_images, model.model_id
            ),
        });
    }
    Ok(())
}

/// Enforce the XOR rule and produce the canonical `Vec<Part>` the rest
/// of the pipeline operates on. When only `prompt` is set (the text-only
/// sugar path), synthesise `vec![Part::text(prompt)]`. Both empty or both
/// set returns Error::Validation.
fn normalize_image_parts(request: &ImageRequest) -> Result<Vec<Part>, Error> {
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

fn build_image_body(parts: &[Part], options: &ImageOptions) -> Value {
    let engine = base64::engine::general_purpose::STANDARD;
    let mut wire: Vec<Value> = Vec::with_capacity(parts.len());
    for part in parts {
        match part {
            Part::Text(s) => wire.push(json!({ "text": s })),
            Part::Image(media) => wire.push(json!({
                "inlineData": {
                    "mimeType": media.mime_type,
                    "data": engine.encode(&media.bytes),
                }
            })),
            // check_part_kinds rejected every other kind before the body
            // is built.
            _ => {}
        }
    }

    let modalities: Vec<&str> = if options.include_text {
        vec!["TEXT", "IMAGE"]
    } else {
        vec!["IMAGE"]
    };

    let mut generation_config = Map::new();
    generation_config.insert(
        "responseModalities".into(),
        Value::Array(
            modalities
                .into_iter()
                .map(|m| Value::String(m.into()))
                .collect(),
        ),
    );
    let mut image_config = Map::new();
    if let Some(ratio) = &options.aspect_ratio {
        image_config.insert("aspectRatio".into(), Value::String(ratio.clone()));
    }
    if let Some(size) = &options.image_size {
        image_config.insert("imageSize".into(), Value::String(size.clone()));
    }
    if let Some(bg) = &options.background {
        image_config.insert("background".into(), Value::String(bg.clone()));
    }
    if !image_config.is_empty() {
        generation_config.insert("imageConfig".into(), Value::Object(image_config));
    }

    let mut body = json!({
        "contents": [{ "parts": wire }],
        "generationConfig": Value::Object(generation_config),
    });
    if !options.safety_settings.is_empty() {
        let ss: Vec<Value> = options
            .safety_settings
            .iter()
            .map(|s| json!({"category": s.category, "threshold": s.threshold}))
            .collect();
        body.as_object_mut()
            .unwrap()
            .insert("safetySettings".into(), Value::Array(ss));
    }
    body
}

fn build_image_url(provider: &Provider, cfg: &crate::ProviderSpec, model: &str) -> String {
    let base = provider
        .base_url_override()
        .map(str::to_string)
        .unwrap_or_else(|| cfg.base_url.to_string());
    let mut endpoint = cfg.endpoint.replace("{model}", model);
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

/// JSON body for /v1/images/generations.
///
/// Note: gpt-image-* models always return base64-encoded images via
/// `data[i].b64_json` and reject the `response_format` parameter (it
/// belonged to the legacy dall-e-* surface). Don't set it.
fn build_openai_gen_body(parts: &[Part], model: &str, options: &ImageOptions) -> Value {
    let mut body = Map::new();
    body.insert("model".into(), Value::String(model.into()));
    body.insert("prompt".into(), Value::String(join_text_parts(parts)));
    if let Some(size) = &options.image_size {
        body.insert("size".into(), Value::String(size.clone()));
    }
    if let Some(q) = &options.quality {
        body.insert("quality".into(), Value::String(q.clone()));
    }
    if let Some(f) = &options.output_format {
        body.insert("output_format".into(), Value::String(f.clone()));
    }
    if let Some(bg) = &options.background {
        body.insert("background".into(), Value::String(bg.clone()));
    }
    if let Some(n) = options.count {
        body.insert("n".into(), Value::Number(n.into()));
    }
    for (k, v) in &options.extra_fields {
        body.insert(k.clone(), v.clone());
    }
    Value::Object(body)
}

/// Multipart form for /v1/images/edits. Each image Part becomes one
/// image[] file in caller order; text Parts join into the ``prompt`` field.
/// `parts` and `mask` are typed by [`prepare_image`].
fn build_openai_edit_form(
    parts: &[Part],
    mask: Option<&MediaRef>,
    model: &str,
    options: &ImageOptions,
) -> Result<reqwest::multipart::Form, Error> {
    let mut form = reqwest::multipart::Form::new()
        .text("model", model.to_string())
        .text("prompt", join_text_parts(parts));
    if let Some(size) = &options.image_size {
        form = form.text("size", size.clone());
    }
    if let Some(q) = &options.quality {
        form = form.text("quality", q.clone());
    }
    if let Some(f) = &options.output_format {
        form = form.text("output_format", f.clone());
    }
    if let Some(bg) = &options.background {
        form = form.text("background", bg.clone());
    }
    if let Some(n) = options.count {
        form = form.text("n", n.to_string());
    }
    for (k, v) in &options.extra_fields {
        let s = match v {
            Value::String(s) => s.clone(),
            other => crate::json_text::write_json(other)?,
        };
        form = form.text(k.clone(), s);
    }
    let mut idx = 0;
    for part in parts {
        if let Part::Image(media) = part {
            let mime = media.mime_type.as_str();
            let ext = ext_from_mime(mime);
            let part_form = reqwest::multipart::Part::bytes(media.bytes.clone())
                .file_name(format!("image-{}{}", idx, ext))
                .mime_str(mime)
                .unwrap_or_else(|_| reqwest::multipart::Part::bytes(media.bytes.clone()));
            form = form.part("image[]", part_form);
            idx += 1;
        }
    }
    if let Some(mask) = mask {
        let mime = mask.mime_type.as_str();
        let ext = ext_from_mime(mime);
        let mask_form = reqwest::multipart::Part::bytes(mask.bytes.clone())
            .file_name(format!("mask{}", ext))
            .mime_str(mime)
            .unwrap_or_else(|_| reqwest::multipart::Part::bytes(mask.bytes.clone()));
        form = form.part("mask", mask_form);
    }
    Ok(form)
}

/// JSON body for xAI Grok's /v1/images/generations (text only) and
/// /v1/images/edits (with reference images). Text parts join into `prompt`.
/// image_size maps to `resolution` (xAI's name); aspect_ratio maps as-is.
/// response_format=b64_json is forced because xAI defaults to URL. One image
/// part → `image: {url: "data:..."}`; several → `images: [...]` in caller
/// order; none → no image field.
fn build_xai_body(parts: &[Part], model: &str, options: &ImageOptions) -> Value {
    let engine = base64::engine::general_purpose::STANDARD;
    let mut body = Map::new();
    body.insert("model".into(), Value::String(model.into()));
    body.insert("prompt".into(), Value::String(join_text_parts(parts)));
    body.insert("response_format".into(), Value::String("b64_json".into()));
    if let Some(ratio) = &options.aspect_ratio {
        body.insert("aspect_ratio".into(), Value::String(ratio.clone()));
    }
    if let Some(size) = &options.image_size {
        body.insert("resolution".into(), Value::String(size.clone()));
    }
    if let Some(n) = options.count {
        body.insert("n".into(), Value::Number(n.into()));
    }
    let mut refs: Vec<Value> = Vec::new();
    for part in parts {
        if let Part::Image(media) = part {
            let data_url = format!(
                "data:{};base64,{}",
                media.mime_type,
                engine.encode(&media.bytes)
            );
            let mut entry = Map::new();
            entry.insert("url".into(), Value::String(data_url));
            refs.push(Value::Object(entry));
        }
    }
    match refs.len() {
        0 => {}
        1 => {
            body.insert("image".into(), refs.into_iter().next().unwrap());
        }
        _ => {
            body.insert("images".into(), Value::Array(refs));
        }
    }
    for (k, v) in &options.extra_fields {
        body.insert(k.clone(), v.clone());
    }
    Value::Object(body)
}

/// JSON body for Recraft's text-to-image /v1/images/generations endpoint.
/// image_size maps to `size`; count maps to `n`. response_format is forced
/// to b64_json because Recraft defaults to URL delivery — forcing it keeps
/// the response shape uniform (data[].b64_json). Vector/SVG output is
/// selected by a vector model id (recraftv3_vector), not a body flag, so the
/// body shape is identical for raster and vector. Style and other Recraft-
/// specific knobs ride extra_fields.
fn build_recraft_gen_body(parts: &[Part], model: &str, options: &ImageOptions) -> Value {
    let mut body = Map::new();
    body.insert("model".into(), Value::String(model.into()));
    body.insert("prompt".into(), Value::String(join_text_parts(parts)));
    body.insert("response_format".into(), Value::String("b64_json".into()));
    if let Some(size) = &options.image_size {
        body.insert("size".into(), Value::String(size.clone()));
    }
    if let Some(n) = options.count {
        body.insert("n".into(), Value::Number(n.into()));
    }
    for (k, v) in &options.extra_fields {
        body.insert(k.clone(), v.clone());
    }
    Value::Object(body)
}

/// Report whether the decoded image bytes are an SVG document. SVG is XML
/// text starting (after optional whitespace) with an XML prolog (<?xml) or
/// the root <svg element. Used to label vector-model output (Recraft)
/// correctly when the provider does not echo a mime type.
fn looks_like_svg(data: &[u8]) -> bool {
    let s = String::from_utf8_lossy(data);
    let s = s.trim_start();
    s.starts_with("<?xml") || s.starts_with("<svg")
}

/// Names an image's media type from its first bytes, by the generated image
/// format table: a format matches when every part of any one of its
/// signatures matches. SVG has no signature and is matched as text after the
/// table. `None` when no format matches.
fn image_type_from_bytes(data: &[u8]) -> Option<&'static str> {
    IMAGE_FORMATS
        .iter()
        .find(|format| {
            format
                .signatures
                .iter()
                .any(|signature| matches_image_signature(data, signature))
        })
        .map(|format| format.media_type)
        .or_else(|| looks_like_svg(data).then_some("image/svg+xml"))
}

fn matches_image_signature(data: &[u8], signature: &[ImageSignaturePart]) -> bool {
    signature.iter().all(|part| {
        part.offset
            .checked_add(part.bytes.len())
            .and_then(|end| data.get(part.offset..end))
            == Some(part.bytes)
    })
}

/// Names the type of an image the provider's reply did not label, from its
/// first bytes. Bytes that match no format are reported as
/// application/octet-stream; the parser does not guess a type (BUG-124).
fn image_mime_from_bytes(data: &[u8]) -> &'static str {
    image_type_from_bytes(data).unwrap_or("application/octet-stream")
}

/// The validation error for an image that states no type and whose bytes
/// match no image format. The same text in every SDK.
const UNTYPED_IMAGE_MESSAGE: &str = "the image states no MIME type and its bytes match no known image format; set the image's MIME type";

/// Sets the type of `media` when it states none. A stated type always wins;
/// an image that states none is typed from its bytes. When no format matches,
/// the request stops here with a validation error naming `field`.
pub(crate) fn set_image_type(media: &mut MediaRef, field: &str) -> Result<(), Error> {
    if media.mime_type.is_empty() {
        media.mime_type = image_type_from_bytes(&media.bytes)
            .ok_or_else(|| Error::Validation {
                field: field.into(),
                message: UNTYPED_IMAGE_MESSAGE.into(),
            })?
            .to_string();
    }
    Ok(())
}

/// Returns a copy of `media` with its type set ([`set_image_type`]). The
/// caller's image is not changed.
fn typed_image(media: &MediaRef, field: &str) -> Result<MediaRef, Error> {
    let mut typed = media.clone();
    set_image_type(&mut typed, field)?;
    Ok(typed)
}

/// Returns `parts` with every image part typed ([`set_image_type`]). It takes
/// the pre-flight step's own copy of the parts, so the caller's parts are not
/// changed.
pub(crate) fn typed_image_parts(mut parts: Vec<Part>) -> Result<Vec<Part>, Error> {
    for (index, part) in parts.iter_mut().enumerate() {
        if let Part::Image(media) = part {
            set_image_type(media, &format!("parts[{index}]"))?;
        }
    }
    Ok(parts)
}

/// Each image part, in caller order, as an OpenRouter ContentPartImage
/// {type:"image_url", image_url:{url}} with the bytes as a base64 data URL
/// (live probe 2026-10-18).
fn image_url_content_parts(parts: &[Part]) -> Vec<Value> {
    parts
        .iter()
        .filter_map(|p| match p {
            Part::Image(media) => Some(image_url_content_part(media)),
            _ => None,
        })
        .collect()
}

/// One OpenRouter ContentPartImage for `media`, the bytes as a base64 data
/// URL. The video path sends the same item (frame_images, input_references).
/// `media` is typed by the pre-flight step ([`typed_image`]).
pub(crate) fn image_url_content_part(media: &MediaRef) -> Value {
    let engine = base64::engine::general_purpose::STANDARD;
    let url = format!(
        "data:{};base64,{}",
        media.mime_type,
        engine.encode(&media.bytes)
    );
    json!({ "type": "image_url", "image_url": { "url": url } })
}

fn join_text_parts(parts: &[Part]) -> String {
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

/// The file extension of an image type, by the generated image format table;
/// ".bin" for a type no format lists.
fn ext_from_mime(mime: &str) -> &'static str {
    IMAGE_FORMATS
        .iter()
        .find(|format| format.media_type == mime || format.aliases.contains(&mime))
        .map_or(".bin", |format| format.extension)
}

/// Reads the usage of an image reply at the paths the image config declares
/// (dotted from the root). An empty path leaves that dimension unreported: xAI
/// declares no token paths and a cost path, usage.cost_in_usd_ticks.
fn image_usage(raw: &Value, img_cfg: &ImageGenDef, provider: ProviderName) -> Usage {
    Usage {
        input: opt_int_path(raw, img_cfg.usage_input_path),
        output: opt_int_path(raw, img_cfg.usage_output_path),
        reasoning: opt_int_path(raw, img_cfg.usage_reasoning_path),
        cost: decode_cost(raw, img_cfg.usage_cost_path, provider),
        ..Usage::default()
    }
}

/// Walk the data[] array shape used by the OpenAI, xAI, OpenRouter and
/// Recraft image APIs. Decodes data[i].b64_json. The MIME type is the value
/// at data[i][mime_type_field] when the provider's config names that key and
/// the entry holds it (xAI mime_type, OpenRouter media_type). Otherwise the
/// type comes from the image's first bytes ([`image_mime_from_bytes`]).
/// data[i].revised_prompt strings are joined into text. Usage is the
/// caller's to fill ([`image_usage`]).
fn parse_image_response_data_array(raw: &Value, mime_type_field: &str) -> ImageResponse {
    let engine = base64::engine::general_purpose::STANDARD;
    let mut images: Vec<ImageData> = Vec::new();
    let mut revised: Vec<String> = Vec::new();
    if let Some(data) = raw.get("data").and_then(|v| v.as_array()) {
        for entry in data {
            if let Some(b64) = entry.get("b64_json").and_then(|v| v.as_str()) {
                if !b64.is_empty() {
                    if let Ok(decoded) = engine.decode(b64) {
                        let named = if mime_type_field.is_empty() {
                            None
                        } else {
                            entry
                                .get(mime_type_field)
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.is_empty())
                        };
                        let mime = named.unwrap_or_else(|| image_mime_from_bytes(&decoded));
                        images.push(ImageData {
                            mime_type: mime.to_string(),
                            bytes: decoded,
                        });
                    }
                }
            }
            if let Some(rp) = entry.get("revised_prompt").and_then(|v| v.as_str()) {
                if !rp.is_empty() {
                    revised.push(rp.to_string());
                }
            }
        }
    }
    ImageResponse {
        images,
        text: revised.join("\n"),
        ..ImageResponse::default()
    }
}

fn extract_google_image_parts(raw: &Value) -> (Vec<ImageData>, String, String, String) {
    let engine = base64::engine::general_purpose::STANDARD;
    let candidates = match raw.get("candidates").and_then(|v| v.as_array()) {
        Some(a) if !a.is_empty() => a,
        _ => return (Vec::new(), String::new(), String::new(), String::new()),
    };
    let first = &candidates[0];
    let finish_reason = first
        .get("finishReason")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let finish_message = first
        .get("finishMessage")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let parts = first
        .get("content")
        .and_then(|c| c.get("parts"))
        .and_then(|p| p.as_array());
    let parts = match parts {
        Some(p) => p,
        None => return (Vec::new(), String::new(), finish_reason, finish_message),
    };

    let mut images = Vec::new();
    let mut text_parts: Vec<String> = Vec::new();
    for part in parts {
        if let Some(inline) = part.get("inlineData") {
            let data = inline.get("data").and_then(|v| v.as_str()).unwrap_or("");
            let mime = inline
                .get("mimeType")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if !data.is_empty() {
                if let Ok(decoded) = engine.decode(data) {
                    images.push(ImageData {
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
    (images, text_parts.join(""), finish_reason, finish_message)
}

/// Names the stated facts of a listed image model the request contradicts,
/// in this order in every SDK: image input, aspect ratio, image size
/// (ADR-102 MPT-008). An unlisted model (`None`) and an unknown fact give
/// none.
fn image_hint(
    model: Option<&ImageModelDef>,
    options: &ImageOptions,
    image_count: usize,
) -> Option<String> {
    let model = model?;
    let mut facts = Vec::new();
    if image_count > 0 && model.supports_image_input == Some(false) {
        facts.push("no image input".to_string());
    }
    let ratio = options.aspect_ratio.as_deref().unwrap_or("");
    if off_list(model.aspect_ratios, ratio) {
        facts.push(format!("no aspect ratio {ratio}"));
    }
    let size = options.image_size.as_deref().unwrap_or("");
    if off_list(model.image_sizes, size) {
        facts.push(format!("no image size {size}"));
    }
    catalogue_hint(model.model_id, &facts)
}























































































































































































