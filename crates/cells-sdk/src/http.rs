//! Ergonomic outbound HTTP client (`send` & `send_all`) for `cells` WASI guests.
//!
//! - Under the default `p3` feature (`wasi:http/client@0.3.0`), [`send`] and [`send_all`] are
//!   native `async fn`s backed by `wasip3::http::client::send` and `futures::future::join_all`.
//! - Under the legacy `p2` feature (`wasi:http/outgoing-handler@0.2`), [`send`] and [`send_all`]
//!   are synchronous functions backed by `wasi:io/poll`.

use std::fmt;

use crate::{Headers, Method};

/// Outbound HTTP request built by guest business code.
#[derive(Debug, Clone)]
pub struct OutboundRequest {
    method: Method,
    url: String,
    headers: Headers,
    body: Vec<u8>,
    timeout_ms: Option<u64>,
}

impl OutboundRequest {
    pub fn new(method: Method, url: impl Into<String>) -> Self {
        Self {
            method,
            url: url.into(),
            headers: Headers::new(),
            body: Vec::new(),
            timeout_ms: None,
        }
    }

    pub fn get(url: impl Into<String>) -> Self {
        Self::new(Method::Get, url)
    }

    pub fn post(url: impl Into<String>) -> Self {
        Self::new(Method::Post, url)
    }

    pub fn put(url: impl Into<String>) -> Self {
        Self::new(Method::Put, url)
    }

    pub fn patch(url: impl Into<String>) -> Self {
        Self::new(Method::Patch, url)
    }

    pub fn delete(url: impl Into<String>) -> Self {
        Self::new(Method::Delete, url)
    }

    pub fn header(mut self, name: impl Into<String>, value: impl Into<Vec<u8>>) -> Self {
        self.headers.append(name, value);
        self
    }

    pub fn body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = body.into();
        self
    }

    #[cfg(feature = "json")]
    pub fn json<T: serde::Serialize>(mut self, value: &T) -> Result<Self, HttpError> {
        let bytes = serde_json::to_vec(value)
            .map_err(|err| HttpError::InvalidRequest(format!("failed to serialize JSON: {err}")))?;
        self.headers.set("content-type", "application/json");
        self.body = bytes;
        Ok(self)
    }

    /// Set connect, first-byte, and between-bytes timeout hint in milliseconds.
    pub fn timeout_ms(mut self, ms: u64) -> Self {
        self.timeout_ms = Some(ms);
        self
    }

    pub fn method(&self) -> &Method {
        &self.method
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn headers(&self) -> &Headers {
        &self.headers
    }

    pub fn body_bytes(&self) -> &[u8] {
        &self.body
    }

    pub fn timeout(&self) -> Option<u64> {
        self.timeout_ms
    }
}

/// Outbound HTTP response returned to guest business code.
#[derive(Debug, Clone)]
pub struct OutboundResponse {
    status: u16,
    headers: Headers,
    body: Vec<u8>,
}

impl OutboundResponse {
    pub fn new(status: u16, headers: Headers, body: Vec<u8>) -> Self {
        Self {
            status,
            headers,
            body,
        }
    }

    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn headers(&self) -> &Headers {
        &self.headers
    }

    pub fn body(&self) -> &[u8] {
        &self.body
    }

    pub fn text(&self) -> Result<&str, std::str::Utf8Error> {
        std::str::from_utf8(&self.body)
    }

    #[cfg(feature = "json")]
    pub fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T, serde_json::Error> {
        serde_json::from_slice(&self.body)
    }
}

/// Errors returned by [`send`] and [`send_all`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpError {
    InvalidUrl(String),
    InvalidRequest(String),
    DestinationProhibited(String),
    Timeout(String),
    Network(String),
    UnsupportedTarget,
}

impl HttpError {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::InvalidUrl(_) => "invalid_url",
            Self::InvalidRequest(_) => "invalid_request",
            Self::DestinationProhibited(_) => "destination_prohibited",
            Self::Timeout(_) => "timeout",
            Self::Network(_) => "network",
            Self::UnsupportedTarget => "unsupported_target",
        }
    }
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl(msg) => write!(f, "invalid url: {msg}"),
            Self::InvalidRequest(msg) => write!(f, "invalid request: {msg}"),
            Self::DestinationProhibited(msg) => write!(f, "destination prohibited: {msg}"),
            Self::Timeout(msg) => write!(f, "timeout: {msg}"),
            Self::Network(msg) => write!(f, "network error: {msg}"),
            Self::UnsupportedTarget => {
                f.write_str("outbound HTTP is only available on wasm32-wasip2 targets")
            }
        }
    }
}

