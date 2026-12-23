//! Calls: the service stands between two phones and stays there, so that it
//! can bill, hold, transfer or cut (a "back-to-back user agent").
//!
//! Every call has its own task, the only place where its state changes. It
//! goes through these files:
//!
//! | File           | Role                                                 |
//! |----------------|------------------------------------------------------|
//! | `service`      | Entry points: receive, place, transfer, hang up      |
//! | `ringing`      | Make the phones of someone ring until one answers    |
//! | `conversation` | Two people talk: hold, codec changes, end            |
//! | `transfer`     | One of them leaves their place to someone else       |
//! | `messages`     | Pass on what a phone sends to the other one          |
//! | `reports`      | Tell a phone how the transfer it asked for is going  |
//! | `party`        | Someone in a call: their phone line and their audio  |
//! | `registry`     | The live calls, and what is announced about them     |

mod conversation;
mod messages;
mod party;
mod registry;
mod reports;
mod ringing;
mod service;
mod transfer;

pub use registry::CallRegistry;
pub use service::{CallRules, CallService, CallTools, IncomingCall};
