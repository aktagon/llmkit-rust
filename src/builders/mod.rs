//! Typed-builder API surface introduced in ADR-009 / plan 016.
//!
//! As of phase 3 every terminal is wired against the legacy
//! free-function runtime in a hand-written sibling module
//! (text.rs, image.rs, batch.rs, stream.rs, upload.rs, agent.rs).
//! Phase 4 will move this surface into the main module once the
//! legacy free-function surface is deleted.

// Code generated — DO NOT EDIT.

mod agent;
mod batch;
mod image;


mod music;
mod speech;
mod stream;
mod text;
pub(crate) mod transcription;
mod upload;
mod video;

use self::agent::AgentState;
use self::agent::{agent_prompt, agent_reset, agent_stream};
use self::batch::text_batch;
pub use self::batch::BatchHandleExt;
use self::image::{image_generate, image_preview_request};
use self::music::{music_generate, music_preview_request};
use self::speech::{speech_generate, speech_preview_request};
use self::stream::text_stream;
use self::text::text_prompt;
pub use self::transcription::TranscriptionHandleExt;
use self::transcription::{transcription_submit, transcription_transcribe};
use self::upload::upload_run;
pub use self::video::VideoHandleExt;
use self::video::{video_preview_request, video_resume, video_submit};

/// The defaultSeconds fact of Timeout.
pub(crate) const DEFAULT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);

use crate::agent_stream::AgentStream;
use crate::error::Error;
use crate::image::Part;
use crate::middleware::MiddlewareFn;
use crate::providers::generated::batch::batch_config;
use crate::providers::generated::caching::caching_config;
use crate::providers::generated::image_gen::image_gen_config;
use crate::providers::generated::music_gen::music_gen_config;
use crate::providers::generated::request::file_upload_config;
use crate::providers::generated::speech_gen::speech_gen_config;
use crate::providers::generated::transcription_gen::transcription_config;
use crate::providers::generated::video_gen::video_gen_config;
use crate::stream::TextStream;
use crate::structs::{
    BatchHandle, File, ImageResponse, Message, MusicResponse, Response, SpeechResponse,
    TranscriptionHandle, TranscriptionResponse, VideoHandle,
};
use crate::types::{Capability, Tool};
use crate::ProviderName;

/// Provider configuration carried by a [`Client`]. Use [`Client::new`]
/// or one of the per-provider helpers (`anthropic(...)`, `openai(...)`,
/// ...) to construct one; mutate `base_url` via [`Client::base_url`]
/// if you need to point at a self-hosted endpoint or a local mock.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ProviderConfig {
    pub name: ProviderName,
    /// API key. Wrap or zeroize at the call site if you need defence
    /// against accidental logging — the library prints it via the
    /// derived `Debug`.
    pub api_key: String,
    pub base_url: Option<String>,
    /// Custom HTTP headers attached to every request (ADR-052). Added
    /// via [`Client::add_header`]; merged before the provider auth header.
    pub headers: std::collections::HashMap<String, String>,
    /// How long a request waits for the next response bytes (BUG-062). Set
    /// via [`Client::timeout`]; `Duration::ZERO` disables it.
    pub timeout: std::time::Duration,
    /// Sends every provider request of this client (ADR-112). Set via
    /// [`Client::http_client`]; `None` means the client llmkit builds.
    pub http_client: Option<crate::HttpClient>,
}

/// Entry point for the typed-builder API. Hold one per (provider, key)
/// pair. `Clone` copies the inner `ProviderConfig` (one `String`
/// allocation for the API key); cheap relative to per-request HTTP,
/// expensive relative to an `Arc`. Phase 3 may wrap in `Arc` once
/// fan-out lands.
///
/// `Debug` is derived for `tracing::instrument` ergonomics; the
/// `api_key` field is printed verbatim. Wrap/zeroize at the call site
/// if your logs may leak.
#[derive(Clone)]
pub struct Client {
    pub provider: ProviderConfig,
    /// Middleware seeded into every builder this client constructs (ADR-054).
    /// Opt-in telemetry pushes its export hook here via the handwritten
    ///
    /// owns no telemetry behaviour.
    pub(crate) default_middleware: Vec<MiddlewareFn>,
    /// Each provider's live model list, kept for one hour (ADR-102
    /// MPT-005). Clones share it. Sends never read it.
    pub(crate) model_cache: std::sync::Arc<crate::model_cache::ModelCache>,
}

// Manual Debug: default_middleware holds non-Debug Arc<dyn Fn> hooks; print the
// provider only, preserving the output the derived Debug produced before ADR-054.
impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("provider", &self.provider)
            .finish()
    }
}

impl Client {
    pub fn new(name: ProviderName, api_key: impl Into<String>) -> Self {
        Self {
            provider: ProviderConfig {
                name,
                api_key: api_key.into(),
                base_url: None,
                headers: std::collections::HashMap::new(),
                timeout: DEFAULT_TIMEOUT,
                http_client: None,
            },
            default_middleware: Vec::new(),
            model_cache: std::sync::Arc::default(),
        }
    }

