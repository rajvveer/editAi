mod demo;
mod openai;
mod webhook;

use std::path::Path;

use anyhow::Result;
use async_trait::async_trait;

pub use demo::DemoProvider;
pub use openai::OpenAiProvider;
pub use webhook::WebhookProvider;

#[async_trait]
pub trait ImageEditProvider: Send + Sync {
    fn name(&self) -> &'static str;
    async fn edit(&self, source: &Path, prompt: &str, output: &Path) -> Result<()>;
}