impl std::error::Error for HttpError {}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ParsedScheme {
    Http,
    Https,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedUrl {
    scheme: ParsedScheme,
    authority: String,
    path_and_query: String,
}

fn parse_http_url(raw: &str) -> Result<ParsedUrl, HttpError> {
    let trimmed = raw.trim();
    let (scheme, rest) = if let Some(rest) = trimmed.strip_prefix("http://") {
        (ParsedScheme::Http, rest)
    } else if let Some(rest) = trimmed.strip_prefix("https://") {
        (ParsedScheme::Https, rest)
    } else {
        return Err(HttpError::InvalidUrl(
            "URL must start with 'http://' or 'https://'".to_owned(),
        ));
    };

    // Strip any URL fragment (#...) before splitting authority and path/query.
    let without_fragment = rest.split('#').next().unwrap_or(rest);
    let split_idx = without_fragment.find(['/', '?']);
    let (authority, tail) = match split_idx {
        Some(idx) => (&without_fragment[..idx], &without_fragment[idx..]),
        None => (without_fragment, ""),
    };

    if authority.is_empty() {
        return Err(HttpError::InvalidUrl("URL is missing host".to_owned()));
    }
    if authority.contains('@') || authority.bytes().any(|b| b.is_ascii_whitespace()) {
        return Err(HttpError::InvalidUrl(
            "URL authority contains unsupported characters".to_owned(),
        ));
    }

    let path_and_query = if tail.is_empty() {
        "/".to_owned()
    } else if tail.starts_with('?') {
        format!("/{tail}")
    } else {
        tail.to_owned()
    };

    Ok(ParsedUrl {
        scheme,
        authority: authority.to_owned(),
        path_and_query,
    })
}

// ----------------------------------------------------------------------------
// WASI 0.3 (`p3`) async outbound HTTP client (default)
// ----------------------------------------------------------------------------

/// Send a single outbound HTTP/HTTPS request asynchronously via `wasi:http/client@0.3.0`.
#[cfg(all(feature = "p3", target_arch = "wasm32"))]
pub async fn send(request: OutboundRequest) -> Result<OutboundResponse, HttpError> {
    wasi_p3_client::send_impl(request).await
}

/// Host-target stub for unit tests: validates URL syntax and reports [`HttpError::UnsupportedTarget`].
#[cfg(all(feature = "p3", not(target_arch = "wasm32")))]
pub async fn send(request: OutboundRequest) -> Result<OutboundResponse, HttpError> {
    parse_http_url(&request.url)?;
    Err(HttpError::UnsupportedTarget)
}

/// Send multiple outbound HTTP/HTTPS requests concurrently via native WASI 0.3 async I/O.
///
/// Results are returned in the exact same order as `requests`. Network waits suspend cleanly
/// without burning CPU `Fuel` and multiplex cooperatively inside `shared` instances.
#[cfg(feature = "p3")]
pub async fn send_all(requests: Vec<OutboundRequest>) -> Vec<Result<OutboundResponse, HttpError>> {
    futures::future::join_all(requests.into_iter().map(send)).await
}

#[cfg(all(feature = "p3", target_arch = "wasm32"))]
mod wasi_p3_client {
    use wasip3::http::client;
    use wasip3::http::types::{
        ErrorCode, Fields, Method as WasiMethod, Request as WasiRequest, RequestOptions,
        Response as WasiResponse, Scheme as WasiScheme,
    };
    use wasip3::{wit_bindgen, wit_future, wit_stream};

    use super::{HttpError, OutboundRequest, OutboundResponse, ParsedScheme, parse_http_url};
    use crate::{Headers, Method};

