use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crate::error::Error;
use crate::json_text::write_json;
use crate::types::Provider;

/// An HTTP client the caller supplies, set with
/// [`Client::http_client`](crate::builders::Client::http_client) or on
/// [`Provider::http_client`].
///
/// It holds a `reqwest::Client`. Build that with [`crate::reqwest`], the
/// version of reqwest llmkit uses:
///
/// ```no_run
/// # fn main() -> Result<(), Box<dyn std::error::Error>> {
/// use llmkit::{reqwest, HttpClient};
///
/// let proxy = reqwest::Proxy::all("http://proxy.example.com:8080")?;
/// let http = HttpClient::new(reqwest::Client::builder().proxy(proxy).build()?);
/// let client = llmkit::builders::openai("sk-proj-...").http_client(http);
/// # let _ = client;
/// # Ok(())
/// # }
/// ```
///
/// Every provider request of that client goes through it, and so does every
/// request of a batch, video or transcription handle the client returns. The
/// client owns the proxy, certificates, mutual TLS and the redirect policy,
/// including which headers it sends to the host a redirect names. The llmkit
/// timeout still applies. A timeout set on the `reqwest::Client` applies as
/// well, and the shorter one ends the request.
///
/// Clones share one client. Two values are equal when they hold the same
/// instance, so a `Provider` compares equal to its clone. A handle rebuilt
/// from a saved job id uses the client llmkit builds, unless its `Provider`
/// is given a client again.
#[derive(Clone)]
pub struct HttpClient(Arc<reqwest::Client>);

impl HttpClient {
    /// Wraps the caller's `reqwest::Client`.
    pub fn new(client: reqwest::Client) -> Self {
        HttpClient(Arc::new(client))
    }
}

impl PartialEq for HttpClient {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Prints no part of the client: its default headers can hold a secret.
impl std::fmt::Debug for HttpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpClient").finish_non_exhaustive()
    }
}

/// The `reqwest::Client` for a given idle timeout (BUG-062): one connection
/// pool and one TLS configuration per distinct timeout value, built once and
/// reused. Every request used to build its own (BUG-063), which parsed the
/// root store and built a pool it dropped after one request.
///
/// The timeout is an idle timeout. It bounds the wait for the response
/// headers and for every gap between body chunks. It restarts after each
/// read, so a long healthy stream never times out. Expiry returns
/// `Error::Timeout`. `Duration::ZERO` disables it.
///
/// On a native build the client follows a redirect only to the origin of the
/// request that was redirected ([`same_origin_redirects`]). reqwest's wasm32
/// client has no redirect policy: there the runtime's `fetch` follows
/// redirects by its own rules, and llmkit does not check them.
///
/// Native builds use reqwest's `read_timeout`. reqwest's wasm32 client has no
/// `read_timeout`, so on wasm32 [`Transport::within`] races each wait against
/// `crate::clock::sleep` (BUG-113).
pub(crate) fn client_for(timeout: Duration) -> Result<reqwest::Client, Error> {
    client_with(timeout, Redirects::SameOrigin)
}

/// What a client llmkit builds does with a redirect. Every provider request
/// uses `SameOrigin`. The other two serve the video download step alone
/// ([`get_bytes_dropping_headers_off_origin`]). reqwest takes the redirect
/// policy per client, so each value has its own client.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Redirects {
    /// Followed on the origin of the request that was redirected, refused
    /// with an error elsewhere ([`same_origin_redirects`]).
    SameOrigin,
    /// Not followed: the redirect reply is returned and llmkit sends the
    /// next hop itself.
    #[cfg(not(target_arch = "wasm32"))]
    Returned,
    /// Every redirect fails the request: the hop after the redirect limit.
    #[cfg(not(target_arch = "wasm32"))]
    Refused,
}

