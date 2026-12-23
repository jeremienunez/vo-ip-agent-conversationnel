//! The outside world, on both sides of the rules of `voip-core`.
//!
//! | Module       | Outside                       | Role                         |
//! |--------------|-------------------------------|------------------------------|
//! | `sip`        | Phones                        | Receive and place the calls  |
//! | `media`      | Phones                        | Carry the audio              |
//! | `accounts`   | Settings, PostgreSQL          | Know the subscribers         |
//! | `observers`  | Prometheus, NATS, PostgreSQL  | Tell what happens            |
//! | `grpc`       | REST API                      | Control interface            |
//! | `http_admin` | Operators                     | `/health` and `/metrics`     |

pub mod accounts;
pub mod grpc;
pub mod http_admin;
pub mod media;
pub mod observers;
pub mod sip;
