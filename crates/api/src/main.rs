//! Command-line entry point of the REST API.
//!
//! - `voip-api` serves the API;
//! - `voip-api token <subject> [admin|agent] [seconds]` prints an access token.

// A service that carries calls does not stop on an error.
#![warn(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use voip_api::auth::Role;
use voip_api::config::ApiConfig;
use voip_api::{serve, AppState};
use voip_common::{
    init_telemetry, shutdown_signal, Env, Metrics, Result, ServiceConfig, Storage, VoipError,
};

const USAGE: &str = "usage: voip-api [token <subject> [admin|agent] [seconds]]";
const DEFAULT_TOKEN_TTL: u32 = 3600;

#[tokio::main]
async fn main() -> Result<()> {
    let env = Env::process();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        [] => run(&env).await,
        ["token", subject] => print_token(&env, subject, "agent", None),
        ["token", subject, role] => print_token(&env, subject, role, None),
        ["token", subject, role, ttl] => print_token(&env, subject, role, Some(ttl)),
        ["--help" | "-h"] => {
            println!("{USAGE}");
            Ok(())
        }
        _ => Err(VoipError::Validation(USAGE.into())),
    }
}

fn print_token(env: &Env, subject: &str, role: &str, ttl: Option<&str>) -> Result<()> {
    let role: Role = role.parse()?;
    let ttl = match ttl {
        Some(ttl) => ttl
            .parse()
            .map_err(|_| VoipError::Validation(USAGE.into()))?,
        None => DEFAULT_TOKEN_TTL,
    };
    let keys = ApiConfig::jwt_from_env(env)?;
    println!("{}", keys.issue(subject, role, ttl)?);
    Ok(())
}

async fn run(env: &Env) -> Result<()> {
    let service = ServiceConfig::from_env(env, "voip-api");
    let config = ApiConfig::from_env(env)?;
    let _telemetry = init_telemetry(&service.name, &service)?;

    let storage = match &service.postgres_url {
        Some(url) => Some(Storage::connect(url).await?),
        None => None,
    };
    let state = AppState::new(&config, storage.clone(), &Metrics::new()?)?;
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
