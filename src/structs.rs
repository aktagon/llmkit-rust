// Code generated — DO NOT EDIT.

use crate::job::{JobFailure, JobState};
use crate::providers::generated::middleware::Usage;
use crate::providers::generated::response::FinishReason;
use crate::types::{Capability, Provider};
use std::collections::HashMap;

/// AudioData is one decoded audio payload returned in a MusicResponse. Same shape as MediaRef (mime type + raw bytes) but a distinct type so capability-specific return semantics stay typed: MusicResponse.audio carries decoded outputs; MediaRef appears in input payloads.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AudioData {
    /// mime_type is the IANA media type of the returned audio (audio/wav, audio/mpeg). Drives the file extension the caller picks for storage.
    pub mime_type: String,

    /// bytes is the raw (not encoded) decoded audio payload. The SDK decodes the provider wire format (base64 for Vertex/Gemini, hex for MiniMax) before returning so callers always see raw bytes.
    pub bytes: Vec<u8>,
}

/// BatchHandle is a value struct identifying a submitted batch. Cross-process resume works by persisting the three fields and reconstructing the handle.
#[derive(Clone, Debug, PartialEq)]
pub struct BatchHandle {
    /// id is the provider-assigned batch identifier returned by the create endpoint. Opaque to the SDK; round-tripped to the polling and result endpoints verbatim.
    pub id: String,

    /// provider is the Provider config used to submit the batch. Carried on the handle so Wait knows where to poll without re-parameterising the client.
    pub provider: Provider,

    /// raw is the ADR-014 opt-in: when true, every Response returned from Wait carries Response.raw set to the parsed per-item provider body. Text.Batch propagates the chain's .raw() flag onto the handle; cross-process resume callers set the field directly.
    pub raw: bool,
}

/// File is a reference to an uploaded file. Returned by UploadFile and attached to a later text-generation request as a file Part.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct File {
    /// id is the provider-assigned file identifier returned by the upload endpoint. Empty when the provider returns only a URI.
    pub id: String,

    /// uri is the provider-hosted URI of the uploaded file. Used in subsequent prompts to refer back to the file without re-uploading.
    pub uri: String,

    /// mime_type is the IANA media type of the uploaded file as recorded by the provider (e.g., application/pdf, image/png). Carried so downstream prompts can route the file to the correct vision / document / audio path.
    pub mime_type: String,

    /// name is the original filename supplied at upload time. Round-tripped through the provider so the caller can correlate the handle with the source artifact.
    pub name: String,
}

/// ImageData is one decoded image payload returned in an ImageResponse. Same shape as MediaRef (mime type + raw bytes) but a distinct type so capability-specific return semantics stay typed: ImageResponse.images carries decoded outputs; MediaRef appears in input payloads and edit masks.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ImageData {
    /// mime_type is the IANA media type of the returned image (image/png, image/jpeg, image/webp). Drives the file extension or data URI scheme the caller picks for storage.
    pub mime_type: String,

    /// bytes is the raw (not base64-encoded) decoded image payload. The SDK decodes provider wire format (base64, URL fetch) before returning so callers always see raw bytes.
    pub bytes: Vec<u8>,
}

/// ImageHints is what the SDK's catalogue states about one image-generation model (ADR-102 MPT-008). The values are hints: a request outside them is still sent, and the provider answers.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct ImageHints {
    /// aspect_ratios are the aspect ratios the catalogue lists for the model, such as "16:9". Empty when it lists no fixed set.
    pub aspect_ratios: Vec<String>,

    /// sizes are the image sizes the catalogue lists for the model, such as "1K". Empty when it lists no fixed set.
    pub sizes: Vec<String>,

    /// image_input is whether the model takes image parts: yes, no, or unknown when no source states it.
    pub image_input: Option<bool>,

    /// max_input_images is the most input images the catalogue lists for the model (maxInputImages). Zero or absent when no source states a limit (ADR-104 PUB-004).
    pub max_input_images: Option<i64>,
}