    pub async fn send_impl(req: OutboundRequest) -> Result<OutboundResponse, HttpError> {
        let parsed = parse_http_url(&req.url)?;

        let fields = Fields::new();
        for (name, value) in req.headers.entries() {
            fields.append(name, value).map_err(|err| {
                HttpError::InvalidRequest(format!("invalid header '{name}': {err:?}"))
            })?;
        }
        if !req.body.is_empty() && req.headers.get("content-length").is_none() {
            let len = req.body.len().to_string();
            fields
                .append("content-length", len.as_bytes())
                .map_err(|err| {
                    HttpError::InvalidRequest(format!("failed to set content-length: {err:?}"))
                })?;
        }

        let options = req.timeout_ms.map(|ms| {
            let ns = ms.saturating_mul(1_000_000);
            let opts = RequestOptions::new();
            let _ = opts.set_connect_timeout(Some(ns));
            let _ = opts.set_first_byte_timeout(Some(ns));
            let _ = opts.set_between_bytes_timeout(Some(ns));
            opts
        });

        let (trailers_tx, trailers_rx) = wit_future::new(|| Ok(None));
        let (out_req, _req_io) = if req.body.is_empty() {
            let pair = WasiRequest::new(fields, None, trailers_rx, options);
            drop(trailers_tx);
            pair
        } else {
            let (mut body_tx, body_rx) = wit_stream::new();
            let pair = WasiRequest::new(fields, Some(body_rx), trailers_rx, options);
            let body = req.body;
            // IMPORTANT: never assert `remaining.is_empty()` when streaming bodies;
            // an early upstream disconnect/error drops `body_rx` cleanly.
            wit_bindgen::spawn_local(async move {
                let _ = body_tx.write_all(body).await;
                drop(body_tx);
                drop(trailers_tx);
            });
            pair
        };

        out_req
            .set_method(&to_wasi_method(&req.method))
            .map_err(|()| HttpError::InvalidRequest("invalid HTTP method".to_owned()))?;
        out_req
            .set_scheme(Some(&match parsed.scheme {
                ParsedScheme::Http => WasiScheme::Http,
                ParsedScheme::Https => WasiScheme::Https,
            }))
            .map_err(|()| HttpError::InvalidUrl("invalid URL scheme".to_owned()))?;
        out_req
            .set_authority(Some(&parsed.authority))
            .map_err(|()| HttpError::InvalidUrl("invalid URL authority".to_owned()))?;
        out_req
            .set_path_with_query(Some(&parsed.path_and_query))
            .map_err(|()| HttpError::InvalidUrl("invalid URL path or query".to_owned()))?;

        let resp = client::send(out_req).await.map_err(map_wasi_error)?;
        let status = resp.get_status_code();
        let headers = Headers::from_entries(resp.get_headers().copy_all());

        let (res_tx, res_rx) = wit_future::new(|| Ok(()));
        let (body_stream, resp_trailers_rx) = WasiResponse::consume_body(resp, res_rx);
        let body = body_stream.collect().await;
        let trailers_res = resp_trailers_rx.await;
        drop(res_tx);

        if let Err(code) = trailers_res {
            return Err(map_wasi_error(code));
        }

        Ok(OutboundResponse::new(status, headers, body))
    }

    fn to_wasi_method(method: &Method) -> WasiMethod {
        match method {
            Method::Get => WasiMethod::Get,
            Method::Head => WasiMethod::Head,
            Method::Post => WasiMethod::Post,
            Method::Put => WasiMethod::Put,
            Method::Delete => WasiMethod::Delete,
            Method::Connect => WasiMethod::Connect,
            Method::Options => WasiMethod::Options,
            Method::Trace => WasiMethod::Trace,
            Method::Patch => WasiMethod::Patch,
            Method::Other(other) => WasiMethod::Other(other.clone()),
        }
    }

    fn map_wasi_error(code: ErrorCode) -> HttpError {
        match code {
            ErrorCode::DestinationIpProhibited | ErrorCode::HttpRequestDenied => {
                HttpError::DestinationProhibited(format!("{code:?}"))
            }
            ErrorCode::ConnectionTimeout
            | ErrorCode::ConnectionReadTimeout
            | ErrorCode::ConnectionWriteTimeout
            | ErrorCode::DnsTimeout
            | ErrorCode::HttpResponseTimeout => HttpError::Timeout(format!("{code:?}")),
            ErrorCode::HttpRequestUriInvalid | ErrorCode::HttpRequestUriTooLong => {
                HttpError::InvalidUrl(format!("{code:?}"))
            }
            ErrorCode::HttpRequestMethodInvalid => HttpError::InvalidRequest(format!("{code:?}")),
            other => HttpError::Network(format!("{other:?}")),
        }
    }
}

// ----------------------------------------------------------------------------
// Legacy WASI 0.2 (`p2`) synchronous outbound HTTP client
// ----------------------------------------------------------------------------

/// Send a single outbound HTTP/HTTPS request via `wasi:http/outgoing-handler@0.2`.
#[cfg(feature = "p2")]
pub fn send(request: OutboundRequest) -> Result<OutboundResponse, HttpError> {
    let mut results = send_all(vec![request]);
    results
        .pop()
        .unwrap_or(Err(HttpError::InvalidRequest("empty request".to_owned())))
}

/// Send multiple outbound HTTP/HTTPS requests concurrently via `wasi:io/poll`.
///
/// Results are returned in the exact same order as `requests`. Both response headers and streaming
/// response bodies are multiplexed concurrently without spinning CPU `Fuel`.
#[cfg(all(feature = "p2", target_arch = "wasm32"))]
pub fn send_all(requests: Vec<OutboundRequest>) -> Vec<Result<OutboundResponse, HttpError>> {
    wasi_p2_client::send_all_impl(requests)
}

#[cfg(all(feature = "p2", not(target_arch = "wasm32")))]
pub fn send_all(requests: Vec<OutboundRequest>) -> Vec<Result<OutboundResponse, HttpError>> {
    requests
        .into_iter()
        .map(|req| {
            parse_http_url(&req.url)?;
            Err(HttpError::UnsupportedTarget)
        })
        .collect()
}

#[cfg(all(feature = "p2", target_arch = "wasm32"))]
mod wasi_p2_client {
    use std::io::Write as _;

