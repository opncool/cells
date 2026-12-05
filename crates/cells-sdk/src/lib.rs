//! Unified Rust guest SDK for `cells` `wasm32-wasip2` HTTP components.
//!
//! # Default WASI 0.3 (`p3`) Async Contract
//!
//! By default (`features = ["json", "p3"]`), `cells-sdk` targets `wasi:http/handler@0.3.0`
//! (`wasip3 = "=0.9.0"`):
//!
//! ```ignore
//! use cells_sdk::{Request, Response};
//!
//! async fn handle(req: Request) -> Response {
//!     Response::text(200, format!("path={}", req.path()))
//! }
//!
//! cells_sdk::export!(handle);
//! ```
//!
//! Outbound HTTP requests use [`http::send`] and [`http::send_all`] natively with `.await`.
//!
//! # Stateless Coding Contract (`ephemeral` & `shared` Modes)
//!
//! The same compiled `.wasm` artifact can run in either `ephemeral` (fresh instance per
//! request) or `shared` (concurrent requests sharing an instance) using `execution.mode` in `cell.json`
//! without recompiling.
//!
//! To ensure zero cross-request leakage and safe mode switching:
//! - **NEVER** store request-scoped, user-scoped, or secret data in global `static` variables,
//!   `OnceLock`, `Mutex`, or thread-locals.
//! - Read configuration via `std::env::var` or request headers/body per request (only read-only
//!   immutable initialization tables or explicitly non-sensitive shared data belong in statics).
//! - **NEVER** `.await` `std::future::pending()` or custom futures that never yield to SDK async
//!   primitives. Use [`sleep_ms`] or [`http::send`] / [`http::send_all`] instead.
//!
//! # WASI 0.2 (`p2`) Target
//!
//! Synchronous cells targeting `wasi:http/proxy@0.2` can opt into `p2` via
//! `default-features = false, features = ["json", "p2"]` when this standard target is required.

#[cfg(all(feature = "p2", feature = "p3"))]
compile_error!(
    "features `p2` and `p3` are mutually exclusive; select `default-features = false, features = [\"json\", \"p2\"]` for WASI 0.2 cells"
);

#[cfg(not(any(feature = "p2", feature = "p3")))]
compile_error!("either feature `p3` (default) or `p2` must be enabled");

mod headers;
pub mod http;
mod request;
mod response;

#[cfg(all(target_arch = "wasm32", feature = "p2"))]
mod wasi_bridge;
#[cfg(all(target_arch = "wasm32", feature = "p3"))]
mod wasi_p3_bridge;

pub use headers::Headers;
pub use request::{Method, Request};
pub use response::{IntoResponse, Response};

#[cfg(all(target_arch = "wasm32", feature = "p2"))]
#[doc(hidden)]
pub use wasip2 as __wasip2;

#[cfg(all(target_arch = "wasm32", feature = "p3"))]
#[doc(hidden)]
pub use wasip3 as __wasip3;

/// Suspend the current async task for `ms` milliseconds.
///
/// Prefer this over `std::thread::sleep` (which blocks concurrent requests) and over
/// `std::future::pending()`.
#[cfg(feature = "p3")]
pub async fn sleep_ms(ms: u64) {
    #[cfg(target_arch = "wasm32")]
    {
        let ns = ms.saturating_mul(1_000_000);
        wasip3::clocks::monotonic_clock::wait_for(ns).await;
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        if ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }
    }
}

#[doc(hidden)]
pub mod __internal {
    #[cfg(all(target_arch = "wasm32", feature = "p2"))]
    pub use crate::wasi_bridge::handle_incoming;

    #[cfg(all(target_arch = "wasm32", feature = "p3"))]
    pub use crate::wasi_p3_bridge::handle_incoming_p3;

    #[cfg(all(not(target_arch = "wasm32"), feature = "p2"))]
    pub fn assert_handler_signature<F, R>(_handler: F)
    where
        F: FnOnce(crate::Request) -> R,
        R: crate::IntoResponse,
    {
    }

    #[cfg(all(not(target_arch = "wasm32"), feature = "p3"))]
    pub fn assert_async_handler_signature<F, Fut, R>(_handler: F)
    where
        F: FnOnce(crate::Request) -> Fut,
        Fut: std::future::Future<Output = R>,
        R: crate::IntoResponse,
    {
    }
}

/// Export an async Rust function `async fn(Request) -> impl IntoResponse` as a WASI 0.3
/// (`wasi:http/handler@0.3.0`) component.
#[cfg(feature = "p3")]
#[macro_export]
macro_rules! export {
    ($handler:path) => {
        #[cfg(target_arch = "wasm32")]
        const _: () = {
            struct __CellsGuest;

            impl $crate::__wasip3::exports::http::handler::Guest for __CellsGuest {
                async fn handle(
                    request: $crate::__wasip3::http::types::Request,
                ) -> ::core::result::Result<
                    $crate::__wasip3::http::types::Response,
                    $crate::__wasip3::http::types::ErrorCode,
                > {
                    $crate::__internal::handle_incoming_p3(request, $handler).await
                }
            }

            $crate::__wasip3::http::service::export!(
                __CellsGuest with_types_in $crate::__wasip3
            );
        };

        #[cfg(not(target_arch = "wasm32"))]
        const _: fn() = || {
            $crate::__internal::assert_async_handler_signature($handler);
        };
    };
}

/// Export a synchronous Rust function `fn(Request) -> impl IntoResponse` as a legacy WASI 0.2
/// (`wasi:http/proxy@0.2`) component.
#[cfg(feature = "p2")]
#[macro_export]
macro_rules! export {
    ($handler:path) => {
        #[cfg(target_arch = "wasm32")]
        const _: () = {
            struct __CellsGuest;

            impl $crate::__wasip2::exports::http::incoming_handler::Guest for __CellsGuest {
                fn handle(
                    request: $crate::__wasip2::http::types::IncomingRequest,
                    response_out: $crate::__wasip2::http::types::ResponseOutparam,
                ) {
                    $crate::__internal::handle_incoming(request, response_out, $handler);
                }
            }

            $crate::__wasip2::http::proxy::export!(
                __CellsGuest with_types_in $crate::__wasip2
            );
        };

        #[cfg(not(target_arch = "wasm32"))]
        const _: fn() = || {
            $crate::__internal::assert_handler_signature($handler);
        };
    };
}