fn client_with(timeout: Duration, redirects: Redirects) -> Result<reqwest::Client, Error> {
    static CLIENTS: OnceLock<Mutex<HashMap<(Duration, Redirects), reqwest::Client>>> =
        OnceLock::new();
    let mut clients = CLIENTS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(client) = clients.get(&(timeout, redirects)) {
        return Ok(client.clone());
    }
    #[cfg(not(target_arch = "wasm32"))]
    let builder = reqwest::Client::builder().redirect(match redirects {
        Redirects::SameOrigin => same_origin_redirects(),
        Redirects::Returned => reqwest::redirect::Policy::none(),
        Redirects::Refused => {
            reqwest::redirect::Policy::custom(|attempt| attempt.error("too many redirects"))
        }
    });
    #[cfg(not(target_arch = "wasm32"))]
    let builder = if timeout.is_zero() {
        builder
    } else {
        builder.read_timeout(timeout)
    };
    #[cfg(target_arch = "wasm32")]
    let builder = reqwest::Client::builder();
    let client = builder.build()?;
    clients.insert((timeout, redirects), client.clone());
    Ok(client)
}

/// Reports whether `url` is an absolute http or https URL with the same
/// origin as `called`, the URL the SDK just requested: the same scheme, host
/// and port. Host case and a written-out default port (`:443` on https, `:80`
/// on http) make no difference. A URL that does not parse, is relative, or
/// has another scheme is never the same origin.
///
/// It is the one origin rule of the SDK, used in two places. A URL named in
/// a provider's reply gets the API key and the caller's headers only when
/// this is true (BUG-128). The client llmkit builds follows a redirect only
/// when this is true ([`same_origin_redirects`]). The video download keeps
/// its headers on a redirect only when this is true
/// ([`get_bytes_dropping_headers_off_origin`]).
pub(crate) fn same_origin(url: &str, called: &str) -> bool {
    let (Ok(url), Ok(called)) = (reqwest::Url::parse(url), reqwest::Url::parse(called)) else {
        return false;
    };
    matches!(url.scheme(), "http" | "https") && url.origin() == called.origin()
}

/// The redirect policy of the client llmkit builds (ADR-112 Amendment 1). It
/// follows a redirect only when the target has the origin of the previous
/// hop ([`same_origin`]), so every hop stays on the origin of the request
/// before it. reqwest drops `Authorization` and cookies when a redirect
/// changes the host and keeps every other header, so a custom key header such
/// as `x-api-key` would reach the other host.
///
/// A redirect to another origin fails the request with `Error::Http`. Its
/// text names the redirect status and the target's scheme, host and port. It
/// never holds the target's path or query, or a request header. reqwest's
/// default limit of 10 redirects still applies. A client the caller supplies
/// does not get this policy.
#[cfg(not(target_arch = "wasm32"))]
fn same_origin_redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        let on_origin = attempt
            .previous()
            .last()
            .is_some_and(|previous| same_origin(attempt.url().as_str(), previous.as_str()));
        if on_origin {
            return reqwest::redirect::Policy::default().redirect(attempt);
        }
        let refused = format!(
            "redirect refused: status {} names another origin ({}); the HTTP client llmkit builds follows a redirect only on the origin it called",
            attempt.status().as_u16(),
            attempt.url().origin().ascii_serialization()
        );
        attempt.error(refused)
    })
}

/// How one provider request is sent: the HTTP client and the idle timeout.
/// Every send helper takes one, built by [`Provider::transport`], so a job
/// handle that polls from its stored `Provider` uses the same client as the
/// call that returned it (ADR-112).
#[derive(Clone, Debug)]
pub(crate) struct Transport {
    supplied: Option<HttpClient>,
    timeout: Duration,
}

impl Provider {
    /// The client and idle timeout for this provider's requests.
    pub(crate) fn transport(&self) -> Transport {
        Transport {
            supplied: self.http_client.clone(),
            timeout: self.timeout,
        }
    }
}