/// ImageResponse is the universal image-generation response container returned by Image.Generate. Carries the decoded images, optional text captions/refusals, usage, and the same finish-reason / finish-message / raw fields the text-gen Response carries.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImageResponse {
    /// images are the decoded image payloads (mime type + raw bytes) returned by the provider. Empty when the provider blocks or refuses the request — inspect FinishReason / FinishMessage for the cause.
    pub images: Vec<ImageData>,

    /// text is the optional text response accompanying the images (captions, refusals, or model commentary). Populated only when the caller opted into mixed text + image output via the builder's IncludeText() chain method on providers that support it.
    pub text: String,

    /// usage holds token consumption metrics for the image-generation call. Google reports image-output tokens in usageMetadata.candidatesTokenCount; the OpenAI Images API does not return token counts, so on that provider no dimension is reported at all — absent, not zero.
    pub usage: Usage,

    /// provider_finish_reason is the provider stop signal, passed through verbatim (ADR-099 CRF-003). Examples per provider: Google STOP/IMAGE_OTHER/SAFETY/MAX_TOKENS; OpenAI Images API has no equivalent field (always absent); xAI Grok has no equivalent field (always absent).
    pub provider_finish_reason: Option<String>,

    /// finish_message is the free-text provider explanation of the stop signal. Gemini populates this for non-success FinishReason values; other providers leave it empty. Use as the user-facing message when len(Images) == 0.
    pub finish_message: Option<String>,

    /// raw is the parsed provider response body, populated only when the caller opted in via the builder's .raw() chain method (ADR-014). Type-erased — consumers cast to a provider-shape type for fields the universal ImageResponse does not carry.
    pub raw: Option<serde_json::Value>,
}

/// LiveResult is returned by c.Models.List(ctx) — the aggregated cross-provider live result. Partial success is the documented normal case: per-provider failures land in Errors while everything that succeeded lands in Models.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LiveResult {
    /// models are the ModelInfo records that returned successfully across configured providers. Sorted by (provider name, id) for deterministic ordering across calls.
    pub models: Vec<ModelInfo>,

    /// errors is the per-provider failure map. Empty when every configured provider succeeded. Keyed by Provider; each value carries the per-provider error sentinel (ErrModelsScope / ErrModelsUnavailable / ErrModelsNotSupported).
    pub errors: HashMap<String, ProviderError>,
}

/// MediaRef is an inline media payload (mime type + raw bytes). Reused by every Part variant that carries non-text content, and by image-generation knobs like Mask that pass through a single binary blob.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct MediaRef {
    /// mime_type is the IANA media type of the bytes payload (image/png, image/jpeg, audio/wav, ...). Drives both the wire encoding (base64 mime prefix on data URIs) and provider routing on multimodal endpoints.
    pub mime_type: String,

    /// bytes is the raw (not base64-encoded) media payload. The transform layer base64-encodes at wire time per provider; callers always pass raw bytes.
    pub bytes: Vec<u8>,
}

/// Message is a single turn in a multi-turn conversation: a role plus an ordered list of parts (ADR-100 MSG-001). The role decides which part kinds the turn may carry: a user turn text, images and files; an assistant turn text and tool calls; a tool turn tool results (MSG-002). The encoder rejects any other kind with a ValidationError.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Message {
    /// role is the speaker: "user", "assistant" or "tool". Provider transforms may map it to other roles (Bedrock's "USER"/"ASSISTANT", Google's "user"/"model").
    pub role: String,

    /// parts are the turn's content, in order. The encoder keeps this order where the provider's wire keeps it (Anthropic, Google, Bedrock, Responses); OpenAI Chat Completions joins the text parts into content and moves the tool calls into tool_calls (ADR-100 MSG-003).
    pub parts: Vec<Part>,

    /// provider_turn is the provider's own serialization of this turn, when the SDK received it from a provider (ADR-085). Null on user turns, tool turns, and any assistant turn the caller authored via History(...) or a compaction hook — those are reconstructed from the parts, as every turn was before ADR-085. Consumers never need to read it: it exists so the next request can replay the turn verbatim instead of rebuilding a lossy copy.
    pub provider_turn: Option<ProviderTurn>,
}

