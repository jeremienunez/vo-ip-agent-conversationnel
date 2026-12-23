use std::future::Future;
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::server::graceful::GracefulShutdown;
use hyper_util::service::TowerToHyperService;
use tokio::net::TcpListener;
use tracing::{debug, info, warn};

use voip_common::Result;

use crate::error::ApiError;
use crate::{router, AppState};

/// Pause when no connection can be accepted, for lack of open files.
const RETRY_DELAY: Duration = Duration::from_millis(100);

/// Serve the API until `stop` resolves, then finish the requests in progress.
///
/// A client that takes too long to send its request is disconnected: otherwise
/// a few of them would be enough to use up the open files.
pub async fn serve(
    listener: TcpListener,
    state: AppState,
    stop: impl Future<Output = ()>,
) -> Result<()> {
    info!(addr = %listener.local_addr()?, "REST API ready");
    let mut http = http1::Builder::new();
    http.timer(TokioTimer::new())
        .header_read_timeout(state.request_timeout);
    let routes = TowerToHyperService::new(router(state));
    let connections = GracefulShutdown::new();
    tokio::pin!(stop);
    loop {
        let stream = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => stream,
                Err(error) => {
                    warn!(%error, "connection not accepted");
                    tokio::time::sleep(RETRY_DELAY).await;
                    continue;
                }
            },
            () = &mut stop => break,
        };
        let connection = http.serve_connection(TokioIo::new(stream), routes.clone());
        let connection = connections.watch(connection);
        tokio::spawn(async move {
            if let Err(error) = connection.await {
                debug!(%error, "connection lost");
            }
        });
    }
    drop(listener);
    connections.shutdown().await;
    Ok(())
}

/// Middleware that gives up on a request whose body does not come.
pub async fn limit_time(State(limit): State<Duration>, request: Request, next: Next) -> Response {
    match tokio::time::timeout(limit, next.run(request)).await {
        Ok(response) => response,
        Err(_) => ApiError::new(
            StatusCode::REQUEST_TIMEOUT,
            "TIMEOUT",
            "the request took too long",
        )
        .into_response(),
    }
}
