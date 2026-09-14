use crate::{
    error::{ApiError, success},
    models::now,
    routes::sessions::Owner,
    state::AppState,
};
use axum::{Extension, Json, extract::State, http::StatusCode};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

fn capabilities(state: &AppState) -> Value {
    let provider = state.provider.name();
    json!({
        "reference_images": provider != "demo",
        "edit_region": true,
        "quality_modes": if provider == "demo" { Vec::<&str>::new() } else { vec!["quick", "standard", "detail"] },
        "seed": provider == "webhook",
        "preserve_identity": provider != "demo",
        "transparent_background": false,
    })
}

pub async fn health(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    success(
        StatusCode::OK,
        json!({"status":"ok", "provider":state.provider.name(), "capabilities":capabilities(&state)}),
    )
}

pub async fn ready(State(state): State<AppState>) -> Result<(StatusCode, Json<Value>), ApiError> {
    state
        .database()?
        .query_row("SELECT 1", [], |row| row.get::<_, u64>(0))?;
    state.provider.ready().await.map_err(|error| {
        tracing::warn!(%error, "provider readiness failed");
        ApiError::unavailable("The image provider is not ready yet.")
    })?;
    Ok(success(
        StatusCode::OK,
        json!({"status":"ready", "provider":state.provider.name(), "capabilities":capabilities(&state)}),
    ))
}

pub async fn credits(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let day = now() / 86_400;
    let used: u64 = state
        .database()?
        .query_row(
            "SELECT edits FROM owner_usage WHERE owner=?1 AND day=?2",
            params![owner.0, day],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or_default();
    Ok(success(
        StatusCode::OK,
        json!({"remaining":state.daily_limit.saturating_sub(used), "limit":state.daily_limit, "plan":"free", "resets_at":(day+1)*86_400}),
    ))
}
