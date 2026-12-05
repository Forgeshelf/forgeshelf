//! Per-request id, generated server-side and returned in `x-request-id`.

use actix_web::Error;
use actix_web::body::MessageBody;
use actix_web::dev::{ServiceRequest, ServiceResponse};
use actix_web::http::header::{HeaderName, HeaderValue};
use actix_web::middleware::Next;
use uuid::Uuid;

pub const HEADER: &str = "x-request-id";

tokio::task_local! {
    static REQUEST_ID: String;
}

/// Id of the request being handled, if called from inside one.
pub fn current() -> Option<String> {
    REQUEST_ID.try_with(Clone::clone).ok()
}

/// Middleware. The id is never taken from the incoming request, so a client
/// cannot forge log lines.
pub async fn assign(
    req: ServiceRequest,
    next: Next<impl MessageBody>,
) -> Result<ServiceResponse<impl MessageBody>, Error> {
    let id = Uuid::now_v7().to_string();
    let mut res = REQUEST_ID.scope(id.clone(), next.call(req)).await?;
    res.headers_mut().insert(
        HeaderName::from_static(HEADER),
        HeaderValue::from_str(&id).expect("a UUID is a valid header value"),
    );
    Ok(res)
}
