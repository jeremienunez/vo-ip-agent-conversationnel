//! Audio packets (RFC 3550), and what they tell about the line.

mod packet;
mod quality;

pub use packet::{is_rtcp, set_payload_type, Header};
pub use quality::{QualityMeter, StreamQuality};
