use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use tonic::Code;
use uuid::Uuid;

use super::input::{self, Body, PageParams};
use super::ApiResult;
use crate::auth::{Claims, Role};
use crate::error::ApiError;
use crate::views::{page_info, CallView, Page};
use crate::AppState;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewCall {
    /// SIP username whose phones ring first.
    from: String,
    /// SIP username to call next.
    to: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewTransfer {
    /// SIP username to call.
    to: String,
    /// Party who leaves the call: by default the agent who asks, or the callee
    /// for an administrator.
    by: Option<String>,
}

/// Ring `from`, then `to`, and connect them.
pub async fn create(
    State(state): State<AppState>,
    claims: Claims,
    body: Body<NewCall>,
) -> ApiResult<Response> {
    let call = input::body(body)?;
    if claims.role == Role::Agent && claims.sub != call.from {
        return Err(ApiError::forbidden(
            "an agent can only call from their own phone",
        ));
    }
    // Clients follow the call with GET.
    let id = state.signalling.call(call.from, call.to).await?;
    let location = format!("/api/v1/calls/{id}");
    Ok((
        StatusCode::ACCEPTED,
        [(header::LOCATION, location)],
        Json(json!({ "id": id, "state": "initiating" })),
    )
        .into_response())
}

/// Live calls. An agent only sees their own.
pub async fn list(
    State(state): State<AppState>,
    claims: Claims,
    page: PageParams,
) -> ApiResult<Json<Page<CallView>>> {
    let page = input::page(page)?;
    let user = match claims.role {
        Role::Admin => None,
        Role::Agent => Some(claims.sub),
    };
    let list = state.signalling.live_calls(&page, user).await?;
    Ok(Json(Page {
        items: list.calls.into_iter().map(CallView::from).collect(),
        page: page_info(list.page_info),
    }))
}

/// A live call or, once finished, its record in the journal.
pub async fn get(
    State(state): State<AppState>,
    claims: Claims,
    Path(id): Path<String>,
) -> ApiResult<Json<CallView>> {
    let id = input::id(&id)?;
    let call = match (state.signalling.live_call(id).await, &state.storage) {
        (Ok(call), _) => CallView::from(call),
        (Err(status), Some(storage)) if status.code() == Code::NotFound => {
            storage.get_call(id).await?.into()
        }
        (Err(status), _) => return Err(status.into()),
    };
    claims.require_party(&call.users())?;
    Ok(Json(call))
}

pub async fn end(
    State(state): State<AppState>,
    claims: Claims,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let id = input::id(&id)?;
    require_on_line(&state, &claims, id).await?;
    let reason = "ended through the API";
    state.signalling.hang_up(id, reason).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Replace one of the parties. They keep talking until the new one answers.
pub async fn transfer(
    State(state): State<AppState>,
    claims: Claims,
    Path(id): Path<String>,
    body: Body<NewTransfer>,
) -> ApiResult<StatusCode> {
    let id = input::id(&id)?;
    let NewTransfer { to, by } = input::body(body)?;
    require_on_line(&state, &claims, id).await?;
    let by = match claims.role {
        Role::Admin => by,
        Role::Agent if by.as_ref().is_some_and(|by| *by != claims.sub) => {
            return Err(ApiError::forbidden(
                "an agent can only give their own place",
            ));
        }
        Role::Agent => Some(claims.sub),
    };
    state.signalling.transfer(id, by, to).await?;
    Ok(StatusCode::ACCEPTED)
}

/// Only those who are in a call act on it, and no longer those who left it.
async fn require_on_line(state: &AppState, claims: &Claims, id: Uuid) -> ApiResult<()> {
    let call = state.signalling.live_call(id).await?;
    if call.on_line.is_empty() {
        // Nobody talks yet.
        return claims.require_party(&CallView::from(call).users());
    }
    let users: Vec<&str> = call.on_line.iter().map(String::as_str).collect();
    claims.require_party(&users)
}
