//! Command-line entry point of the signalling service.

use voip_common::{
    init_service, init_telemetry, shutdown_signal, types::ServiceConfig, Env, Result, VoipError,
};
use voip_signalling::config::SipConfig;
use voip_signalling::SignallingService;

#[tokio::main]
async fn main() -> Result<()> {
    let env = Env::process();
    let config = ServiceConfig::from_env(&env, "signalling-service");
    let sip = SipConfig::from_env(&env)?;
    let _telemetry = init_telemetry(&config.name, &config)?;

    let context = init_service(&config).await?;
    let mut service = SignallingService::start(sip, &context).await?;

    let result = tokio::select! {
        result = shutdown_signal() => result,
        () = service.failed() => Err(VoipError::Internal("the SIP stack stopped".into())),
    };
    service.shut_down().await;
    if let Some(storage) = context.storage {
        storage.close().await;
    }
    result
}
