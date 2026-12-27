use thiserror::Error;

/// Library-wide error type. Marked `#[non_exhaustive]` so new variants
/// can be added in 1.0.x without a SemVer break — match arms in
/// downstream code MUST include `_ =>` to handle future additions.
///
/// `Debug` is written by hand (below) so that `{:?}` leaves out the `body` of
/// [`Error::Api`]. Every other variant prints as `#[derive(Debug)]` prints it.
#[derive(Error)]
#[non_exhaustive]
pub enum Error {
    /// Returned when a request, option, or builder field fails
    /// pre-flight validation. `field` names the field: a builder or
    /// `Request` field, or a field of a decoded request body such as
    /// `messages[1].tool_calls` (`decode_request`).
    #[error("validation: {field} - {message}")]
    Validation { field: String, message: String },
    #[error("unsupported: {0}")]
    Unsupported(String),
    /// The URL is stripped before storage (`reqwest::Error::without_url`) —
    /// a request URL can carry a secret (a caller's base URL), and `reqwest::Error`'s `Display` embeds
    /// the full URL. Every `?`-propagated transport error in `http.rs`
    /// goes through this `From` impl (below), not `#[from]`, precisely so
    /// the redaction can't be bypassed at a call site.
    ///
    /// A redirect that reqwest's redirect policy refused prints the policy's
    /// reason after reqwest's own text. The client llmkit builds refuses a
    /// redirect to another origin, and its reason names the redirect status
    /// and the target's origin, never the target's path or query
    /// (`reqwest::Error::is_redirect` is true for it).
    #[error("http: {}", http_error_text(.0))]
    Http(reqwest::Error),
    /// The provider sent nothing for the client timeout (`Client::timeout`).
    /// No response headers came, or no next body chunk (BUG-062, BUG-113).
    /// Native builds and wasm32 (browsers, Cloudflare Workers) both return
    /// it, and the request is cancelled. A timeout from the operating system,
    /// such as a TCP connect the kernel gave up on, is [`Error::Http`].
    #[error("timeout: the provider sent nothing for the client timeout")]
    Timeout,
    #[error("json: {0}")]
    Json(#[from] serde_json::Error),
    /// The provider answered with an error status.
    ///
    /// `provider` is the provider's name in lower case, such as `"openai"`.
    ///
    /// `message` is the provider's message text. It is `HTTP <status>`, for
    /// example `HTTP 502`, when no message can be read from the reply; it is
    /// never the reply body.
    ///
    /// `body` is the reply body as received, and empty when the error has no
    /// reply body behind it. A body can repeat parts of the request, such as
    /// a rejected prompt, so `Display` and `Debug` both leave it out. Take
    /// care when you log it yourself.
    ///
    /// `error_type` is the provider's error type, such as OpenAI's
    /// `"invalid_request_error"`, Anthropic's `"rate_limit_error"` or
    /// Google's `"INVALID_ARGUMENT"`. It is `None` when the reply carries
    /// none.
    ///
    /// `reason` is the provider's machine-readable error code, read at the
    /// error reason path the provider declares, such as Google's
    /// `error.details[0].reason` (`"API_KEY_INVALID"` for a rejected key).
    /// It is `None` when the provider declares no such path or the reply
    /// carries no reason. Branch on `error_type` and `reason`, never on
    /// `message` text.
    ///
    /// `hint` names the stated catalogue facts a rejected request for a
    /// listed model contradicts, for example `"catalogue:
    /// heygen/heygen-video-1 lists no last frame"`. It is set only on a 400
    /// or 422 reply, and `Display` then appends `"; "` and the hint.
    ///
    /// `retryable` is true when the same request may succeed if sent again.
    /// When the provider says so in a reply header (Anthropic's
    /// `x-should-retry: true` or `false`), that value is the answer.
    /// Otherwise it is true for a 429 or 5xx status. For a stream error event
    /// it is true when the provider lists the event's code as retryable
    /// (OpenAI Responses `server_error` and `rate_limit_exceeded`). A failure
    /// reported inside a streamed reply has `status_code` 200.
    ///
    /// `retry_after` is how long the provider asks you to wait before a
    /// retry, read from the reply's `retry-after-ms` or `retry-after` header.
    /// `None` means the provider named no wait, and
    /// `Some(Duration::ZERO)` means it said to retry now. The SDK does not
    /// retry by itself:
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use llmkit::Error;
    /// # let err = Error::api("anthropic", 429, "rate limited");
    /// if let Error::Api { retryable: true, retry_after, .. } = &err {
    ///     let wait = retry_after.unwrap_or(Duration::from_secs(2));
    ///     # let _ = wait;
    /// }
    /// ```
    ///
    /// `step` names the request the error answers when the call can send
    /// more than one kind of request: a video, transcription or batch job, or
    /// a file upload. `wait_video`, for example, sends a status check, then
    /// for some providers a file lookup, a download and a delete. It is `None`
    /// for every other call, such as a chat prompt. `Display` and `Debug` do
    /// not print it. [`CallStep`](crate::CallStep) is `#[non_exhaustive]`: a
    /// later minor version may add values. The set of steps one call can
    /// return is not fixed, because a provider can gain or lose a request.
    ///
    /// ```
    /// # use llmkit::{CallStep, Error};
    /// # let result: Result<(), Error> =
    /// #     Err(Error::api("openrouter", 404, "not found").step(CallStep::Download));
    /// match result {
    ///     Err(Error::Api { status_code: 404, step: Some(CallStep::Poll), .. }) => { /* the job is gone */ }
    ///     Err(Error::Api { status_code: 404, step: Some(CallStep::Download), .. }) => { /* check the status again */ }
    ///     Err(Error::Api { status_code: 404, .. }) => { /* a step this code does not know */ }
    ///     _ => {}
    /// }
    /// ```
    ///
    /// The variant is `#[non_exhaustive]`: match it with `..`. Build it
    /// with [`Error::api`], then set the other fields with [`Error::body`],
    /// [`Error::error_type`], [`Error::reason`], [`Error::hint`],
    /// [`Error::retryable`], [`Error::retry_after`] and [`Error::step`].
    #[error("{}", api_error_text(provider, message, *status_code, hint.as_deref()))]
    #[non_exhaustive]
    Api {
        provider: String,
        status_code: u16,
        message: String,
        body: String,
        error_type: Option<String>,
        reason: Option<String>,
        hint: Option<String>,
        retryable: bool,
        retry_after: Option<std::time::Duration>,
        step: Option<crate::CallStep>,
    },
    #[error("middleware veto: {0}")]
    MiddlewareVeto(String),
    /// The blocking `wait`/`wait_batch`/`wait_video` deadline backstop fired
    /// before the job reached a terminal state (ADR-062 OQ-1 / ADR-063
    /// POLL-008). Reachable ONLY from the blocking `wait` path — a single
    /// `poll` is one round-trip and never times out. A provider-reported
    /// failure is NOT this variant: `wait_video` returns
    /// [`Error::JobFailed`], and `wait_batch`/`wait_transcription` return
    /// `Error::Unsupported("<noun> failed: <msg>")`. Branch on this to
    /// persist the handle and poll it later, or raise the deadline.
    #[error("poll: deadline exceeded for {provider} job {id}; the job may still be running — poll the handle across requests, or raise the deadline")]
    PollTimeout { provider: String, id: String },
    /// The provider ended a video generation job with a failure (BUG-103).
    /// Only `wait_video` returns it, because video has no public `poll` to
    /// carry the cause (ADR-063 Amendment 1). Batch and transcription keep
    /// their failure detail on `poll`'s `JobStatus::cause`. The job is over:
    /// waiting on it again returns the same failure.
    ///
    /// - `job` is `"video generation"`.
    /// - `status` is the provider's raw terminal status, such as `"failed"`,
    ///   `"expired"`, `"FAILED"` or PixVerse's `"8"`. A Vertex Veo operation that
    ///   ends with an `error` object has the status `"error"`.
    /// - `message` is the provider's error message. It is empty for a shape
    ///   that sends only a status (Qwen, Together, Zhipu, PixVerse, MiniMax),
    ///   and for Grok when it sends none. Vidu, Vertex Veo and Bedrock
    ///   use `"operation failed"` when the provider sends no message.
    ///
    /// A failed status check is NOT this variant: it is [`Error::Api`] with
    /// the HTTP status code, and the job may still be running.
    #[error("{}", job_failed_text(job, status, message))]
    JobFailed {
        job: &'static str,
        provider: String,
        id: String,
        status: String,
        message: String,
    },
    /// The provider's reply parsed but lacks a field llmkit needs to build
    /// the result (BUG-103), such as a finished video operation that carries
    /// no video. Unlike [`Error::JobFailed`], the provider reported success.
    #[error("decoding: {0}")]
    Decoding(String),
    /// `wait_video` has the finished video but could not delete the
    /// provider's stored job (HANDOFF-109). Only providers that store the job
    /// get the delete (Gemini Omni), and only when the handle's `keep_stored`
    /// is false. `std::error::Error::source` returns the delete's error.
    ///
    /// - `id` is the stored job's id, the handle's `id`.
    /// - `video` is the finished video `wait_video` received before the
    ///   delete failed, so the caller still has it.
    /// - `source` is the delete call's error: [`Error::Api`] for a non-2xx
    ///   reply, [`Error::Timeout`] when the client timeout fired, and
    ///   [`Error::Http`] for another transport failure.
    #[error("video delete: stored job {id} was not deleted: {source}")]
    VideoDelete {
        id: String,
        video: Box<crate::structs::VideoResponse>,
        source: Box<Error>,
    },
    /// A streamed reply could not be read to its end. A failure the provider
    /// reports inside the stream is [`Error::Api`] with `status_code` 200,
    /// not this variant. `kind` says what went wrong; `message` describes it
    /// for a person.
    #[error("stream {}: {message}", kind.as_str())]
    Stream {
        kind: StreamErrorKind,
        message: String,
    },
}

/// Why a streamed reply could not be read ([`Error::Stream`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
#[non_exhaustive]
pub enum StreamErrorKind {
    /// A limit was passed: 16 MiB received with no complete event, or a
    /// rebuilt turn of more than 16 MiB.
    TooLarge,
    /// The reply ended before the done signal its provider sends, such as
    /// Chat Completions' `data: [DONE]` and the blank line after it.
    Incomplete,
    /// The stream contradicted itself: a field that is sent once arrived with
    /// two different values, or text arrived as something other than a
    /// string.
    Malformed,
}

impl StreamErrorKind {
    /// The kind as `"too_large"`, `"incomplete"` or `"malformed"`.
    pub fn as_str(self) -> &'static str {
        match self {
            StreamErrorKind::TooLarge => "too_large",
            StreamErrorKind::Incomplete => "incomplete",
            StreamErrorKind::Malformed => "malformed",
        }
    }
}

