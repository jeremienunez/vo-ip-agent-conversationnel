use voip_common::paging::{PageInfo, PageRequest};
use voip_common::proto::common as pb;

const MAX_PAGE_SIZE: u32 = 200;

/// Items of the page asked, and where it is in the list.
pub fn paginate<T>(items: Vec<T>, page: Option<pb::PageRequest>) -> (Vec<T>, pb::PageInfo) {
    let page = page.unwrap_or_default();
    let request = PageRequest {
        page: page.page.max(1),
        page_size: match page.page_size {
            0 => PageRequest::default().page_size,
            size => size.min(MAX_PAGE_SIZE),
        },
    };
    let info = PageInfo::new(&request, items.len() as u64);
    let items = items
        .into_iter()
        .skip(request.offset() as usize)
        .take(request.limit() as usize)
        .collect();
    let info = pb::PageInfo {
        page: info.page,
        page_size: info.page_size,
        total_pages: info.total_pages,
        total_items: info.total_items,
        has_next: info.has_next,
        has_previous: info.has_previous,
    };
    (items, info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_bounded() {
        let page = |page, page_size| {
            Some(pb::PageRequest {
                page,
                page_size,
                ..Default::default()
            })
        };
        let items: Vec<u32> = (0..500).collect();

        let (first, info) = paginate(items.clone(), None);
        assert_eq!(first.len(), 20);
        assert_eq!(info.total_items, 500);
        assert!(info.has_next && !info.has_previous);

        let (all, _) = paginate(items.clone(), page(1, u32::MAX));
        assert_eq!(all.len(), MAX_PAGE_SIZE as usize);

        let (last, info) = paginate(items.clone(), page(5, 100));
        assert_eq!(last, (400..500).collect::<Vec<_>>());
        assert!(!info.has_next);

        assert!(paginate(items, page(u32::MAX, 200)).0.is_empty());
    }
}
