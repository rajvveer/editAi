use axum::{Json, extract::Multipart, extract::State, http::StatusCode};
use image::ImageFormat;
use serde_json::{Value, json};
use tokio::fs;
use tracing::error;
use uuid::Uuid;

use crate::{error::ApiError, error::success, state::AppState};

pub async fn upload(
    State(state): State<AppState>,
    mut multipart: Multipart,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    let field = multipart
        .next_field()
        .await
        .map_err(|_| {
            ApiError::bad_request("INVALID_UPLOAD", "The image upload could not be read.")
        })?
        .ok_or_else(|| ApiError::bad_request("IMAGE_REQUIRED", "Choose an image to upload."))?;

    let content_type = field
        .content_type()
        .unwrap_or("application/octet-stream")
        .to_owned();
    let format = match content_type.as_str() {
        "image/jpeg" | "image/jpg" => ImageFormat::Jpeg,
        "image/png" => ImageFormat::Png,
        "image/webp" => ImageFormat::WebP,
        _ => {
            return Err(ApiError::bad_request(
                "UNSUPPORTED_IMAGE",
                "Use a JPEG, PNG, or WebP image.",
            ));
        }
    };
    let extension = match format {
        ImageFormat::Jpeg => "jpg",
        ImageFormat::WebP => "webp",
        _ => "png",
    };
    let bytes = field.bytes().await.map_err(|_| {
        ApiError::bad_request("INVALID_UPLOAD", "The image upload could not be read.")
    })?;
    if bytes.is_empty() || bytes.len() > 20 * 1024 * 1024 {
        return Err(ApiError::bad_request(
            "INVALID_IMAGE_SIZE",
            "Images must be between 1 byte and 20 MB.",
        ));
    }

    let decoded = image::load_from_memory_with_format(&bytes, format).map_err(|_| {
        ApiError::bad_request("INVALID_IMAGE", "That file is not a readable image.")
    })?;
    if decoded.width() > 12_000 || decoded.height() > 12_000 {
        return Err(ApiError::bad_request(
            "IMAGE_TOO_LARGE",
            "Image dimensions cannot exceed 12000 × 12000.",
        ));
    }
    let name = format!("{}.{}", Uuid::new_v4(), extension);
    fs::write(state.data_dir.join(&name), bytes)
        .await
        .map_err(|error| {
            error!(%error, "failed to store upload");
            ApiError::internal()
        })?;
    Ok(success(
        StatusCode::CREATED,
        json!({ "file_url": format!("/files/{name}"), "width": decoded.width(), "height": decoded.height() }),
    ))
}
