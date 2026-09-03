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
    let app = app::router(state);

    let port = std::env::var("PORT")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(8787);
    let address = SocketAddr::from(([0, 0, 0, 0], port));
    info!(%address, "EditAI API listening");
    let listener = tokio::net::TcpListener::bind(address).await?;
    axum::serve(listener, app).await?;
    Ok(())
}
