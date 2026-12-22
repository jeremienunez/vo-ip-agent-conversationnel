//! Routes and handlers.

use std::time::Instant;

use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{DefaultBodyLimit, MatchedPath, Path, Query, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get};
use axum::{Json, Router};
use serde_json::{json, Value};

use voip_common::proto::common::{CallId, PageRequest as PageRequestPb, SipUri};
use voip_common::proto::sip as pb;
use voip_common::storage::{Device, NewDevice, NewUser, User};
use voip_common::types::{PageInfo, PageRequest};
use voip_common::{Storage, VoipError};

use crate::auth::{Claims, Role};
use crate::error::ApiError;
use crate::models::{
    date, page_info, parse_id, CallView, NewCall, NewDeviceBody, Page, PageQuery, RegistrationView,
};
use crate::AppState;

const MAX_BODY_BYTES: usize = 64 * 1024;

type ApiResult<T> = Result<T, ApiError>;

/// Build the HTTP routes.
pub fn router(state: AppState) -> Router {
    let v1 = Router::new()
        .route("/stats", get(stats))
        .route("/calls", get(list_calls).post(create_call))
        .route("/calls/:id", get(get_call).delete(end_call))
        .route("/history", get(history))
        .route("/registrations", get(registrations))
        .route("/users", get(list_users).post(create_user))
        .route("/users/:id", get(get_user).delete(delete_user))
        .route("/users/:id/devices", get(list_devices).post(create_device))
        .route("/devices/:id", delete(delete_device));
    Router::new()
        .route("/health", get(health))
        .route("/metrics", get(metrics))
        .route("/info", get(info))
        .nest("/api/v1", v1)
        .fallback(|| async { ApiError::new(StatusCode::NOT_FOUND, "NOT_FOUND", "unknown route") })
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(middleware::from_fn_with_state(state.clone(), measure))
        .with_state(state)
}

async fn measure(State(state): State<AppState>, request: Request, next: Next) -> Response {
    let method = request.method().to_string();
    // The template of the route, never the URL: identifiers would create one
    // time series per call.
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| "unmatched".to_string(), |path| path.as_str().to_string());
    let started = Instant::now();
    let response = next.run(request).await;
    state
        .latency
        .with_label_values(&[&method, &route])
        .observe(started.elapsed().as_secs_f64());
    state
        .requests
        .with_label_values(&[method.as_str(), &route, response.status().as_str()])
        .inc();
    response
}

/// Always answers 200 while the API runs: restarting it would not repair a
/// database or a signalling service that is down.
async fn health(State(state): State<AppState>) -> Json<Value> {
    let signalling = state
        .signalling
        .clone()
        .get_stats(pb::GetStatsRequest {})
        .await
        .is_ok();
    let postgres = match &state.storage {
        Some(storage) => Some(storage.ping().await.is_ok()),
        None => None,
    };
    let describe = |healthy: bool| if healthy { "healthy" } else { "unhealthy" };
    let healthy = signalling && postgres != Some(false);
    Json(json!({
        "status": if healthy { "healthy" } else { "degraded" },
        "version": voip_common::VERSION,
        "checks": {
            "signalling": describe(signalling),
            "postgres": postgres.map_or("disabled", describe),
        },
    }))
}

async fn metrics(State(state): State<AppState>) -> impl IntoResponse {
    (
        [(header::CONTENT_TYPE, "text/plain; version=0.0.4")],
        state.metrics.export(),
    )
}

async fn info() -> Json<Value> {
    Json(json!({ "service": "voip-api", "version": voip_common::VERSION }))
}

async fn stats(State(state): State<AppState>, _: Claims) -> ApiResult<Json<Value>> {
    let stats = state
        .signalling
        .clone()
        .get_stats(pb::GetStatsRequest {})
        .await?
        .into_inner();
    Ok(Json(json!({
        "active_calls": stats.active_calls,
        "registrations": stats.registrations,
        "media_sessions": stats.media_sessions,
        "signalling_started_at": date(stats.started_at),
    })))
}