    /// True iff an explicit request for `cap` will not hard-fail
    /// pre-flight on this client's provider (ADR-030). Gated arms
    /// dispatch the same generated lookups as the strict validation
    /// paths; capabilities with no provider-level gate return `true`.
    /// Says nothing about per-model or per-option rejections — use the
    /// catalogue's `ModelInfo.capabilities` for model-level facts.
    /// Sync, no IO, infallible.
    pub fn supports(&self, cap: Capability) -> bool {
        match cap {
            Capability::Caching => caching_config(self.provider.name).is_some(),
            Capability::Batching => batch_config(self.provider.name).is_some(),
            Capability::FileUpload => file_upload_config(self.provider.name).is_some(),
            Capability::ImageGeneration => image_gen_config(self.provider.name).is_some(),
            Capability::SpeechGeneration => speech_gen_config(self.provider.name).is_some(),
            Capability::MusicGeneration => music_gen_config(self.provider.name).is_some(),
            Capability::VideoGeneration => video_gen_config(self.provider.name).is_some(),
            Capability::Transcription => transcription_config(self.provider.name).is_some(),
            _ => true,
        }
    }

    /// Attach a custom HTTP header to every request for this client; calls accumulate. Applied before the provider auth header, so a gateway header (e.g. cf-aig-authorization) rides alongside the provider key.
    pub fn add_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.provider.headers.insert(name.into(), value.into());
        self
    }
    /// Override the provider's default base URL. Required for providers whose default base URL is a template the caller must substitute (e.g. Vertex AI) and to point an OpenAI-compatible provider or gateway at a self-hosted endpoint.
    pub fn base_url(mut self, url: impl Into<String>) -> Self {
        self.provider.base_url = Some(url.into());
        self
    }
    /// Set the HTTP client that sends every provider request of this client and of every job handle it returns. Build it with [`crate::HttpClient::new`] from a `reqwest::Client`; `llmkit::reqwest` is the matching version. The client owns proxy, certificates, mutual TLS and redirects. The timeout setting still applies.
    pub fn http_client(mut self, client: crate::HttpClient) -> Self {
        self.provider.http_client = Some(client);
        self
    }
    /// Set how long this client waits for the next bytes from the provider before the request fails with a timeout error. The wait covers the response headers and every gap between body chunks, so a long healthy stream never times out. `Duration::ZERO` disables it.
    pub fn timeout(mut self, d: std::time::Duration) -> Self {
        self.provider.timeout = d;
        self
    }
    /// ChatCompletion builder.
    pub fn text(&self) -> Text {
        Text::new(self.clone())
    }
    /// ImageGeneration builder.
    pub fn image(&self) -> Image {
        Image::new(self.clone())
    }
    /// MusicGeneration builder.
    pub fn music(&self) -> Music {
        Music::new(self.clone())
    }
    /// SpeechGeneration builder.
    pub fn speech(&self) -> Speech {
        Speech::new(self.clone())
    }
    /// Transcription builder.
    pub fn transcription(&self) -> Transcription {
        Transcription::new(self.clone())
    }
    /// VideoGeneration builder.
    pub fn video(&self) -> Video {
        Video::new(self.clone())
    }
    /// ToolCalling builder.
    pub fn agent(&self) -> Agent {
        Agent::new(self.clone())
    }
    /// FileUpload builder.
    pub fn upload(&self) -> Upload {
        Upload::new(self.clone())
    }
    /// Catalogue namespace: live model list and lookup.
    pub fn models(&self) -> catalogue::Models {
        catalogue::Models::new(self.clone())
    }
    /// Providers namespace: configured + supported provider lookup.
    pub fn providers(&self) -> catalogue::Providers {
        catalogue::Providers::new(self.clone())
    }
}

/// ADR-019 catalogue builders live in a sibling module; `builders` is
/// their one import path (ADR-104 PUB-009).
mod catalogue;
pub use catalogue::{Models, Providers, ScopedModels};

/// Generic factory; per-provider helpers below are ergonomic shortcuts.
pub fn new_client(name: ProviderName, api_key: impl Into<String>) -> Client {
    Client::new(name, api_key)
}

// === Per-provider factory functions ===
pub fn ai21(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::AI21, api_key)
}
pub fn anthropic(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Anthropic, api_key)
}
pub fn assemblyai(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Assemblyai, api_key)
}
pub fn azure(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Azure, api_key)
}
pub fn bedrock(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Bedrock, api_key)
}
pub fn cerebras(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Cerebras, api_key)
}
pub fn cohere(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Cohere, api_key)
}
pub fn deepseek(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Deepseek, api_key)
}
pub fn doubao(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Doubao, api_key)
}
pub fn ernie(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Ernie, api_key)
}
pub fn fireworks(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Fireworks, api_key)
}
pub fn google(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Google, api_key)
}
pub fn grok(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Grok, api_key)
}
pub fn groq(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Groq, api_key)
}
pub fn inworld(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Inworld, api_key)
}
pub fn jan(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Jan, api_key)
}
pub fn llamacpp(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Llamacpp, api_key)
}
pub fn lmstudio(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Lmstudio, api_key)
}
pub fn minimax(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Minimax, api_key)
}
pub fn mistral(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Mistral, api_key)
}
pub fn moonshot(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Moonshot, api_key)
}
pub fn ollama(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Ollama, api_key)
}
pub fn openai(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::OpenAI, api_key)
}
pub fn openrouter(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Openrouter, api_key)
}
pub fn perplexity(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Perplexity, api_key)
}
pub fn pixverse(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Pixverse, api_key)
}
pub fn qwen(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Qwen, api_key)
}
pub fn recraft(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Recraft, api_key)
}
pub fn sambanova(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Sambanova, api_key)
}
pub fn together(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Together, api_key)
}
pub fn vertex(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Vertex, api_key)
}
pub fn vidu(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Vidu, api_key)
}
pub fn vllm(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Vllm, api_key)
}
pub fn workersai(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Workersai, api_key)
}
pub fn yi(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Yi, api_key)
}
pub fn zhipu(api_key: impl Into<String>) -> Client {
    Client::new(ProviderName::Zhipu, api_key)
}