impl Error {
    pub(crate) fn stream(kind: StreamErrorKind, message: impl Into<String>) -> Error {
        Error::Stream {
            kind,
            message: message.into(),
        }
    }
}

/// Prints what `#[derive(Debug)]` prints, except that [`Error::Api`] leaves
/// out `body` and `step` and ends with `..` in their place (ADR-113 ERR-007,
/// Amendment 1). The match
/// has no catch-all arm, so a new variant does not compile until it is added
/// here.
impl std::fmt::Debug for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Validation { field, message } => f
                .debug_struct("Validation")
                .field("field", field)
                .field("message", message)
                .finish(),
            Error::Unsupported(text) => f.debug_tuple("Unsupported").field(text).finish(),
            Error::Http(cause) => f.debug_tuple("Http").field(cause).finish(),
            Error::Timeout => f.write_str("Timeout"),
            Error::Json(cause) => f.debug_tuple("Json").field(cause).finish(),
            Error::Api {
                provider,
                status_code,
                message,
                body: _,
                error_type,
                reason,
                hint,
                retryable,
                retry_after,
                step: _,
            } => f
                .debug_struct("Api")
                .field("provider", provider)
                .field("status_code", status_code)
                .field("message", message)
                .field("error_type", error_type)
                .field("reason", reason)
                .field("hint", hint)
                .field("retryable", retryable)
                .field("retry_after", retry_after)
                .finish_non_exhaustive(),
            Error::MiddlewareVeto(text) => f.debug_tuple("MiddlewareVeto").field(text).finish(),
            Error::PollTimeout { provider, id } => f
                .debug_struct("PollTimeout")
                .field("provider", provider)
                .field("id", id)
                .finish(),
            Error::JobFailed {
                job,
                provider,
                id,
                status,
                message,
            } => f
                .debug_struct("JobFailed")
                .field("job", job)
                .field("provider", provider)
                .field("id", id)
                .field("status", status)
                .field("message", message)
                .finish(),
            Error::Decoding(text) => f.debug_tuple("Decoding").field(text).finish(),
            Error::VideoDelete { id, video, source } => f
                .debug_struct("VideoDelete")
                .field("id", id)
                .field("video", video)
                .field("source", source)
                .finish(),
            Error::Stream { kind, message } => f
                .debug_struct("Stream")
                .field("kind", kind)
                .field("message", message)
                .finish(),
        }
    }
}

