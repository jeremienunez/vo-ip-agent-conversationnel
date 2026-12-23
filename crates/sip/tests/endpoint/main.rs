//! Two endpoints of the SIP stack talk to each other, over real sockets.
//!
//! | File             | What is tested                                      |
//! |------------------|-----------------------------------------------------|
//! | `calls`          | Life of a call, over each transport                 |
//! | `authentication` | Challenges, on requests and on calls                |
//! | `transfer`       | One party sends the other to someone else           |
//! | `network`        | Messages lost, repeated, or that make no sense      |
//! | `support`        | The two phones                                      |

mod authentication;
mod calls;
mod network;
mod support;
mod transfer;
