use axum::{Json, extract::Path as AxumPath, extract::State, http::StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    error::{ApiError, success},
    models::{CreateProject, Project, now},
    state::AppState,
    storage::safe_file_name,
};

pub async fn list(State(state): State<AppState>) -> (StatusCode, Json<Value>) {
    let mut projects: Vec<_> = state.projects.read().await.values().cloned().collect();
    projects.sort_by_key(|project| std::cmp::Reverse(project.created_at));
    success(StatusCode::OK, projects)
}

pub async fn create(
    State(state): State<AppState>,
    Json(input): Json<CreateProject>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    safe_file_name(&input.preview_url)?;
    let project = Project {
        id: Uuid::new_v4(),
        title: input
            .title
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "Untitled edit".into()),
        preview_url: input.preview_url,
        created_at: now(),
    };
    state
        .projects
        .write()
        .await
        .insert(project.id, project.clone());
    Ok(success(StatusCode::CREATED, project))
}

pub async fn delete(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<Uuid>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    state
        .projects
        .write()
        .await
        .remove(&id)
        .ok_or_else(|| ApiError::not_found("That project no longer exists."))?;
    Ok(success(StatusCode::OK, json!({ "deleted": true })))
}
