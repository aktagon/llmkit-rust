//! WHATWG raw SSE parser. Stateful, byte-fed, standard library only.
//!
//! This file has no imports from the rest of the crate, so it can be copied
//! into another crate unchanged. It builds under edition 2021 and Rust 1.75.

use std::str;

/// One raw SSE event emitted by [`RawSseParser::feed`] after a blank-line dispatch.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct RawSseEvent {
    pub event: String,
    pub data: String,
    pub last_event_id: String,
    pub retry: Option<u64>,
}

impl RawSseEvent {
    /// Construct an event. Exists because [`RawSseEvent`] is
    /// `#[non_exhaustive]`, so callers outside this crate cannot use a struct
    /// literal. Reading the fields is unaffected.
    ///
    /// Intended for tests that build expected values; the parser produces
    /// events itself.
    #[must_use]
    pub const fn new(
        event: String,
        data: String,
        last_event_id: String,
        retry: Option<u64>,
    ) -> Self {
        Self {
            event,
            data,
            last_event_id,
            retry,
        }
    }
}

/// Terminal state of the parser after [`RawSseParser::finish`] or
/// [`RawSseParser::abort`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TerminalState {
    Eof,
    Aborted,
    /// Reserved for target-level unrecoverable failures (not WHATWG field
    /// quirks). **The raw parser never returns this.** `finish` yields `Eof` and
    /// `abort` yields `Aborted`; no other code path sets the terminal field.
    ///
    ///
    /// which carries `sse:reservedFor "Phase 2: target-level errors only"` and
    /// `sse:parserReachable false`. That second fact is machine-checked rather
    /// than documentary: it keeps `sse:Failed` out of the TLA+ model's
    /// `TerminalStates`, so `TypeOK` fails if any action ever produces it, and
    /// out of the generated fixture schema, so no fixture can claim it.
    ///
    /// The normalization layer's own failure state is
    /// `ProviderTerminalState::Failed`, a separate type and a separate concept
    /// (`sse:NormalizationFailed`).
    Failed,
}

impl TerminalState {
    /// Wire-form label as used in conformance fixtures.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Eof => "eof",
            Self::Aborted => "aborted",
            Self::Failed => "failed",
        }
    }
}

/// Largest `retry` value either target represents exactly: 2^53-1, the
/// ceiling of an IEEE-754 double and therefore of TypeScript's `number`.
///
/// `u64` reaches far higher, but a value only one target can carry is a value
/// the two disagree on (BUG-009), so both drop above this line. The bound is
///
/// generated fixture schema projects it from there. This is a restatement with
/// a pointer: HANDOFF-004 phase 6 derived the emitter's copy and deliberately
/// left both targets' copies by hand, because a literal in compiled source is
/// not something any emitter in this pipeline writes. Editing the shape does
/// not move this line.
const MAX_RETRY: u64 = 9_007_199_254_740_991;

/// Stateful WHATWG raw SSE parser. Construct with [`RawSseParser::new`], feed
/// arbitrary byte chunks via [`RawSseParser::feed`], terminate with
/// [`RawSseParser::finish`] or [`RawSseParser::abort`], reuse via
/// [`RawSseParser::reset`].
#[derive(Debug, Default)]
pub struct RawSseParser {
    utf8_pending: Vec<u8>,
    bom_stripped: bool,
    // `pub(crate)` for the BUG-007 regression tests in `normalize.rs`, which
    // check buffer memory that the public API cannot observe. They are not
    // part of the public API.
    pub(crate) line_buffer: String,
    pending_cr: bool,
    event_type_buffer: String,
    pub(crate) data_buffer: String,
    last_event_id: String,
    retry_value: Option<u64>,
    retry_changed: bool,
    pub(crate) terminal: Option<TerminalState>,
}

impl RawSseParser {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed a chunk of bytes. Returns events completed by blank-line dispatch
    /// during this call. Empty input or input received after the parser
    /// terminated returns an empty vector.
    ///
    /// # Resource limits
    ///
    /// **This parser sets no memory ceiling, and the caller owns it.** The line
    /// buffer is drained only by a line terminator and the data buffer only by
    /// a blank line, so a stream withholding either grows the corresponding
    /// buffer for as long as you keep feeding. No malformed input is required.
    ///
    /// Bound it at the call site: count bytes fed, reset the count whenever
    /// this method returns a non-empty vector, and [`RawSseParser::abort`] past
    /// your ceiling. One counter covers both growing buffers, because dispatch
    /// requires an empty line buffer and empties the data buffer. It does not
    /// cover the last-event-ID buffer, which WHATWG requires to persist across
    /// events, so the bound is the ceiling plus one line.
    ///
    /// The crate README carries the full recipe and a suggested ceiling. The
    /// decision to ship no ceiling, and the alternatives rejected, are ADR 0009
    /// in the project repository.
    #[must_use = "feed returns the events produced by this chunk; the parser \
                  does not buffer them, so dropping the value loses the stream"]
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<RawSseEvent> {
        if self.terminal.is_some() || bytes.is_empty() {
            return Vec::new();
        }
        let text = self.decode_chunk(bytes);
        if text.is_empty() {
            return Vec::new();
        }
        self.consume(&text)
    }