///
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct ModelInfo {
    /// id is the provider-scoped model identifier (e.g. claude-opus-4-7, gpt-5, gemini-2.5-flash). Round-tripped to provider endpoints verbatim.
    pub id: String,

    /// provider is the provider that exposes this model. It carries the provider name only, with no API key; pass a Provider with a key to Models.Provider(p).Get(ctx, m.ID) to read live data.
    pub provider: Provider,

    ///
    pub capabilities: Vec<Capability>,

    /// display_name is the human-readable name: the provider's when its wire shape carries one (Anthropic display_name, Google displayName), else the catalogue's label for the model. Empty when neither states one.
    pub display_name: String,

    /// description is the provider's free-text description (Google description). Empty for providers that do not publish a description field.
    pub description: String,

    /// context_window is the maximum input token count when published (Anthropic max_input_tokens, Google inputTokenLimit). Zero when the provider does not publish it (OpenAI-shape cohort).
    pub context_window: i64,

    /// max_output is the maximum output token count when published (Anthropic max_tokens, Google outputTokenLimit). Zero when the provider does not publish it.
    pub max_output: i64,

    /// created is the Unix-timestamp creation time when the provider publishes one (Anthropic created_at parsed to Unix, OpenAI created). Zero for providers that do not publish it.
    pub created: i64,

    /// raw is the parsed provider-native record for this model, populated only when the caller opted in via the builder's .Raw() chain method (ADR-014). Type-erased — consumers cast to a provider-shape type for fields the universal ModelInfo does not carry (Anthropic capability matrix, Google supportedGenerationMethods, etc.).
    pub raw: Option<serde_json::Value>,

    /// image is what the SDK's catalogue states about this model for image generation (ADR-102 MPT-008). Absent when the catalogue does not list the model for image generation.
    pub image: Option<ImageHints>,

    /// video is what the SDK's catalogue states about this model for video generation (ADR-102 MPT-008). Absent when the catalogue does not list the model for video generation.
    pub video: Option<VideoHints>,

    /// speech is what the SDK's catalogue states about this model for speech generation (ADR-102 MPT-008). Absent when the catalogue does not list the model for speech generation.
    pub speech: Option<SpeechHints>,

    /// music is what the SDK's catalogue states about this model for music generation (ADR-102 MPT-010). Absent when the catalogue does not list the model for music generation.
    pub music: Option<MusicHints>,
}

/// MusicHints is what the SDK's catalogue states about one music-generation model (ADR-102 MPT-010). The values are hints: a request outside them is still sent, and the provider answers.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct MusicHints {
    /// lyrics is whether the model takes lyrics: yes, no, or unknown when no source states it. No means the model makes instrumental music only.
    pub lyrics: Option<bool>,

    /// max_duration_seconds is the longest track the catalogue lists for the model, in seconds. Zero when it states none.
    pub max_duration_seconds: i64,

    /// output_formats are the audio MIME types the model can return, such as "audio/mpeg".
    pub output_formats: Vec<String>,

    /// image_input is whether llmkit sends image parts to the model: yes or no. Every music model states it.
    pub image_input: Option<bool>,
}

/// MusicResponse is the universal music-generation response container returned by Music.Generate. Carries the decoded audio, optional text (generated lyrics / commentary), usage, and the same finish-reason / finish-message / raw fields the image-gen and text-gen responses carry.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MusicResponse {
    /// audio are the decoded audio payloads (mime type + raw bytes) returned by the provider. Empty when the provider blocks or refuses the request — inspect FinishReason / FinishMessage for the cause.
    pub audio: Vec<AudioData>,

    /// text is the optional text accompanying the audio (generated lyrics, song structure, or model commentary). Populated by Gemini Lyria 3; empty on Vertex Lyria 2 and MiniMax.
    pub text: String,

    /// usage holds token consumption metrics for the music-generation call. None of the three verified providers report audio-output tokens as a distinct dimension; the dimension is unreported unless a provider surfaces counts (ADR-033 OQ-3). Unreported is not zero.
    pub usage: Usage,

    /// provider_finish_reason is the provider stop signal, passed through verbatim (ADR-099 CRF-003). Gemini surfaces STOP/SAFETY etc.; Vertex Lyria surfaces its RAI filter reason (raiFilteredReason); MiniMax carries a base_resp status. Optional.
    pub provider_finish_reason: Option<String>,

    /// finish_message is the free-text provider explanation of the stop signal. Use as the user-facing message when len(Audio) == 0.
    pub finish_message: Option<String>,

    /// raw is the parsed provider response body, populated only when the caller opted in via the builder's .raw() chain method (ADR-014). Type-erased — consumers cast to a provider-shape type for fields the universal MusicResponse does not carry.
    pub raw: Option<serde_json::Value>,
}

/// ProviderError is the per-provider failure carried in LiveResult.errors (ADR-019 Amendment 1). Discriminated by Kind so consumers can branch typed in any SDK; Message is the human-readable form for display.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProviderError {
    ///
    pub kind: String,

    /// message is the human-readable explanation. Free-form; not part of the contract beyond display.
    pub message: String,
}

