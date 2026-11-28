//! Server-sent events. `raw.rs` is llmkit-sse's WHATWG raw parser, vendored
//! byte for byte (ADR-111 VND-001); `make lint-vendor-sse` fails on any edit,
//! so every allowance it needs is on its module line here.

// The vendored file is a public crate in llmkit-sse; inside this crate it is
// private, and llmkit calls only part of its surface.
#[allow(dead_code, unreachable_pub)]
mod raw;
pub(crate) mod reader;
mod rebuild;

pub(crate) use raw::RawSseParser;
pub(crate) use rebuild::Rebuild;
























































































