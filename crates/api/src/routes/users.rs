use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;

use voip_common::paging::PageInfo;
use voip_common::storage::{NewUser, User};

use super::input::{self, Body, PageParams};
use super::{admin_storage, ApiResult};
use crate::auth::Claims;
use crate::views::Page;
use crate::AppState;

pub async fn list(
    State(state): State<AppState>,
    claims: Claims,
    page: PageParams,
) -> ApiResult<Json<Page<User>>> {
    let (storage, page) = (admin_storage(&state, &claims)?, input::page(page)?);
    let (items, total) = storage.list_users(&page).await?;
    Ok(Json(Page {
        items,
        page: PageInfo::new(&page, total),
    }))
}

pub async fn create(
    State(state): State<AppState>,
    claims: Claims,
    body: Body<NewUser>,
) -> ApiResult<(StatusCode, Json<User>)> {
    let storage = admin_storage(&state, &claims)?;
    let user = storage.create_user(input::body(body)?).await?;
    Ok((StatusCode::CREATED, Json(user)))
}

pub async fn get(
    State(state): State<AppState>,
    claims: Claims,
    Path(id): Path<String>,
) -> ApiResult<Json<User>> {
    let storage = admin_storage(&state, &claims)?;
    Ok(Json(storage.get_user(input::id(&id)?).await?))
}

/// Delete a user, and the access of their devices.
pub async fn delete(
    State(state): State<AppState>,
    claims: Claims,
    Path(id): Path<String>,
) -> ApiResult<StatusCode> {
    let storage = admin_storage(&state, &claims)?;
    storage.delete_user(input::id(&id)?).await?;
    Ok(StatusCode::NO_CONTENT)
}