/// ProviderTurn is one assistant turn exactly as the provider serialized it, captured at assistantTurnPath and replayed unchanged on every subsequent request in the run (ADR-085). It sits BESIDE the canonical projection, not instead of it: Message.role and Message.parts stay the consumer's view of the turn, and this is what goes back on the wire. Present only on a turn the SDK received from a provider; a caller-authored turn (History(...), a compaction hook) has none and is reconstructed as before.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProviderTurn {
    /// wire_shape is the ChatWireShape value that produced this payload, spelled exactly as the SDK constant: ChatOpenAI, ChatAnthropic, ChatGoogle, ChatResponsesOpenAI, ChatBedrock. The spelling is part of the contract, not decoration — a payload whose wire_shape does not match is dropped rather than rejected, so a caller who hand-writes a lower-case variant gets silent reconstruction with no error to explain it. Load-bearing: a payload captured under one shape is never replayed under another, because the shapes disagree on what an assistant turn even is — an array of blocks on Anthropic, a message object on OpenAI, an item list on Responses. On a mismatch the payload is dropped and the turn reconstructed (ADR-085 RSN-006).
    pub wire_shape: String,

    /// wire is the verbatim JSON text of one assistant turn, held as a string rather than a decoded value so it survives at rest byte-for-byte in every SDK and through Save/Load. The SDK never parses, canonicalizes, re-encodes or truncates it (ADR-085 RSN-002); it is spliced into the next request as raw JSON. String — not a parsed JSON value — because the parsed representations disagree across languages: Go's json.RawMessage keeps the source bytes, but serde_json's default Map is a BTreeMap that would re-sort the keys on re-encode.
    pub wire: String,
}

/// Request is the one form of a chat call (ADR-098): every turn, the tool definitions, and every option that shapes the request body. Text, Agent and batch build one and encode it; nothing else builds a chat body (RQC-001). Settings that do not shape the request (transport, caching, middleware, the Agent's loop limit, raw) stay outside it (RQC-002). Unset and empty fields are absent from the wire body.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Request {
    /// model is the model id. When set, it wins over the builder's and the client's model (RQC-004); empty keeps the usual resolution.
    pub model: String,

    /// system is the system prompt. Empty sends none.
    pub system: String,

    /// messages are every turn, including the final prompt (RQC-001). Media are parts of a user turn (ADR-100 MSG-015).
    pub messages: Vec<Message>,

    /// tools are the tools the model may call (RQC-018).
    pub tools: Vec<ToolDefinition>,

    /// schema is the JSON Schema text for structured output. Empty asks for none.
    pub schema: String,

    /// max_tokens is the cap on output tokens.
    pub max_tokens: Option<i64>,

    /// temperature is the sampling temperature.
    pub temperature: Option<f64>,

    /// top_p is the nucleus sampling probability mass.
    pub top_p: Option<f64>,

    /// top_k is the number of most likely tokens sampled from.
    pub top_k: Option<i64>,

    /// stop are the stop sequences. Empty sets none.
    pub stop: Vec<String>,

    /// seed is the sampling seed.
    pub seed: Option<i64>,

    /// frequency_penalty is the penalty on tokens by how often they appeared.
    pub frequency_penalty: Option<f64>,

    /// presence_penalty is the penalty on tokens that already appeared.
    pub presence_penalty: Option<f64>,

    /// reasoning_effort is the reasoning effort level, such as "low" or "high". Unset sends none.
    pub reasoning_effort: Option<String>,

    /// thinking_budget is the token budget for extended thinking.
    pub thinking_budget: Option<i64>,

    /// safety_settings are the per-category safety filters for Gemini providers. Empty sets none.
    pub safety_settings: Vec<SafetySetting>,

    /// thinking_type is the thinking mode, such as "adaptive" or "disabled". When set it wins over the thinking type that the reasoning effort or the thinking budget would send. Unset sends none.
    pub thinking_type: Option<String>,
}

