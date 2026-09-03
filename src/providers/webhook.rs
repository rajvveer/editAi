use std::path::Path;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use reqwest::multipart::{Form, Part};
use tokio::fs;

use super::ImageEditProvider;

/// Adapter for a private model gateway. The gateway accepts multipart fields
/// `image` and `prompt`, and returns the edited image bytes on success.
pub struct WebhookProvider {
    client: reqwest::Client,
    url: String,
    token: Option<String>,
}

impl WebhookProvider {
    pub fn new(url: String, token: Option<String>) -> Self {
        Self {
            client: reqwest::Client::new(),
            url,
            token,
        }
    }
}

#[async_trait]
impl ImageEditProvider for WebhookProvider {
    fn name(&self) -> &'static str {
        "webhook"
    }

    async fn edit(&self, source: &Path, prompt: &str, output: &Path) -> Result<()> {
        let bytes = fs::read(source).await.context("read provider input")?;
        let form = Form::new()
            .part(
                "image",
                Part::bytes(bytes)
                    .file_name("source.png")
                    .mime_str("image/png")?,
            )
            .text("prompt", prompt.to_owned());
        let mut request = self.client.post(&self.url).multipart(form);
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        let response = request.send().await.context("call image provider")?;
        if !response.status().is_success() {
            bail!("provider returned {}", response.status());
        }
        let result = response.bytes().await.context("read provider output")?;
        image::load_from_memory(&result).context("provider returned an invalid image")?;
        fs::write(output, result)
            .await
            .context("store provider output")?;
        Ok(())
    }
}
