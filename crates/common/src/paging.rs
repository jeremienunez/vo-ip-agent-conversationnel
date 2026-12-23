//! Lists are returned page by page.

use serde::Serialize;

/// Page asked by a client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageRequest {
    pub page: u32,
    pub page_size: u32,
}

impl Default for PageRequest {
    fn default() -> Self {
        Self {
            page: 1,
            page_size: 20,
        }
    }
}

impl PageRequest {
    /// Items to skip.
    pub fn offset(&self) -> u32 {
        self.page.saturating_sub(1).saturating_mul(self.page_size)
    }

    /// Items to return.
    pub fn limit(&self) -> u32 {
        self.page_size
    }
}

/// Position of a page in the whole list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PageInfo {
    pub page: u32,
    pub page_size: u32,
    pub total_pages: u32,
    pub total_items: u64,
    pub has_next: bool,
    pub has_previous: bool,
}

impl PageInfo {
    /// Describe the answer to `request`, in a list of `total_items`.
    pub fn new(request: &PageRequest, total_items: u64) -> Self {
        let total_pages = total_items
            .div_ceil(u64::from(request.page_size.max(1)))
            .try_into()
            .unwrap_or(u32::MAX);

        Self {
            page: request.page,
            page_size: request.page_size,
            total_pages,
            total_items,
            has_next: request.page < total_pages,
            has_previous: request.page > 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_are_located_in_the_list() {
        let request = PageRequest {
            page: 2,
            page_size: 10,
        };
        assert_eq!((request.offset(), request.limit()), (10, 10));
        let info = PageInfo::new(&request, 25);
        assert_eq!(info.total_pages, 3);
        assert!(info.has_next);
        assert!(info.has_previous);
    }

    #[test]
    fn page_arithmetic_does_not_overflow_or_divide_by_zero() {
        let last = PageRequest {
            page: u32::MAX,
            page_size: u32::MAX,
        };
        assert_eq!(last.offset(), u32::MAX);

        let empty = PageRequest {
            page: 1,
            page_size: 0,
        };
        assert_eq!(PageInfo::new(&empty, 3).total_pages, 3);
    }
}