/// Response is the universal response container returned by text-generation terminals (Text.Prompt, Agent.Prompt). Every field is core (no per-capability augmentation).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Response {
    /// parts are the assistant turn this response carried, as ordered parts: text parts and tool-call parts, in the order the provider sent them (ADR-100 Part; owner decision 1, HANDOFF-105 F4). A block-array wire (Anthropic, Google, Bedrock) keeps text and tool calls in one array, so their order is its order; OpenAI Chat Completions carries the text first and the tool calls after it. An empty text block adds no part. The SDK reads the response text and the tool calls from these parts: the text is the text parts joined with no separator, and is empty when there are none; the tool calls are the tool-call parts in order, not run. Empty on a failed batch item.
    pub parts: Vec<Part>,

    ///
    pub usage: Usage,

    /// finish_reason is why the response stopped, as one of five canonical values shared by every provider: stop, length, tool_calls, content_filter, other (ADR-099 CRF-001). The provider's own value maps through the finish-reason table of the response's chat wire shape (Anthropic end_turn is stop, Google SAFETY is content_filter); a value with no entry is other (CRF-011). The provider's string is in provider_finish_reason. Absent when the response reports no finish reason; Go leaves the empty value there.
    pub finish_reason: Option<FinishReason>,

    /// finish_message is the provider-supplied free-text explanation of the stop signal. Populated by Google when present; OpenAI / Anthropic / xAI carry no equivalent field, so it is ABSENT for them rather than empty (ADR-081). A failed batch item carries its error message in cause, not here (ADR-099 CRF-015).
    pub finish_message: Option<String>,

    /// raw is the parsed provider response body, populated only when the caller opted in via the typed builder's .raw() chain method (ADR-014). Type-erased — provider-specific fields (Anthropic citations, OpenAI logprobs, Google promptFeedback, ...) are not part of the universal Response shape; consumers cast to a provider-shape type once they know which provider they're talking to.
    pub raw: Option<serde_json::Value>,

    /// provider_turn is the assistant turn this response carried, as the provider serialized it (ADR-085). Always captured — unlike raw, it is not opt-in — so a caller running their own loop on Text.Prompt can thread the turn into the next request without parsing raw per provider, which is the work this library exists to absorb. Null when the response carries no assistant turn at the wire shape's declared position, or when the shape declares none (Bedrock).
    pub provider_turn: Option<ProviderTurn>,

    /// id is the provider-assigned id of this response, passed through verbatim (OpenAI chatcmpl-..., Anthropic msg_..., Google responseId). ABSENT (not empty) when the response carries none: Bedrock Converse sends no id (ADR-081).
    pub id: Option<String>,

    /// model is the model the provider reports for this response, passed through verbatim. It can differ from the requested model: OpenAI returns the dated snapshot, and Google reports the served version (modelVersion). ABSENT (not empty) when the response carries none: Bedrock Converse reports no model (ADR-081).
    pub model: Option<String>,

    /// state is the outcome of one batch item: succeeded or failed (ADR-099 CRF-015). Set on every batch item, and on no other response: ABSENT means the response is not a batch item (owner decision 7, HANDOFF-105 section 3b).
    pub state: Option<JobState>,

    /// cause is why a batch item failed, set only when its state is failed (ADR-099 CRF-015): the typed code, the provider's failure status verbatim, and the provider's error message. A failed item carries no finish reason and no finish message.
    pub cause: Option<JobFailure>,

    /// provider_finish_reason is the provider stop signal, passed through verbatim (ADR-099 CRF-002). ABSENT (not empty) when the provider response carries no signal or the provider declares no path for it — the two are the same observation, and neither is an empty string (ADR-081). Examples per provider: Google STOP/MAX_TOKENS/SAFETY/RECITATION; OpenAI stop/length/content_filter/tool_calls; Anthropic end_turn/max_tokens/stop_sequence/tool_use; OpenAI Responses completed/incomplete.
    pub provider_finish_reason: Option<String>,

    /// created is when the provider created this response, in Unix seconds, passed through verbatim (OpenAI created, Responses created_at; owner decision 4, HANDOFF-105 section 3b). ABSENT (not zero) when the body carries none: Anthropic, Google and Bedrock send no creation time (ADR-081).
    pub created: Option<i64>,

    /// chat_wire_shape is the chat wire shape this response was decoded from (ChatOpenAI, ChatResponsesOpenAI, ChatAnthropic, ChatGoogle, ChatBedrock). Every decode path sets it: one-shot, stream, batch item and agent. ABSENT when the response was not decoded from a wire body, such as one the caller built. EncodeResponse writes provider_finish_reason verbatim only when this equals the target shape (owner decision 1, HANDOFF-105 F3).
    pub chat_wire_shape: Option<String>,
}

/// SafetySetting configures one per-category content safety filter for Gemini providers. Category and threshold pass through verbatim to the wire body: use the HARM_CATEGORY_* and HARM_BLOCK_THRESHOLD_* constants or Google's latest string values.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SafetySetting {
    /// category is the harm category, for example "HARM_CATEGORY_DANGEROUS_CONTENT".
    pub category: String,

    /// threshold is the block threshold, for example "BLOCK_ONLY_HIGH" or "BLOCK_NONE".
    pub threshold: String,
}

