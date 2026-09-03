use axum::{Json, extract::State, http::StatusCode};
use serde_json::{Value, json};

use crate::{error::success, state::AppState};

pub async fn health(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    success(
        StatusCode::OK,
        json!({ "status": "ok", "provider": state.provider.name() }),
    )
}

pub async fn credits() -> (StatusCode, Json<Value>) {
    success(StatusCode::OK, json!({ "remaining": 12, "plan": "guest" }))
}
