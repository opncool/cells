use std::fmt;

use crate::Headers;

/// HTTP request method.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Method {
    Get,
    Head,
    Post,
    Put,
    Delete,
    Connect,
    Options,
    Trace,
    Patch,
    Other(String),
}

impl Method {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Get => "GET",
            Self::Head => "HEAD",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Delete => "DELETE",
            Self::Connect => "CONNECT",
            Self::Options => "OPTIONS",
            Self::Trace => "TRACE",
            Self::Patch => "PATCH",
            Self::Other(other) => other.as_str(),
        }
    }
}

impl fmt::Display for Method {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Strongly-typed HTTP request delivered to a `cells` Wasm handler.
#[derive(Debug, Clone)]
pub struct Request {
    method: Method,
    path_with_query: String,
    scheme: Option<String>,
    authority: Option<String>,
    headers: Headers,
    body: Vec<u8>,
}

impl Request {
    pub fn new(
        method: Method,
        path_with_query: impl Into<String>,
        scheme: Option<String>,
        authority: Option<String>,
        headers: Headers,
        body: Vec<u8>,
    ) -> Self {
        let path_with_query = path_with_query.into();
        let normalized = if path_with_query.is_empty() {
            "/".to_owned()
        } else {
            path_with_query
        };
        Self {
            method,
            path_with_query: normalized,
            scheme,
            authority,
            headers,
            body,
        }
    }

    pub fn method(&self) -> &Method {
        &self.method
    }

    /// Full stripped path and optional raw query string (e.g. `"/echo?k=v"` or `"/"`).
    pub fn path_with_query(&self) -> &str {
        &self.path_with_query
    }

    /// Request path without query string (e.g. `"/echo"` or `"/"`).
    pub fn path(&self) -> &str {
        match self.path_with_query.split_once('?') {
            Some((path, _)) if !path.is_empty() => path,
            Some(_) => "/",
            None => &self.path_with_query,
        }
    }

    /// Raw query string without leading `?`, if present.
    pub fn query(&self) -> Option<&str> {
        self.path_with_query.split_once('?').map(|(_, query)| query)
    }

    /// Parse raw query pairs (`key=value`) with basic percent-decoding.
    pub fn query_pairs(&self) -> Vec<(String, String)> {
        let Some(query) = self.query() else {
            return Vec::new();
        };
        query
            .split('&')
            .filter(|pair| !pair.is_empty())
            .map(|pair| match pair.split_once('=') {
                Some((k, v)) => (percent_decode(k), percent_decode(v)),
                None => (percent_decode(pair), String::new()),
            })
            .collect()
    }

    /// Return the first query parameter matching `key`.
    pub fn query_param(&self, key: &str) -> Option<String> {
        self.query_pairs()
            .into_iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    pub fn scheme(&self) -> Option<&str> {
        self.scheme.as_deref()
    }

    pub fn authority(&self) -> Option<&str> {
        self.authority.as_deref()
    }

    pub fn headers(&self) -> &Headers {
        &self.headers
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)
    }

    /// Trusted gateway-injected `x-request-id`.
    pub fn request_id(&self) -> Option<&str> {
        self.header("x-request-id")
    }

    /// Trusted gateway-injected `x-cells-owner`.
    pub fn owner(&self) -> Option<&str> {
        self.header("x-cells-owner")
    }

    /// Trusted gateway-injected `x-cells-cell`.
    pub fn cell(&self) -> Option<&str> {
        self.header("x-cells-cell")
    }

    /// Trusted gateway-injected `x-forwarded-prefix`.
    pub fn forwarded_prefix(&self) -> Option<&str> {
        self.header("x-forwarded-prefix")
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

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let (Some(hi), Some(lo)) = (from_hex(bytes[i + 1]), from_hex(bytes[i + 2])) {
                    out.push((hi << 4) | lo);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            byte => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn from_hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{Headers, Method, Request};

    #[test]
    fn request_splits_path_and_query_and_reads_trusted_headers() {
        let mut headers = Headers::new();
        headers.set("x-request-id", b"req-1".to_vec());
        headers.set("x-cells-owner", b"demo".to_vec());
        headers.set("x-cells-cell", b"hello".to_vec());
        headers.set("x-forwarded-prefix", b"/demo/hello".to_vec());

        let req = Request::new(
            Method::Get,
            "/echo?k=hello%20world&flag=1",
            Some("http".to_owned()),
            Some("localhost".to_owned()),
            headers,
            b"payload".to_vec(),
        );

        assert_eq!(req.method().as_str(), "GET");
        assert_eq!(req.path(), "/echo");
        assert_eq!(req.query(), Some("k=hello%20world&flag=1"));
        assert_eq!(req.query_param("k").as_deref(), Some("hello world"));
        assert_eq!(req.query_param("flag").as_deref(), Some("1"));
        assert_eq!(req.request_id(), Some("req-1"));
        assert_eq!(req.owner(), Some("demo"));
        assert_eq!(req.cell(), Some("hello"));
        assert_eq!(req.forwarded_prefix(), Some("/demo/hello"));
        assert_eq!(req.text().unwrap(), "payload");
    }

    #[test]
    fn cell_identity_does_not_use_the_retired_header() {
        let mut headers = Headers::new();
        headers.set("x-cells-service", b"old-identity".to_vec());
        let request = Request::new(Method::Get, "/", None, None, headers, Vec::new());
        assert_eq!(request.cell(), None);
    }
}