/// SpeechHints is what the SDK's catalogue states about one speech-generation model (ADR-102 MPT-008). The values are hints: a request outside them is still sent, and the provider answers.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct SpeechHints {
    /// style is whether the model takes a speech style: yes, no, or unknown when no source states it.
    pub style: Option<bool>,

    /// max_speakers is the number of speakers the catalogue lists for the model. Zero or absent when no source states it (ADR-102 MPT-010).
    pub max_speakers: Option<i64>,

    /// rejects are the request options the SDK rejects before send for this model, because the provider's request has no place for them: "speakers", "style". Sorted; empty when it rejects none (ADR-102 MPT-010).
    pub rejects: Vec<String>,
}

/// SpeechResponse is the universal text-to-speech response container returned by Speech.Generate. Carries the synthesized audio (a single clip), the provider-reported usage, and an optional finish reason — reusing the music pipeline's AudioData container unchanged (ADR-049).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpeechResponse {
    /// audio is the synthesized audio (mime type + raw bytes). One synthesis yields one clip, so this is a single AudioData, not a list (ADR-049 OQ-4).
    pub audio: AudioData,

    /// usage holds provider-reported usage. Inworld returns usage.processedCharactersCount, but the SDK does not yet surface it: the Usage carrier has no characters axis and OQ-3 declined to overload a token axis, so it is left UNREPORTED pending a typed characters dimension (ADR-049 OQ-3, deferred) — honest absence rather than a zero that would read as a measurement.
    pub usage: Usage,

    /// provider_finish_reason is the provider stop signal, passed through verbatim, when present (ADR-099 CRF-003). Optional.
    pub provider_finish_reason: Option<String>,
}

/// ToolCall is a single tool invocation issued by the model on an assistant turn. Carries the provider-issued id, the tool name, and the JSON-decoded argument object. ADR-020 promotes this from a private per-SDK type into a public generated struct so *Agent history can carry tool turns end to end.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ToolCall {
    /// id is the provider-issued call identifier. Round-tripped to ToolResult.tool_use_id on the response turn so the model can correlate the request with its execution outcome.
    pub id: String,

    /// name is the tool name the model selected. Matches the name registered via the Tool functional option on the *Agent builder.
    pub name: String,

    /// input is the argument JSON the model passed, as the text the provider sent: key order, number spelling and string escapes are kept, and the encoders write it back as it is (HANDOFF-105 F6). A JSON-string argument (OpenAI) keeps its spaces too; an argument embedded as a JSON value (Anthropic, Google, Bedrock) is its tokens without the body's layout. Absent when the provider sent no arguments, null embedded as a JSON value, or an empty argument string; the text null when a JSON-string argument holds null. A caller-built input is written as the caller gave it, an embedded value without its layout; a request sends {} when the input is absent, null or empty (HANDOFF-105 F8). Typically an object, but type-erased because schemas vary per tool.
    pub input: Option<String>,
}

/// ToolDefinition is a tool the model may call, as the request describes it: name, description and input schema (ADR-098 RQC-018). It is plain data; the Agent keeps the function that runs the tool beside the Request.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ToolDefinition {
    /// name is the tool name the model calls it by. ToolCall.name carries it back.
    pub name: String,

    /// description tells the model what the tool does and when to call it.
    pub description: String,

    /// schema is the JSON Schema of the tool's input object.
    pub schema: serde_json::Value,
}

/// ToolResult is the execution result of one tool call, attached to a role=tool turn. Pairs with a prior ToolCall via tool_use_id. ADR-020 promotes this from a private per-SDK type into a public generated struct.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ToolResult {
    /// tool_use_id is the ToolCall.id this result responds to. Lets the model correlate the response with its earlier request when multiple tools are called in parallel.
    pub tool_use_id: String,

    /// content is the stringified tool return value. Tool authors that return non-string types must stringify before yielding; this stays string-typed to keep the wire shape uniform across providers.
    pub content: String,

    /// is_error is true when the tool failed or was not registered (ADR-088 STEP-013). The agent loop sets it; the request encoder writes the provider's error field from it where the provider has one. False by default. A result a caller builds is sent as given: nothing checks that this flag and the content agree.
    pub is_error: bool,
}

/// TranscriptSegment is one timed span of transcript (ADR-048). Slice-1 segments carry text + millisecond offsets + an optional diarized speaker label; confidence (a float) is deferred until the struct-field type table gains a float type (ADR-048 OQ-4).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TranscriptSegment {
    /// text is the segment text.
    pub text: String,

    /// start is the segment start offset in milliseconds.
    pub start: i64,

    /// end is the segment end offset in milliseconds.
    pub end: i64,

    /// speaker is the diarized speaker label, when the provider reports one. Empty otherwise.
    pub speaker: String,
}

