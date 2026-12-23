//! Room for the sockets.

use rustix::process::{getrlimit, setrlimit, Resource, Rlimit};
use tracing::{info, warn};

/// RTP and RTCP, for each of the two phones.
const SOCKETS_PER_CALL: u64 = 4;

/// Use every open file the system is ready to give. Programs often start with
/// 1024 of them, whereas they may have many more: only 250 calls would fit.
pub fn allow_as_many_as_possible() {
    let limit = getrlimit(Resource::Nofile);
    let raised = Rlimit {
        current: limit.maximum,
        maximum: limit.maximum,
    };
    if let Err(error) = setrlimit(Resource::Nofile, raised) {
        warn!(%error, "the limit of open files cannot be raised");
    }
    if let Some(files) = getrlimit(Resource::Nofile).current {
        let calls = files / SOCKETS_PER_CALL;
        info!(
            files,
            calls, "open files allowed, and calls they are enough for"
        );
    }
}
