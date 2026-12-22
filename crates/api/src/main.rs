//! Command-line entry point of the REST API.
//!
//! - `voip-api` serves the API;
//! - `voip-api token <subject> [admin|agent] [seconds]` prints an access token.

use voip_api::auth::Role;
use voip_api::config::ApiConfig;
use voip_api::{serve, AppState};
use voip_common::{
    init_telemetry, shutdown_signal, types::ServiceConfig, Env, Metrics, Result, Storage, VoipError,
};

const USAGE: &str = "usage: voip-api [token <subject> [admin|agent] [seconds]]";
const DEFAULT_TOKEN_TTL: u32 = 3600;

#[tokio::main]
async fn main() -> Result<()> {
    let env = Env::process();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => run(&env).await,
        ["token", subject, options @ ..] if options.len() <= 2 => {
            let role = options
                .first()
                .map_or(Ok(Role::Agent), |role| role.parse::<Role>())?;
            let ttl = match options.get(1) {
                Some(ttl) => ttl
                    .parse()
                    .map_err(|_| VoipError::Validation(USAGE.into()))?,
                None => DEFAULT_TOKEN_TTL,
            };
            let keys = ApiConfig::jwt_from_env(&env)?;
            println!("{}", keys.issue(subject, role, ttl)?);
            Ok(())
        }
        ["--help" | "-h"] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => Err(VoipError::Validation(USAGE.into())),
    }
}

async fn run(env: &Env) -> Result<()> {
    let service = ServiceConfig::from_env(env, "voip-api");
    let config = ApiConfig::from_env(env)?;
    let _telemetry = init_telemetry(&service.name, &service)?;

    let storage = match &service.postgres_url {
        Some(url) => Some(Storage::connect(url).await?),
        None => None,
    };
    let state = AppState::new(&config, storage.clone(), &Metrics::new())?;
    let listener = tokio::net::TcpListener::bind(config.bind_addr)
        .await
        .map_err(|e| {
            VoipError::Config(format!(
                "API_BIND_ADDR: cannot listen on {}: {e}",
                config.bind_addr
            ))
        })?;
    serve(listener, state, async {
        if let Err(error) = shutdown_signal().await {
            tracing::error!(%error, "stop signals cannot be received");
        }
    })
    .await?;
    if let Some(storage) = storage {
        storage.close().await;
    }
    Ok(())
}