/// TranscriptionHandle is a value struct identifying a submitted transcription job, modeled on VideoHandle / BatchHandle (ADR-014 / ADR-034). Cross-process resume works by persisting the fields and reconstructing the handle; the poll loop (Wait) is hand-written runtime, not part of the generated value.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct TranscriptionHandle {
    /// id is the provider-assigned transcript id returned by the submit endpoint (AssemblyAI: id). Opaque to the SDK; round-tripped to the poll endpoint verbatim.
    pub id: String,

    /// provider is the Provider config used to submit the job. Carried on the handle so Wait knows where to poll without re-parameterising the client.
    pub provider: Provider,
}

/// TranscriptionResponse is the universal speech-to-text response container returned by TranscriptionHandle.Wait. Carries the full transcript text, the timed transcript segments, and the provider-reported usage. The container is text-shaped, NOT a media *Data container — the structural divergence from video (ADR-048).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TranscriptionResponse {
    /// text is the full transcript text.
    pub text: String,

    /// segments are the timed transcript segments (start/end offsets in milliseconds). Empty when the provider returns no word-level timing.
    pub segments: Vec<TranscriptSegment>,

    /// usage holds provider-reported usage. AssemblyAI bills by audio duration, not tokens; no dimension is reported unless a provider surfaces a token axis (ADR-048 OQ-2). Unreported is not zero.
    pub usage: Usage,
}

/// VideoData is one finished video returned in a VideoResponse. Models bytes (downloaded payload) XOR url (a provider link or caller S3 URI) — the source-XOR pattern (VID-004). url-delivery and output-uri providers set url; download-delivery providers set bytes.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct VideoData {
    /// mime_type is the IANA media type of the video (video/mp4). Drives the file extension the caller picks for storage.
    pub mime_type: String,

    /// url is the provider link (grok: a temporary xAI-hosted URL) or the caller-supplied S3 URI (Bedrock). Set for url and output-uri delivery; empty for download delivery. XOR with bytes.
    pub url: String,

    /// bytes is the raw (not encoded) video payload, present only for download-delivery providers the SDK fetched on the caller's behalf. Empty for url and output-uri delivery. XOR with url.
    pub bytes: Vec<u8>,

    /// duration_seconds is the duration of the finished video in seconds, when the provider reports it (grok: video.duration). Zero when unreported.
    pub duration_seconds: i64,
}

/// VideoHandle is a value struct identifying a submitted video job, modeled on BatchHandle (ADR-014). Cross-process resume works by persisting the fields and reconstructing the handle; the poll loop (Wait) is hand-written runtime, not part of the generated value.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct VideoHandle {
    /// id is the provider-assigned request id returned by the submit endpoint (grok: request_id). Opaque to the SDK; round-tripped to the poll endpoint verbatim.
    pub id: String,

    /// provider is the Provider config used to submit the job. Carried on the handle so Wait knows where to poll without re-parameterising the client.
    pub provider: Provider,

    /// raw is the ADR-014 opt-in: when true, the VideoResponse returned from Wait carries raw set to the parsed provider poll body. Submit propagates the chain's .raw() flag onto the handle; cross-process resume callers set it directly.
    pub raw: bool,

    /// model is the submitted model id, carried so Wait can build a model-templated poll URL (Vertex Veo polls POST /{model}:fetchPredictOperation). Submit sets it from the request; empty for providers whose poll endpoint does not template the model.
    pub model: String,

    /// keep_stored is the caller's choice to keep the provider's stored job after Wait has the video. False (the default) makes Wait delete it on providers that store jobs (Gemini Omni); a failed delete returns the video with a VideoDeleteError. Submit copies the builder's KeepStored() flag here; cross-process resume callers set it directly.
    pub keep_stored: bool,
}

/// VideoHints is what the SDK's catalogue states about one video-generation model (ADR-102 MPT-008). The values are hints: a request outside them is still sent, and the provider answers.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct VideoHints {
    /// resolutions are the resolutions the catalogue lists for the model, such as "720p". Empty when it lists no fixed set.
    pub resolutions: Vec<String>,

    /// aspect_ratios are the aspect ratios the catalogue lists for the model, such as "16:9". Empty when it lists no fixed set.
    pub aspect_ratios: Vec<String>,

    /// max_duration_seconds is the longest video the catalogue lists for the model, in seconds. Zero when it states none.
    pub max_duration_seconds: i64,

    /// image_to_video is whether the model takes a seed image: yes, no, or unknown when no source states it.
    pub image_to_video: Option<bool>,

    /// last_frame is whether the model takes a last frame: yes, no, or unknown when no source states it.
    pub last_frame: Option<bool>,

    /// reference_images is whether the model takes reference images: yes, no, or unknown when no source states it.
    pub reference_images: Option<bool>,

    /// max_input_images is the most input images the catalogue lists for the model (maxInputImages), such as 1 for a single seed-frame slot. Zero or absent when no source states a limit (ADR-104 PUB-004).
    pub max_input_images: Option<i64>,
}