// === Text — ChatCompletion builder ===

#[derive(Clone)]
#[non_exhaustive]
pub struct Text {
    pub(crate) client: Client,
    pub(crate) middleware: Vec<MiddlewareFn>,
    pub(crate) cache_ttl: Option<u32>,
    pub(crate) caching: bool,
    pub(crate) files: Vec<File>,
    pub(crate) frequency_penalty: Option<f64>,
    pub(crate) history: Vec<Message>,
    pub(crate) parts: Vec<Part>,
    pub(crate) max_tokens: Option<i64>,
    pub(crate) model: Option<String>,
    pub(crate) presence_penalty: Option<f64>,
    pub(crate) protocol: Option<String>,
    pub(crate) raw: bool,
    pub(crate) reasoning_effort: Option<String>,
    pub(crate) tools: Vec<crate::structs::ToolDefinition>,
    pub(crate) safety_settings: Vec<crate::structs::SafetySetting>,
    pub(crate) schema: Option<String>,
    pub(crate) seed: Option<i64>,
    pub(crate) stop_sequences: Vec<String>,
    pub(crate) system: Option<String>,
    pub(crate) temperature: Option<f64>,
    pub(crate) thinking_budget: Option<i64>,
    pub(crate) thinking_type: Option<String>,
    pub(crate) top_k: Option<i64>,
    pub(crate) top_p: Option<f64>,
}

impl Text {
    fn new(client: Client) -> Self {
        let middleware = client.default_middleware.clone();
        Self {
            client,
            middleware,
            cache_ttl: None,
            caching: false,
            files: Vec::new(),
            frequency_penalty: None,
            history: Vec::new(),
            parts: Vec::new(),
            max_tokens: None,
            model: None,
            presence_penalty: None,
            protocol: None,
            raw: false,
            reasoning_effort: None,
            tools: Vec::new(),
            safety_settings: Vec::new(),
            schema: None,
            seed: None,
            stop_sequences: Vec::new(),
            system: None,
            temperature: None,
            thinking_budget: None,
            thinking_type: None,
            top_k: None,
            top_p: None,
        }
    }

    pub fn add_middleware(mut self, fns: Vec<MiddlewareFn>) -> Self {
        self.middleware.extend(fns);
        self
    }

    /// Sets how long the cache that Caching creates for this call lives.
    /// Only resource caching (Google) creates a cache and reads it; without it
    /// the provider's default TTL applies. Other providers ignore it. The TTL
    /// is a positive whole number of seconds; any other value fails the call
    /// with a validation error on the TTL.
    pub fn cache_ttl(mut self, seconds: u32) -> Self {
        self.cache_ttl = Some(seconds);
        self
    }

    pub fn caching(mut self) -> Self {
        self.caching = true;
        self
    }

    pub fn file(mut self, id: impl Into<String>) -> Self {
        // ordered
        self.files.push(File {
            id: id.into(),
            uri: String::new(),
            mime_type: String::new(),
            name: String::new(),
        });
        self
    }

    pub fn frequency_penalty(mut self, v: f64) -> Self {
        self.frequency_penalty = Some(v);
        self
    }

    /// Replaces the conversation history for this call.
    ///
    /// ADR-085 RSN-005 — a message you author here carries no captured
    /// provider payload, so an assistant turn with tool calls is rebuilt from
    /// its role, content and tool calls alone, and any reasoning the provider
    /// returned with that turn is absent from the next request. To preserve
    /// it, pass back the messages this SDK produced rather than
    /// reconstructing them by hand.
    pub fn history(mut self, msgs: Vec<Message>) -> Self {
        self.history = msgs;
        self
    }

    pub fn image(mut self, mime: impl Into<String>, data: Vec<u8>) -> Self {
        // ordered
        self.parts.push(Part::image(mime, data));
        self
    }

    pub fn max_tokens(mut self, n: u32) -> Self {
        self.max_tokens = Some(n.into());
        self
    }

    pub fn model(mut self, name: impl Into<String>) -> Self {
        self.model = Some(name.into());
        self
    }

    pub fn presence_penalty(mut self, v: f64) -> Self {
        self.presence_penalty = Some(v);
        self
    }

    pub fn protocol(mut self, name: impl Into<String>) -> Self {
        self.protocol = Some(name.into());
        self
    }

    pub fn raw(mut self) -> Self {
        self.raw = true;
        self
    }

    pub fn reasoning_effort(mut self, level: impl Into<String>) -> Self {
        self.reasoning_effort = Some(level.into());
        self
    }

