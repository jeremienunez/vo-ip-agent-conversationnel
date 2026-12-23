//! What the service does.
//!
//! | File             | Role                                  |
//! |------------------|---------------------------------------|
//! | `phone_book`     | Which phones each subscriber is using |
//! | `limit_attempts` | Slow down those who guess passwords   |
//! | `calls`          | Ring, talk, hold, transfer, hang up   |

pub mod calls;
mod limit_attempts;
mod phone_book;

pub use limit_attempts::AttemptLimiter;
pub use phone_book::PhoneBook;
