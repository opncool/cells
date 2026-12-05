use std::io::{Read as _, Write as _};

use wasip2::http::types::{
    Fields, IncomingBody, IncomingRequest, Method as WasiMethod, OutgoingBody, OutgoingResponse,
    ResponseOutparam, Scheme as WasiScheme,
};

use crate::{Headers, IntoResponse, Method, Request};

pub fn handle_incoming<F, R>(request: IncomingRequest, response_out: ResponseOutparam, handler: F)
where
    F: FnOnce(Request) -> R,
    R: IntoResponse,
{
    let req = convert_incoming_request(request);
    let resp = handler(req).into_response();

    let fields = Fields::new();
    for (name, value) in resp.headers().entries() {
        let _ = fields.append(name, value);
    }

    let outgoing = OutgoingResponse::new(fields);
    let _ = outgoing.set_status_code(resp.status());
    let outgoing_body = outgoing
        .body()
        .expect("freshly constructed outgoing response always yields a body");

    ResponseOutparam::set(response_out, Ok(outgoing));

    if !resp.body().is_empty() {
        let mut stream = outgoing_body
            .write()
            .expect("freshly constructed outgoing body is writable");
        let _ = stream.write_all(resp.body());
        let _ = stream.flush();
        drop(stream);
    }

    let _ = OutgoingBody::finish(outgoing_body, None);
}

fn convert_incoming_request(request: IncomingRequest) -> Request {
    let method = match request.method() {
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

    let path_with_query = request.path_with_query().unwrap_or_else(|| "/".to_owned());

    let scheme = request.scheme().map(|scheme| match scheme {
        WasiScheme::Http => "http".to_owned(),
        WasiScheme::Https => "https".to_owned(),
        WasiScheme::Other(other) => other,
    });

    let authority = request.authority();
    let headers = Headers::from_entries(request.headers().entries());

    let mut body = Vec::new();
    if let Ok(incoming_body) = request.consume() {
        if let Ok(mut stream) = incoming_body.stream() {
            let _ = stream.read_to_end(&mut body);
            drop(stream);
        }
        let _ = IncomingBody::finish(incoming_body);
    }

    Request::new(method, path_with_query, scheme, authority, headers, body)
}
