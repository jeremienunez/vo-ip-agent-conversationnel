//! gRPC control interface (`voip.sip.SipService`).
//!
//! It is meant for the other services of the platform, which prove who they are
//! with `INTERNAL_GRPC_TOKEN`. The REST API is the public entry point.
//!
//! | File       | Role                                             |
//! |------------|--------------------------------------------------|
//! | `requests` | Answer each request of the contract              |
//! | `follow`   | Streams: progress of a call, events              |
//! | `convert`  | Domain objects to messages of the contract       |
//! | `paging`   | Lists returned page by page                      |

mod convert;
mod follow;
mod paging;
mod requests;

use std::sync::Arc;

use chrono::{DateTime, Utc};

use voip_core::domain::HomeDomain;
use voip_core::usecases::calls::{CallRegistry, CallService};
use voip_core::usecases::PhoneBook;

use super::observers::Broadcast;

/// What the control interface gives access to.
pub struct ControlApi {
    pub calls: Arc<CallService>,
    pub registry: Arc<CallRegistry>,
    pub phones: Arc<PhoneBook>,
    pub notices: Arc<Broadcast>,
    pub home: HomeDomain,
    pub service_name: String,
    pub started_at: DateTime<Utc>,
}