    /// Replaces this call's request with req: its model, system prompt,
    /// messages, tools, schema and options. It drops what the chain set
    /// before it, the text, image and file parts included; a chain method
    /// after it changes its own field. The prompt text, when not empty, is
    /// a final user turn after req's messages. The send settings (caching
    /// and its TTL, middleware, raw) and the protocol are kept.
    pub fn request(mut self, req: crate::structs::Request) -> Self {
        self.set_request(req);
        self
    }

    pub fn safety_settings(mut self, s: Vec<crate::structs::SafetySetting>) -> Self {
        self.safety_settings = s;
        self
    }

    pub fn schema(mut self, s: impl Into<String>) -> Self {
        self.schema = Some(s.into());
        self
    }

    pub fn seed(mut self, n: i64) -> Self {
        self.seed = Some(n);
        self
    }

    pub fn stop_sequences(mut self, seqs: Vec<String>) -> Self {
        self.stop_sequences = seqs;
        self
    }

    pub fn system(mut self, s: impl Into<String>) -> Self {
        self.system = Some(s.into());
        self
    }

    pub fn temperature(mut self, t: f64) -> Self {
        self.temperature = Some(t);
        self
    }

    pub fn text(mut self, s: impl Into<String>) -> Self {
        // ordered
        self.parts.push(Part::text(s));
        self
    }

    pub fn thinking_budget(mut self, n: u32) -> Self {
        self.thinking_budget = Some(n.into());
        self
    }

    /// Sets the thinking mode: adaptive, enabled, disabled or between_tools.
    /// Anthropic sends it as thinking.type, and it wins over the type that
    /// ReasoningEffort or ThinkingBudget would send. Which model accepts which
    /// mode is the provider's call; an unknown mode fails before send.
    pub fn thinking_type(mut self, mode: impl Into<String>) -> Self {
        self.thinking_type = Some(mode.into());
        self
    }

    pub fn top_k(mut self, n: u32) -> Self {
        self.top_k = Some(n.into());
        self
    }

    pub fn top_p(mut self, v: f64) -> Self {
        self.top_p = Some(v);
        self
    }

    pub async fn prompt(self, msg: impl Into<String>) -> Result<Response, Error> {
        text_prompt(self, msg).await
    }

    pub fn stream(self, msg: impl Into<String>) -> TextStream {
        text_stream(self, msg)
    }

    pub async fn batch(self, prompts: Vec<String>) -> Result<BatchHandle, Error> {
        text_batch(self, prompts).await
    }
}

// === Image — ImageGeneration builder ===

#[derive(Clone)]
#[non_exhaustive]
pub struct Image {
    pub(crate) client: Client,
    pub(crate) middleware: Vec<MiddlewareFn>,
    pub(crate) aspect_ratio: Option<String>,
    pub(crate) background: Option<String>,
    pub(crate) count: Option<u32>,
    pub(crate) parts: Vec<Part>,
    pub(crate) image_size: Option<String>,
    pub(crate) include_text: bool,
    pub(crate) mask: Option<crate::image::MediaRef>,
    pub(crate) model: Option<String>,
    pub(crate) output_format: Option<String>,
    pub(crate) quality: Option<String>,
    pub(crate) raw: bool,
    pub(crate) safety_settings: Vec<crate::structs::SafetySetting>,
    pub(crate) extra_fields: std::collections::HashMap<String, serde_json::Value>,
}

impl Image {
    fn new(client: Client) -> Self {
        let middleware = client.default_middleware.clone();
        Self {
            client,
            middleware,
            aspect_ratio: None,
            background: None,
            count: None,
            parts: Vec::new(),
            image_size: None,
            include_text: false,
            mask: None,
            model: None,
            output_format: None,
            quality: None,
            raw: false,
            safety_settings: Vec::new(),
            extra_fields: std::collections::HashMap::new(),
        }
    }

    pub fn add_middleware(mut self, fns: Vec<MiddlewareFn>) -> Self {
        self.middleware.extend(fns);
        self
    }

    /// Sets the output aspect ratio, such as "16:9". The SDK sends a ratio the
    /// model does not list; if the provider rejects it, the error names the
    /// catalogue fact. On a video, OpenRouter, Grok, Veo and Gemini Omni send it;
    /// for other video providers the SDK rejects it before send.
    pub fn aspect_ratio(mut self, r: impl Into<String>) -> Self {
        self.aspect_ratio = Some(r.into());
        self
    }

    pub fn background(mut self, s: impl Into<String>) -> Self {
        self.background = Some(s.into());
        self
    }

    pub fn count(mut self, n: u32) -> Self {
        self.count = Some(n);
        self
    }

    pub fn image(mut self, mime: impl Into<String>, data: Vec<u8>) -> Self {
        // ordered
        self.parts.push(Part::image(mime, data));
        self
    }

    pub fn image_size(mut self, s: impl Into<String>) -> Self {
        self.image_size = Some(s.into());
        self
    }

    pub fn include_text(mut self) -> Self {
        self.include_text = true;
        self
    }

    pub fn mask(mut self, mime: impl Into<String>, data: Vec<u8>) -> Self {
        self.mask = Some(crate::image::MediaRef {
            mime_type: mime.into(),
            bytes: data,
        });
        self
    }

    pub fn model(mut self, name: impl Into<String>) -> Self {
        self.model = Some(name.into());
        self
    }

    pub fn output_format(mut self, s: impl Into<String>) -> Self {
        self.output_format = Some(s.into());
        self
    }

