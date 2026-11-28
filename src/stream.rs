use std::collections::VecDeque;

use crate::error::Error;
use crate::options::SendOptions;
use crate::providers::generated::providers::provider_config;
use crate::request::send_headers;
use crate::sse::reader::{open_stream, Reader};
use crate::structs::{Request, Response};
use crate::types::Provider;

/// A streaming chat reply, returned by `Text::stream`. Pull each text delta
/// with [`TextStream::next`], then read the final [`Response`] with
/// [`TextStream::response`].
///
/// ```no_run
/// # async fn run() -> Result<(), llmkit::Error> {
/// let mut stream = llmkit::builders::openai("sk-...")
///     .text()
///     .model("gpt-4o-mini")
///     .stream("Tell me a joke");
/// while let Some(delta) = stream.next().await {
///     print!("{}", delta?);
/// }
/// let usage = &stream.response().expect("the reply ended").usage;
/// # Ok(()) }
/// ```
///
/// The request is sent on the first `next()`, and never sent again: if that
/// call is dropped before it returns, the stream ends. Each `next()` waits
/// at most the client timeout for the provider's next bytes. An error is the
/// last item: the following `next()` returns `None`. Dropping the stream
/// cancels the request, also in the middle of a reply.
///
/// The stream is `Send` on native targets. On wasm32 it holds JavaScript
/// values, which are never `Send`.
#[must_use = "a TextStream sends nothing until `next().await` is called"]
pub struct TextStream {
    state: State,
    /// Deltas read from the last chunk and not yet returned.
    deltas: VecDeque<String>,
    /// The reply's `Response`, held until the last delta is returned.
    finished: Option<Response>,
    response: Option<Response>,
}

enum State {
    Unsent(Box<Unsent>),
    Reading(Box<Reader>),
    Failed(Error),
    Ended,
}

struct Unsent {
    provider: Provider,
    request: Request,
    protocol: String,
    options: SendOptions,
}

impl TextStream {
    pub(crate) fn new(
        provider: Provider,
        request: Request,
        protocol: String,
        options: Result<SendOptions, Error>,
    ) -> Self {
        let state = match options {
            Ok(options) => State::Unsent(Box::new(Unsent {
                provider,
                request,
                protocol,
                options,
            })),
            // A setup error is the stream's only item, as in Go.
            Err(error) => State::Failed(error),
        };
        TextStream {
            state,
            deltas: VecDeque::new(),
            finished: None,
            response: None,
        }
    }

    /// The next text delta, or `None` when the reply has ended.
    ///
    /// The first call sends the request. An error ends the stream: the call
    /// after it returns `None`, and [`TextStream::response`] stays `None`.
    pub async fn next(&mut self) -> Option<Result<String, Error>> {
        loop {
            if let Some(delta) = self.deltas.pop_front() {
                return Some(Ok(delta));
            }
            if let Some(response) = self.finished.take() {
                self.state = State::Ended;
                self.response = Some(response);
                return None;
            }
            match &mut self.state {
                State::Ended => return None,
                State::Failed(_) => {
                    let State::Failed(error) = std::mem::replace(&mut self.state, State::Ended)
                    else {
                        unreachable!()
                    };
                    return Some(Err(error));
                }
                State::Unsent(_) => {
                    // The state is `Ended` while the request is in flight. A
                    // first `next()` dropped before it returns therefore ends
                    // the stream; a resend could bill the call twice.
                    let State::Unsent(unsent) = std::mem::replace(&mut self.state, State::Ended)
                    else {
                        unreachable!()
                    };
                    match open(&unsent).await {
                        Ok(reader) => self.state = State::Reading(Box::new(reader)),
                        Err(error) => return Some(Err(error)),
                    }
                }
                State::Reading(reader) => match reader.read(&mut self.deltas).await {
                    Ok(false) => {}
                    Ok(true) => {
                        let State::Reading(reader) =
                            std::mem::replace(&mut self.state, State::Ended)
                        else {
                            unreachable!()
                        };
                        match reader.into_response() {
                            Ok(response) => self.finished = Some(response),
                            Err(error) => {
                                self.deltas.clear();
                                return Some(Err(error));
                            }
                        }
                    }
                    Err(error) => {
                        // Dropping the reader drops the body, which aborts
                        // the fetch on wasm32 and closes the connection
                        // natively.
                        self.state = State::Ended;
                        self.deltas.clear();
                        return Some(Err(error));
                    }
                },
            }
        }
    }

    /// The final `Response`: the whole text, usage, finish reason, id and
    /// model. `None` until [`TextStream::next`] has returned `None`, and
    /// `None` for good after an error.
    pub fn response(&self) -> Option<&Response> {
        self.response.as_ref()
    }
}

impl std::fmt::Debug for TextStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let state = match self.state {
            State::Unsent(_) => "unsent",
            State::Reading(_) => "reading",
            State::Failed(_) => "failed",
            State::Ended => "ended",
        };
        f.debug_struct("TextStream")
            .field("state", &state)
            .field("response", &self.response)
            .finish_non_exhaustive()
    }
}

/// Validates the call, encodes the request and opens the stream.
async fn open(unsent: &Unsent) -> Result<Reader, Error> {
    let Unsent {
        provider,
        request,
        protocol,
        options,
    } = unsent;
    crate::request::validate_provider(provider)?;
    // ADR-055: a non-default protocol (Responses) overrides the endpoint and
    // wire shape, and the wire shape selects the stream facts (HANDOFF-087).
    let base_config = provider_config(provider.name);
    let config = crate::request::resolve_chat_protocol(base_config, protocol)?;
    let crate::request::ChatRequest {
        request,
        body,
        headers: content,
    } = crate::request::encode_chat(provider, &config, request)?;
    let headers = send_headers(provider, &config, &content);
    open_stream(provider, &config, &request.model, body, &headers, options).await
}
