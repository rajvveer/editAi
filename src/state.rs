use std::{collections::HashMap, path::PathBuf, sync::Arc};

use anyhow::{Context, Result};
use tokio::{fs, sync::RwLock};
use uuid::Uuid;

use crate::{
    models::{EditJob, Project},
    providers::{DemoProvider, ImageEditProvider},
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
        let provider: Arc<dyn ImageEditProvider> = Arc::new(DemoProvider);
        Ok(Self {
            jobs: Arc::new(RwLock::new(HashMap::new())),
            projects: Arc::new(RwLock::new(HashMap::new())),
            data_dir,
            provider,
        })
    }
}
