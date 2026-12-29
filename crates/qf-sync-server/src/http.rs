//! The queue over HTTP. Anyone can get this far, so nothing is taken in of a
//! request before it is known to be a device's.

use crate::{clock, Caller, Database, Error};
use axum::{
    body::HttpBody,
    extract::{rejection::JsonRejection, DefaultBodyLimit, FromRequest, Request, State},
    http::{HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, RequestExt, Router,
};
use qf_core::sync::{
    ExchangeRequest, ExchangeResponse, Rejection, ACCEPT_HEADER, ACCEPT_UNCHANGED, DEVICE_HEADER,
    MAX_HTTP_BYTES,
};
use serde::Serialize;
use std::{
    future::{poll_fn, Future, IntoFuture},
    io,
    pin::Pin,
    sync::Arc,
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{oneshot, Mutex, Semaphore, SemaphorePermit},
};

/// How many requests are taken in at once. Each can be `MAX_HTTP_BYTES` long.
pub(crate) const SLOTS: usize = 8;
const DEADLINE: Duration = Duration::from_secs(30);
/// How long one who is refused may go on sending.
const PATIENCE: Duration = Duration::from_secs(3);
/// How long a server that is stopped waits for what is under way. Docker
/// kills one that takes ten seconds.
const GRACE: Duration = Duration::from_secs(3);

#[derive(Clone)]
struct App {
    database: Arc<Mutex<Database>>,
    slots: Arc<Semaphore>,
}

impl App {
    /// Do some work on the database, on a thread that may block. Those who
    /// wait go in turn, and one who has left by then is passed over. Work that
    /// has begun is finished, whoever leaves.
    ///
    /// A device is only told that storage failed, if it is still there. How is
    /// said here, for the operator.
    async fn with<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Database) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        let mut database = self.database.clone().lock_owned().await;
        tokio::task::spawn_blocking(move || {
            let result = work(&mut database);
            if let Err(Error::Storage(problem)) = &result {
                eprintln!("qf-sync-server: storage failed: {problem}");
            }
            result
        })
        .await
        .unwrap_or_else(|_| Err(Error::Storage("the work on the database stopped".into())))
    }

    /// Settle who asks, and only then whether there is a slot. A stranger costs
    /// one look-up in the database, and takes no slot that a device needs.
    async fn admit(&self, headers: &HeaderMap) -> Result<(Caller, SemaphorePermit<'_>), Refusal> {
        let caller = caller(headers).ok_or(Error::Unauthorized)?;
        let caller = self
            .with(move |database| database.authenticate(&caller).map(|()| caller))
            .await?;
        let slot = self.slots.try_acquire().map_err(|_| {
            Refusal::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "Server is busy. Retry the same command.",
            )
        })?;
        Ok((caller, slot))
    }
}

/// Serve until `stop`, and then what is under way. A connection on which the
/// rest of a request never comes would hold that up for ever, so it is not
/// waited for longer than `GRACE`. Such a one still has the database then: only
/// the end of the runtime lets go of it, and saves its clock.
pub async fn serve(
    database: Database,
    listener: TcpListener,
    stop: impl Future<Output = ()> + Send + 'static,
) -> io::Result<()> {
    let (stopping, stopped) = oneshot::channel();
    let serving = axum::serve(listener, router(database)).with_graceful_shutdown(async {
        stop.await;
        let _ = stopping.send(());
    });
    let overdue = async {
        let _ = stopped.await;
        tokio::time::sleep(GRACE).await;
    };
    tokio::select! {
        result = serving.into_future() => result,
        () = overdue => Ok(()),
    }
}

pub(crate) fn router(database: Database) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/v1/exchange", post(exchange))
        .layer(DefaultBodyLimit::max(MAX_HTTP_BYTES))
        .layer(middleware::from_fn(deadline))
        .with_state(App {
            database: Arc::new(Mutex::new(database)),
            slots: Arc::new(Semaphore::new(SLOTS)),
        })
}

async fn deadline(request: Request, next: Next) -> Response {
    match tokio::time::timeout(DEADLINE, next.run(request)).await {
        Ok(response) => response,
        Err(_) => Refusal::new(
            StatusCode::REQUEST_TIMEOUT,
            "Request timed out. Retry the same command.",
        )
        .into_response(),
    }
}

/// Takes no slot: a server that is busy is not one to be replaced.
async fn health(State(app): State<App>) -> StatusCode {
    match app.with(|database| database.check()).await {
        Ok(()) => StatusCode::OK,
        Err(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
}

/// The body is only taken in once the request is admitted.
async fn exchange(
    State(app): State<App>,
    request: Request,
) -> Result<Json<ExchangeResponse>, Refusal> {
    let (caller, _slot) = match app.admit(request.headers()).await {
        Ok(admitted) => admitted,
        Err(refusal) => {
            let_pass(request).await;
            return Err(refusal);
        }
    };
    let Json(request) = Json::<ExchangeRequest>::from_request(request, &()).await?;
    let response = app
        .with(move |database| database.exchange(&caller, &request, clock::now))
        .await?;
    Ok(Json(response))
}

/// Let the rest of a request go by, kept nowhere, before it is refused, but not
/// for longer than `PATIENCE`. The answer can be lost on one who is still
/// sending when the connection is closed, and a device that is not told goes on
/// asking.
async fn let_pass(request: Request) {
    let mut body = request.with_limited_body().into_body();
    let rest =
        async { while let Some(Ok(_)) = poll_fn(|cx| Pin::new(&mut body).poll_frame(cx)).await {} };
    let _ = tokio::time::timeout(PATIENCE, rest).await;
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

/// How the server says no. A device goes by the status: a 5xx, a 408 or a 429
/// passes, and any other stops it until its user acts. It tells the server's
/// word from a proxy's by both fields being there, so both always are.
#[derive(Serialize)]
struct Refusal {
    #[serde(skip)]
    status: StatusCode,
    message: String,
    reason: Option<Rejection>,
}

impl Refusal {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            reason: None,
        }
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        (self.status, Json(self)).into_response()
    }
}

impl From<JsonRejection> for Refusal {
    fn from(rejection: JsonRejection) -> Self {
        Self::new(rejection.status(), rejection.body_text())
    }
}

impl From<Error> for Refusal {
    fn from(error: Error) -> Self {
        let status = match &error {
            Error::Unauthorized => StatusCode::UNAUTHORIZED,
            Error::ReceiptMismatch
            | Error::Protocol(Rejection::WrongDataset | Rejection::HistoryMismatch) => {
                StatusCode::CONFLICT
            }
            Error::Protocol(_) | Error::Invalid(_) => StatusCode::BAD_REQUEST,
            Error::Storage(_) => {
                return Self::new(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Sync storage is unavailable. Retry the same command.",
                )
            }
        };
        let message = error.to_string();
        let reason = match error {
            Error::Protocol(reason) => Some(reason),
            _ => None,
        };
        Self {
            status,
            message,
            reason,
        }
    }
}
