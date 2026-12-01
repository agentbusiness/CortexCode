//! `cortex-gateway`: the share gateway (`docs/BUILDER-PLAN.md` 8.5, 10.3; README.md).
//!
//! `cortex-gateway --config <gateway.toml>`: serves `https://<site>.<domain>` (a person's
//! published site: its files kept here, or forwarded to their computer over the mesh) and
//! `https://g-<token>.<domain>` (a guest link to a board), with one wildcard certificate.

mod access;
mod config;
mod http;
mod mesh;
mod store;
mod tls;

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

/// The gateway's secret (signs password cookies): 32 random bytes, `<data_dir>/secret.key`.
fn secret(data_dir: &std::path::Path) -> Result<Vec<u8>, String> {
    let file = data_dir.join("secret.key");
    if let Ok(text) = std::fs::read_to_string(&file)
        && let Ok(bytes) = hex::decode(text.trim())
        && bytes.len() == 32
    {
        return Ok(bytes);
    }
    let mut bytes = vec![0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| format!("no randomness for the gateway's secret: {e}"))?;
    let _ = std::fs::remove_file(&file);
    store::write_private(&file, hex::encode(&bytes).as_bytes()).map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    Ok(bytes)
}

fn main() -> ExitCode {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_env("CORTEX_LOG").unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"))).init();
    let mut args = std::env::args().skip(1);
    let mut config_path: Option<PathBuf> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" => config_path = args.next().map(PathBuf::from),
            "--version" => {
                println!("cortex-gateway {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("cortex-gateway: unknown argument {other}; usage: cortex-gateway --config <gateway.toml>");
                return ExitCode::from(2);
            }
        }
    }
    let Some(config_path) = config_path else {
        eprintln!("cortex-gateway: usage: cortex-gateway --config <gateway.toml>");
        return ExitCode::from(2);
    };
    let config = match config::Config::load(&config_path) {
        Ok(config) => config,
        Err(error) => {
            eprintln!("cortex-gateway: {error}");
            return ExitCode::from(2);
        }
    };
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("cortex-gateway: cannot start the runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(run(config)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("cortex-gateway: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(config: config::Config) -> Result<(), String> {
    std::fs::create_dir_all(&config.data_dir).map_err(|e| format!("cannot create {}: {e}", config.data_dir.display()))?;
    let store = store::Store::open(&config.data_dir, &config.blobs())?;
    let secret = secret(&config.data_dir)?;
    let certs = Arc::new(tls::Certs::default());
    tls::keep(config.clone(), certs.clone());
    let tls_config = tls::server_config(certs)?;
    let (gateway, router) = mesh::Gateway::start(config.clone(), store).await?;
    let http = Arc::new(http::Http { gateway, limits: http::Limits::default(), secret });
    tokio::spawn(http::serve_plain(config.http.clone()));
    tokio::spawn(http::serve_tls(http, config.https.clone(), tls_config));
    tracing::info!(domain = %config.domain, "the gateway serves");
    tokio::signal::ctrl_c().await.map_err(|e| e.to_string())?;
    let _ = router.shutdown().await;
    Ok(())
}