impl Transport {
    /// The caller's client when one is set, else the client llmkit builds
    /// for this timeout ([`client_for`]).
    pub(crate) fn client(&self) -> Result<reqwest::Client, Error> {
        match &self.supplied {
            Some(client) => Ok(client.0.as_ref().clone()),
            None => client_for(self.timeout),
        }
    }

    /// True when llmkit's own timer bounds each wait. A client llmkit builds
    /// for a native target carries `read_timeout`, so it needs none. A
    /// caller's client cannot be given one, and reqwest's wasm32 client has
    /// none.
    fn own_timer(&self) -> bool {
        cfg!(target_arch = "wasm32") || self.supplied.is_some()
    }

    /// Awaits `work`: sending a request, or reading the next body chunk.
    ///
    /// With llmkit's own timer ([`Transport::own_timer`]) it fails with
    /// `Error::Timeout` when `work` takes longer than the timeout. A
    /// Cloudflare Worker sets no time limit on a subrequest, and a caller's
    /// client may set none. Without this, a silent provider would hold the
    /// request open without end. Otherwise reqwest's `read_timeout` already
    /// bounds every read, so this only awaits `work`.
    ///
    /// On expiry `work` is dropped. A dropped send cancels the request. A
    /// body read only borrows the [`Body`], so the request is cancelled when
    /// the caller drops the `Body`. Every caller does so by returning the
    /// error.
    pub(crate) async fn within<T>(
        &self,
        work: impl Future<Output = Result<T, reqwest::Error>>,
    ) -> Result<T, Error> {
        use std::task::Poll;
        if self.timeout.is_zero() || !self.own_timer() {
            return Ok(work.await?);
        }
        let mut work = std::pin::pin!(work);
        let mut timer = std::pin::pin!(crate::clock::sleep(self.timeout));
        std::future::poll_fn(|cx| {
            if let Poll::Ready(result) = work.as_mut().poll(cx) {
                return Poll::Ready(result.map_err(Error::from));
            }
            match timer.as_mut().poll(cx) {
                Poll::Ready(Ok(())) => Poll::Ready(Err(Error::Timeout)),
                Poll::Ready(Err(cause)) => Poll::Ready(Err(cause)),
                Poll::Pending => Poll::Pending,
            }
        })
        .await
    }
}

/// A response body read chunk by chunk, each read under the idle timeout.
pub(crate) struct Body {
    transport: Transport,
    #[cfg(not(target_arch = "wasm32"))]
    response: reqwest::Response,
    #[cfg(target_arch = "wasm32")]
    chunks: std::pin::Pin<Box<dyn futures_util::Stream<Item = reqwest::Result<Vec<u8>>>>>,
}

impl Body {
    pub(crate) fn new(response: reqwest::Response, transport: &Transport) -> Self {
        let transport = transport.clone();
        #[cfg(not(target_arch = "wasm32"))]
        return Body {
            transport,
            response,
        };
        #[cfg(target_arch = "wasm32")]
        {
            use futures_util::StreamExt;
            let chunks = response.bytes_stream().map(|chunk| chunk.map(Vec::from));
            Body {
                transport,
                chunks: Box::pin(chunks),
            }
        }
    }

    /// The next chunk, or `None` at the end of the body.
    pub(crate) async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, Error> {
        #[cfg(not(target_arch = "wasm32"))]
        return Ok(self
            .transport
            .within(self.response.chunk())
            .await?
            .map(Vec::from));
        #[cfg(target_arch = "wasm32")]
        {
            use futures_util::StreamExt;
            self.transport
                .within(async { self.chunks.next().await.transpose() })
                .await
        }
    }

    /// The rest of the body, read chunk by chunk.
    async fn into_bytes(mut self) -> Result<Vec<u8>, Error> {
        let mut bytes = Vec::new();
        while let Some(chunk) = self.next_chunk().await? {
            if bytes.is_empty() {
                bytes = chunk;
            } else {
                bytes.extend_from_slice(&chunk);
            }
        }
        Ok(bytes)
    }
}

