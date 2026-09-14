use super::ImageEditProvider;
use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use reqwest::multipart::{Form, Part};
use std::{path::Path, time::Duration};
use tokio::fs;

pub struct WebhookProvider {
    client: reqwest::Client,
    url: String,
    token: Option<String>,
}
impl WebhookProvider {
    pub fn new(url: String, token: Option<String>) -> Self {
        Self {
            client: reqwest::Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(530))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("valid HTTP client configuration"),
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
    async fn ready(&self) -> Result<()> {
        // Custom gateways may expose their health endpoint explicitly; inference itself is never used as a probe.
        if let Ok(url) = std::env::var("EDITAI_PROVIDER_HEALTH_URL") {
            let mut request = self.client.get(url).timeout(Duration::from_secs(5));
            if let Some(token) = &self.token {
                request = request.bearer_auth(token);
            }
            let response = request.send().await?;
            anyhow::ensure!(
                response.status().is_success(),
                "provider health returned {}",
                response.status()
            );
        }
        Ok(())
    }
    async fn edit(
        &self,
        source: &Path,
        reference: Option<&Path>,
        prompt: &str,
        options: &crate::models::EditOptions,
        output: &Path,
    ) -> Result<()> {
        let bytes = fs::read(source).await.context("read provider input")?;
        let mut form = Form::new()
            .part(
                "image",
                Part::bytes(bytes)
                    .file_name("source.png")
                    .mime_str("image/png")?,
            )
            .text("prompt", prompt.to_owned())
            .text("options", serde_json::to_string(options)?);
        if let Some(reference) = reference {
            form = form.part(
                "reference_image",
                Part::bytes(fs::read(reference).await?)
                    .file_name("reference.png")
                    .mime_str("image/png")?,
            );
        }
        let mut request = self.client.post(&self.url).multipart(form);
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        let mut response = request.send().await.context("call image provider")?;
        if !response.status().is_success() {
            bail!("provider returned {}", response.status());
        }
        let mut result = Vec::new();
        while let Some(chunk) = response.chunk().await.context("read provider output")? {
            anyhow::ensure!(
                result.len() + chunk.len() <= crate::storage::MAX_IMAGE_BYTES,
                "provider output exceeds 20 MB"
            );
            result.extend_from_slice(&chunk);
        }
        fs::write(output, result)
            .await
            .context("store provider output")?;
        Ok(())
    }
}
