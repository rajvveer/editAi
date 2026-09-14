use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Deserialize, Serialize)]
pub struct EditJob {
    pub id: Uuid,
    pub status: JobStatus,
    pub source_url: String,
    #[serde(default)]
    pub reference_url: Option<String>,
    pub result_url: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub options: EditOptions,
    pub message: Option<String>,
    pub created_at: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JobStatus {
    Queued,
    Preparing,
    Processing,
    Validating,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Project {
    pub id: Uuid,
    pub title: String,
    pub preview_url: String,
    pub created_at: u64,
}

#[derive(Deserialize)]
pub struct CreateEdit {
    pub source_url: String,
    pub prompt: String,
    pub reference_url: Option<String>,
    #[serde(default)]
    pub options: EditOptions,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct EditOptions {
    pub quality: EditQuality,
    pub seed: Option<u32>,
    pub region: Option<EditRegion>,
    pub preserve_identity: bool,
}

impl Default for EditOptions {
    fn default() -> Self {
        Self {
            quality: EditQuality::Detail,
            seed: None,
            region: None,
            preserve_identity: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EditQuality {
    Quick,
    Standard,
    Detail,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EditRegion {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl EditOptions {
    pub fn validate(&self) -> Result<(), crate::error::ApiError> {
        if self.seed.is_some_and(|seed| seed > i32::MAX as u32) {
            return Err(crate::error::ApiError::bad_request(
                "INVALID_OPTIONS",
                "Seed must be between 0 and 2147483647.",
            ));
        }
        if let Some(region) = self.region
            && (![region.left, region.top, region.right, region.bottom]
                .iter()
                .all(|value| value.is_finite() && (0.0..=1.0).contains(value))
                || region.left >= region.right
                || region.top >= region.bottom)
        {
            return Err(crate::error::ApiError::bad_request(
                "INVALID_OPTIONS",
                "Select a non-empty edit region inside the image.",
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
pub struct CreateProject {
    pub title: Option<String>,
    pub preview_url: String,
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