    pub fn quality(mut self, s: impl Into<String>) -> Self {
        self.quality = Some(s.into());
        self
    }

    pub fn raw(mut self) -> Self {
        self.raw = true;
        self
    }

    pub fn safety_settings(mut self, s: Vec<crate::structs::SafetySetting>) -> Self {
        self.safety_settings = s;
        self
    }

    pub fn text(mut self, s: impl Into<String>) -> Self {
        // ordered
        self.parts.push(Part::text(s));
        self
    }

    pub fn extra_fields(
        mut self,
        extras: std::collections::HashMap<String, serde_json::Value>,
    ) -> Self {
        for (k, v) in extras {
            self.extra_fields.insert(k, v);
        }
        self
    }

    pub async fn generate(self, msg: impl Into<String>) -> Result<ImageResponse, Error> {
        image_generate(self, msg).await
    }

    pub fn preview_request(&self, msg: impl Into<String>) -> Result<String, Error> {
        image_preview_request(self, msg)
    }
}

// === Music — MusicGeneration builder ===

#[derive(Clone)]
#[non_exhaustive]
pub struct Music {
    pub(crate) client: Client,
    pub(crate) middleware: Vec<MiddlewareFn>,
    pub(crate) parts: Vec<Part>,
    pub(crate) model: Option<String>,
    pub(crate) raw: bool,
}

impl Music {
    fn new(client: Client) -> Self {
        let middleware = client.default_middleware.clone();
        Self {
            client,
            middleware,
            parts: Vec::new(),
            model: None,
            raw: false,
        }
    }

    pub fn add_middleware(mut self, fns: Vec<MiddlewareFn>) -> Self {
        self.middleware.extend(fns);
        self
    }

    pub fn lyrics(mut self, s: impl Into<String>) -> Self {
        // ordered
        self.parts.push(Part::lyrics(s));
        self
    }

    pub fn model(mut self, name: impl Into<String>) -> Self {
        self.model = Some(name.into());
        self
    }

    pub fn raw(mut self) -> Self {
        self.raw = true;
        self
    }

    pub fn text(mut self, s: impl Into<String>) -> Self {
        // ordered
        self.parts.push(Part::text(s));
        self
    }

    pub async fn generate(self, msg: impl Into<String>) -> Result<MusicResponse, Error> {
        music_generate(self, msg).await
    }

    pub fn preview_request(&self, msg: impl Into<String>) -> Result<String, Error> {
        music_preview_request(self, msg)
    }
}

// === Speech — SpeechGeneration builder ===

#[derive(Clone)]
#[non_exhaustive]
pub struct Speech {
    pub(crate) client: Client,
    pub(crate) lines: Vec<crate::types::SpeechLine>,
    pub(crate) middleware: Vec<MiddlewareFn>,
    pub(crate) speakers: Vec<crate::types::SpeechSpeaker>,
    pub(crate) model: Option<String>,
    pub(crate) style: Option<String>,
    pub(crate) voice: Option<String>,
}

impl Speech {
    fn new(client: Client) -> Self {
        let middleware = client.default_middleware.clone();
        Self {
            client,
            lines: Vec::new(),
            middleware,
            speakers: Vec::new(),
            model: None,
            style: None,
            voice: None,
        }
    }

    /// Appends a line said by a declared speaker. Lines are spoken in call
    /// order. When lines are set, the text passed to Generate must be empty.
    pub fn add_line(mut self, speaker: impl Into<String>, text: impl Into<String>) -> Self {
        // ordered
        self.lines.push(crate::types::SpeechLine {
            speaker: speaker.into(),
            style: String::new(),
            text: text.into(),
        });
        self
    }

    pub fn add_middleware(mut self, fns: Vec<MiddlewareFn>) -> Self {
        self.middleware.extend(fns);
        self
    }

    /// Declares a named speaker and its voice for a multi-speaker speech
    /// request. Declare exactly 2 speakers, and do not set a Voice with them.
    pub fn add_speaker(mut self, name: impl Into<String>, voice: impl Into<String>) -> Self {
        // ordered
        self.speakers.push(crate::types::SpeechSpeaker {
            name: name.into(),
            voice: voice.into(),
        });
        self
    }

    /// Appends a line said by a declared speaker in a delivery style, such as
    /// "calm and relaxed". Otherwise it works like AddLine.
    pub fn add_styled_line(
        mut self,
        speaker: impl Into<String>,
        style: impl Into<String>,
        text: impl Into<String>,
    ) -> Self {
        // ordered
        self.lines.push(crate::types::SpeechLine {
            speaker: speaker.into(),
            style: style.into(),
            text: text.into(),
        });
        self
    }

    pub fn model(mut self, name: impl Into<String>) -> Self {
        self.model = Some(name.into());
        self
    }

    /// Sets the delivery style for a single-voice speech request, such as
    /// "cheerful". A model that does not take a style rejects it before send.
    pub fn style(mut self, s: impl Into<String>) -> Self {
        self.style = Some(s.into());
        self
    }

    pub fn voice(mut self, id: impl Into<String>) -> Self {
        self.voice = Some(id.into());
        self
    }

    pub async fn generate(self, msg: impl Into<String>) -> Result<SpeechResponse, Error> {
        speech_generate(self, msg).await
    }

