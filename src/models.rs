use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Serialize)]
pub struct EditJob {
    pub id: Uuid,
    pub status: JobStatus,
    pub source_url: String,
    pub result_url: Option<String>,
    pub prompt: String,
    pub message: Option<String>,
    pub created_at: u64,
}

#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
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

#[derive(Clone, Serialize)]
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
