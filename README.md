# llmkit (Rust)

One Rust API for Anthropic, OpenAI, Google, and 20+ other providers — including local models through Ollama and vLLM. Switch providers without rewriting your request.

Async, built on `tokio` and `reqwest`.

Also available for Go, TypeScript, Python, Swift, and Java.

<p align="center">
  <img src="https://raw.githubusercontent.com/aktagon/llmkit-rust/master/assets/logos/llmkit-languages.svg" alt="Go, TypeScript, Python, Rust, Swift, Java" height="26">
</p>
<p align="center">
  <img src="https://raw.githubusercontent.com/aktagon/llmkit-rust/master/assets/logos/llmkit-providers.svg" alt="Anthropic, OpenAI, Google, and 26 more providers" height="26">
</p>

## Install

```toml
[dependencies]
llmkit-rust = "3.0"
tokio = { version = "1", features = ["macros", "rt-multi-thread"] }
```

The package is named `llmkit-rust` on crates.io; the library imports as `llmkit` (`use llmkit::...`).

## Quick Start

```rust
use llmkit::builders::anthropic;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let c = anthropic(std::env::var("ANTHROPIC_API_KEY")?);
    let resp = c.text()
        .system("Be concise.")
        .temperature(0.3)
        .max_tokens(50)
        .prompt("Say hi")
        .await?;

    println!("{}", resp.text());
    // Optional: None means the provider reported no count, not a count of 0.
    println!("{:?} input tokens", resp.usage.input);
    Ok(())
}
```

The typed builder is the only public surface as of v1.0.0. One mental model — `client.<capability>().<chain>.<terminal>` — across every capability.

Runnable counterparts to every code block below live in [`examples/`](./examples/) and are exercised by `tests/examples.rs` against a mock HTTP server, so the call shapes shown here are guaranteed to execute against the real builder surface.

## Providers

Per-provider factory functions in `llmkit::builders`:

```
ai21       anthropic  azure      bedrock    cerebras   cohere
deepseek   doubao     ernie      fireworks  google     grok
groq       jan        llamacpp   lmstudio   minimax    mistral
moonshot   ollama     openai     openrouter perplexity qwen
sambanova  together   vertex     vllm       yi         zhipu
```

Or use the generic `new_client(ProviderName::OpenAI, key)`. 30 providers, 4 API shapes (OpenAI-compatible, Anthropic Messages, Google Generative AI, AWS Bedrock Converse). Bedrock auth uses SigV4; other providers use API-key auth.

## API

### Text — one-shot prompt

```rust
let resp = c.text()
    .system("You are helpful")
    .temperature(0.7)
    .max_tokens(200)
    .prompt("What is 2+2?")
    .await?;

println!("{}", resp.text()); // "4"

// Every Usage dimension is Option<_>. None means the provider did not report
// the value, which is NOT the same as reporting zero: a provider that says it
// used no cached tokens and one that never mentions caching are different
// facts, and a plain 0 cannot tell you which you have.
resp.usage.input;       // Option<i64> — prompt tokens
resp.usage.output;      // Option<i64> — completion tokens
resp.usage.cache_read;  // Option<i64> — tokens served from cache
resp.usage.cache_write; // Option<i64> — tokens written to cache (Anthropic explicit)
resp.usage.reasoning;   // Option<i64> — internal reasoning tokens (OpenAI o-series, Gemini 2.5+)
resp.usage.cost;        // Option<f64> — provider-reported USD; None is unreported, never "free"

if let Some(cached) = resp.usage.cache_read {
    println!("{cached} tokens served from cache");
}
```

Capability-scoped fields (`cache_read`, `cache_write`, `reasoning`) are zero when the provider doesn't report them separately.

### Stream — trailing handle

`stream` returns a `TextStream`. Pull each chunk with `next().await`; after it returns `None`, `response()` holds the final `Response` with token counts.

<!-- llmkit:include rust/examples/streaming.rs#stream -->
```rust
let mut stream = c.text().system("Be brief").stream("Tell me a joke");
while let Some(chunk) = stream.next().await {
    print!("{}", chunk?);
    let _ = std::io::stdout().flush();
}
let resp = stream.response().expect("the stream ended");

println!();
println!(
    "Usage: {} in / {} out",
    resp.usage
        .input
        .map_or("unreported".to_string(), |v| v.to_string()),
    resp.usage
        .output
        .map_or("unreported".to_string(), |v| v.to_string())
);
```