    use wasip2::http::outgoing_handler;
    use wasip2::http::types::{
        ErrorCode, Fields, FutureIncomingResponse, IncomingBody, Method as WasiMethod,
        OutgoingBody, OutgoingRequest, RequestOptions, Scheme as WasiScheme,
    };
    use wasip2::io::poll::{self, Pollable};
    use wasip2::io::streams::{InputStream, StreamError};

    use super::{HttpError, OutboundRequest, OutboundResponse, ParsedScheme, parse_http_url};
    use crate::{Headers, Method};

    const READ_CHUNK_SIZE: u64 = 64 * 1024;

    // Field order guarantees child WASI resources (`pollable`, `stream`) drop BEFORE their parent
    // resources (`future`, `body`).
    enum Slot {
        Empty,
        WaitingResponse {
            pollable: Pollable,
            future: FutureIncomingResponse,
        },
        ReadingBody {
            pollable: Pollable,
            stream: InputStream,
            body: IncomingBody,
            status: u16,
            headers: Headers,
            buf: Vec<u8>,
        },
        Done(Result<OutboundResponse, HttpError>),
    }

    pub fn send_all_impl(
        requests: Vec<OutboundRequest>,
    ) -> Vec<Result<OutboundResponse, HttpError>> {
        if requests.is_empty() {
            return Vec::new();
        }

        let mut slots: Vec<Slot> = requests
            .into_iter()
            .map(|req| match start_request(req) {
                Ok(future) => {
                    let pollable = future.subscribe();
                    Slot::WaitingResponse { pollable, future }
                }
                Err(err) => Slot::Done(Err(err)),
            })
            .collect();

        loop {
            let mut active_indices: Vec<usize> = Vec::new();
            let mut pollables: Vec<&Pollable> = Vec::new();

            for (idx, slot) in slots.iter().enumerate() {
                match slot {
                    Slot::WaitingResponse { pollable, .. } | Slot::ReadingBody { pollable, .. } => {
                        active_indices.push(idx);
                        pollables.push(pollable);
                    }
                    Slot::Done(_) | Slot::Empty => {}
                }
            }

            if active_indices.is_empty() {
                break;
            }

            let ready_positions = poll::poll(&pollables);
            drop(pollables);

            for ready_pos in ready_positions {
                let slot_idx = active_indices[ready_pos as usize];
                advance_slot(&mut slots[slot_idx]);
            }
        }

        slots
            .into_iter()
            .map(|slot| match slot {
                Slot::Done(res) => res,
                _ => Err(HttpError::Network(
                    "outbound request terminated unexpectedly".to_owned(),
                )),
            })
            .collect()
    }

