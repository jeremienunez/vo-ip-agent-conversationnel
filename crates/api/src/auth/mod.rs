//! Who sends a request, and what they may do.
//!
//! | File     | Role                                                  |
//! |----------|-------------------------------------------------------|
//! | `claims` | What a token says of its bearer, and their rights     |
//! | `token`  | Sign and check the tokens (JWT, HS256)                |

mod claims;
mod token;

pub use claims::{Claims, Role};
pub use token::JwtKeys;
