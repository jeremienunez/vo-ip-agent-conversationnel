use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;

use voip_common::storage::{Device, NewDevice};

use super::input::{self, Body};
use super::{admin_storage, ApiResult};
use crate::auth::Claims;
use crate::AppState;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewDeviceBody {
    username: String,
    password: String,
    #[serde(rename = "type")]
    kind: Option<String>,
}

/// Devices of a user.
pub async fn list(
    State(state): State<AppState>,
    claims: Claims,
    Path(user_id): Path<String>,
) -> ApiResult<Json<Vec<Device>>> {
    let storage = admin_storage(&state, &claims)?;
    let user = storage.get_user(input::id(&user_id)?).await?;
    Ok(Json(storage.list_devices(user.id).await?))
}

/// Give a SIP account to a user.
pub async fn create(
    State(state): State<AppState>,
    claims: Claims,
    Path(user_id): Path<String>,
    body: Body<NewDeviceBody>,
) -> ApiResult<(StatusCode, Json<Device>)> {
    let storage = admin_storage(&state, &claims)?;
    let device = input::body(body)?;
    let device = NewDevice {
        user_id: input::id(&user_id)?,
        username: device.username,
        realm: state.sip_domain.clone(),
        password: device.password,
        kind: device.kind,
    };
    let device = storage.create_device(device).await?;
    Ok((StatusCode::CREATED, Json(device)))
}

pub async fn delete(
    State(state): State<AppState>,
    claims: Claims,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let storage = admin_storage(&state, &claims)?;
    storage.delete_device(input::id(&id)?).await?;
    Ok(StatusCode::NO_CONTENT)
}
