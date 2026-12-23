use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::Query;
use axum::Json;
use serde::Deserialize;
use uuid::Uuid;

use voip_common::paging::PageRequest;

use super::ApiResult;
use crate::error::ApiError;

const MAX_PAGE_SIZE: u32 = 200;

/// A JSON body that may be wrong.
pub type Body<T> = Result<Json<T>, JsonRejection>;
/// `?page=1&page_size=20`, that may be wrong.
pub type PageParams = Result<Query<PageQuery>, QueryRejection>;

#[derive(Debug, Deserialize)]
pub struct PageQuery {
    page: Option<u32>,
    page_size: Option<u32>,
}

pub fn body<T>(body: Body<T>) -> ApiResult<T> {
    body.map(|Json(value)| value).map_err(|rejection| {
        ApiError::new(rejection.status(), "INVALID_BODY", rejection.body_text())
    })
}

pub fn page(params: PageParams) -> ApiResult<PageRequest> {
    let Query(query) = params.map_err(|rejection| ApiError::invalid(rejection.body_text()))?;
    let defaults = PageRequest::default();
    let page = query.page.unwrap_or(defaults.page);
    let page_size = query.page_size.unwrap_or(defaults.page_size);
    if page == 0 || page_size == 0 || page_size > MAX_PAGE_SIZE {
        return Err(ApiError::invalid(format!(
            "page starts at 1 and page_size goes from 1 to {MAX_PAGE_SIZE}"
        )));
    }
    Ok(PageRequest { page, page_size })
}

/// Identifier found in a URL.
pub fn id(value: &str) -> ApiResult<Uuid> {
    Uuid::parse_str(value).map_err(|_| ApiError::invalid("the identifier is not a UUID"))
}
