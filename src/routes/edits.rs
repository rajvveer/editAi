use std::{path::PathBuf, time::Duration};

use axum::{Json, extract::Path as AxumPath, extract::State, http::StatusCode};
use serde_json::Value;
use tokio::{fs, time::sleep};
use tracing::error;
use uuid::Uuid;

use crate::{
    error::{ApiError, success},
    models::{CreateEdit, EditJob, JobStatus, now},
    state::AppState,
    storage::safe_file_name,
};

pub async fn create(
    State(state): State<AppState>,
    Json(input): Json<CreateEdit>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let prompt = input.prompt.trim();
    if prompt.len() < 3 || prompt.len() > 1_500 {
        return Err(ApiError::bad_request(
            "INVALID_PROMPT",
            "Describe the edit in 3 to 1500 characters.",
        ));
    }
    let source_name = safe_file_name(&input.source_url)?;
    let source_path = state.data_dir.join(source_name);
    if !source_path.is_file() {
        return Err(ApiError::not_found("The source image could not be found."));
    }

    let id = Uuid::new_v4();
    let job = EditJob {
        id,
        status: JobStatus::Queued,
        source_url: input.source_url,
        result_url: None,
        prompt: prompt.to_owned(),
        message: None,
        created_at: now(),
    };
    state.jobs.write().await.insert(id, job.clone());
    tokio::spawn(run_job(state, id, source_path));
    Ok(success(StatusCode::ACCEPTED, job))
}

pub async fn get(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<Uuid>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let job = state
        .jobs
        .read()
        .await
        .get(&id)
        .cloned()
        .ok_or_else(|| ApiError::not_found("That edit no longer exists."))?;
    Ok(success(StatusCode::OK, job))
}

pub async fn cancel(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<Uuid>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let mut jobs = state.jobs.write().await;
    let job = jobs
        .get_mut(&id)
        .ok_or_else(|| ApiError::not_found("That edit no longer exists."))?;
    if !matches!(job.status, JobStatus::Completed | JobStatus::Failed) {
        job.status = JobStatus::Cancelled;
    }
    Ok(success(StatusCode::OK, job.clone()))
}

async fn run_job(state: AppState, id: Uuid, source: PathBuf) {
    if set_status(&state, id, JobStatus::Preparing).await.is_none() {
        return;
    }
    sleep(Duration::from_millis(350)).await;
    if set_status(&state, id, JobStatus::Processing)
        .await
        .is_none()
    {
        return;
    }

    let prompt = match state.jobs.read().await.get(&id) {
        Some(job) if job.status != JobStatus::Cancelled => job.prompt.clone(),
        _ => return,
    };
    let output_name = format!("{id}-result.png");
    let output = state.data_dir.join(&output_name);
    if let Err(error) = state.provider.edit(&source, &prompt, &output).await {
        error!(%error, %id, "edit provider failed");
        if let Some(job) = state.jobs.write().await.get_mut(&id) {
            job.status = JobStatus::Failed;
            job.message = Some("We couldn't finish that edit. Try a different description.".into());
        }
        return;
    }

    if set_status(&state, id, JobStatus::Validating)
        .await
        .is_none()
    {
        let _ = fs::remove_file(output).await;
        return;
    }
    sleep(Duration::from_millis(300)).await;
    if image::open(&output).is_err() {
        if let Some(job) = state.jobs.write().await.get_mut(&id) {
            job.status = JobStatus::Failed;
            job.message = Some("The generated image did not pass quality checks.".into());
        }
        return;
    }

    if let Some(job) = state.jobs.write().await.get_mut(&id)
        && job.status != JobStatus::Cancelled
    {
        job.status = JobStatus::Completed;
        job.result_url = Some(format!("/files/{output_name}"));
    }
}

async fn set_status(state: &AppState, id: Uuid, status: JobStatus) -> Option<()> {
    let mut jobs = state.jobs.write().await;
    let job = jobs.get_mut(&id)?;
    if job.status == JobStatus::Cancelled {
        return None;
    }
    job.status = status;
    Some(())
}
