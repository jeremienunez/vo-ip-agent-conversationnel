//! gRPC contracts, generated from the `proto` folder.
#![allow(clippy::all)]

pub mod common {
    tonic::include_proto!("voip.common");

    /// Date type used by every contract.
    pub use prost_types::Timestamp;
}

pub mod sip {
    tonic::include_proto!("voip.sip");
}
