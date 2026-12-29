//! API error type: every error leaves the server as `{ "error": "..." }`.

use actix_web::http::StatusCode;
use actix_web::{HttpResponse, ResponseError};
use serde::Serialize;
use shelf_core::repository::PersistenceError;

#[derive(Debug)]
pub enum ApiError {
    BadRequest(String),
    Unauthorized(String),
    /// A package repository asking clients for HTTP Basic credentials
    /// (a read token as password).
    UnauthorizedBasic(String),
    /// Constant message: a 403 never tells whether the target exists.
    Forbidden,
    NotFound(String),
    Conflict(String),
    PayloadTooLarge(String),
    UnsupportedMediaType(String),
    /// Too many attempts: retry after this many seconds.
    TooManyRequests(String, u64),
    /// Busy for now: retry after this many seconds.
    Busy(String, u64),
    /// The forge failed to provide a file.
    BadGateway(String),
    /// A required background service is off.
    Unavailable(String),
    /// Logged with the request id; the client only sees a generic message.
    Internal(String),
}

impl ApiError {
    pub fn bad_request(msg: impl Into<String>) -> Self {
        Self::BadRequest(msg.into())
    }

    pub fn unauthorized(msg: impl Into<String>) -> Self {
        Self::Unauthorized(msg.into())
    }

    pub fn unauthorized_basic(msg: impl Into<String>) -> Self {
        Self::UnauthorizedBasic(msg.into())
    }

    pub fn not_found(msg: impl Into<String>) -> Self {
        Self::NotFound(msg.into())
    }

    pub fn forbidden() -> Self {
        Self::Forbidden
    }

    fn message(&self) -> &str {
        match self {
            Self::BadRequest(m)
            | Self::Unauthorized(m)
            | Self::UnauthorizedBasic(m)
            | Self::NotFound(m)
            | Self::Conflict(m)
            | Self::PayloadTooLarge(m)
            | Self::UnsupportedMediaType(m)
            | Self::Unavailable(m)
            | Self::BadGateway(m)
            | Self::TooManyRequests(m, _)
            | Self::Busy(m, _)
            | Self::Internal(m) => m,
            Self::Forbidden => "forbidden",
        }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    error: &'a str,
}

impl ResponseError for ApiError {
    fn status_code(&self) -> StatusCode {
        match self {
            Self::BadRequest(_) => StatusCode::BAD_REQUEST,
            Self::Unauthorized(_) | Self::UnauthorizedBasic(_) => StatusCode::UNAUTHORIZED,
            Self::Forbidden => StatusCode::FORBIDDEN,
            Self::NotFound(_) => StatusCode::NOT_FOUND,
            Self::Conflict(_) => StatusCode::CONFLICT,
            Self::PayloadTooLarge(_) => StatusCode::PAYLOAD_TOO_LARGE,
            Self::UnsupportedMediaType(_) => StatusCode::UNSUPPORTED_MEDIA_TYPE,
            Self::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            Self::BadGateway(_) => StatusCode::BAD_GATEWAY,
            Self::TooManyRequests(..) => StatusCode::TOO_MANY_REQUESTS,
            Self::Busy(..) => StatusCode::SERVICE_UNAVAILABLE,
            Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    fn error_response(&self) -> HttpResponse {
        let error = match self {
            Self::Internal(detail) => {
                let request = crate::request_id::current().unwrap_or_default();
                log::error!("internal error [{request}]: {detail}");
                "internal server error"
            }
            other => other.message(),
        };
        let mut resp = HttpResponse::build(self.status_code());
        if let Self::TooManyRequests(_, secs) | Self::Busy(_, secs) = self {
            resp.insert_header((actix_web::http::header::RETRY_AFTER, secs.to_string()));
        }
        if matches!(self, Self::UnauthorizedBasic(_)) {
            resp.insert_header((
                actix_web::http::header::WWW_AUTHENTICATE,
                r#"Basic realm="Forgeshelf", charset="UTF-8""#,
            ));
        }
        resp.json(ErrorBody { error })
    }
}

impl From<PersistenceError> for ApiError {
    fn from(err: PersistenceError) -> Self {
        match err {
            PersistenceError::NotFound => Self::not_found("resource not found"),
            PersistenceError::UniqueViolation(m) => Self::Conflict(m),
            PersistenceError::Conflict(m) => Self::Conflict(m),
            PersistenceError::LastAdmin => Self::bad_request("the last administrator must stay"),
            PersistenceError::Mapping(m) | PersistenceError::Db(m) => Self::Internal(m),
        }
    }
}

#[cfg(test)]
mod tests {
    use actix_web::ResponseError;
    use actix_web::body::to_bytes;

    use super::ApiError;

    async fn body_of(err: ApiError) -> (u16, String) {
        let response = err.error_response();
        let status = response.status().as_u16();
        let bytes = to_bytes(response.into_body()).await.unwrap();
        (status, String::from_utf8(bytes.to_vec()).unwrap())
    }

    #[actix_web::test]
    async fn internal_errors_never_reach_the_client() {
        let (status, body) = body_of(ApiError::Internal("no such column: x".into())).await;
        assert_eq!(status, 500);
        assert_eq!(body, r#"{"error":"internal server error"}"#);
    }

    #[actix_web::test]
    async fn forbidden_has_a_constant_message() {
        let (status, body) = body_of(ApiError::forbidden()).await;
        assert_eq!(status, 403);
        assert_eq!(body, r#"{"error":"forbidden"}"#);
    }

    #[actix_web::test]
    async fn client_errors_keep_their_message() {
        let (status, body) = body_of(ApiError::bad_request("name must not be empty")).await;
        assert_eq!(status, 400);
        assert_eq!(body, r#"{"error":"name must not be empty"}"#);
    }

    #[actix_web::test]
    async fn busy_answers_503_with_a_retry_delay() {
        let response = ApiError::Busy("try again".into(), 5).error_response();
        assert_eq!(response.status().as_u16(), 503);
        assert_eq!(
            response
                .headers()
                .get(actix_web::http::header::RETRY_AFTER)
                .unwrap(),
            "5"
        );
    }
}
