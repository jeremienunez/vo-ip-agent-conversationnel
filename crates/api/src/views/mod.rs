//! JSON documents sent to the clients.
//!
//! | File           | Role                          |
//! |----------------|-------------------------------|
//! | `call`         | A live or finished call       |
//! | `page`         | A list, returned page by page |
//! | `registration` | A registered phone            |

mod call;
mod page;
mod registration;

use voip_common::dates::{from_timestamp, rfc3339};
use voip_common::proto::common::Timestamp;

pub use call::CallView;
pub use page::{page_info, Page};
pub use registration::RegistrationView;

/// RFC 3339 form of a protobuf date.
pub fn date(timestamp: Option<Timestamp>) -> Option<String> {
    from_timestamp(timestamp?).map(rfc3339)
}