/// Ring `from`, then `to`, and connect them.
async fn create_call(
    State(state): State<AppState>,
    claims: Claims,
    body: Result<Json<NewCall>, JsonRejection>,
) -> ApiResult<Response> {
    let call = json_body(body)?;
    if claims.role == Role::Agent && claims.sub != call.from {
        return Err(ApiError::forbidden(
            "an agent can only call from their own phone",
        ));
    }
    let uri = |user: String| {
        Some(SipUri {
            user,
            ..Default::default()
        })
    };
    let mut events = state
        .signalling
        .clone()
        .invite(pb::InviteRequest {
            from: uri(call.from),
            to: uri(call.to),
            ..Default::default()
        })
        .await?
        .into_inner();
    // The first event only acknowledges the call; clients follow it with GET.
    let id = events
        .message()
        .await?
        .and_then(|event| event.call_id)
        .ok_or_else(|| VoipError::Internal("the call has no identifier".into()))?
        .id;
    let location = format!("/api/v1/calls/{id}");
    Ok((
        StatusCode::ACCEPTED,
        [(header::LOCATION, location)],
        Json(json!({ "id": id, "state": "initiating" })),
    )
        .into_response())
}

/// Live calls. An agent only sees their own.
async fn list_calls(
    State(state): State<AppState>,
    claims: Claims,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> ApiResult<Json<Page<CallView>>> {
    let page = page_query(query)?;
    let filter_user = match claims.role {
        Role::Admin => String::new(),
        Role::Agent => claims.sub,
    };
    let list = state
        .signalling
        .clone()
        .list_calls(pb::ListCallsRequest {
            page: Some(page_to_proto(&page)),
            filter_user,
            ..Default::default()
        })
        .await?
        .into_inner();
    Ok(Json(Page {
        items: list.calls.into_iter().map(CallView::from).collect(),
        page: page_info(list.page_info),
    }))
}

/// A live call or, once finished, its record in the journal.
async fn get_call(
    State(state): State<AppState>,
    claims: Claims,
    Path(id): Path<String>,
) -> ApiResult<Json<CallView>> {
    let id = parse_id(&id)?;
    let live = live_call(&state, id).await;
    let call = match (live, &state.storage) {
        (Ok(call), _) => CallView::from(call),
        (Err(status), Some(storage)) if status.code() == tonic::Code::NotFound => {
            storage.get_call(id).await?.into()
        }
        (Err(status), _) => return Err(status.into()),
    };
    claims.require_party(&[user_of(&call.from), user_of(&call.to)])?;
    Ok(Json(call))
}

async fn end_call(
    State(state): State<AppState>,
    claims: Claims,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let id = parse_id(&id)?;
    let call = CallView::from(live_call(&state, id).await?);
    claims.require_party(&[user_of(&call.from), user_of(&call.to)])?;
    state
        .signalling
        .clone()
        .bye(pb::ByeRequest {
            call_id: call_id(id),
            reason: "ended through the API".into(),
        })
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Call journal, most recent first.
async fn history(
    State(state): State<AppState>,
    claims: Claims,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> ApiResult<Json<Page<CallView>>> {
    let (storage, page) = (admin_storage(&state, &claims)?, page_query(query)?);
    let (calls, total) = storage.list_calls(&page).await?;
    Ok(Json(Page {
        items: calls.into_iter().map(CallView::from).collect(),
        page: PageInfo::new(&page, total),
    }))
}

async fn registrations(
    State(state): State<AppState>,
    claims: Claims,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> ApiResult<Json<Page<RegistrationView>>> {
    claims.require_admin()?;
    let page = page_query(query)?;
    let list = state
        .signalling
        .clone()
        .list_registrations(pb::ListRegistrationsRequest {
            page: Some(page_to_proto(&page)),
            ..Default::default()
        })
        .await?
        .into_inner();
    Ok(Json(Page {
        items: list.registrations.into_iter().map(Into::into).collect(),
        page: page_info(list.page_info),
    }))
}

async fn list_users(
    State(state): State<AppState>,
    claims: Claims,
    query: Result<Query<PageQuery>, QueryRejection>,
) -> ApiResult<Json<Page<User>>> {
    let (storage, page) = (admin_storage(&state, &claims)?, page_query(query)?);
    let (items, total) = storage.list_users(&page).await?;
    Ok(Json(Page {
        items,
        page: PageInfo::new(&page, total),
    }))
}

async fn create_user(
    State(state): State<AppState>,
    claims: Claims,
    body: Result<Json<NewUser>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<User>)> {
    let user = admin_storage(&state, &claims)?
        .create_user(json_body(body)?)
        .await?;
    Ok((StatusCode::CREATED, Json(user)))
}

async fn get_user(
    State(state): State<AppState>,
    claims: Claims,
    Path(id): Path<String>,
) -> ApiResult<Json<User>> {
    let user = admin_storage(&state, &claims)?
        .get_user(parse_id(&id)?)
        .await?;
    Ok(Json(user))
}

async fn delete_user(
    State(state): State<AppState>,
    claims: Claims,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    admin_storage(&state, &claims)?
        .delete_user(parse_id(&id)?)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn list_devices(
    State(state): State<AppState>,
    claims: Claims,
    Path(user_id): Path<String>,
) -> ApiResult<Json<Vec<Device>>> {
    let storage = admin_storage(&state, &claims)?;
    let user = storage.get_user(parse_id(&user_id)?).await?;
    Ok(Json(storage.list_devices(user.id).await?))
}

async fn create_device(
    State(state): State<AppState>,
    claims: Claims,
    Path(user_id): Path<String>,
    body: Result<Json<NewDeviceBody>, JsonRejection>,
) -> ApiResult<(StatusCode, Json<Device>)> {
    let storage = admin_storage(&state, &claims)?;
    let device = json_body(body)?;
    let device = storage
        .create_device(NewDevice {
            user_id: parse_id(&user_id)?,
            username: device.username,
            realm: state.sip_domain.clone(),
            password: device.password,
            kind: device.kind,
        })
        .await?;
    Ok((StatusCode::CREATED, Json(device)))
}

async fn delete_device(
    State(state): State<AppState>,
    claims: Claims,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    admin_storage(&state, &claims)?
        .delete_device(parse_id(&id)?)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

fn admin_storage<'a>(state: &'a AppState, claims: &Claims) -> ApiResult<&'a Storage> {
    claims.require_admin()?;
    state
        .storage
        .as_ref()
        .ok_or_else(ApiError::database_disabled)
}

async fn live_call(state: &AppState, id: uuid::Uuid) -> Result<pb::Call, tonic::Status> {
    let request = pb::GetCallRequest {
        call_id: call_id(id),
    };
    let response = state.signalling.clone().get_call(request).await?;
    Ok(response.into_inner())
}

fn call_id(id: uuid::Uuid) -> Option<CallId> {
    Some(CallId {
        id: id.to_string(),
        ..Default::default()
    })
}

fn page_to_proto(page: &PageRequest) -> PageRequestPb {
    PageRequestPb {
        page: page.page,
        page_size: page.page_size,
        ..Default::default()
    }
}

/// `sip:alice@pbx` → `alice`
fn user_of(uri: &str) -> &str {
    uri.trim_start_matches("sip:")
        .split('@')
        .next()
        .unwrap_or_default()
}

fn json_body<T>(body: Result<Json<T>, JsonRejection>) -> ApiResult<T> {
    body.map(|Json(value)| value).map_err(|rejection| {
        ApiError::new(rejection.status(), "INVALID_BODY", rejection.body_text())
    })
}

fn page_query(query: Result<Query<PageQuery>, QueryRejection>) -> ApiResult<PageRequest> {
    let Query(query) = query.map_err(|rejection| ApiError::invalid(rejection.body_text()))?;
    query.try_into()
}
