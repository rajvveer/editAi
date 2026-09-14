use crate::{
    error::{ApiError, success},
    models::{CreateProject, Project, now},
    routes::sessions::Owner,
    state::AppState,
    storage::{require_owned_file, safe_file_name},
};
use axum::{
    Extension, Json,
    extract::{Path, State},
    http::StatusCode,
};
use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use uuid::Uuid;

pub async fn list(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let db = state.database()?;
    let mut statement = db.prepare(
        "SELECT payload FROM projects WHERE owner=?1 ORDER BY created_at DESC, id DESC LIMIT 500",
    )?;
    let payloads = statement
        .query_map([owner.0], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let projects = payloads
        .iter()
        .map(|payload| serde_json::from_str::<Project>(payload))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(success(StatusCode::OK, projects))
}

pub async fn create(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Json(input): Json<CreateProject>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    safe_file_name(&input.preview_url)?;
    let title = input
        .title
        .unwrap_or_else(|| "Untitled edit".into())
        .trim()
        .to_owned();
    if title.is_empty() || title.chars().count() > 100 || title.chars().any(char::is_control) {
        return Err(ApiError::bad_request(
            "INVALID_TITLE",
            "Use a project title between 1 and 100 characters.",
        ));
    }
    let project = Project {
        id: Uuid::new_v4(),
        title,
        preview_url: input.preview_url,
        created_at: now(),
    };
    let db = state.database()?;
    owner.ensure_current(&db)?;
    require_owned_file(&db, &owner, &project.preview_url)?;
    let count: u64 = db.query_row(
        "SELECT count(*) FROM projects WHERE owner=?1",
        [&owner.0],
        |row| row.get(0),
    )?;
    if count >= 500 {
        return Err(ApiError::limit(
            "PROJECT_LIMIT",
            "Delete an old project before saving another.",
        ));
    }
    // Repeated Save requests for the same image are idempotent.
    let existing: Option<String> = db.query_row("SELECT payload FROM projects WHERE owner=?1 AND json_extract(payload,'$.preview_url')=?2 LIMIT 1", params![owner.0, project.preview_url], |row| row.get(0)).optional()?;
    if let Some(payload) = existing {
        return Ok(success(
            StatusCode::OK,
            serde_json::from_str::<Project>(&payload)?,
        ));
    }
    db.execute(
        "INSERT INTO projects(id,owner,created_at,payload) VALUES (?1,?2,?3,?4)",
        params![
            project.id.to_string(),
            owner.0,
            project.created_at,
            serde_json::to_string(&project)?
        ],
    )?;
    Ok(success(StatusCode::CREATED, project))
}

pub async fn delete(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let count = state.database()?.execute(
        "DELETE FROM projects WHERE id=?1 AND owner=?2",
        params![id.to_string(), owner.0],
    )?;
    if count == 0 {
        return Err(ApiError::not_found("That project no longer exists."));
    }
    Ok(success(StatusCode::OK, json!({"deleted":true})))
}
