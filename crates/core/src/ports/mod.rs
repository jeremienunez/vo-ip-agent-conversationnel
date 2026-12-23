//! What the rules need from the outside world.
//!
//! | File          | Role                                              |
//! |---------------|---------------------------------------------------|
//! | `accounts`    | `AccountStore`: the subscribers and their secrets |
//! | `phone_lines` | `PhoneLines`: talk to the phones                  |
//! | `media`       | `MediaGateway`: carry the audio                   |
//! | `observer`    | `Observer`: be told what happens                  |

mod accounts;
mod media;
mod observer;
mod phone_lines;

pub use accounts::{AccountStore, AccountStoreError};
pub use media::{MediaError, MediaGateway, MediaId, MediaOffer};
pub use observer::{CallEvent, Notice, Observer, RegistrationEvent};
pub use phone_lines::{DialogName, LineError, LineEvent, LineEvents, LineId, PhoneLines};