    /// Mark end of input. Pending data without a final blank line is discarded
    /// per WHATWG. Idempotent: subsequent calls return the original terminal.
    pub fn finish(&mut self) -> TerminalState {
        if let Some(t) = self.terminal {
            return t;
        }
        self.utf8_pending.clear();
        self.terminal = Some(TerminalState::Eof);
        TerminalState::Eof
    }

    /// Consumer-invoked abort. Idempotent.
    pub fn abort(&mut self) -> TerminalState {
        if let Some(t) = self.terminal {
            return t;
        }
        self.terminal = Some(TerminalState::Aborted);
        TerminalState::Aborted
    }

    /// Reset all parser state so the instance can decode a new stream.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    fn decode_chunk(&mut self, bytes: &[u8]) -> String {
        let mut combined = std::mem::take(&mut self.utf8_pending);
        combined.extend_from_slice(bytes);

        let mut text = String::new();
        let mut idx = 0;
        while idx < combined.len() {
            match str::from_utf8(&combined[idx..]) {
                Ok(s) => {
                    text.push_str(s);
                    idx = combined.len();
                }
                Err(e) => {
                    let valid_up_to = e.valid_up_to();
                    if valid_up_to > 0 {
                        text.push_str(
                            str::from_utf8(&combined[idx..idx + valid_up_to])
                                .expect("valid prefix"),
                        );
                    }
                    idx += valid_up_to;

                    match e.error_len() {
                        None => {
                            self.utf8_pending.extend_from_slice(&combined[idx..]);
                            idx = combined.len();
                        }
                        Some(len) => {
                            text.push('\u{FFFD}');
                            idx += len;
                        }
                    }
                }
            }
        }
        text
    }

    fn consume(&mut self, text: &str) -> Vec<RawSseEvent> {
        let mut events = Vec::new();
        let mut chars = text.chars().peekable();

        if !self.bom_stripped {
            self.bom_stripped = true;
            if chars.peek() == Some(&'\u{FEFF}') {
                chars.next();
            }
        }

        for ch in chars {
            if self.pending_cr {
                self.pending_cr = false;
                if ch == '\n' {
                    continue;
                }
            }

            match ch {
                '\r' => {
                    self.pending_cr = true;
                    self.flush_line(&mut events);
                }
                '\n' => self.flush_line(&mut events),
                _ => self.line_buffer.push(ch),
            }
        }
        events
    }

    fn flush_line(&mut self, events: &mut Vec<RawSseEvent>) {
        if self.line_buffer.is_empty() {
            self.dispatch(events);
            return;
        }

        if self.line_buffer.starts_with(':') {
            self.line_buffer.clear();
            return;
        }

        let line = std::mem::take(&mut self.line_buffer);
        let (name, value) = if let Some(idx) = line.find(':') {
            let value = &line[idx + 1..];
            let value = value.strip_prefix(' ').unwrap_or(value);
            (&line[..idx], value)
        } else {
            (line.as_str(), "")
        };

        match name {
            "data" => {
                self.data_buffer.push_str(value);
                self.data_buffer.push('\n');
            }
            "event" => {
                self.event_type_buffer.clear();
                self.event_type_buffer.push_str(value);
            }
            "id" => {
                if !value.bytes().any(|b| b == 0) {
                    self.last_event_id.clear();
                    self.last_event_id.push_str(value);
                }
            }
            "retry" => {
                // A `match` rather than a let-chain, so this file builds
                // under edition 2021.
                let digits = !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit());
                match value.parse::<u64>() {
                    Ok(n) if digits && n <= MAX_RETRY => {
                        self.retry_value = Some(n);
                        self.retry_changed = true;
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn dispatch(&mut self, events: &mut Vec<RawSseEvent>) {
        if self.data_buffer.is_empty() {
            self.event_type_buffer.clear();
            return;
        }

        if self.data_buffer.ends_with('\n') {
            self.data_buffer.pop();
        }

        let event = if self.event_type_buffer.is_empty() {
            String::from("message")
        } else {
            std::mem::take(&mut self.event_type_buffer)
        };

        events.push(RawSseEvent {
            event,
            data: std::mem::take(&mut self.data_buffer),
            last_event_id: self.last_event_id.clone(),
            retry: if self.retry_changed {
                self.retry_value
            } else {
                None
            },
        });

        self.event_type_buffer.clear();
        self.retry_changed = false;
    }
}
