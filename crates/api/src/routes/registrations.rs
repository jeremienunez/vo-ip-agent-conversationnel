use axum::extract::State;
use axum::Json;

use super::input::{self, PageParams};
use super::ApiResult;
use crate::auth::Claims;
use crate::views::{page_info, Page, RegistrationView};
use crate::AppState;

/// Phones that can be called now.
pub async fn list(
    State(state): State<AppState>,
    claims: Claims,
    page: PageParams,
) -> ApiResult<Json<Page<RegistrationView>>> {
    claims.require_admin()?;
    let page = input::page(page)?;
    let list = state.signalling.registrations(&page).await?;
    Ok(Json(Page {
        items: list.registrations.into_iter().map(Into::into).collect(),
        page: page_info(list.page_info),
    }))
}