/// The whole body as text.
///
/// A native build with the client llmkit builds reads it in one call, which
/// reqwest's `read_timeout` bounds, and decodes it as reqwest does. With a
/// caller's client it reads chunk by chunk under the idle timeout and decodes
/// as UTF-8, invalid bytes as U+FFFD: what reqwest's `text` does in llmkit's
/// own build of it.
///
/// wasm32 reads chunk by chunk under the idle timeout. It decodes like the
/// browser's `Response.text()`: UTF-8, invalid bytes as U+FFFD, and a leading
/// byte order mark removed.
pub(crate) async fn read_text(
    response: reqwest::Response,
    transport: &Transport,
) -> Result<String, Error> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if !transport.own_timer() {
            return transport.within(response.text()).await;
        }
        let bytes = Body::new(response, transport).into_bytes().await?;
        Ok(lossy_utf8(bytes))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let text = lossy_utf8(read_bytes(response, transport).await?);
        Ok(match text.strip_prefix('\u{FEFF}') {
            Some(rest) => rest.to_owned(),
            None => text,
        })
    }
}

/// `bytes` as UTF-8 text, invalid bytes as U+FFFD. Valid text is not copied.
fn lossy_utf8(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes)
        .unwrap_or_else(|invalid| String::from_utf8_lossy(invalid.as_bytes()).into_owned())
}

/// The whole body as bytes. A native build with the client llmkit builds
/// reads it in one call, which reqwest's `read_timeout` bounds. A caller's
/// client, and wasm32, read it chunk by chunk under the idle timeout.
pub(crate) async fn read_bytes(
    response: reqwest::Response,
    transport: &Transport,
) -> Result<Vec<u8>, Error> {
    #[cfg(not(target_arch = "wasm32"))]
    if !transport.own_timer() {
        return transport.within(response.bytes()).await.map(Vec::from);
    }
    Body::new(response, transport).into_bytes().await
}

/// A provider's reply, read to its end: the status, the headers and the body.
/// Every send helper returns one. A caller gets the body with
/// [`Reply::success`], which turns an error status into the API error. The
/// model list is the one caller that reads the fields itself: it reports a
/// `CatalogueError` with the API error as its source.
pub(crate) struct Reply<B> {
    pub(crate) status: reqwest::StatusCode,
    pub(crate) headers: reqwest::header::HeaderMap,
    pub(crate) body: B,
}

impl Reply<String> {
    /// The body of a 2xx reply. Any other status is the [`Error::Api`] that
    /// [`crate::api_error::from_reply`] builds for `provider`, with no step.
    pub(crate) fn success(self, provider: crate::ProviderName) -> Result<String, Error> {
        self.success_or(provider, None)
    }

    /// [`Reply::success`] for a request of a job or file call: the
    /// [`Error::Api`] names `step` (ADR-113 Amendment 1).
    pub(crate) fn success_at(
        self,
        provider: crate::ProviderName,
        step: crate::CallStep,
    ) -> Result<String, Error> {
        self.success_or(provider, Some(step))
    }

    fn success_or(
        self,
        provider: crate::ProviderName,
        step: Option<crate::CallStep>,
    ) -> Result<String, Error> {
        if self.status.is_success() {
            return Ok(self.body);
        }
        Err(crate::api_error::from_reply(
            provider,
            self.status.as_u16(),
            &self.headers,
            &self.body,
            step,
        ))
    }
}

impl Reply<Vec<u8>> {
    /// [`Reply::success`] for a reply read as bytes, with no step. The body
    /// of an error reply is read as UTF-8 text, invalid bytes as U+FFFD.
    pub(crate) fn success(self, provider: crate::ProviderName) -> Result<Vec<u8>, Error> {
        self.success_or(provider, None)
    }

    /// [`Reply::success_at`] for a reply read as bytes.
    pub(crate) fn success_at(
        self,
        provider: crate::ProviderName,
        step: crate::CallStep,
    ) -> Result<Vec<u8>, Error> {
        self.success_or(provider, Some(step))
    }

