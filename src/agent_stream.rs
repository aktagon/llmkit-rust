//! `Agent::stream`: the agent loop with each turn's request streamed
//! (ADR-111 AGS-001, AGS-002).

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::Poll;

use crate::error::Error;
use crate::structs::{Response, ToolCall, ToolResult};
use crate::types::Usage;

/// One event of a streaming agent run, in the order the run makes them.
///
/// For each turn: a [`AgentEvent::TextDelta`] for each piece of reply text
/// as it arrives; then, once the turn's reply has ended, for each tool call
/// in order a [`AgentEvent::ToolCall`] before the tool runs and a
/// [`AgentEvent::ToolResult`] after it; then [`AgentEvent::TurnEnd`] with
/// that turn's usage.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum AgentEvent {
    /// A piece of the model's reply text.
    TextDelta(String),
    /// A tool call the model asked for. The tool runs after this event.
    ToolCall(ToolCall),
    /// What a tool returned.
    ToolResult(ToolResult),
    /// A turn ended; its usage, not the run's total.
    TurnEnd(Usage),
}

/// Where a running stream puts its events. The run waits after each event
/// until the caller has taken it.
#[derive(Default)]
pub(crate) struct EventSink {
    queue: Mutex<VecDeque<AgentEvent>>,
}

impl EventSink {
    fn queue(&self) -> MutexGuard<'_, VecDeque<AgentEvent>> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Queues `event` and returns once the caller has taken it. The future
    /// is pending only while the queue holds an event, and
    /// [`AgentStream::next`] polls the run again after it takes one, so no
    /// waker is needed.
    pub(crate) async fn emit(&self, event: AgentEvent) {
        self.queue().push_back(event);
        std::future::poll_fn(|_| {
            if self.queue().is_empty() {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await
    }
}

#[cfg(not(target_arch = "wasm32"))]
type RunFuture = Pin<Box<dyn Future<Output = Result<Response, Error>> + Send>>;
#[cfg(target_arch = "wasm32")]
type RunFuture = Pin<Box<dyn Future<Output = Result<Response, Error>>>>;

/// A streaming agent run, returned by `Agent::stream`. Pull each
/// [`AgentEvent`] with [`AgentStream::next`], then read the final
/// [`Response`] with [`AgentStream::response`].
///
/// ```no_run
/// # async fn run() -> Result<(), llmkit::Error> {
/// use llmkit::AgentEvent;
/// let mut bot = llmkit::builders::openrouter("sk-or-...")
///     .agent()
///     .model("openai/gpt-5-mini");
/// let mut s = bot.stream("Weather in Paris?");
/// while let Some(ev) = s.next().await {
///     match ev? {
///         AgentEvent::TextDelta(t) => print!("{t}"),
///         AgentEvent::ToolCall(c) => println!("call {}", c.name),
///         _ => {}
///     }
/// }
/// let usage = &s.response().expect("the run ended").usage;
/// # Ok(()) }
/// ```
///
/// The run starts on the first `next()`, and goes no further than the
/// caller reads: a tool runs only after its `ToolCall` event was taken. The
/// response is the one `prompt` would return, with the usage of every turn
/// added up.
///
/// To stop, drop the stream. The run cannot see that the caller stopped
/// reading until the stream is dropped, so read `unsaved_turns` after the
/// drop. The run's turns join the agent's history just before the last
/// `TurnEnd` event, so a caller that has taken that event finds the history
/// saved. An error is the last item, and leaves the history as it was; so
/// does dropping the stream before the last `TurnEnd`. Either way the run's
/// complete turns are kept for `unsaved_turns`: a model turn is complete when
/// every tool call in it has a result, and a turn that is not complete, or
/// was only partly streamed, is left out with the results it has. A tool
/// that already ran is not undone, so a retry runs it again.
///
/// Only Chat Completions providers stream an agent run; any other provider
/// returns a validation error naming its wire shape.
///
/// The stream is `Send` on native targets. On wasm32 it holds JavaScript
/// values, which are never `Send`.
#[must_use = "an AgentStream sends nothing until `next().await` is called"]
pub struct AgentStream {
    run: Option<RunFuture>,
    sink: Arc<EventSink>,
    /// The run's outcome, held until every queued event was returned.
    outcome: Option<Result<Response, Error>>,
    response: Option<Response>,
}

impl AgentStream {
    /// A stream that runs `start(sink)`, which emits its events into `sink`.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn new<F, Fut>(start: F) -> Self
    where
        F: FnOnce(Arc<EventSink>) -> Fut,
        Fut: Future<Output = Result<Response, Error>> + Send + 'static,
    {
        let sink = Arc::new(EventSink::default());
        AgentStream::with(Box::pin(start(sink.clone())), sink)
    }

    /// A stream that runs `start(sink)`, which emits its events into `sink`.
    #[cfg(target_arch = "wasm32")]
    pub(crate) fn new<F, Fut>(start: F) -> Self
    where
        F: FnOnce(Arc<EventSink>) -> Fut,
        Fut: Future<Output = Result<Response, Error>> + 'static,
    {
        let sink = Arc::new(EventSink::default());
        AgentStream::with(Box::pin(start(sink.clone())), sink)
    }

    fn with(run: RunFuture, sink: Arc<EventSink>) -> Self {
        AgentStream {
            run: Some(run),
            sink,
            outcome: None,
            response: None,
        }
    }

    /// A stream whose only item is `error`: a setup error.
    pub(crate) fn failed(error: Error) -> Self {
        AgentStream {
            run: None,
            sink: Arc::default(),
            outcome: Some(Err(error)),
            response: None,
        }
    }

    /// The next event, or `None` when the run has ended.
    ///
    /// The first call starts the run. An error ends the stream: the call
    /// after it returns `None`, and [`AgentStream::response`] stays `None`.
    pub async fn next(&mut self) -> Option<Result<AgentEvent, Error>> {
        loop {
            if let Some(event) = self.sink.queue().pop_front() {
                return Some(Ok(event));
            }
            if let Some(outcome) = self.outcome.take() {
                return match outcome {
                    Ok(response) => {
                        self.response = Some(response);
                        None
                    }
                    Err(error) => Some(Err(error)),
                };
            }
            let run = self.run.as_mut()?;
            let sink = &self.sink;
            // Polls the run until it queues an event or ends.
            let ended = std::future::poll_fn(|cx| match run.as_mut().poll(cx) {
                Poll::Ready(outcome) => Poll::Ready(Some(outcome)),
                Poll::Pending if !sink.queue().is_empty() => Poll::Ready(None),
                Poll::Pending => Poll::Pending,
            })
            .await;
            if let Some(outcome) = ended {
                self.run = None;
                self.outcome = Some(outcome);
            }
        }
    }

    /// The final `Response`, the one `prompt` would return: the last turn's
    /// reply with the usage of every turn added up. `None` until
    /// [`AgentStream::next`] has returned `None`, and `None` for good after
    /// an error.
    pub fn response(&self) -> Option<&Response> {
        self.response.as_ref()
    }
}

impl std::fmt::Debug for AgentStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AgentStream")
            .field("running", &self.run.is_some())
            .field("response", &self.response)
            .finish_non_exhaustive()
    }
}