The request is sent on the first `next()` and never again: if that call is dropped before it returns, the stream ends. Each `next()` waits at most the client timeout for the next bytes. An error is the last item. Dropping the stream cancels the request, also in the middle of a reply.

### Agent — tool loop

```rust
use llmkit::Tool;

let add = Tool::new(
    "add",
    "Add two numbers",
    serde_json::json!({
        "type": "object",
        "properties": {
            "a": {"type": "number"},
            "b": {"type": "number"},
        },
    }),
    |args| Ok((args["a"].as_f64().unwrap() + args["b"].as_f64().unwrap()).to_string()),
);

let mut bot = c.agent()
    .system("You are a calculator.")
    .add_tool(add)
    .max_tool_iterations(5);

let resp = bot.prompt("What is 2+3?").await?;
println!("{}", resp.text());
```

`*Agent` is **stateful** — repeated `bot.prompt(...)` calls accumulate history. Chain methods (`.system(...)`, `.add_tool(...)`) consume `self` and produce a fresh-state clone, so a forked builder gets a fresh conversation. `bot.reset()` clears state without dropping chained config.

A `bot.prompt(...)` call that fails leaves the history as it was and returns the error that stopped it, such as `Error::Api`. `bot.unsaved_turns()` returns the turns that call made, tool results included. The next `bot.prompt(...)` call clears them when it starts, and so do `bot.reset()` and a chain method, whose returned builder starts with none.

Tool dispatch covers Anthropic `tool_use`, OpenAI `tool_calls`, Google `functionCall`, and Bedrock Converse `toolUse`.

### Image input (vision)

Attach an image to a text prompt with `.image(mime, bytes)`; it is sent as the
provider's native image block (works on Anthropic, OpenAI, Google, and
Bedrock). Bytes-based, so no filesystem is required:

```rust
let resp = c.text()
    .image("image/png", &screenshot_bytes)
    .prompt("Describe this screenshot in one sentence.")
    .await?;
```

### Image — text-to-image and edit

Supports Google's Nano Banana 2.1 (`gemini-nano-banana-2.1`); OpenAI's `gpt-image-2`, `gpt-image-1.5`, `gpt-image-1`, and `gpt-image-1-mini`; xAI's `grok-imagine-image-quality`.

```rust
use llmkit::builders::google;

let c = google(std::env::var("GOOGLE_API_KEY")?);
let img = c.image()
    .model("gemini-nano-banana-2.1")
    .aspect_ratio("16:9")
    .image_size("2K")
    .generate("A nano banana dish, studio lighting")
    .await?;

std::fs::write("out.png", &img.images[0].bytes)?;
```

For compositional editing, chain `.text(...)` and `.image(mime, bytes)` to interleave references with descriptions:

```rust
c.image()
    .model("gemini-nano-banana-2.1")
    .text("Person:")
    .image("image/png", person_bytes)
    .text("Outfit:")
    .image("image/png", outfit_bytes)
    .generate("Generate the person wearing the outfit.")
    .await?;
```

The SDK sends any aspect ratio and size you set, whether or not the model documents it, and the provider answers a value it does not accept. OpenAI takes any size within its documented bounds: a maximum edge of 3840, both edges multiples of 16, a ratio of at most 3:1, and 655K to 8.3M total pixels.

For OpenAI, the chain dispatches automatically — no image parts hits `/v1/images/generations` (JSON), one or more image parts hits `/v1/images/edits` (multipart/form-data with one `image[]` field per reference, in caller order).

Provider knobs are typed chain methods on the `Image` builder:

| Method               | Provider support            | Wire field       |
| -------------------- | --------------------------- | ---------------- |
| `.quality(s)`        | OpenAI gpt-image-\*         | `quality`        |
| `.output_format(s)`  | OpenAI gpt-image-\*         | `output_format`  |
| `.background(s)`     | OpenAI + Google             | `background`     |
| `.count(n)`          | OpenAI + xAI Grok           | `n`              |
| `.mask(mime, bytes)` | OpenAI gpt-image-\* (edits) | multipart `mask` |

The chain validates per provider — calling `.quality(...)` on a Google or xAI builder returns `Err(Validation { ... })` immediately, no HTTP round-trip. Knobs without typed methods (OpenAI: `output_compression`, `moderation`) remain reachable via `.extra_fields(...)`, which is unvalidated and freeform.

