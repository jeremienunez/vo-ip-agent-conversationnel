use serde::Serialize;

use voip_common::paging::PageInfo;
use voip_common::proto::common as pb;

/// One page of a list.
#[derive(Debug, Serialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub page: PageInfo,
}

/// Convert the page description of a gRPC answer.
pub fn page_info(info: Option<pb::PageInfo>) -> PageInfo {
    let info = info.unwrap_or_default();
    PageInfo {
        page: info.page,
        page_size: info.page_size,
        total_pages: info.total_pages,
        total_items: info.total_items,
        has_next: info.has_next,
        has_previous: info.has_previous,
    }
}