    pub fn preview_request(&self, msg: impl Into<String>) -> Result<String, Error> {
        speech_preview_request(self, msg)
    }
}

// === Transcription — Transcription builder ===

#[derive(Clone)]
#[non_exhaustive]
pub struct Transcription {
    pub(crate) client: Client,
    pub(crate) middleware: Vec<MiddlewareFn>,
    pub(crate) model: Option<String>,
}

impl Transcription {
    fn new(client: Client) -> Self {
        let middleware = client.default_middleware.clone();
        Self {
            client,
            middleware,
            model: None,
        }
    }

    pub fn add_middleware(mut self, fns: Vec<MiddlewareFn>) -> Self {
        self.middleware.extend(fns);
        self
    }

    pub fn model(mut self, name: impl Into<String>) -> Self {
        self.model = Some(name.into());
        self
    }

    pub async fn submit(self, audio_parts: Vec<Part>) -> Result<TranscriptionHandle, Error> {
        transcription_submit(self, audio_parts).await
    }

    pub async fn transcribe(self, audio_parts: Vec<Part>) -> Result<TranscriptionResponse, Error> {
        transcription_transcribe(self, audio_parts).await
    }
}

// === Video — VideoGeneration builder ===

#[derive(Clone)]
#[non_exhaustive]
pub struct Video {
    pub(crate) client: Client,
    pub(crate) middleware: Vec<MiddlewareFn>,
    pub(crate) reference_images: Vec<crate::image::MediaRef>,
    pub(crate) reference_image_urls: Vec<String>,
    pub(crate) aspect_ratio: Option<String>,
    pub(crate) audio: Option<bool>,
    pub(crate) duration: i64,
    pub(crate) parts: Vec<Part>,
    pub(crate) keep_stored: bool,
    pub(crate) last_frame: Option<crate::image::MediaRef>,
    pub(crate) model: Option<String>,
    pub(crate) output_uri: Option<String>,
    pub(crate) raw: bool,
    pub(crate) resolution: Option<String>,
}

impl Video {
    fn new(client: Client) -> Self {
        let middleware = client.default_middleware.clone();
        Self {
            client,
            middleware,
            reference_images: Vec::new(),
            reference_image_urls: Vec::new(),
            aspect_ratio: None,
            audio: None,
            duration: 0,
            parts: Vec::new(),
            keep_stored: false,
            last_frame: None,
            model: None,
            output_uri: None,
            raw: false,
            resolution: None,
        }
    }

    pub fn add_middleware(mut self, fns: Vec<MiddlewareFn>) -> Self {
        self.middleware.extend(fns);
        self
    }

    /// Appends an asset reference image, such as a person, character or
    /// product the video keeps. A model with a stated limit (Veo: 3) rejects
    /// more before send. Vertex Veo rejects it together with Image or LastFrame.
    pub fn add_reference_image(mut self, mime: impl Into<String>, data: Vec<u8>) -> Self {
        // ordered
        self.reference_images.push(crate::image::MediaRef {
            mime_type: mime.into(),
            bytes: data,
        });
        self
    }

    /// Appends an asset reference image given as an HTTPS URL. The provider
    /// fetches it; the SDK sends the URL as is. OpenRouter sends it; for other
    /// video providers the SDK rejects it before send. URL references follow
    /// the AddReferenceImage references and count toward the same limit.
    pub fn add_reference_image_url(mut self, url: impl Into<String>) -> Self {
        // ordered
        self.reference_image_urls.push(url.into());
        self
    }

    /// Sets the output aspect ratio, such as "16:9". The SDK sends a ratio the
    /// model does not list; if the provider rejects it, the error names the
    /// catalogue fact. On a video, OpenRouter, Grok, Veo and Gemini Omni send it;
    /// for other video providers the SDK rejects it before send.
    pub fn aspect_ratio(mut self, r: impl Into<String>) -> Self {
        self.aspect_ratio = Some(r.into());
        self
    }

    /// Turns the video's audio track on or off. Unset, the provider default
    /// applies. OpenRouter and Vertex Veo send it; for other video providers
    /// the SDK rejects it before send.
    pub fn audio(mut self, on: bool) -> Self {
        self.audio = Some(on);
        self
    }

    /// Sets the video length in whole seconds; 0 means the provider default.
    /// OpenRouter, Grok and Veo send it; for other video providers the SDK
    /// rejects it before send. The SDK rejects a negative value and sends a
    /// value above the model's maximum.
    pub fn duration(mut self, seconds: i64) -> Self {
        self.duration = seconds;
        self
    }

    pub fn image(mut self, mime: impl Into<String>, data: Vec<u8>) -> Self {
        // ordered
        self.parts.push(Part::image(mime, data));
        self
    }

    /// Keeps the stored video job after Wait has the video. By default Wait
    /// deletes it on providers that store jobs (Gemini Omni). The handle records
    /// the choice, so a resumed Wait applies it.
    pub fn keep_stored(mut self) -> Self {
        self.keep_stored = true;
        self
    }

    /// Sets the final frame a video ends on. Send it with a first frame (Image)
    /// on a model that takes a last frame; otherwise it is rejected before send.
    pub fn last_frame(mut self, mime: impl Into<String>, data: Vec<u8>) -> Self {
        self.last_frame = Some(crate::image::MediaRef {
            mime_type: mime.into(),
            bytes: data,
        });
        self
    }