`.background(s)` takes the provider's own values. OpenAI takes `transparent`, `opaque` or `auto`. Google takes `TRANSPARENT`, `OPAQUE` or `AUTO`, sends them as `imageConfig.background`, and documents the setting for `gemini-nano-banana-3`.

```rust
use llmkit::builders::openai;

let c = openai(std::env::var("OPENAI_API_KEY")?);
let resp = c.image()
    .model("gpt-image-2")
    .image_size("1024x1024")
    .quality("high")
    .count(4)
    .generate("A red circle on a white background")
    .await?;
```

OpenAI gpt-image-\* models require organization verification — see [platform.openai.com/docs/guides/your-data#organization-verification](https://platform.openai.com/docs/guides/your-data#organization-verification).

Up to 14 reference images per Google request, 16 per OpenAI request.

### Music — text-to-music

Generate audio from a text prompt via the typed-builder chain on `c.music()` (or the free `generate_music(...)`). Decoded audio bytes come back on `resp.audio[0].bytes`. Models that support vocals take lyrics via `.lyrics(...)` (use section tags like `[verse]`); instrumental-only models reject lyrics before the request is sent.

<!-- llmkit:include rust/examples/music.rs#music -->
```rust
let resp = c
    .music()
    .model("lyria-002")
    .generate("a calm instrumental, warm piano and soft strings")
    .await?;

if let Some(first) = resp.audio.first() {
    std::fs::write("out.wav", &first.bytes)?;
    println!(
        "wrote {} bytes to out.wav ({})",
        first.bytes.len(),
        first.mime_type
    );
} else {
    println!("no audio returned");
}
```

Models with vocals take lyrics via `.lyrics(...)`:

```rust
let song = c.music().model("lyria-3-pro-preview")
    .lyrics("[verse] neon lights").generate("dream pop, 90 bpm").await?;
```

| Provider | Model(s)                                      | Lyrics | Output     |
| -------- | --------------------------------------------- | ------ | ---------- |
| Vertex   | `lyria-002`                                   | no     | WAV (~30s) |
| Google   | `lyria-3-pro-preview`, `lyria-3-clip-preview` | yes    | MP3        |
| MiniMax  | `music-2.6`                                   | yes    | MP3        |

Vertex uses OAuth bearer auth instead of API keys. Pass an access token (e.g. from `gcloud auth print-access-token`) to `vertex(...)` and a base URL with your `{project_id}` and `{location}` filled in via ``.base_url(...)``: `https://{location}-aiplatform.googleapis.com/v1/projects/{project_id}/locations/{location}/publishers/google/models`. The SDK does not refresh the token.

### Video — text-to-video

Generate video from a text prompt. Video generation is asynchronous: `submit` returns a handle immediately, and `handle.wait()` polls until the job finishes. The result carries a temporary hosted URL on `resp.videos[0].url` — download it yourself.

<!-- llmkit:include rust/examples/video.rs#video -->
```rust
let handle = c
    .video()
    .model("grok-imagine-video")
    .submit("a slow cinematic drone shot flying over snow-capped alpine peaks at golden hour")
    .await?;

let resp = handle.wait().await?;

if let Some(first) = resp.videos.first() {
    println!(
        "url={} duration={}s mime={}",
        first.url, first.duration_seconds, first.mime_type
    );
} else {
    println!("no video returned");
}
```

| Provider | Model                | Delivery |
| -------- | -------------------- | -------- |
| Grok     | `grok-imagine-video` | URL      |

### Safety Settings

Control content filtering for Gemini providers. `safety_settings` applies to text
generation, streaming, agents, and Gemini image generation.

```rust
use llmkit::builders::google;
use llmkit::types::{
    SafetySetting,
    HARM_CATEGORY_DANGEROUS_CONTENT,
    HARM_CATEGORY_HARASSMENT,
    HARM_BLOCK_THRESHOLD_NONE,
    HARM_BLOCK_THRESHOLD_HIGH_ONLY,
};

// Gemini text or agent
let c = google(std::env::var("GOOGLE_API_KEY")?);
let resp = c
    .text()
    .safety_settings(vec![
        SafetySetting { category: HARM_CATEGORY_DANGEROUS_CONTENT.into(), threshold: HARM_BLOCK_THRESHOLD_NONE.into() },
        SafetySetting { category: HARM_CATEGORY_HARASSMENT.into(), threshold: HARM_BLOCK_THRESHOLD_HIGH_ONLY.into() },
    ])
    .prompt("Write a story")
    .await?;
```

`safety_settings` on a non-Gemini provider returns `Err(ValidationError)`. The
`HARM_CATEGORY_*` and `HARM_BLOCK_THRESHOLD_*` constants cover all documented
values; raw strings also work.

### Upload — Path or Bytes

```rust
use llmkit::builders::openai;

let c = openai(std::env::var("OPENAI_API_KEY")?);

// from a path
let file = c.upload().path("./data.pdf").run().await?;

// from bytes (filename required)
let file2 = c.upload()
    .bytes(buf)
    .filename("report.pdf")
    .mime_type("application/pdf")
    .run()
    .await?;
```

### Batches

```rust
use llmkit::prelude::*;

// batch queues the prompts and returns a handle; await the handle to wait.
let handle = c.text()
    .system("Be brief")
    .batch(vec!["Translate hello to French".into(), "Translate hello to Spanish".into()])
    .await?;
let results = handle.wait().await?;
for r in &results { println!("{}", r.text()); }

// Blocking one-liner — awaiting the handle delegates to wait():
let results = c.text().system("Be brief").batch(prompts).await?.await?;
```

Both inline (Anthropic) and file-reference (OpenAI two-hop) flows are handled internally. Glob-import `llmkit::prelude::*` to bring `.wait()` / `.poll()` on the returned handle into scope.

### Caching

```rust
// Anthropic — explicit cache_control wrap of the system prompt.
c.text().system(long_sys_prompt).caching().prompt("...").await?;

// OpenAI — automatic server-side caching (caching() is a hint; reads
// surface in resp.usage.cache_read regardless).
c.text().system(long_sys_prompt).caching().prompt("...").await?;

// Google — pre-flight POST creates a cachedContents resource, then
// the main call references it. Google requires ~1k+ tokens of system
// prompt:
c.text().system(big_sys_prompt).caching().prompt("...").await?;
```

The mode is provider-specific and inferred from the provider config. The default TTL for Google is 3600s.

### Model catalogue

`c.models()` and `c.providers()` cover model discovery. Every list comes live from the provider's `/v1/models` endpoint. Runnable counterpart at [`examples/catalogue.rs`](./examples/catalogue.rs).

```rust
use llmkit::{providers, Capability, Provider, ProviderName};

// 1. Live list across configured providers.
let live = c.models().list().await;                    // LiveResult — fan-out
let chat = c.models().with_capability(Capability::ChatCompletion).list().await;
let fresh = c.models().fresh().list().await;           // skip the cache, refill it

// 2. Providers namespace.
c.providers().list();      // configured (credentials + /v1/models endpoint)
providers::list();         // every provider the SDK ships with (static, keyless)

// 3. Scoped to one provider.
let p = Provider::new(ProviderName::Anthropic, "sk-...");
let info = c.models().provider(p.clone()).get("claude-opus-4-7").await?;
let scoped = c.models().provider(p.clone()).list().await?;
let raw = c.models().provider(p).raw().list().await?; // ModelInfo.raw populated
```

`list().await` calls every configured provider's `/v1/models` and aggregates results into `LiveResult.models` + a per-provider `LiveResult.errors` map (partial success is the normal case). Each client keeps every provider's list in memory for one hour, so a repeat `list()` or a `provider(p).get(id)` for a listed id makes no HTTP call. A failed call is not kept. `fresh()` makes the call again and refills the cache. `provider(p).raw().list()` opts into populating `ModelInfo.raw` with the provider-native record — useful when you need fields the universal `ModelInfo` does not carry (Anthropic's capability matrix, Google's `supportedGenerationMethods`, etc.).

### Known models

`llmkit::providers::known_models(name)` returns the models this SDK version states facts for, as a `Vec<ModelInfo>` sorted by id. It needs no client, no API key and no network.

<!-- llmkit:include rust/examples/catalogue.rs#known-models -->
```rust
for m in llmkit::providers::known_models(ProviderName::Google) {
    if let Some(s) = &m.speech {
        println!(
            "{} {} {:?} {:?}",
            m.id, m.display_name, s.max_speakers, s.rejects
        );
    }
}
```

Each model carries its capabilities, its label as the display name, and the hints `image`, `video`, `speech` and `music`. `speech.rejects` names the request options the SDK rejects before send for that model, such as `"style"`. Live fields (`description`, `context_window`, `raw`) are empty, and the provider carries no API key. The list is not proof that the provider serves a model; use `c.models().provider(p).list()` for that. `m.to_json()` writes the JSON form the Go, TypeScript and Rust SDKs share.

## Options

Across every `*Text` / `*Agent` builder:

| Concept          | Method                 |
| ---------------- | ---------------------- |
| System prompt    | `.system(s)`           |
| Model override   | `.model(name)`         |
| Sampling         | `.temperature(t)`      |
| Token cap        | `.max_tokens(n)`       |
| Caching          | `.caching()`           |
| Middleware hooks | `.add_middleware(fns)` |
| Reasoning effort | `.reasoning_effort(l)` |
| Thinking budget  | `.thinking_budget(n)`  |

`*Text` adds `.history(msgs)` and `.schema(json)`; `*Agent` adds `.add_tool(t)` and `.max_tool_iterations(n)` and carries conversation history implicitly across `.prompt(...)` calls.

A `Message` is a role plus an ordered list of parts. A user turn takes text, image and file parts; an assistant turn takes text and tool call parts; a tool turn takes tool result parts. Any turn can carry an image:

```rust
use llmkit::{Message, Part};

let resp = c
    .text()
    .history(vec![
        Message {
            role: "user".into(),
            parts: vec![
                Part::text("What is in this image?"),
                Part::image("image/png", png),
            ],
            provider_turn: None,
        },
        Message::new("assistant", "A single white pixel."),
    ])
    .prompt("What color is that pixel?")
    .await?;
```

A tool call part's `input` is the argument JSON text the provider sent (`Option<String>`). The request and `encode_response` send that text back as it is.

Sampling hyperparameters (`.top_p`, `.top_k`, `.seed`, `.frequency_penalty`, `.presence_penalty`, `.stop_sequences`) are validated per provider; unsupported options return `Error::Validation` rather than silently dropping.

The Image builder has a narrower set: `.model`, `.aspect_ratio`, `.image_size`, `.include_text`, `.text`, `.image`, `.middleware`. Upload: `.path`, `.bytes`, `.filename`, `.mime_type`, `.middleware`.

## Self-hosted endpoints

```rust
use llmkit::builders::openai;

let c = openai("anything").base_url("http://localhost:8080/v1");
```

Works for any OpenAI-compatible server (vLLM, LM Studio, Ollama, corporate gateways).

## WebAssembly

The crate builds for `wasm32-unknown-unknown` and runs in a browser, a Web Worker or Node. Leave out tokio there, and start calls with `wasm_bindgen_futures::spawn_local`. The browser can call a provider directly only when `llmkit::providers::info(name).browser_callable` is `true`; send other providers through your own proxy with `.base_url(...)`.

Differences from native: futures are not `Send`, and reading files or environment variables returns an error. `stream` and the client timeout behave as on native. The guide covers setup, API keys and proxies: [Use llmkit in WebAssembly](https://llmkit.aktagon.com/guides/how-to/use-in-webassembly/).

## Custom headers

Attach a custom HTTP header to every request — for example an authenticated gateway that needs its own auth header alongside the provider key. `add_header` is chainable and calls accumulate.

```rust
use llmkit::builders::anthropic;

let c = anthropic(&api_key)
    .base_url("https://gateway.example.com/anthropic")
    .add_header("cf-aig-authorization", format!("Bearer {gateway_token}"));
```

The custom header is sent in addition to the provider's auth header; it cannot override the provider auth header or the required version header.

## Middleware

Register pre/post hooks around LLM requests, tool calls, image generation, cache creation, uploads, and batch submits. Pre-phase middleware can veto by returning `Some(error)`; post-phase return values are discarded.

```rust
use std::sync::Arc;
use llmkit::builders::anthropic;
use llmkit::middleware::{Event, MiddlewareFn, MiddlewareOp, MiddlewarePhase};

// Observation: log token usage after every LLM request.
let log_usage: MiddlewareFn = Arc::new(|e: &Event| {
    if e.op == MiddlewareOp::LlmRequest && e.phase == MiddlewarePhase::Post {
        if let Some(u) = &e.usage {
            let ms = e.duration.map(|d| d.as_millis()).unwrap_or(0);
            println!(
                "{}/{}: {} in, {} out, {ms} ms",
                e.provider, e.model, u.input, u.output,
            );
        }
    }
    None
});

// Veto: abort if a daily budget is exceeded (pre-phase).
let limit = 5.00_f64;
let spent = Arc::new(std::sync::Mutex::new(0.0_f64));
let spent_for_gate = Arc::clone(&spent);
let budget_gate: MiddlewareFn = Arc::new(move |e: &Event| {
    if e.op == MiddlewareOp::LlmRequest
        && e.phase == MiddlewarePhase::Pre
        && *spent_for_gate.lock().unwrap() >= limit
    {
        let msg = format!("daily budget ${:.2} exceeded", limit);
        return Some(Box::<dyn std::error::Error + Send + Sync>::from(msg));
    }
    None
});

let c = anthropic("…");
let resp = c
    .text()
    .add_middleware(vec![budget_gate, log_usage])
    .prompt("…")
    .await?;
```

A pre-phase veto surfaces as `llmkit::Error::MiddlewareVeto(String)` carrying the formatted cause, so callers can discriminate it from transport or provider errors via `match err { Error::MiddlewareVeto(msg) => … }`. Middlewares fire in registration order; the first `Some(_)` pre-phase return aborts.

Wired at six sites: `Text.prompt` / `Agent::chat` LLM call (`op=LlmRequest`), `Agent` tool execution (`op=ToolCall`), `Image.generate` (`op=ImageGeneration`), `Upload.run` (`op=Upload`), `Text.batch` (`op=BatchSubmit`), Google resource caching pre-flight (`op=CacheCreate`).

## Telemetry

Opt-in OpenTelemetry. Attach a `Telemetry` and every call — success and rejection alike — produces one OTEL GenAI span (operation, provider, model, token usage, and `error.type` on failure) as standards-compliant OTLP/JSON bytes. llmkit builds the span; you decide where the bytes go. Off unless attached.

```rust
use std::collections::HashMap;
use std::sync::Arc;
use llmkit::builders::openai;
use llmkit::{http_export, Telemetry};

// Batteries: POST every span to an OTLP collector.
let client = openai(&key).add_telemetry(Telemetry {
    export: http_export("https://collector:4318", HashMap::new()),
    capture_content: false,
});

// Or bring your own transport — hand the bytes to your OTEL SDK:
client.add_telemetry(Telemetry {
    export: Arc::new(|b| batch_processor.enqueue(b)),
    capture_content: false,
});

let resp = client.text().prompt("Hello").await?;
```

`http_export` is a synchronous, fail-open POST — convenient for low volume; for high volume hand your own callback into your OTEL SDK's batch processor. The same OTLP span shape is emitted byte-for-byte across all seven SDKs. Because `export` is a required field, an enabled-but-no-sink `Telemetry` cannot be constructed.

## Wire-format stability

`*Agent` history persists across process boundaries through two paired
functions:

```rust
let data = bot.save()?;                                  // String
// ...later, fresh process...
let bot = c.agent().system("...").tool(t).load(&data)?;
// returns Err(WireError::UnsupportedVersion { .. }) on mismatch
```

Or the free-function form for admin tooling:

```rust
use llmkit::{save_history, load_history};

let data = save_history(&msgs)?;
let msgs = load_history(&data)?;
```

The output is a JSON document with a `_v` integer envelope plus a
`messages` array. Each message is a role plus its parts, and image
bytes are inline base64. The version is tracked through
`WIRE_SCHEMA_VERSION`, currently 2. New optional fields may arrive
under one version and still load on older readers. A renamed, removed,
or retyped field requires a `_v` bump. `load_history` rejects a version
1 document with `WireError::UnsupportedVersion`. There is no migrator,
so rebuild such a history from your own records.

`save_history` / `load_history` are the ONLY guaranteed-stable
serialization path. `Message` does not implement `serde::Serialize`
today, so direct `serde_json::to_string` will not compile on a
`Message` value; even if that changes, the bytes would still lack the
`_v` envelope and `load_history` would reject them with
`WireError::MissingVersion`. Use the contract path for
anything that crosses a process boundary or a release.

## Mirror

This repo is a read-only mirror. File issues here; send code patches to `christian@aktagon.com`.

## License

MIT
