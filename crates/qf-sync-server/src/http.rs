use crate::{Caller, Database, Error};
use axum::{
    extract::{rejection::JsonRejection, DefaultBodyLimit, Extension, Request, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use qf_core::sync::{
    ClockSample, ExchangeRequest, Rejection, ACCEPT_HEADER, ACCEPT_UNCHANGED, DEVICE_HEADER,
    MAX_HTTP_BYTES,
};
use serde::Serialize;
use std::sync::{Arc, Mutex};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

#[derive(Clone)]
struct App {
    database: Arc<Mutex<Database>>,
    slots: Arc<Semaphore>,
}

pub fn router(database: Database) -> Router {
    let app = App {
        database: Arc::new(Mutex::new(database)),
        slots: Arc::new(Semaphore::new(8)),
    };
    Router::new()
        .route("/health", get(health))
        .route("/v1/exchange", post(exchange))
        .layer(DefaultBodyLimit::max(MAX_HTTP_BYTES))
        .layer(middleware::from_fn_with_state(app.clone(), admission))
        .with_state(app)
}

// Bound requests before buffering JSON. Keep a cloned permit in the blocking
// worker: cancellation of an HTTP request does not cancel a SQLite transaction.
async fn admission(State(app): State<App>, mut request: Request, next: Next) -> Response {
    let permit = match app.slots.clone().try_acquire_owned() {
        Ok(p) => Arc::new(p),
        Err(_) => {
            return failure(
                StatusCode::SERVICE_UNAVAILABLE,
                "Server is busy. Retry the same command.".into(),
                None,
            )
        }
    };
    request.extensions_mut().insert(permit.clone());
    match tokio::time::timeout(std::time::Duration::from_secs(30), next.run(request)).await {
        Ok(response) => response,
        Err(_) => failure(
            StatusCode::REQUEST_TIMEOUT,
            "Request timed out. Retry the same command.".into(),
            None,
        ),
    }
}

async fn health(
    State(app): State<App>,
    Extension(permit): Extension<Arc<OwnedSemaphorePermit>>,
) -> StatusCode {
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        app.database.lock().map(|db| db.healthy()).unwrap_or(false)
    })
    .await
    .unwrap_or(false);
    if result {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    }
}

async fn exchange(
    State(app): State<App>,
    Extension(permit): Extension<Arc<OwnedSemaphorePermit>>,
    headers: HeaderMap,
    request: Result<Json<ExchangeRequest>, JsonRejection>,
) -> Response {
    let Some(caller) = caller(&headers) else {
        return response_error(Error::Unauthorized);
    };
    let Json(request) = match request {
        Ok(request) => request,
        Err(rejection) => return failure(rejection.status(), rejection.body_text(), None),
    };
    let result = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let mut database = app
            .database
            .lock()
            .map_err(|_| Error::Storage("database worker failed".into()))?;
        database.exchange(&caller, &request, ClockSample::now()?)
    })
    .await;
    match result {
        Ok(Ok(response)) => Json(response).into_response(),
        Ok(Err(error)) => response_error(error),
        Err(_) => response_error(Error::Storage("database worker stopped".into())),
    }
}

fn caller(headers: &HeaderMap) -> Option<Caller> {
    let header = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
    Some(Caller {
        token: header("authorization")?
            .strip_prefix("Bearer ")
            .filter(|token| !token.is_empty())?
            .to_owned(),
        device: header(DEVICE_HEADER)?.parse().ok()?,
        takes_unchanged: header(ACCEPT_HEADER)
            .is_some_and(|accepts| accepts.split(',').any(|a| a.trim() == ACCEPT_UNCHANGED)),
    })
}

/// How the server says no. Devices tell its word from a proxy's by both
/// fields being there, so both always are.
#[derive(Serialize)]
struct Failure {
    message: String,
    reason: Option<Rejection>,
}

fn failure(status: StatusCode, message: String, reason: Option<Rejection>) -> Response {
    (status, Json(Failure { message, reason })).into_response()
}

fn response_error(error: Error) -> Response {
    let message = error.to_string();
    match error {
        Error::Unauthorized => failure(StatusCode::UNAUTHORIZED, message, None),
        Error::ReceiptMismatch => failure(StatusCode::CONFLICT, message, None),
        Error::Protocol(reason) => {
            let status = match reason {
                Rejection::WrongDataset | Rejection::HistoryMismatch => StatusCode::CONFLICT,
                _ => StatusCode::BAD_REQUEST,
            };
            failure(status, message, Some(reason))
        }
        Error::Invalid(_) => failure(StatusCode::BAD_REQUEST, message, None),
        Error::Storage(_) => failure(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Sync storage is unavailable. Retry the same command.".into(),
            None,
        ),
    }
}
