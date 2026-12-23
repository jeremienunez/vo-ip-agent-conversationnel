//! The REST API, in front of a real signalling service.
//!
//! | File             | What is tested                                      |
//! |------------------|-----------------------------------------------------|
//! | `access`         | Who may use the API                                 |
//! | `attacks`        | Hostile clients                                     |
//! | `calls`          | Calls started, followed, transferred and ended      |
//! | `concurrency`    | Many clients that do the same thing at once         |
//! | `administration` | Users, SIP accounts, registered phones, journal     |
//! | `program`        | The program itself: settings, tokens, orderly stop  |
//! | `support`        | The API started for a test, and its client          |

mod access;
mod administration;
mod attacks;
mod calls;
mod concurrency;
mod program;
mod support;