/// VideoResponse is the universal video-generation response container returned by VideoHandle.Wait. Carries the finished video references, usage, and the same finish-reason / finish-message / raw fields the image-gen and music-gen responses carry.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VideoResponse {
    /// videos are the finished video references. url-delivery providers (grok) fill VideoData.url; download-delivery providers fill VideoData.bytes with bytes the SDK fetched; output-uri providers (Bedrock) carry the caller S3 URI in url. Empty when the job failed — inspect FinishReason / FinishMessage.
    pub videos: Vec<VideoData>,

    /// usage holds token consumption metrics for the video-generation call, read at the provider config's video usage paths (Gemini Omni: input, output and reasoning tokens). Providers that report no counts leave every dimension unreported (ADR-034 OQ-3). Unreported is not zero.
    pub usage: Usage,

    /// provider_finish_reason is the provider terminal status / stop signal, passed through verbatim (ADR-099 CRF-003) (grok: a non-done status such as expired or failed). Empty on success. Optional.
    pub provider_finish_reason: Option<String>,

    /// finish_message is the free-text provider explanation of a non-success status (grok: error.message on a failed job). Use as the user-facing message when len(Videos) == 0.
    pub finish_message: Option<String>,

    /// raw is the parsed provider poll response body, populated only when the caller opted in via the builder's .raw() chain method (ADR-014). Type-erased — consumers cast to a provider-shape type for fields the universal VideoResponse does not carry.
    pub raw: Option<serde_json::Value>,
}

/// WireRequest is a chat request as the provider receives it, minus the key (ADR-098 RQC-006). EncodeRequest returns it. The base URL is the client's; the send path adds auth and caller headers.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct WireRequest {
    /// path is the endpoint path, with the model filled in where the wire shape puts it.
    pub path: String,

    /// headers are the content headers only, such as anthropic-beta. They need no key.
    pub headers: HashMap<String, String>,

    /// body is the JSON request body.
    pub body: Vec<u8>,
}

/// Part is the universal multimodal input atom: exactly one of text, an image, an uploaded file, a tool call, a tool result, lyrics, an audio URL or audio bytes. Every capability takes the same Part (ADR-100 MSG-010); each one rejects a kind it does not accept with a ValidationError that names the kind (MSG-011).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Part {
    /// Text is a text payload.
    Text(String),

    /// Image is an inline image: its mime type and raw bytes.
    Image(MediaRef),

    /// File is a reference to a file uploaded to the provider.
    File(File),

    /// ToolCall is one tool invocation the model issued on an assistant turn (ADR-100 MSG-008).
    ToolCall(ToolCall),

    /// ToolResult is the result of one tool call, on a tool turn (ADR-100 MSG-008).
    ToolResult(ToolResult),

    /// Lyrics is song lyrics, for music generation (ADR-033).
    Lyrics(String),

    /// AudioUrl is a public audio URL, for transcription (ADR-048). The provider fetches it.
    AudioUrl(String),

    /// Audio is local audio bytes, for transcription (ADR-048). The runtime uploads them first when the provider needs a URL.
    Audio(MediaRef),
}

impl Part {
    /// kind is the variant name of this part, the saved-history key (ADR-100 MSG-012).
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            Part::Text(_) => "text",
            Part::Image(_) => "image",
            Part::File(_) => "file",
            Part::ToolCall(_) => "tool_call",
            Part::ToolResult(_) => "tool_result",
            Part::Lyrics(_) => "lyrics",
            Part::AudioUrl(_) => "audio_url",
            Part::Audio(_) => "audio",
        }
    }
}

/// ACCEPTED_PART_KINDS lists the Part variants each capability accepts,
/// keyed by the capability label (acceptsPartKind, ADR-100 MSG-011).
pub(crate) const ACCEPTED_PART_KINDS: &[(&str, &[&str])] = &[
    (
        "chat",
        &["text", "image", "file", "tool_call", "tool_result"],
    ),
    ("image_generation", &["text", "image"]),
    ("music_generation", &["text", "lyrics"]),
    ("transcription", &["audio_url", "audio"]),
    ("video_generation", &["text", "image"]),
];
