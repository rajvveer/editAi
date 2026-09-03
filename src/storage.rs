use std::path::Path;

use crate::error::ApiError;

pub fn safe_file_name(url: &str) -> Result<&str, ApiError> {
    let path = url.strip_prefix("/files/").ok_or_else(|| {
        ApiError::bad_request("INVALID_SOURCE", "Use an image uploaded to this service.")
    })?;
    let name = Path::new(path)
        .file_name()
        .and_then(|value| value.to_str())
        .ok_or_else(|| {
            ApiError::bad_request("INVALID_SOURCE", "The source image path is invalid.")
        })?;
    if name != path || name.contains("..") {
        return Err(ApiError::bad_request(
            "INVALID_SOURCE",
            "The source image path is invalid.",
        ));
    }
    Ok(name)
}
