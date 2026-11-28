//! `Agent::stream`: the agent loop with each turn's request streamed.

use crate::error::Error;
use crate::structs::Response;

/// A streaming agent run, returned by `Agent::stream`.
#[must_use = "an AgentStream sends nothing until `next().await` is called"]
pub struct AgentStream {
    response: Option<Response>,
    error: Option<Error>,
}

impl AgentStream {
    pub(crate) fn failed(error: Error) -> Self {
        AgentStream {
            response: None,
            error: Some(error),
        }
    }

    /// The next event, or `None` when the run has ended.
    pub async fn next(&mut self) -> Option<Result<(), Error>> {
        self.error.take().map(Err)
    }

    /// The final `Response`.
    pub fn response(&self) -> Option<&Response> {
        self.response.as_ref()
    }
}
