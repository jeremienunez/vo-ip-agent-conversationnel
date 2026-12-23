//! What the service does.

pub mod calls;
mod limit_attempts;
mod phone_book;

pub use limit_attempts::AttemptLimiter;
pub use phone_book::PhoneBook;
