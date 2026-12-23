use std::time::Instant;

use axum::extract::{MatchedPath, Request, State};
use axum::http::Method;
use axum::middleware::Next;
use axum::response::Response;

use voip_common::{Metrics, Result};

/// Requests counted and timed for Prometheus.
#[derive(Clone)]
pub struct RequestMetrics {
    total: prometheus::CounterVec,
    latency: prometheus::HistogramVec,
}

impl RequestMetrics {
    pub fn new(metrics: &Metrics) -> Result<Self> {
        Ok(Self {
            total: metrics.register_counter_vec(
                "voip_api_requests_total",
                "HTTP requests",
                &["method", "route", "status"],
            )?,
            latency: metrics.register_histogram_vec(
                "voip_api_request_duration_seconds",
                "HTTP request duration",
                &["method", "route"],
            )?,
        })
    }
}

/// A client may invent methods, and each value creates a time series.
fn method_label(method: &Method) -> &'static str {
    match *method {
        Method::GET => "GET",
        Method::POST => "POST",
        Method::DELETE => "DELETE",
        _ => "other",
    }
}

/// Middleware that measures every request.
pub async fn measure(
    State(metrics): State<RequestMetrics>,
    request: Request,
    next: Next,
) -> Response {
    let method = method_label(request.method());
    // The template of the route, never the URL: identifiers would create one
    // time series per call.
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| "unmatched".to_string(), |path| path.as_str().to_string());
    let started = Instant::now();
    let response = next.run(request).await;
    metrics
        .latency
        .with_label_values(&[method, &route])
        .observe(started.elapsed().as_secs_f64());
    metrics
        .total
        .with_label_values(&[method, &route, response.status().as_str()])
        .inc();
    response
}