impl Error {
    /// Builds an [`Error::Api`] with an empty `body`, no `error_type`, no
    /// `reason`, no `hint`, no `retry_after` and no `step`, retryable for a 429 or 5xx
    /// status, for example to test how an app handles a provider error:
    ///
    /// ```
    /// # use std::time::Duration;
    /// # use llmkit::Error;
    /// let err = Error::api("anthropic", 429, "rate limited")
    ///     .error_type("rate_limit_error")
    ///     .retry_after(Duration::from_secs(3));
    /// # let _ = err;
    /// ```
    pub fn api(provider: impl Into<String>, status_code: u16, message: impl Into<String>) -> Error {
        Error::Api {
            provider: provider.into(),
            status_code,
            message: message.into(),
            body: String::new(),
            error_type: None,
            reason: None,
            hint: None,
            retryable: retryable_status(status_code),
            retry_after: None,
            step: None,
        }
    }

    /// Sets the `body` of an [`Error::Api`]: the provider's reply body as
    /// received. `Display` and `Debug` do not print it. On any other variant
    /// it returns the error unchanged.
    pub fn body(mut self, b: impl Into<String>) -> Error {
        if let Error::Api { body, .. } = &mut self {
            *body = b.into();
        }
        self
    }

    /// Sets the `error_type` of an [`Error::Api`]. On any other variant it
    /// returns the error unchanged.
    pub fn error_type(mut self, t: impl Into<String>) -> Error {
        if let Error::Api { error_type, .. } = &mut self {
            *error_type = Some(t.into());
        }
        self
    }

