use axum::extract::State;
use axum::Json;

use voip_common::paging::PageInfo;

use super::input::{self, PageParams};
use super::{admin_storage, ApiResult};
use crate::auth::Claims;
use crate::views::{CallView, Page};
use crate::AppState;

/// Call journal, most recent first.
pub async fn list(
    State(state): State<AppState>,
    claims: Claims,
    page: PageParams,
) -> ApiResult<Json<Page<CallView>>> {
    let (storage, page) = (admin_storage(&state, &claims)?, input::page(page)?);
    let (calls, total) = storage.list_calls(&page).await?;
    Ok(Json(Page {
        items: calls.into_iter().map(CallView::from).collect(),
        page: PageInfo::new(&page, total),
    }))
}
