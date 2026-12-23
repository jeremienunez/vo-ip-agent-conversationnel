use std::sync::Arc;

use tokio::sync::{mpsc, Semaphore};

use voip_core::domain::HomeDomain;
use voip_core::usecases::calls::CallService;
use voip_sip::Incoming;

use super::calls::CallDesk;
use super::identity::IdentityCheck;
use super::registrar::Registrar;

/// Requests handled at the same time. Beyond, they wait in the queue of the
/// SIP stack, which refuses new ones when it is full.
const PARALLELISM: usize = 256;

/// Receives the requests of the phones.
pub struct SipServer {
    registrar: Registrar,
    calls: CallDesk,
}

impl SipServer {
    pub fn new(
        registrar: Registrar,
        identity: Arc<IdentityCheck>,
        calls: Arc<CallService>,
        home: HomeDomain,
    ) -> Self {
        Self {
            registrar,
            calls: CallDesk {
                identity,
                calls,
                home,
            },
        }
    }

    /// Handle the requests until the SIP stack stops.
    pub async fn run(self, mut incoming: mpsc::Receiver<Incoming>) {
        let server = Arc::new(self);
        let slots = Arc::new(Semaphore::new(PARALLELISM));
        while let Some(request) = incoming.recv().await {
            let Ok(slot) = Arc::clone(&slots).acquire_owned().await else {
                return;
            };
            let server = Arc::clone(&server);
            tokio::spawn(async move {
                match request {
                    Incoming::Register(transaction) => {
                        server.registrar.receive(&transaction).await;
                    }
                    Incoming::Call(leg) => server.calls.receive(&leg).await,
                }
                drop(slot);
            });
        }
    }
}
