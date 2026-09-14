use crate::{
    error::{ApiError, success},
    models::now,
    routes::sessions::Owner,
    state::AppState,
    storage::{MAX_IMAGE_BYTES, normalize_image},
};
use axum::{
    Extension, Json,
    extract::{Multipart, State},
    http::StatusCode,
};
use rusqlite::params;
use serde_json::{Value, json};
use uuid::Uuid;

pub async fn upload(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let _permit = state.uploads.clone().try_acquire_owned().map_err(|_| {
        ApiError::limit(
            "UPLOAD_BUSY",
            "Other images are uploading. Please try again shortly.",
        )
    })?;
    {
        let db = state.database()?;
        let count: u64 = db.query_row(
            "SELECT count(*) FROM files WHERE owner=?1",
            [&owner.0],
            |row| row.get(0),
        )?;
        let total: u64 = db.query_row("SELECT COALESCE(sum(size),0) FROM files", [], |row| {
            row.get(0)
        })?;
        if count >= 200 {
            return Err(ApiError::limit(
                "STORAGE_LIMIT",
                "Your device has reached its image storage limit. Clear your online data in Settings.",
            ));
        }
        if total + MAX_IMAGE_BYTES as u64 > state.max_storage_bytes {
            return Err(ApiError::unavailable(
                "Image storage is full. Please try again later.",
            ));
        }
    }
    let bytes = tokio::time::timeout(std::time::Duration::from_secs(60), async {
        let field = multipart
            .next_field()
            .await
            .map_err(|_| {
                ApiError::bad_request("INVALID_UPLOAD", "The image upload could not be read.")
            })?
            .ok_or_else(|| ApiError::bad_request("IMAGE_REQUIRED", "Choose an image to upload."))?;
        if !matches!(field.name(), Some("image" | "file")) {
            return Err(ApiError::bad_request(
                "INVALID_UPLOAD",
                "Upload one image in the image field.",
            ));
        }
        let bytes = field.bytes().await.map_err(|_| {
            ApiError::bad_request("INVALID_IMAGE_SIZE", "Images must be no larger than 20 MB.")
        })?;
        if bytes.is_empty() || bytes.len() > MAX_IMAGE_BYTES {
            return Err(ApiError::bad_request(
                "INVALID_IMAGE_SIZE",
                "Images must be between 1 byte and 20 MB.",
            ));
        }
        if multipart
            .next_field()
            .await
            .map_err(|_| {
                ApiError::bad_request("INVALID_UPLOAD", "The image upload could not be read.")
            })?
            .is_some()
        {
            return Err(ApiError::bad_request(
                "INVALID_UPLOAD",
                "Upload one image at a time.",
            ));
        }
        Ok::<_, ApiError>(bytes)
    })
    .await
    .map_err(|_| {
        ApiError::bad_request(
            "UPLOAD_TIMEOUT",
            "The upload took too long. Please try again on a stable connection.",
        )
    })??;
    let name = format!("{}.png", Uuid::new_v4());
    let path = state.media_dir.join(&name);
    let (width, height, size) = normalize_image(bytes.to_vec(), &path)
        .await
        .map_err(|error| {
            tracing::debug!(%error, "upload validation failed");
            ApiError::bad_request(
                "INVALID_IMAGE",
                "Use a readable JPEG, PNG or WebP up to 20 MB and 24 megapixels.",
            )
        })?;
    let stored = (|| -> Result<(), ApiError> {
        let db = state.database()?;
        owner.ensure_current(&db)?;
        let count: u64 = db.query_row(
            "SELECT count(*) FROM files WHERE owner=?1",
            [&owner.0],
            |row| row.get(0),
        )?;
        let total: u64 = db.query_row("SELECT COALESCE(sum(size),0) FROM files", [], |row| {
            row.get(0)
        })?;
        if count >= 200 || total + size > state.max_storage_bytes {
            return Err(ApiError::limit("STORAGE_LIMIT", "Image storage is full."));
        }
        db.execute(
            "INSERT INTO files(name,owner,size,created_at) VALUES (?1,?2,?3,?4)",
            params![name, owner.0, size, now()],
        )?;
        Ok(())
    })();
    if let Err(error) = stored {
        let _ = tokio::fs::remove_file(&path).await;
        return Err(error);
    }
    Ok(success(
        StatusCode::CREATED,
        json!({"file_url":format!("/files/{name}"), "width":width, "height":height}),
    ))
}