    /// Sets the `retry_after` of an [`Error::Api`]: the wait the provider
    /// asked for. On any other variant it returns the error unchanged.
    pub fn retry_after(mut self, wait: std::time::Duration) -> Error {
        if let Error::Api { retry_after, .. } = &mut self {
            *retry_after = Some(wait);
        }
        self
    }

    /// Sets the `retryable` flag of an [`Error::Api`]. On any other variant
    /// it returns the error unchanged.
    pub fn retryable(mut self, r: bool) -> Error {
        if let Error::Api { retryable, .. } = &mut self {
            *retryable = r;
        }
        self
    }

    /// Sets the `reason` of an [`Error::Api`]. On any other variant it
    /// returns the error unchanged.
    pub fn reason(mut self, r: impl Into<String>) -> Error {
        if let Error::Api { reason, .. } = &mut self {
            *reason = Some(r.into());
        }
        self
    }

    /// Sets the `step` of an [`Error::Api`]: the request the error answers.
    /// On any other variant it returns the error unchanged.
    pub fn step(mut self, s: crate::CallStep) -> Error {
        if let Error::Api { step, .. } = &mut self {
            *step = Some(s);
        }
        self
    }

    /// Sets the `hint` of an [`Error::Api`], which `Display` appends after
    /// `"; "`. On any other variant it returns the error unchanged.
    pub fn hint(mut self, h: impl Into<String>) -> Error {
        if let Error::Api { hint, .. } = &mut self {
            *hint = Some(h.into());
        }
        self
    }
}

/// Whether an error status may succeed on a second send: 429 or 5xx, the rule
/// the Go and TS SDKs apply to `Retryable` when the provider's reply does not
/// say (`crate::api_error`).
pub(crate) fn retryable_status(status_code: u16) -> bool {
    status_code == 429 || status_code >= 500
}

/// Renders `Error::Api` as `"<provider>: <message> (<status>)"`, then
/// `"; <hint>"` when a hint is set.
fn api_error_text(provider: &str, message: &str, status_code: u16, hint: Option<&str>) -> String {
    match hint {
        Some(hint) => format!("{provider}: {message} ({status_code}); {hint}"),
        None => format!("{provider}: {message} ({status_code})"),
    }
}

/// Renders `Error::JobFailed` as `"<job> failed: <detail>"`, where the detail
/// is the message, else the raw status. Unlike the `Error::Unsupported` text
/// `wait_video` returned before BUG-103, it has no `"unsupported: "` prefix,
/// and a status-only failure reads `"video generation failed: <status>"`.
fn job_failed_text(job: &str, status: &str, message: &str) -> String {
    let detail = if message.is_empty() { status } else { message };
    if detail.is_empty() {
        format!("{job} failed")
    } else {
        format!("{job} failed: {detail}")
    }
}

/// The text of a transport error. reqwest prints only the kind of failure.
/// For a refused redirect the reason is the redirect policy's own error, the
/// source of the reqwest error, so it is appended. No other kind gets its
/// source appended: a source from the network stack is not llmkit's text.
fn http_error_text(e: &reqwest::Error) -> String {
    match std::error::Error::source(e) {
        Some(reason) if e.is_redirect() => format!("{e}: {reason}"),
        _ => e.to_string(),
    }
}

impl From<reqwest::Error> for Error {
    fn from(e: reqwest::Error) -> Self {
        if is_client_timeout(&e) {
            return Error::Timeout;
        }
        Error::Http(e.without_url())
    }
}

/// True when reqwest's own timer fired: the client timeout. reqwest's
/// `is_timeout` is also true for an operating-system timeout. That one
/// carries an `io::Error` of kind `TimedOut` in its source chain, and stays
/// `Error::Http`.
fn is_client_timeout(e: &reqwest::Error) -> bool {
    if !e.is_timeout() {
        return false;
    }
    let mut source = std::error::Error::source(e);
    while let Some(err) = source {
        if let Some(io) = err.downcast_ref::<std::io::Error>() {
            if io.kind() == std::io::ErrorKind::TimedOut {
                return false;
            }
        }
        source = err.source();
    }
    true
}

impl From<crate::middleware::MiddlewareVeto> for Error {
    fn from(value: crate::middleware::MiddlewareVeto) -> Self {
        Error::MiddlewareVeto(value.to_string())
    }
}



















































