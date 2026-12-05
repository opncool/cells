//! Minimal WASI 0.3 (`p3`) async hello/echo cell.
//!
//! # Statelessness Audit (`ephemeral` & `shared` Safe)
//!
//! Contains **ZERO** request-scoped global or `static` mutable state. Reads only the inbound
//! [`Request`] and per-request `std::env::var`, so the exact same compiled `.wasm` can switch
//! between `ephemeral` and `shared` execution modes purely via `cell.json`.

use std::collections::BTreeMap;

use cells_sdk::{Request, Response};
use serde::Serialize;

#[derive(Serialize)]
struct HelloBody<'a> {
    message: &'a str,
    path: &'a str,
    owner: Option<&'a str>,
    cell: Option<&'a str>,
    request_id: Option<&'a str>,
}

#[derive(Serialize)]
struct EchoBody<'a> {
    method: &'a str,
    path: &'a str,
    query: Option<&'a str>,
    path_with_query: &'a str,
    owner: Option<&'a str>,
    cell: Option<&'a str>,
    forwarded_prefix: Option<&'a str>,
    request_id: Option<&'a str>,
    env_cells_owner: Option<String>,
    env_count: usize,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    env: BTreeMap<String, Option<String>>,
    headers: BTreeMap<String, String>,
    body: String,
}

#[derive(Serialize)]
struct StatusBody<'a> {
    status: u16,
    source: &'a str,
    path: &'a str,
}

async fn handle(req: Request) -> Response {
    match req.path() {
        "/" | "/hello" => Response::json(
            200,
            &HelloBody {
                message: "hello from cells",
                path: req.path(),
                owner: req.owner(),
                cell: req.cell(),
                request_id: req.request_id(),
            },
        )
        .with_header("x-cell-demo", "hello"),
        "/echo" => {
            let mut headers = BTreeMap::new();
            for (name, value) in req.headers().iter_utf8() {
                headers.insert(name.to_ascii_lowercase(), value.to_owned());
            }

            // Only the demo's named, non-sensitive settings are safe to echo.
            // Request parameters never select environment variables to expose.
            let env = ["GREETING", "DEFAULT_LOCALE"]
                .into_iter()
                .map(|key| (key.to_owned(), std::env::var(key).ok()))
                .collect();

            let body = String::from_utf8_lossy(req.body()).into_owned();
            Response::json(
                200,
                &EchoBody {
                    method: req.method().as_str(),
                    path: req.path(),
                    query: req.query(),
                    path_with_query: req.path_with_query(),
                    owner: req.owner(),
                    cell: req.cell(),
                    forwarded_prefix: req.forwarded_prefix(),
                    request_id: req.request_id(),
                    env_cells_owner: std::env::var("CELLS_OWNER").ok(),
                    env_count: std::env::vars_os().count(),
                    env,
                    headers,
                    body,
                },
            )
            .with_header("x-cell-demo", "hello")
        }
        path if path.starts_with("/status/") => {
            let code = path
                .trim_start_matches("/status/")
                .parse::<u16>()
                .ok()
                .filter(|code| (100..=599).contains(code))
                .unwrap_or(400);
            Response::json(
                code,
                &StatusBody {
                    status: code,
                    source: "hello",
                    path,
                },
            )
            .with_header("x-cell-demo", "hello")
        }
        other => Response::json(
            404,
            &StatusBody {
                status: 404,
                source: "hello",
                path: other,
            },
        ),
    }
}

cells_sdk::export!(handle);

#[cfg(test)]
mod tests {
    use super::*;
    use cells_sdk::{Headers, Method};

    #[test]
    fn hello_and_echo_and_status_routes_work() {
        let mut headers = Headers::new();
        headers.set("x-cells-owner", b"demo".to_vec());
        headers.set("x-cells-cell", b"hello".to_vec());
        headers.set("x-request-id", b"req-1".to_vec());

        let hello_resp = futures::executor::block_on(handle(Request::new(
            Method::Get,
            "/hello",
            None,
            None,
            headers.clone(),
            Vec::new(),
        )));
        assert_eq!(hello_resp.status(), 200);
        let hello_json: serde_json::Value = serde_json::from_slice(hello_resp.body()).unwrap();
        assert_eq!(hello_json["message"], "hello from cells");
        assert_eq!(hello_json["owner"], "demo");
        assert_eq!(hello_json["cell"], "hello");

        let echo_resp = futures::executor::block_on(handle(Request::new(
            Method::Post,
            "/echo?k=v",
            None,
            None,
            headers,
            b"ping".to_vec(),
        )));
        assert_eq!(echo_resp.status(), 200);
        let echo_json: serde_json::Value = serde_json::from_slice(echo_resp.body()).unwrap();
        assert_eq!(echo_json["method"], "POST");
        assert_eq!(echo_json["query"], "k=v");
        assert_eq!(echo_json["body"], "ping");

        let status_resp = futures::executor::block_on(handle(Request::new(
            Method::Get,
            "/status/418",
            None,
            None,
            Headers::new(),
            Vec::new(),
        )));
        assert_eq!(status_resp.status(), 418);
    }

    #[test]
    fn echo_query_cannot_select_secret_environment_variables() {
        let response = futures::executor::block_on(handle(Request::new(
            Method::Get,
            "/echo?env=CELLS_SECRET,TOKEN,HOME",
            None,
            None,
            Headers::new(),
            Vec::new(),
        )));
        assert_eq!(response.status(), 200);
        let payload: serde_json::Value = serde_json::from_slice(response.body()).unwrap();
        let displayed = payload["env"].as_object().unwrap();
        assert_eq!(displayed.len(), 2);
        assert!(displayed.contains_key("GREETING"));
        assert!(displayed.contains_key("DEFAULT_LOCALE"));
        for key in ["CELLS_SECRET", "TOKEN", "HOME"] {
            assert!(!displayed.contains_key(key));
        }
    }
}
