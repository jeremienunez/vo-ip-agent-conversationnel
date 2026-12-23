//! JSON documents sent to the clients.

mod call;
mod page;
mod registration;

use chrono::DateTime;

use voip_common::proto::common::Timestamp;

pub use call::CallView;
pub use page::{page_info, Page};
pub use registration::RegistrationView;

/// RFC 3339 form of a protobuf date.
pub fn date(timestamp: Option<Timestamp>) -> Option<String> {
    let timestamp = timestamp?;
    let nanos = u32::try_from(timestamp.nanos).ok()?;
    DateTime::from_timestamp(timestamp.seconds, nanos).map(|date| date.to_rfc3339())
}
