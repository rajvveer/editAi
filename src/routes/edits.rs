use crate::{
    error::{ApiError, success},
    models::{CreateEdit, EditJob, JobStatus, now},
    routes::sessions::Owner,
    state::AppState,
    storage::{MAX_IMAGE_BYTES, normalize_edit, owned_path, prepare_region},
};
use axum::{
    Extension, Json,
    extract::{Path, State},
    http::StatusCode,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use std::{path::PathBuf, time::Duration};
use tokio::sync::OwnedSemaphorePermit;
use uuid::Uuid;

fn read_job(db: &Connection, id: Uuid, owner: Option<&str>) -> Result<Option<EditJob>, ApiError> {
    let payload: Option<String> = db
        .query_row(
            "SELECT payload FROM jobs WHERE id=?1 AND (?2 IS NULL OR owner=?2)",
            params![id.to_string(), owner],
            |row| row.get(0),
        )
        .optional()?;
    payload
        .map(|value| serde_json::from_str(&value).map_err(Into::into))
        .transpose()
}
fn write_job(db: &Connection, job: &EditJob) -> Result<(), ApiError> {
    db.execute(
        "UPDATE jobs SET payload=?1 WHERE id=?2",
        params![serde_json::to_string(job)?, job.id.to_string()],
    )?;
    Ok(())
}
fn terminal(status: JobStatus) -> bool {
    matches!(
        status,
        JobStatus::Completed | JobStatus::Failed | JobStatus::Cancelled
    )
}

pub async fn create(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Json(mut input): Json<CreateEdit>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    input.options.validate()?;
    if input.options.seed.is_some() && state.provider.name() != "webhook" {
        return Err(ApiError::bad_request(
            "SEED_UNSUPPORTED",
            "This provider does not support a fixed variation seed.",
        ));
    }
    // Persist the actual seed, so a retry can reproduce the same local edit.
    if input.options.seed.is_none() && state.provider.name() == "webhook" {
        input.options.seed = Some((Uuid::new_v4().as_u128() as u32) & i32::MAX as u32);
    }
    let prompt = input.prompt.trim();
    if !(3..=1_500).contains(&prompt.chars().count()) || prompt.contains('\0') {
        return Err(ApiError::bad_request(
            "INVALID_PROMPT",
            "Describe the edit in 3 to 1500 characters.",
        ));
    }
    let source = owned_path(&state, &owner, &input.source_url)?;
    let reference = input
        .reference_url
        .as_deref()
        .map(|url| owned_path(&state, &owner, url))
        .transpose()?;
    if reference.is_some() && state.provider.name() == "demo" {
        return Err(ApiError::bad_request(
            "REFERENCE_UNSUPPORTED",
            "Reference images require a connected AI provider. Remove the reference to use demo mode.",
        ));
    }
    if !tokio::fs::try_exists(&source).await.unwrap_or(false) {
        return Err(ApiError::not_found("The source image could not be found."));
    }
    let queue_permit = state.queue.clone().try_acquire_owned().map_err(|_| {
        ApiError::limit(
            "SERVER_BUSY",
            "All edit slots are busy. Please try again shortly.",
        )
    })?;
    let job = EditJob {
        id: Uuid::new_v4(),
        status: JobStatus::Queued,
        source_url: input.source_url,
        reference_url: input.reference_url,
        result_url: None,
        prompt: prompt.to_owned(),
        options: input.options,
        message: None,
        created_at: now(),
    };
    {
        let mut db = state.database()?;
        let tx = db.transaction()?;
        owner.ensure_current(&tx)?;
        for url in std::iter::once(job.source_url.as_str()).chain(job.reference_url.as_deref()) {
            crate::storage::require_owned_file(&tx, &owner, url)?;
        }
        let day = now() / 86_400;
        tx.execute(
            "INSERT OR IGNORE INTO owner_usage(owner,day) VALUES (?1,?2)",
            params![owner.0, day],
        )?;
        tx.execute("INSERT OR IGNORE INTO daily_usage(day) VALUES (?1)", [day])?;
        let used: u64 = tx.query_row(
            "SELECT edits FROM owner_usage WHERE owner=?1 AND day=?2",
            params![owner.0, day],
            |row| row.get(0),
        )?;
        let global: u64 =
            tx.query_row("SELECT edits FROM daily_usage WHERE day=?1", [day], |row| {
                row.get(0)
            })?;
        if used >= state.daily_limit {
            return Err(ApiError::limit(
                "DAILY_LIMIT",
                "Today's free edit allowance is used up. It resets at midnight UTC.",
            ));
        }
        if global >= state.global_daily_limit {
            return Err(ApiError::limit(
                "SERVICE_DAILY_LIMIT",
                "Today's service edit capacity is used up. Please return tomorrow.",
            ));
        }
        let active: u64 = tx.query_row("SELECT count(*) FROM jobs WHERE owner=?1 AND json_extract(payload,'$.status') NOT IN ('completed','failed','cancelled')", [&owner.0], |row| row.get(0))?;
        if active >= 2 {
            return Err(ApiError::limit(
                "EDIT_IN_PROGRESS",
                "Finish or cancel your current edits before starting another.",
            ));
        }
        let total: u64 = tx.query_row("SELECT COALESCE(sum(size),0) FROM files", [], |row| {
            row.get(0)
        })?;
        if total + MAX_IMAGE_BYTES as u64 > state.max_storage_bytes {
            return Err(ApiError::unavailable(
                "Image storage is full. Please try again later.",
            ));
        }
        tx.execute(
            "INSERT INTO jobs(id,owner,created_at,payload) VALUES (?1,?2,?3,?4)",
            params![
                job.id.to_string(),
                owner.0,
                job.created_at,
                serde_json::to_string(&job)?
            ],
        )?;
        tx.execute(
            "UPDATE owner_usage SET edits=edits+1 WHERE owner=?1 AND day=?2",
            params![owner.0, day],
        )?;
        tx.execute("UPDATE daily_usage SET edits=edits+1 WHERE day=?1", [day])?;
        tx.commit()?;
    }
    tokio::spawn(run_job(
        state,
        owner,
        job.id,
        source,
        reference,
        queue_permit,
    ));
    Ok(success(StatusCode::ACCEPTED, job))
}

pub async fn get(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let job = read_job(&*state.database()?, id, Some(&owner.0))?
        .ok_or_else(|| ApiError::not_found("That edit no longer exists."))?;
    Ok(success(StatusCode::OK, job))
}

pub async fn cancel(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    Path(id): Path<Uuid>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let db = state.database()?;
    let mut job = read_job(&db, id, Some(&owner.0))?
        .ok_or_else(|| ApiError::not_found("That edit no longer exists."))?;
    if !terminal(job.status) {
        job.status = JobStatus::Cancelled;
        job.message = Some("The edit was cancelled.".into());
        write_job(&db, &job)?;
    }
    Ok(success(StatusCode::OK, job))
}

fn set_status(
    state: &AppState,
    id: Uuid,
    status: JobStatus,
    message: Option<&str>,
) -> Result<Option<EditJob>, ApiError> {
    let db = state.database()?;
    let Some(mut job) = read_job(&db, id, None)? else {
        return Ok(None);
    };
    if terminal(job.status) {
        return Ok(None);
    }
    job.status = status;
    job.message = message.map(str::to_owned);
    write_job(&db, &job)?;
    Ok(Some(job))
}

async fn run_job(
    state: AppState,
    owner: Owner,
    id: Uuid,
    source: PathBuf,
    reference: Option<PathBuf>,
    _queue_permit: OwnedSemaphorePermit,
) {
    let output_name = format!("{id}-result.png");
    let output = state.media_dir.join(&output_name);
    let outcome = process(&state, &owner, id, source, reference, &output_name, &output).await;
    // Context patches are private transient inputs, never published or retained as project files.
    let _ = tokio::fs::remove_file(state.media_dir.join(format!("{id}-context.png"))).await;
    match outcome {
        Ok(true) => {}
        other => {
            if let Err(error) = other {
                tracing::error!(?error, %id, "edit failed");
                if let Err(error) = set_status(
                    &state,
                    id,
                    JobStatus::Failed,
                    Some(
                        "We couldn't finish that edit. Please try again later or change the description.",
                    ),
                ) {
                    tracing::error!(?error, %id, "could not persist failed edit");
                }
            }
            let _ = tokio::fs::remove_file(&output).await;
        }
    }
}

async fn process(
    state: &AppState,
    owner: &Owner,
    id: Uuid,
    source: PathBuf,
    reference: Option<PathBuf>,
    output_name: &str,
    output: &std::path::Path,
) -> Result<bool, ApiError> {
    let _worker = state
        .workers
        .acquire()
        .await
        .map_err(|_| ApiError::internal())?;
    let Some(preparing) = set_status(state, id, JobStatus::Preparing, None)? else {
        return Ok(false);
    };
    let mut provider_source = source.clone();
    let mut provider_options = preparing.options.clone();
    if let Some(region) = preparing.options.region {
        provider_source = state.media_dir.join(format!("{id}-context.png"));
        prepare_region(&source, region, &provider_source)
            .await
            .map_err(|error| {
                tracing::error!(%error, %id, "could not prepare selected area");
                ApiError::internal()
            })?;
        // The model edits the actual context crop. Numeric full-image rectangles
        // alone cannot reliably bind a new object to a location in a diffusion model.
        provider_options.region = None;
        // Face-specific instructions can hallucinate a face when the crop contains
        // only a clipped shoulder. Use the shared visible-composition preservation
        // prompt for partial images; the outside original remains pixel-exact.
        provider_options.preserve_identity = false;
    }
    let Some(job) = set_status(state, id, JobStatus::Processing, None)? else {
        return Ok(false);
    };
    // Cancellation is durable immediately. Keep the worker permit until an already-running provider finishes, so cancellation cannot bypass GPU concurrency limits.
    tokio::time::timeout(
        Duration::from_secs(540),
        state.provider.edit(
            &provider_source,
            reference.as_deref(),
            &job.prompt,
            &provider_options,
            output,
        ),
    )
    .await
    .map_err(|_| ApiError::unavailable("The image provider timed out."))?
    .map_err(|error| {
        tracing::error!(%error, %id, "image provider failed");
        ApiError::internal()
    })?;
    if set_status(state, id, JobStatus::Validating, None)?.is_none() {
        return Ok(false);
    }
    let bytes = tokio::fs::read(output)
        .await
        .map_err(|_| ApiError::internal())?;
    let (_, _, size) = normalize_edit(bytes, &source, job.options.region, output)
        .await
        .map_err(|error| {
            tracing::error!(%error, %id, "provider output failed validation");
            ApiError::internal()
        })?;
    let mut db = state.database()?;
    let tx = db.transaction()?;
    let Some(mut job) = read_job(&tx, id, Some(&owner.0))? else {
        return Ok(false);
    };
    if terminal(job.status) {
        return Ok(false);
    }
    let total: u64 = tx.query_row("SELECT COALESCE(sum(size),0) FROM files", [], |row| {
        row.get(0)
    })?;
    if total + size > state.max_storage_bytes {
        return Err(ApiError::unavailable("Image storage is full."));
    }
    let count: u64 = tx.query_row(
        "SELECT count(*) FROM files WHERE owner=?1",
        [&owner.0],
        |row| row.get(0),
    )?;
    if count >= 200 {
        return Err(ApiError::limit(
            "STORAGE_LIMIT",
            "Your device image storage is full.",
        ));
    }
    tx.execute(
        "INSERT INTO files(name,owner,size,created_at) VALUES (?1,?2,?3,?4)",
        params![output_name, owner.0, size, now()],
    )?;
    job.status = JobStatus::Completed;
    job.result_url = Some(format!("/files/{output_name}"));
    write_job(&tx, &job)?;
    tx.commit()?;
    Ok(true)
}
