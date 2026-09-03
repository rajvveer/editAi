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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_cannot_escape_the_upload_directory() {
        assert!(safe_file_name("/files/photo.png").is_ok());
        assert!(safe_file_name("/files/../secret.png").is_err());
        assert!(safe_file_name("https://example.com/photo.png").is_err());
    }
}