    pub fn model(mut self, name: impl Into<String>) -> Self {
        self.model = Some(name.into());
        self
    }

    pub fn output_uri(mut self, uri: impl Into<String>) -> Self {
        self.output_uri = Some(uri.into());
        self
    }

    pub fn raw(mut self) -> Self {
        self.raw = true;
        self
    }

    /// Sets the video resolution, such as "720p". OpenRouter, Grok, Veo and
    /// Gemini Omni send it; for other video providers the SDK rejects it before
    /// send. The SDK sends a resolution the model does not list; if the provider
    /// rejects it, the error names the catalogue fact.
    pub fn resolution(mut self, r: impl Into<String>) -> Self {
        self.resolution = Some(r.into());
        self
    }

    pub fn text(mut self, s: impl Into<String>) -> Self {
        // ordered
        self.parts.push(Part::text(s));
        self
    }

    pub async fn submit(self, msg: impl Into<String>) -> Result<VideoHandle, Error> {
        video_submit(self, msg).await
    }

    pub fn preview_request(&self, msg: impl Into<String>) -> Result<String, Error> {
        video_preview_request(self, msg)
    }

    pub fn resume(self, id: impl Into<String>) -> VideoHandle {
        video_resume(self, id)
    }
}

// === Agent — ToolCalling builder ===

#[non_exhaustive]
pub struct Agent {
    pub(crate) client: Client,
    pub(crate) middleware: Vec<MiddlewareFn>,
    pub(crate) tools: Vec<Tool>,
    pub(crate) cache_ttl: Option<u32>,
    pub(crate) caching: bool,
    pub(crate) frequency_penalty: Option<f64>,
    pub(crate) history: Vec<Message>,
    pub(crate) max_tokens: Option<i64>,
    pub(crate) max_tool_iterations: Option<u32>,
    pub(crate) model: Option<String>,
    pub(crate) presence_penalty: Option<f64>,
    pub(crate) raw: bool,
    pub(crate) reasoning_effort: Option<String>,
    pub(crate) safety_settings: Vec<crate::structs::SafetySetting>,
    pub(crate) seed: Option<i64>,
    pub(crate) stop_sequences: Vec<String>,
    pub(crate) system: Option<String>,
    pub(crate) temperature: Option<f64>,
    pub(crate) thinking_budget: Option<i64>,
    pub(crate) thinking_type: Option<String>,
    pub(crate) top_k: Option<i64>,
    pub(crate) top_p: Option<f64>,
    pub(crate) state: Option<AgentState>,
}

impl Agent {
    fn new(client: Client) -> Self {
        let middleware = client.default_middleware.clone();
        Self {
            client,
            middleware,
            tools: Vec::new(),
            cache_ttl: None,
            caching: false,
            frequency_penalty: None,
            history: Vec::new(),
            max_tokens: None,
            max_tool_iterations: None,
            model: None,
            presence_penalty: None,
            raw: false,
            reasoning_effort: None,
            safety_settings: Vec::new(),
            seed: None,
            stop_sequences: Vec::new(),
            system: None,
            temperature: None,
            thinking_budget: None,
            thinking_type: None,
            top_k: None,
            top_p: None,
            state: None,
        }
    }

    pub fn add_middleware(mut self, fns: Vec<MiddlewareFn>) -> Self {
        self.middleware.extend(fns);
        self.state = None;
        self
    }

    pub fn add_tool(mut self, t: Tool) -> Self {
        self.tools.push(t);
        self.state = None;
        self
    }

    /// Sets how long the cache that Caching creates for this call lives.
    /// Only resource caching (Google) creates a cache and reads it; without it
    /// the provider's default TTL applies. Other providers ignore it. The TTL
    /// is a positive whole number of seconds; any other value fails the call
    /// with a validation error on the TTL.
    pub fn cache_ttl(mut self, seconds: u32) -> Self {
        self.cache_ttl = Some(seconds);
        self.state = None;
        self
    }

    pub fn caching(mut self) -> Self {
        self.caching = true;
        self.state = None;
        self
    }

    pub fn frequency_penalty(mut self, v: f64) -> Self {
        self.frequency_penalty = Some(v);
        self.state = None;
        self
    }

    /// Replaces the conversation history for this call.
    ///
    /// ADR-085 RSN-005 — a message you author here carries no captured
    /// provider payload, so an assistant turn with tool calls is rebuilt from
    /// its role, content and tool calls alone, and any reasoning the provider
    /// returned with that turn is absent from the next request. To preserve
    /// it, pass back the messages this SDK produced rather than
    /// reconstructing them by hand.
    pub fn history(mut self, msgs: Vec<Message>) -> Self {
        self.history = msgs;
        self.state = None;
        self
    }

    pub fn max_tokens(mut self, n: u32) -> Self {
        self.max_tokens = Some(n.into());
        self.state = None;
        self
    }

    pub fn max_tool_iterations(mut self, n: u32) -> Self {
        self.max_tool_iterations = Some(n);
        self.state = None;
        self
    }

    pub fn model(mut self, name: impl Into<String>) -> Self {
        self.model = Some(name.into());
        self.state = None;
        self
    }

    pub fn presence_penalty(mut self, v: f64) -> Self {
        self.presence_penalty = Some(v);
        self.state = None;
        self
    }