    fn success_or(
        self,
        provider: crate::ProviderName,
        step: Option<crate::CallStep>,
    ) -> Result<Vec<u8>, Error> {
        if self.status.is_success() {
            return Ok(self.body);
        }
        Err(crate::api_error::from_reply(
            provider,
            self.status.as_u16(),
            &self.headers,
            &lossy_utf8(self.body),
            step,
        ))
    }
}

/// Sends a request and reads its reply as text, both under the idle timeout.
pub(crate) async fn text_reply(
    transport: &Transport,
    send: impl Future<Output = Result<reqwest::Response, reqwest::Error>>,
) -> Result<Reply<String>, Error> {
    let response = transport.within(send).await?;
    let status = response.status();
    let headers = response.headers().clone();
    Ok(Reply {
        status,
        headers,
        body: read_text(response, transport).await?,
    })
}

/// Sends a request and reads its reply as bytes, both under the idle timeout.
async fn bytes_reply(
    transport: &Transport,
    send: impl Future<Output = Result<reqwest::Response, reqwest::Error>>,
) -> Result<Reply<Vec<u8>>, Error> {
    let response = transport.within(send).await?;
    let status = response.status();
    let headers = response.headers().clone();
    Ok(Reply {
        status,
        headers,
        body: read_bytes(response, transport).await?,
    })
}

/// Apply caller custom headers (Client::add_header, ADR-052) to an
/// already-signed SigV4 request. Skips any header whose name already exists
/// (i.e. an AWS-signed header) so the signature is never altered; a gateway
/// in front of Bedrock can still read the extra unsigned headers.
fn apply_unsigned_headers(request: &mut reqwest::Request, custom_headers: &[(String, String)]) {
    for (name, value) in custom_headers {
        if let (Ok(hn), Ok(hv)) = (
            reqwest::header::HeaderName::from_bytes(name.as_bytes()),
            reqwest::header::HeaderValue::from_str(value),
        ) {
            if !request.headers().contains_key(&hn) {
                request.headers_mut().insert(hn, hv);
            }
        }
    }
}

/// Adds the caller's header list to a request, except `Content-Type`.
///
/// The helper that writes a body sets its Content-Type, and a request with no
/// body has none. `RequestBuilder::header` appends, so a `content-type` entry
/// in the list would go out as a second header line; OpenRouter answers that
/// with HTTP 400 (BUG-122). Every send that takes a header list goes through
/// here, so the list cannot add one.
pub(crate) fn with_headers(
    mut request: reqwest::RequestBuilder,
    headers: &[(String, String)],
) -> reqwest::RequestBuilder {
    for (name, value) in headers {
        if name.eq_ignore_ascii_case(reqwest::header::CONTENT_TYPE.as_str()) {
            continue;
        }
        request = request.header(name, value);
    }
    request
}

pub async fn post_json(
    url: &str,
    transport: &Transport,
    body: serde_json::Value,
    headers: &[(String, String)],
) -> Result<Reply<String>, Error> {
    post_json_text(url, transport, write_json(&body)?, headers).await
}

/// POSTs an already-written JSON body as given. The media terminals write
/// their body once, so the bytes `preview_request` returns are the bytes
/// sent (ADR-106 PRV-002).
pub(crate) async fn post_json_text(
    url: &str,
    transport: &Transport,
    body: String,
    headers: &[(String, String)],
) -> Result<Reply<String>, Error> {
    let client = transport.client()?;
    let request = with_headers(json_post_text(&client, url, body), headers);
    text_reply(transport, request.send()).await
}

/// A POST of `body` as JSON, written by [`write_json`], the one body writer
/// (HANDOFF-105 F7): it splices a tool call's argument text into the body.
pub(crate) fn json_post(
    client: &reqwest::Client,
    url: &str,
    body: &serde_json::Value,
) -> Result<reqwest::RequestBuilder, Error> {
    Ok(json_post_text(client, url, write_json(body)?))
}

