use std::future::Future;

use wasip3::http::types::{
    ErrorCode, Fields, Method as WasiMethod, Request as WasiRequest, Response as WasiResponse,
    Scheme as WasiScheme,
};
use wasip3::{wit_bindgen, wit_future, wit_stream};

use crate::{Headers, IntoResponse, Method, Request};

pub async fn handle_incoming_p3<F, Fut, R>(
    request: WasiRequest,
    handler: F,
) -> Result<WasiResponse, ErrorCode>
where
    F: FnOnce(Request) -> Fut,
    Fut: Future<Output = R>,
    R: IntoResponse,
{
    let req = convert_incoming_request(request).await;
    let resp = handler(req).await.into_response();

    let fields = Fields::new();
    for (name, value) in resp.headers().entries() {
        let _ = fields.append(name, value);
    }

    let status = resp.status();
    let body = resp.body().to_vec();

    if body.is_empty() {
        let (trailers_tx, trailers_rx) = wit_future::new(|| Ok(None));
        let (response, _tx_result) = WasiResponse::new(fields, None, trailers_rx);
        response
            .set_status_code(status)
            .map_err(|()| ErrorCode::InternalError(Some("invalid status code".to_owned())))?;
        drop(trailers_tx);
        return Ok(response);
    }

    let (mut body_tx, body_rx) = wit_stream::new();
    let (trailers_tx, trailers_rx) = wit_future::new(|| Ok(None));
    let (response, _tx_result) = WasiResponse::new(fields, Some(body_rx), trailers_rx);
    response
        .set_status_code(status)
        .map_err(|()| ErrorCode::InternalError(Some("invalid status code".to_owned())))?;

    // IMPORTANT:
    // Never assert `remaining.is_empty()` on `body_tx.write_all(...)`. When a client disconnects
    // mid-stream or a response is aborted early, `body_rx` drops and leaves unwritten bytes.
    wit_bindgen::spawn_local(async move {
        let _ = body_tx.write_all(body).await;
        drop(body_tx);
        drop(trailers_tx);
    });

    Ok(response)
}

async fn convert_incoming_request(request: WasiRequest) -> Request {
    let method = match request.get_method() {
        WasiMethod::Get => Method::Get,
        WasiMethod::Head => Method::Head,
        WasiMethod::Post => Method::Post,
        WasiMethod::Put => Method::Put,
        WasiMethod::Delete => Method::Delete,
        WasiMethod::Connect => Method::Connect,
        WasiMethod::Options => Method::Options,
        WasiMethod::Trace => Method::Trace,
        WasiMethod::Patch => Method::Patch,
        WasiMethod::Other(other) => Method::Other(other),
    };

    let path_with_query = request
        .get_path_with_query()
        .unwrap_or_else(|| "/".to_owned());

    let scheme = request.get_scheme().map(|scheme| match scheme {
        WasiScheme::Http => "http".to_owned(),
        WasiScheme::Https => "https".to_owned(),
        WasiScheme::Other(other) => other,
    });

    let authority = request.get_authority();
    let headers = Headers::from_entries(request.get_headers().copy_all());

    let (res_tx, res_rx) = wit_future::new(|| Ok(()));
    let (body_stream, trailers_rx) = WasiRequest::consume_body(request, res_rx);
    let body = body_stream.collect().await;
    let _ = trailers_rx.await;
    drop(res_tx);

    Request::new(method, path_with_query, scheme, authority, headers, body)
}
