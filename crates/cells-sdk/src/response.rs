use std::fmt;

use crate::Headers;

/// Strongly-typed HTTP response returned by a `cells` Wasm handler.
#[derive(Debug, Clone)]
pub struct Response {
    status: u16,
    headers: Headers,
    body: Vec<u8>,
}

impl Response {
    pub fn new(status: u16) -> Self {
        Self {
            status,
            headers: Headers::new(),
            body: Vec::new(),
        }
    }

    pub fn ok(body: impl Into<Vec<u8>>) -> Self {
        Self::new(200).with_body(body)
    }

    pub fn text(status: u16, body: impl Into<String>) -> Self {
        Self::new(status)
            .with_header("content-type", "text/plain; charset=utf-8")
            .with_body(body.into().into_bytes())
    }

    pub fn bytes(status: u16, content_type: &str, body: impl Into<Vec<u8>>) -> Self {
        Self::new(status)
            .with_header("content-type", content_type)
            .with_body(body)
    }

    #[cfg(feature = "json")]
    pub fn json<T: serde::Serialize>(status: u16, value: &T) -> Self {
        match serde_json::to_vec(value) {
            Ok(bytes) => Self::bytes(status, "application/json", bytes),
            Err(err) => Self::text(500, format!("failed to serialize json response: {err}")),
        }
    }

    pub fn with_status(mut self, status: u16) -> Self {
        self.status = status;
        self
    }

    pub fn with_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.set(name, value.into().into_bytes());
        self
    }

    pub fn append_header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.append(name, value.into().into_bytes());
        self
    }

    pub fn with_body(mut self, body: impl Into<Vec<u8>>) -> Self {
        self.body = body.into();
        self
    }

    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn headers(&self) -> &Headers {
        &self.headers
    }

    pub fn body(&self) -> &[u8] {
        &self.body
    }
}

/// Conversion trait allowing handlers to return `Response`, plain strings, or `Result<Response, E>`.
pub trait IntoResponse {
    fn into_response(self) -> Response;
}

impl IntoResponse for Response {
    fn into_response(self) -> Response {
        self
    }
}

impl IntoResponse for String {
    fn into_response(self) -> Response {
        Response::text(200, self)
    }
}

impl IntoResponse for &'static str {
    fn into_response(self) -> Response {
        Response::text(200, self)
    }
}

impl<T, E> IntoResponse for Result<T, E>
where
    T: IntoResponse,
    E: fmt::Display,
{
    fn into_response(self) -> Response {
        match self {
            Ok(ok) => ok.into_response(),
            Err(err) => Response::text(500, err.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{IntoResponse, Response};

    #[test]
    fn json_response_sets_content_type_and_status() {
        let resp = Response::json(201, &serde_json::json!({ "ok": true }))
            .with_header("x-cell-demo", "hello");
        assert_eq!(resp.status(), 201);
        assert_eq!(resp.headers().get("content-type"), Some("application/json"));
        assert_eq!(resp.headers().get("x-cell-demo"), Some("hello"));
        assert_eq!(resp.body(), br#"{"ok":true}"#);
    }

    #[test]
    fn result_error_converts_to_500_text_response() {
        let resp: Response = Result::<Response, &str>::Err("boom").into_response();
        assert_eq!(resp.status(), 500);
        assert_eq!(resp.body(), b"boom");
    }
}
