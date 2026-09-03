use std::{collections::HashMap, path::PathBuf, sync::Arc};

use anyhow::{Context, Result};
use tokio::{fs, sync::RwLock};
use uuid::Uuid;

use crate::{
    models::{EditJob, Project},
    providers::{DemoProvider, ImageEditProvider, OpenAiProvider, WebhookProvider},
};

#[derive(Clone)]
pub struct AppState {
    pub jobs: Arc<RwLock<HashMap<Uuid, EditJob>>>,
    pub projects: Arc<RwLock<HashMap<Uuid, Project>>>,
    pub data_dir: PathBuf,
    pub provider: Arc<dyn ImageEditProvider>,
}

impl AppState {
    pub async fn new(data_dir: PathBuf) -> Result<Self> {
        fs::create_dir_all(&data_dir)
            .await
            .context("create data directory")?;
        let provider: Arc<dyn ImageEditProvider> = if let Ok(key) = std::env::var("OPENAI_API_KEY")
        {
            Arc::new(OpenAiProvider::new(
                key,
                std::env::var("OPENAI_IMAGE_MODEL").unwrap_or_else(|_| "gpt-image-2".into()),
            ))
        } else if let Ok(url) = std::env::var("EDITAI_PROVIDER_URL") {
            Arc::new(WebhookProvider::new(
                url,
                std::env::var("EDITAI_PROVIDER_TOKEN").ok(),
            ))
        } else {
            Arc::new(DemoProvider)
        };
        Ok(Self {
            jobs: Arc::new(RwLock::new(HashMap::new())),
            projects: Arc::new(RwLock::new(HashMap::new())),
            data_dir,
            provider,
        })
    }
}
