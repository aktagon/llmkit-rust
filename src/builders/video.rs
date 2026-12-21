//! Wires Video::submit against `submit_video` and adds `VideoHandle::wait`
//! via the `VideoHandleExt` extension trait (ADR-034). Mirror of
//! builders/batch.rs (handle pattern) and builders/music.rs (submit seam).
//!
//!
//! `wait()` method lives on the extension trait so the data struct stays
//! generated while the poll loop stays hand-coded. `VideoHandle.raw`
//! (ADR-014) is honored automatically; cross-process resume callers set
//! the field on the struct before calling `wait()`.

use std::future::IntoFuture;

use crate::error::Error;
use crate::image::Part;
use crate::structs::{VideoHandle, VideoResponse};
use crate::types::Provider;
use crate::video::{preview_video_request, submit_video, VideoPoll, VideoRequest};

use super::Video;

pub(crate) async fn video_submit(b: Video, msg: impl Into<String>) -> Result<VideoHandle, Error> {
    let (provider, request) = video_inputs(&b, msg);
    // keep_stored rides the handle, not the request (HANDOFF-109): wait_video
    // reads it, so a resumed handle applies the same choice.
    let mut handle = submit_video(&provider, &request, &b.middleware, b.raw).await?;
    handle.keep_stored = b.keep_stored;
    Ok(handle)
}

/// ADR-106: the body `submit` would send, from the same inputs.
pub(crate) fn video_preview_request(b: &Video, msg: impl Into<String>) -> Result<String, Error> {
    let (provider, request) = video_inputs(b, msg);
    preview_video_request(&provider, &request)
}

/// The handle for a job submitted earlier, so another process can wait on it
/// (ADR-014 cross-process resume). The handle carries the client's provider
/// with its key, base URL, headers and timeout, the builder's model (Vertex
/// Veo polls a model-templated URL), and its raw and keep_stored choices, as
/// submit's handle does. It sends nothing. Mirror of go/video_builder.go
/// Resume.
pub(crate) fn video_resume(b: Video, id: impl Into<String>) -> VideoHandle {
    let mut handle = VideoHandle::resume(id, video_provider(&b));
    handle.model = b.model.clone().unwrap_or_default();
    handle.raw = b.raw;
    handle.keep_stored = b.keep_stored;
    handle
}

/// The client's provider config lowered to the Provider the video runtime
/// and the handle use.
fn video_provider(b: &Video) -> Provider {
    Provider {
        name: b.client.provider.name,
        api_key: b.client.provider.api_key.clone(),
        model: None,
        base_url: b.client.provider.base_url.clone(),
        headers: b.client.provider.headers.clone(),
        timeout: b.client.provider.timeout,
        http_client: b.client.provider.http_client.clone(),
    }
}

/// The runtime inputs the builder's chain state maps to.
fn video_inputs(b: &Video, msg: impl Into<String>) -> (Provider, VideoRequest) {
    let final_text: String = msg.into();

    let provider = video_provider(b);

    let mut request = VideoRequest {
        model: b.model.clone().unwrap_or_default(),
        prompt: String::new(),
        parts: Vec::new(),
        output_uri: b.output_uri.clone().unwrap_or_default(),
        last_frame: b.last_frame.clone(),
        reference_images: b.reference_images.clone(),
        reference_image_urls: b.reference_image_urls.clone(),
        duration_seconds: b.duration,
        aspect_ratio: b.aspect_ratio.clone().unwrap_or_default(),
        resolution: b.resolution.clone().unwrap_or_default(),
        generate_audio: b.audio,
    };

    // XOR rule: prompt or parts, never both. If the chain accumulated
    // parts (via .text()), append msg as a trailing text Part and use the
    // parts path; otherwise use the prompt sugar path.
    if !b.parts.is_empty() {
        let mut parts = b.parts.clone();
        if !final_text.is_empty() {
            parts.push(Part::text(final_text));
        }
        request.parts = parts;
    } else if !final_text.is_empty() {
        request.prompt = final_text;
    }

    (provider, request)
}

/// Extension trait — adds `wait()` to VideoHandle so the typed-builder API
/// can offer a method-style call site. `VideoHandle.raw` (ADR-014) is
/// honored automatically; cross-process resume callers rebuild the handle
/// with `VideoHandle::resume(id, provider)` and its setters before calling
/// `wait()`.
#[allow(async_fn_in_trait)]
pub trait VideoHandleExt {
    async fn wait(&self) -> Result<VideoResponse, Error>;
}

impl VideoHandleExt for VideoHandle {
    async fn wait(&self) -> Result<VideoResponse, Error> {
        crate::video::wait_video(self, VideoPoll::default()).await
    }
}

// ADR-064 AJU-007: awaiting a VideoHandle directly delegates to `wait`, so the
// blocking one-liner `c.video().submit(...).await?.await?` works.
impl IntoFuture for VideoHandle {
    type Output = Result<VideoResponse, Error>;
    type IntoFuture = crate::job::HandleFuture<Self::Output>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(async move { self.wait().await })
    }
}