    fn start_request(req: OutboundRequest) -> Result<FutureIncomingResponse, HttpError> {
        let parsed = parse_http_url(&req.url)?;

        let fields = Fields::new();
        for (name, value) in req.headers.entries() {
            fields.append(name, value).map_err(|err| {
                HttpError::InvalidRequest(format!("invalid header '{name}': {err:?}"))
            })?;
        }
        if !req.body.is_empty() && req.headers.get("content-length").is_none() {
            let len = req.body.len().to_string();
            fields
                .append("content-length", len.as_bytes())
                .map_err(|err| {
                    HttpError::InvalidRequest(format!("failed to set content-length: {err:?}"))
                })?;
        }

        let outgoing_req = OutgoingRequest::new(fields);
        outgoing_req
            .set_method(&to_wasi_method(&req.method))
            .map_err(|()| HttpError::InvalidRequest("invalid HTTP method".to_owned()))?;
        outgoing_req
            .set_scheme(Some(&match parsed.scheme {
                ParsedScheme::Http => WasiScheme::Http,
                ParsedScheme::Https => WasiScheme::Https,
            }))
            .map_err(|()| HttpError::InvalidUrl("invalid URL scheme".to_owned()))?;
        outgoing_req
            .set_authority(Some(&parsed.authority))
            .map_err(|()| HttpError::InvalidUrl("invalid URL authority".to_owned()))?;
        outgoing_req
            .set_path_with_query(Some(&parsed.path_and_query))
            .map_err(|()| HttpError::InvalidUrl("invalid URL path or query".to_owned()))?;

        let options = if let Some(ms) = req.timeout_ms {
            let ns = ms.saturating_mul(1_000_000);
            let opts = RequestOptions::new();
            let _ = opts.set_connect_timeout(Some(ns));
            let _ = opts.set_first_byte_timeout(Some(ns));
            let _ = opts.set_between_bytes_timeout(Some(ns));
            Some(opts)
        } else {
            None
        };

        if req.body.is_empty() {
            outgoing_handler::handle(outgoing_req, options).map_err(map_wasi_error)
        } else {
            let outgoing_body = outgoing_req.body().map_err(|()| {
                HttpError::InvalidRequest("failed to acquire outgoing request body".to_owned())
            })?;
            let future = outgoing_handler::handle(outgoing_req, options).map_err(map_wasi_error)?;

            let mut stream = outgoing_body.write().map_err(|()| {
                HttpError::InvalidRequest("failed to open outgoing request body stream".to_owned())
            })?;
            stream
                .write_all(&req.body)
                .and_then(|()| std::io::Write::flush(&mut stream))
                .map_err(|err| {
                    HttpError::Network(format!("failed to write request body: {err}"))
                })?;
            drop(stream);
            OutgoingBody::finish(outgoing_body, None).map_err(map_wasi_error)?;

            Ok(future)
        }
    }

    fn advance_slot(slot: &mut Slot) {
        let current = std::mem::replace(slot, Slot::Empty);
        match current {
            Slot::WaitingResponse { pollable, future } => {
                // Drop child pollable before inspecting or dropping `future`.
                drop(pollable);
                let Some(outer) = future.get() else {
                    let pollable = future.subscribe();
                    *slot = Slot::WaitingResponse { pollable, future };
                    return;
                };
                drop(future);

                let resp = match outer {
                    Ok(Ok(resp)) => resp,
                    Ok(Err(code)) => {
                        *slot = Slot::Done(Err(map_wasi_error(code)));
                        return;
                    }
                    Err(()) => {
                        *slot = Slot::Done(Err(HttpError::Network(
                            "duplicate read of future incoming response".to_owned(),
                        )));
                        return;
                    }
                };

                let status = resp.status();
                let headers = Headers::from_entries(resp.headers().entries());
                let body = match resp.consume() {
                    Ok(body) => body,
                    Err(()) => {
                        *slot = Slot::Done(Ok(OutboundResponse::new(status, headers, Vec::new())));
                        return;
                    }
                };
                let stream = match body.stream() {
                    Ok(stream) => stream,
                    Err(()) => {
                        let _ = IncomingBody::finish(body);
                        *slot = Slot::Done(Ok(OutboundResponse::new(status, headers, Vec::new())));
                        return;
                    }
                };
                let pollable = stream.subscribe();
                *slot = Slot::ReadingBody {
                    pollable,
                    stream,
                    body,
                    status,
                    headers,
                    buf: Vec::new(),
                };
            }
            Slot::ReadingBody {
                pollable,
                stream,
                body,
                status,
                headers,
                mut buf,
            } => match stream.read(READ_CHUNK_SIZE) {
                Ok(chunk) => {
                    buf.extend_from_slice(&chunk);
                    *slot = Slot::ReadingBody {
                        pollable,
                        stream,
                        body,
                        status,
                        headers,
                        buf,
                    };
                }
                Err(StreamError::Closed) => {
                    drop(pollable);
                    drop(stream);
                    let _ = IncomingBody::finish(body);
                    *slot = Slot::Done(Ok(OutboundResponse::new(status, headers, buf)));
                }
                Err(StreamError::LastOperationFailed(err)) => {
                    let msg = err.to_debug_string();
                    drop(pollable);
                    drop(stream);
                    drop(body);
                    *slot = Slot::Done(Err(HttpError::Network(msg)));
                }
            },
            other => {
                *slot = other;
            }
        }
    }

