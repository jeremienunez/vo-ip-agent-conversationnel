//! The words of the trade.
//!
//! | File      | Role                                        |
//! |-----------|---------------------------------------------|
//! | `address` | Who is called: a name in a domain           |
//! | `home`    | The names of this server                    |
//! | `phone`   | A registered phone, and where to reach it   |
//! | `call`    | A call: its state, its origin, how it ended |
//! | `quality` | What the parties heard: losses, jitter, MOS |

mod address;
mod call;
mod home;
mod phone;
mod quality;

pub use address::Address;
pub use call::{Call, CallEnd, CallOrigin, CallState, Transfer};
pub use home::HomeDomain;
pub use phone::{Phone, PhoneContact, Transport};
pub use quality::{CallQuality, LineQuality};