    pub fn raw(mut self) -> Self {
        self.raw = true;
        self.state = None;
        self
    }

    pub fn reasoning_effort(mut self, level: impl Into<String>) -> Self {
        self.reasoning_effort = Some(level.into());
        self.state = None;
        self
    }

    pub fn safety_settings(mut self, s: Vec<crate::structs::SafetySetting>) -> Self {
        self.safety_settings = s;
        self.state = None;
        self
    }

    pub fn seed(mut self, n: i64) -> Self {
        self.seed = Some(n);
        self.state = None;
        self
    }

    pub fn stop_sequences(mut self, seqs: Vec<String>) -> Self {
        self.stop_sequences = seqs;
        self.state = None;
        self
    }

    pub fn system(mut self, s: impl Into<String>) -> Self {
        self.system = Some(s.into());
        self.state = None;
        self
    }

    pub fn temperature(mut self, t: f64) -> Self {
        self.temperature = Some(t);
        self.state = None;
        self
    }

    pub fn thinking_budget(mut self, n: u32) -> Self {
        self.thinking_budget = Some(n.into());
        self.state = None;
        self
    }

    /// Sets the thinking mode: adaptive, enabled, disabled or between_tools.
    /// Anthropic sends it as thinking.type, and it wins over the type that
    /// ReasoningEffort or ThinkingBudget would send. Which model accepts which
    /// mode is the provider's call; an unknown mode fails before send.
    pub fn thinking_type(mut self, mode: impl Into<String>) -> Self {
        self.thinking_type = Some(mode.into());
        self.state = None;
        self
    }

    pub fn top_k(mut self, n: u32) -> Self {
        self.top_k = Some(n.into());
        self.state = None;
        self
    }

    pub fn top_p(mut self, v: f64) -> Self {
        self.top_p = Some(v);
        self.state = None;
        self
    }

    /// bot.messages() returns the agent's accumulated history as
    /// public Message values (ADR-020 HIST-004). Empty before the
    /// first .prompt() call.
    pub fn messages(&self) -> Vec<crate::structs::Message> {
        match &self.state {
            Some(state) => state.public_messages(),
            None => Vec::new(),
        }
    }

    /// bot.unsaved_turns() returns the turns of the last .prompt() or
    /// .stream() call when it failed or was stopped, in order: the user
    /// turn, then each complete assistant turn and its tool results. An
    /// assistant turn whose tool calls do not all have results is left
    /// out, so the turns are always valid to send again. A failed or
    /// stopped call leaves the history as it was, so these turns are in
    /// no history. Tools that ran are not undone. Empty after a call
    /// that succeeded, after a call rejected before it started, and
    /// before the first call. A stream is stopped when it is dropped.
    pub fn unsaved_turns(&self) -> Vec<crate::structs::Message> {
        match &self.state {
            Some(state) => state.unsaved_turns(),
            None => Vec::new(),
        }
    }

    /// bot.save() serializes the agent's accumulated history
    /// into the canonical wire format (ADR-023 STAB-012).
    pub fn save(&self) -> Result<String, crate::wire::WireError> {
        crate::wire::save_history(&self.messages())
    }

    /// bot.load(data) decodes a wire document, replaces the
    /// chain's history list, and clears runtime state so the
    /// next prompt rebuilds the legacy agent with the loaded
    /// history (ADR-023 STAB-012).
    pub fn load(mut self, data: &str) -> Result<Self, crate::wire::WireError> {
        let msgs = crate::wire::load_history(data)?;
        self.history = msgs;
        self.state = None;
        Ok(self)
    }

    pub async fn prompt(&mut self, msg: impl Into<String>) -> Result<Response, Error> {
        agent_prompt(self, msg).await
    }

    pub fn stream(&mut self, msg: impl Into<String>) -> AgentStream {
        agent_stream(self, msg)
    }

    pub fn reset(&mut self) {
        agent_reset(self)
    }
}

// === Upload — FileUpload builder ===

#[derive(Clone)]
#[non_exhaustive]
pub struct Upload {
    pub(crate) client: Client,
    pub(crate) middleware: Vec<MiddlewareFn>,
    pub(crate) bytes: Vec<u8>,
    pub(crate) filename: Option<String>,
    pub(crate) mime_type: Option<String>,
    pub(crate) path: Option<String>,
}

impl Upload {
    fn new(client: Client) -> Self {
        let middleware = client.default_middleware.clone();
        Self {
            client,
            middleware,
            bytes: Vec::new(),
            filename: None,
            mime_type: None,
            path: None,
        }
    }

    pub fn add_middleware(mut self, fns: Vec<MiddlewareFn>) -> Self {
        self.middleware.extend(fns);
        self
    }

    pub fn bytes(mut self, data: Vec<u8>) -> Self {
        self.bytes = data;
        self
    }

    pub fn filename(mut self, name: impl Into<String>) -> Self {
        self.filename = Some(name.into());
        self
    }

    pub fn mime_type(mut self, mime: impl Into<String>) -> Self {
        self.mime_type = Some(mime.into());
        self
    }

    pub fn path(mut self, p: impl Into<String>) -> Self {
        self.path = Some(p.into());
        self
    }

    pub async fn run(self) -> Result<File, Error> {
        upload_run(self).await
    }
}