/// A POST of JSON text that [`write_json`] already wrote.
fn json_post_text(client: &reqwest::Client, url: &str, body: String) -> reqwest::RequestBuilder {
    client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body)
}

/// POST with an empty body (no Content-Type), as Google's long-running
/// operation `:cancel` requires.
pub(crate) async fn post_empty(
    url: &str,
    transport: &Transport,
    headers: &[(String, String)],
) -> Result<Reply<String>, Error> {
    let client = transport.client()?;
    let request = with_headers(client.post(url), headers);
    text_reply(transport, request.send()).await
}

/// POST a JSON body and return the raw response bytes (not text). Used by wire
/// shapes whose response body is binary, e.g. OpenAI /v1/audio/speech returns
/// raw audio bytes (ADR-051).
/// `body` is JSON text that [`write_json`] already wrote.
pub(crate) async fn post_json_bytes(
    url: &str,
    transport: &Transport,
    body: String,
    headers: &[(String, String)],
) -> Result<Reply<Vec<u8>>, Error> {
    let client = transport.client()?;
    let request = with_headers(json_post_text(&client, url, body), headers);
    bytes_reply(transport, request.send()).await
}

/// The AWS SigV4 signing inputs. Every signed request needs all five.
pub(crate) struct SigV4Credentials<'a> {
    pub access_key: &'a str,
    pub secret_key: &'a str,
    pub session_token: &'a str,
    pub region: &'a str,
    pub service: &'a str,
}

pub(crate) async fn post_json_sigv4(
    url: &str,
    transport: &Transport,
    body: serde_json::Value,
    creds: &SigV4Credentials<'_>,
    custom_headers: &[(String, String)],
) -> Result<Reply<String>, Error> {
    post_json_sigv4_text(url, transport, write_json(&body)?, creds, custom_headers).await
}

/// [`post_json_sigv4`] for JSON text that [`write_json`] already wrote.
pub(crate) async fn post_json_sigv4_text(
    url: &str,
    transport: &Transport,
    body: String,
    creds: &SigV4Credentials<'_>,
    custom_headers: &[(String, String)],
) -> Result<Reply<String>, Error> {
    let client = transport.client()?;
    let body_bytes = body.into_bytes();
    let mut request = client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body_bytes.clone())
        .build()?;
    crate::sigv4::sign_request(
        &mut request,
        &body_bytes,
        creds.access_key,
        creds.secret_key,
        creds.session_token,
        creds.region,
        creds.service,
    );
    apply_unsigned_headers(&mut request, custom_headers);
    text_reply(transport, client.execute(request)).await
}

/// SigV4-signed GET with an empty body (Bedrock async-invoke poll).
/// The url MUST already carry the ARN percent-encoded as a single path
/// segment (`/`→`%2F`, `:` left literal) so the signer's canonical path —
/// derived from `Url::path()`, which preserves the encoding — equals the
/// wire path.
pub(crate) async fn get_text_sigv4(
    url: &str,
    transport: &Transport,
    creds: &SigV4Credentials<'_>,
    custom_headers: &[(String, String)],
) -> Result<Reply<String>, Error> {
    let client = transport.client()?;
    let mut request = client.get(url).build()?;
    crate::sigv4::sign_request(
        &mut request,
        b"",
        creds.access_key,
        creds.secret_key,
        creds.session_token,
        creds.region,
        creds.service,
    );
    apply_unsigned_headers(&mut request, custom_headers);
    text_reply(transport, client.execute(request)).await
}

pub async fn get_text(
    url: &str,
    transport: &Transport,
    headers: &[(String, String)],
) -> Result<Reply<String>, Error> {
    let client = transport.client()?;
    let request = with_headers(client.get(url), headers);
    text_reply(transport, request.send()).await
}

