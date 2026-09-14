use axum::{
    Extension, Json,
    extract::{Request, State},
    http::{StatusCode, header},
    middleware::Next,
    response::Response,
};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
    error::{ApiError, success},
    models::now,
    state::AppState,
};

#[derive(Clone)]
pub struct Owner(pub String, pub u64);

impl Owner {
    pub fn ensure_current(&self, db: &rusqlite::Connection) -> Result<(), ApiError> {
        let current: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?1 AND generation=?2)",
            params![self.0, self.1],
            |row| row.get(0),
        )?;
        if !current {
            return Err(ApiError::bad_request(
                "DATA_CLEARED",
                "Your online data changed during this request. Please try again.",
            ));
        }
        Ok(())
    }
}

fn token_hash(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.as_bytes()))
}

pub async fn authenticate(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let token = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|value| value.len() == 64)
        .ok_or_else(ApiError::unauthorized)?;
    let owner: Option<(String, u64)> = state
        .database()?
        .query_row(
            "SELECT id,generation FROM sessions WHERE token_hash=?1",
            [token_hash(token)],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let (id, generation) = owner.ok_or_else(ApiError::unauthorized)?;
    request.extensions_mut().insert(Owner(id, generation));
    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "private, no-store".parse().unwrap());
    response
        .headers_mut()
        .insert("x-content-type-options", "nosniff".parse().unwrap());
    Ok(response)
}

pub async fn create(State(state): State<AppState>) -> Result<(StatusCode, Json<Value>), ApiError> {
    let token = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let id = Uuid::new_v4().to_string();
    let day = now() / 86_400;
    let mut db = state.database()?;
    let tx = db.transaction()?;
    tx.execute("INSERT OR IGNORE INTO daily_usage(day) VALUES (?1)", [day])?;
    let sessions: u64 = tx.query_row(
        "SELECT sessions FROM daily_usage WHERE day=?1",
        [day],
        |row| row.get(0),
    )?;
    if sessions >= 500 {
        return Err(ApiError::limit(
            "SESSION_LIMIT",
            "New device connections are busy today. Please try again tomorrow.",
        ));
    }
    tx.execute(
        "INSERT INTO sessions(id, token_hash, created_at) VALUES (?1, ?2, ?3)",
        params![id, token_hash(&token), now()],
    )?;
    tx.execute(
        "UPDATE daily_usage SET sessions=sessions+1 WHERE day=?1",
        [day],
    )?;
    tx.commit()?;
    Ok(success(
        StatusCode::CREATED,
        json!({"token":token, "user_id":id, "remaining":state.daily_limit, "limit":state.daily_limit}),
    ))
}

pub async fn clear_data(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    tokio::task::spawn_blocking(move || -> Result<(), ApiError> {
        let db = state.database()?;
        db.execute(
            "UPDATE sessions SET generation=generation+1 WHERE id=?1",
            [&owner.0],
        )?;
        let names: Vec<String> = db
            .prepare("SELECT name FROM files WHERE owner=?1")?
            .query_map([&owner.0], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        db.execute("DELETE FROM jobs WHERE owner=?1", [&owner.0])?;
        db.execute("DELETE FROM projects WHERE owner=?1", [&owner.0])?;
        for name in names {
            crate::storage::safe_file_name(&format!("/files/{name}"))?;
            match std::fs::remove_file(state.media_dir.join(&name)) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    tracing::error!(%error, "failed to delete private image");
                    return Err(ApiError::internal());
                }
            }
            // Keep a failed deletion tracked so the request can be retried and retention can recover it.
            db.execute(
                "DELETE FROM files WHERE name=?1 AND owner=?2",
                params![name, owner.0],
            )?;
        }
        Ok(())
    })
    .await
    .map_err(|_| ApiError::internal())??;
    Ok(success(StatusCode::OK, json!({"deleted":true})))
}

pub async fn delete(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let _ = clear_data(State(state.clone()), Extension(owner.clone())).await?;
    state
        .database()?
        .execute("DELETE FROM sessions WHERE id=?1", [&owner.0])?;
    Ok(success(StatusCode::OK, json!({"deleted":true})))
}