    fn to_wasi_method(method: &Method) -> WasiMethod {
        match method {
            Method::Get => WasiMethod::Get,
            Method::Head => WasiMethod::Head,
            Method::Post => WasiMethod::Post,
            Method::Put => WasiMethod::Put,
            Method::Delete => WasiMethod::Delete,
            Method::Connect => WasiMethod::Connect,
            Method::Options => WasiMethod::Options,
            Method::Trace => WasiMethod::Trace,
            Method::Patch => WasiMethod::Patch,
            Method::Other(other) => WasiMethod::Other(other.clone()),
        }
    }

    fn map_wasi_error(code: ErrorCode) -> HttpError {
        match code {
            ErrorCode::DestinationIpProhibited | ErrorCode::HttpRequestDenied => {
                HttpError::DestinationProhibited(format!("{code:?}"))
            }
            ErrorCode::ConnectionTimeout
            | ErrorCode::ConnectionReadTimeout
            | ErrorCode::ConnectionWriteTimeout
            | ErrorCode::DnsTimeout
            | ErrorCode::HttpResponseTimeout => HttpError::Timeout(format!("{code:?}")),
            ErrorCode::HttpRequestUriInvalid | ErrorCode::HttpRequestUriTooLong => {
                HttpError::InvalidUrl(format!("{code:?}"))
            }
            ErrorCode::HttpRequestMethodInvalid => HttpError::InvalidRequest(format!("{code:?}")),
            other => HttpError::Network(format!("{other:?}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{HttpError, OutboundRequest, ParsedScheme, parse_http_url, send_all};

    #[test]
    fn parses_ipv4_ipv6_and_query_http_urls() {
        let u1 = parse_http_url("https://api.example.com/v1/items?a=1&b=2#frag").unwrap();
        assert_eq!(u1.scheme, ParsedScheme::Https);
        assert_eq!(u1.authority, "api.example.com");
        assert_eq!(u1.path_and_query, "/v1/items?a=1&b=2");

        let u2 = parse_http_url("http://127.0.0.1:8080").unwrap();
        assert_eq!(u2.scheme, ParsedScheme::Http);
        assert_eq!(u2.authority, "127.0.0.1:8080");
        assert_eq!(u2.path_and_query, "/");

        let u3 = parse_http_url("http://[::1]:9000?k=v").unwrap();
        assert_eq!(u3.authority, "[::1]:9000");
        assert_eq!(u3.path_and_query, "/?k=v");

        assert!(matches!(
            parse_http_url("ftp://example.com/file"),
            Err(HttpError::InvalidUrl(_))
        ));
        assert!(matches!(
            parse_http_url("http:///no-host"),
            Err(HttpError::InvalidUrl(_))
        ));
    }

    #[cfg(feature = "p3")]
    #[test]
    fn host_target_p3_validates_urls_and_reports_unsupported_target() {
        use std::future::Future;
        use std::pin::pin;
        use std::task::{Context, Poll, Waker};

        let mut fut = pin!(send_all(vec![
            OutboundRequest::get("https://example.com/ok"),
            OutboundRequest::get("invalid-url"),
        ]));
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        let Poll::Ready(results) = fut.as_mut().poll(&mut cx) else {
            panic!("host stub send_all should resolve immediately");
        };
        assert_eq!(results.len(), 2);
        assert_eq!(
            results[0].as_ref().unwrap_err(),
            &HttpError::UnsupportedTarget
        );
        assert!(matches!(results[1], Err(HttpError::InvalidUrl(_))));
    }

    #[cfg(feature = "p2")]
    #[test]
    fn host_target_p2_validates_urls_and_reports_unsupported_target() {
        let results = send_all(vec![
            OutboundRequest::get("https://example.com/ok"),
            OutboundRequest::get("invalid-url"),
        ]);
        assert_eq!(results.len(), 2);
        assert_eq!(
            results[0].as_ref().unwrap_err(),
            &HttpError::UnsupportedTarget
        );
        assert!(matches!(results[1], Err(HttpError::InvalidUrl(_))));
    }
}