/// DELETE with no body, as the Gemini Omni stored-job delete requires
/// (HANDOFF-109). Transport errors go through `From<reqwest::Error>`, which
/// strips the URL, so a secret in a URL never prints (VULN-001).
pub(crate) async fn delete_text(
    url: &str,
    transport: &Transport,
    headers: &[(String, String)],
) -> Result<Reply<String>, Error> {
    let client = transport.client()?;
    let request = with_headers(client.delete(url), headers);
    text_reply(transport, request.send()).await
}

pub async fn get_bytes(
    url: &str,
    transport: &Transport,
    headers: &[(String, String)],
) -> Result<Reply<Vec<u8>>, Error> {
    let client = transport.client()?;
    let request = with_headers(client.get(url), headers);
    bytes_reply(transport, request.send()).await
}

/// The GET of the video download step, and of that step only (ADR-112
/// Amendment 1, HTTP-012). A provider may redirect a download to a storage
/// host on purpose, so with the client llmkit builds a redirect to another
/// origin is followed. The hop that leaves the origin ([`same_origin`]) and
/// every later hop go out with no request header, also a hop that returns to
/// the first origin. A redirect on the same origin keeps `headers`.
///
/// reqwest cannot remove a caller's header on a redirect, so the client
/// returns each redirect reply and this function sends the next hop. After
/// 10 redirects, reqwest's default limit, one more fails the request with
/// `Error::Http`.
///
/// A client the caller supplied keeps its own redirect policy. reqwest's
/// wasm32 client has no redirect policy: there the runtime's `fetch` follows
/// redirects by its own rules, as for every other request.
pub(crate) async fn get_bytes_dropping_headers_off_origin(
    url: &str,
    transport: &Transport,
    headers: &[(String, String)],
) -> Result<Reply<Vec<u8>>, Error> {
    #[cfg(not(target_arch = "wasm32"))]
    if transport.supplied.is_none() {
        const MAX_REDIRECTS: usize = 10;
        let mut current = url.to_owned();
        let mut headers = headers;
        let mut followed = 0;
        loop {
            let redirects = if followed < MAX_REDIRECTS {
                Redirects::Returned
            } else {
                Redirects::Refused
            };
            let client = client_with(transport.timeout, redirects)?;
            let request = with_headers(client.get(&current), headers);
            let response = transport.within(request.send()).await?;
            let next = match redirect_target(&response, &current) {
                Some(next) if followed < MAX_REDIRECTS => next,
                _ => return bytes_reply(transport, std::future::ready(Ok(response))).await,
            };
            if !same_origin(&next, &current) {
                headers = &[];
            }
            current = next;
            followed += 1;
        }
    }
    get_bytes(url, transport, headers).await
}

/// The absolute URL a redirect reply names, or `None` when `response` is not
/// a redirect with a `Location` that resolves against `current`. The statuses
/// are the five reqwest follows.
#[cfg(not(target_arch = "wasm32"))]
fn redirect_target(response: &reqwest::Response, current: &str) -> Option<String> {
    use reqwest::StatusCode;
    if !matches!(
        response.status(),
        StatusCode::MOVED_PERMANENTLY
            | StatusCode::FOUND
            | StatusCode::SEE_OTHER
            | StatusCode::TEMPORARY_REDIRECT
            | StatusCode::PERMANENT_REDIRECT
    ) {
        return None;
    }
    let location = response.headers().get(reqwest::header::LOCATION)?;
    let base = reqwest::Url::parse(current).ok()?;
    let target = base.join(location.to_str().ok()?).ok()?;
    Some(target.into())
}

pub async fn post_multipart(
    url: &str,
    transport: &Transport,
    form: reqwest::multipart::Form,
    headers: &[(String, String)],
) -> Result<Reply<String>, Error> {
    let client = transport.client()?;
    let request = with_headers(client.post(url).multipart(form), headers);
    text_reply(transport, request.send()).await
}
