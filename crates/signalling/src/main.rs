//! Command-line entry point of the signalling service.

use voip_common::{
    init_service, init_telemetry, shutdown_signal, types::ServiceConfig, ConsulRegistration, Env,
    Result, ServiceEndpoint, VoipError,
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
    let advertised_ip = sip.advertised_addr.ip();
    let mut service = SignallingService::start(sip, &context).await?;

    let consul = match &config.consul_addr {
        Some(addr) => {
            let endpoint = ServiceEndpoint {
                host: advertised_ip.to_string(),
                port: service.grpc_addr().port(),
                health_url: Some(format!(
                    "http://{advertised_ip}:{}/health",
                    service.admin_addr().port()
                )),
            };
            Some(ConsulRegistration::register(addr, &context.info, &endpoint).await?)
        }
        None => None,
    };

    let result = tokio::select! {
        result = shutdown_signal() => result,
        () = service.failed() => Err(VoipError::Internal("the SIP stack stopped".into())),
    };
    if let Some(consul) = consul {
        consul.deregister().await;
    }
    service.shut_down().await;
    if let Some(storage) = context.storage {
        storage.close().await;
    }
    result
}
