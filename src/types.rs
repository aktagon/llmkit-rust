use crate::ProviderName;

/// Build one with [`Provider::new`] and set fields on it; `#[non_exhaustive]`
/// keeps a future field from breaking callers again (BUG-062 added `timeout`).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Provider {
    pub name: ProviderName,
    pub api_key: String,
    pub model: Option<String>,
    pub base_url: Option<String>,
    /// Custom HTTP headers added via Client::add_header (ADR-052). Merged into
    /// every request before the provider auth header and the static required
    /// header, so a gateway header (e.g. cf-aig-authorization) rides alongside
    /// the provider key without clobbering it.
    pub headers: std::collections::HashMap<String, String>,
    /// How long a request waits for the next response bytes (BUG-062),
    /// copied from `ProviderConfig::timeout`. `Duration::ZERO` disables it.
    pub timeout: std::time::Duration,
    /// The caller's HTTP client (ADR-112), copied from
    /// `ProviderConfig::http_client`. Every request made from this
    /// `Provider` goes through it, including the polls of a job handle that
    /// stores it. `None` uses the client llmkit builds.
    pub http_client: Option<crate::HttpClient>,
}

/// Capability names one of the SDK's modelled capabilities. The set mirrors
///
///
/// provider wire data. A model lists ImageGeneration, SpeechGeneration,
/// MusicGeneration or VideoGeneration when the provider's image, speech,
/// music or video model list holds it (ADR-102 MPT-010). `#[non_exhaustive]`: a later variant is a
/// minor release.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum Capability {
    ChatCompletion,
    ImageGeneration,
    ToolCalling,
    FileUpload,
    Batching,
    Caching,
    Reasoning,
    Catalogue,
    SpeechGeneration,
    MusicGeneration,
    VideoGeneration,
    Transcription,
}

impl Capability {
    pub fn as_str(self) -> &'static str {
        match self {
            Capability::ChatCompletion => "chat_completion",
            Capability::ImageGeneration => "image_generation",
            Capability::ToolCalling => "tool_calling",
            Capability::FileUpload => "file_upload",
            Capability::Batching => "batching",
            Capability::Caching => "caching",
            Capability::Reasoning => "reasoning",
            Capability::Catalogue => "catalogue",
            Capability::SpeechGeneration => "speech_generation",
            Capability::MusicGeneration => "music_generation",
            Capability::VideoGeneration => "video_generation",
            Capability::Transcription => "transcription",
        }
    }
}

impl Provider {
    pub fn new(name: ProviderName, api_key: impl Into<String>) -> Self {
        Self {
            name,
            api_key: api_key.into(),
            model: None,
            base_url: None,
            headers: std::collections::HashMap::new(),
            timeout: crate::builders::DEFAULT_TIMEOUT,
            http_client: None,
        }
    }

    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = Some(base_url.into());
        self
    }

    /// The caller's base URL override as request URLs use it: without
    /// trailing slashes, so joining it to an endpoint that starts with "/"
    /// never yields "//" (BUG-064). A value that is empty after that is no
    /// override, and the caller gets the catalogue base URL. Every request
    /// URL and the model cache key read the override here; the `base_url`
    /// field keeps the caller's value.
    pub(crate) fn base_url_override(&self) -> Option<&str> {
        self.base_url
            .as_deref()
            .map(|base| base.trim_end_matches('/'))
            .filter(|base| !base.is_empty())
    }
}

impl crate::structs::Message {
    /// A turn with one text part, or with no parts when `text` is empty.
    pub fn new(role: impl Into<String>, text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            role: role.into(),
            parts: if text.is_empty() {
                Vec::new()
            } else {
                vec![crate::structs::Part::Text(text)]
            },
            provider_turn: None,
        }
    }
}

/// The callback a `Tool` runs: JSON arguments in, text result or error text out.
type ToolRunFn =
    dyn Fn(serde_json::Map<String, serde_json::Value>) -> Result<String, String> + Send + Sync;

#[derive(Clone)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub schema: serde_json::Value,
    pub run: std::sync::Arc<ToolRunFn>,
}

impl Tool {
    pub fn new(
        name: impl Into<String>,
        description: impl Into<String>,
        schema: serde_json::Value,
        run: impl Fn(serde_json::Map<String, serde_json::Value>) -> Result<String, String>
            + Send
            + Sync
            + 'static,
    ) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            schema,
            run: std::sync::Arc::new(run),
        }
    }

    pub fn run(&self, args: serde_json::Map<String, serde_json::Value>) -> Result<String, String> {
        (self.run)(args)
    }
}

// Usage is GENERATED from the TokenDimension instances (plus the ADR-027
// cost field) into providers/generated/middleware.rs, and re-exported here so
// the hand-written surface keeps one name for it. It used to be redeclared in
// this file, which meant two types named Usage in one crate: the generated one
// was i64 and gained optional dimensions (ADR-081) while this copy stayed u32
// and non-optional, and five hand-written `usage_to_event` converters carried
// values between them. A converter between a type and itself is the drift
// announcing itself.
pub use crate::providers::generated::middleware::Usage;

/// One named speaker of a multi-speaker speech request and its voice (BUG-091).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SpeechSpeaker {
    pub name: String,
    pub voice: String,
}

/// One line of a multi-speaker speech request; an empty style means none
/// (BUG-091).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SpeechLine {
    pub speaker: String,
    pub style: String,
    pub text: String,
}

// Harm category constants for SafetySetting.category
pub const HARM_CATEGORY_HARASSMENT: &str = "HARM_CATEGORY_HARASSMENT";
pub const HARM_CATEGORY_HATE_SPEECH: &str = "HARM_CATEGORY_HATE_SPEECH";
pub const HARM_CATEGORY_SEXUALLY_EXPLICIT: &str = "HARM_CATEGORY_SEXUALLY_EXPLICIT";
pub const HARM_CATEGORY_DANGEROUS_CONTENT: &str = "HARM_CATEGORY_DANGEROUS_CONTENT";
pub const HARM_CATEGORY_CIVIC_INTEGRITY: &str = "HARM_CATEGORY_CIVIC_INTEGRITY";

// Harm block threshold constants for SafetySetting.threshold
pub const HARM_BLOCK_THRESHOLD_NONE: &str = "BLOCK_NONE";
pub const HARM_BLOCK_THRESHOLD_LOW_AND_ABOVE: &str = "BLOCK_LOW_AND_ABOVE";
pub const HARM_BLOCK_THRESHOLD_MEDIUM_AND_ABOVE: &str = "BLOCK_MEDIUM_AND_ABOVE";
pub const HARM_BLOCK_THRESHOLD_HIGH_ONLY: &str = "BLOCK_ONLY_HIGH";

























