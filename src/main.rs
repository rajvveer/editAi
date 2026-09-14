mod app;
mod error;
mod models;
mod providers;
mod routes;
mod state;
mod storage;

use std::{net::SocketAddr, path::PathBuf};

use anyhow::Result;
use state::AppState;
use tracing::info;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env()
                .add_directive("editai_api=info".parse()?),
        )
        .compact()
        .init();

    let data_dir =
        PathBuf::from(std::env::var("EDITAI_DATA_DIR").unwrap_or_else(|_| "data".into()));
    let state = AppState::new(data_dir).await?;
    info!(directory = %state.data_dir.display(), "Private storage initialized");
    let maintenance = state.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
            if let Err(error) = maintenance.cleanup().await {
                tracing::error!(%error, "image retention cleanup failed");
            }
        }
    });
    let app = app::router(state);

    let port = std::env::var("PORT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(8787);
    let address = SocketAddr::from(([0, 0, 0, 0], port));
    info!(%address, "EditAI API listening");
    let listener = tokio::net::TcpListener::bind(address).await?;
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            #[cfg(unix)]
            {
                let mut terminate =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                        .expect("install SIGTERM handler");
                tokio::select! { _ = tokio::signal::ctrl_c() => {}, _ = terminate.recv() => {} }
            }
            #[cfg(not(unix))]
            let _ = tokio::signal::ctrl_c().await;
            info!("Shutting down; unfinished edits are recovered as failed on restart");
        })
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests;
