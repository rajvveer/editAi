use std::{path::Path, time::Duration};

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use base64::{Engine, engine::general_purpose::STANDARD};
use reqwest::multipart::{Form, Part};
use serde::Deserialize;
use tokio::fs;

use super::ImageEditProvider;

pub struct OpenAiProvider {
    client: reqwest::Client,
    api_key: String,
    model: String,
}

#[derive(Deserialize)]
struct ImageResponse {
    data: Vec<ImageData>,
}

#[derive(Deserialize)]
struct ImageData {
    b64_json: String,
}

impl OpenAiProvider {
    pub fn new(api_key: String, model: String) -> Self {
        Self {
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(240))
                .build()
                .expect("valid HTTP client configuration"),
            api_key,
            model,
        }
    }

    fn decode(response: ImageResponse) -> Result<Vec<u8>> {
        let encoded = response
            .data
            .into_iter()
            .next()
            .context("OpenAI returned no image")?
            .b64_json;
        STANDARD.decode(encoded).context("decode OpenAI image")
    }
}

#[async_trait]
impl ImageEditProvider for OpenAiProvider {
    fn name(&self) -> &'static str {
        "openai"
    }

    async fn edit(&self, source: &Path, prompt: &str, output: &Path) -> Result<()> {
        let bytes = fs::read(source).await.context("read OpenAI input")?;
        let format = image::guess_format(&bytes).context("detect OpenAI input format")?;
        let (file_name, mime) = match format {
            image::ImageFormat::Jpeg => ("source.jpg", "image/jpeg"),
            image::ImageFormat::WebP => ("source.webp", "image/webp"),
            _ => ("source.png", "image/png"),
        };
        let instruction = format!(
            "{prompt}\n\nPreserve the subject's identity, composition, camera angle, and all unrelated regions unless the request explicitly changes them. Produce a photorealistic, clean result without adding text or logos unless requested."
        );
        let form = Form::new()
            .text("model", self.model.clone())
            .text("prompt", instruction)
            .text("quality", "medium")
            .part(
                "image[]",
                Part::bytes(bytes).file_name(file_name).mime_str(mime)?,
            );
        let response = self
            .client
            .post("https://api.openai.com/v1/images/edits")
            .bearer_auth(&self.api_key)
            .multipart(form)
            .send()
            .await
            .context("call OpenAI image edit")?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            bail!(
                "OpenAI image edit failed ({status}): {}",
                body.chars().take(500).collect::<String>()
            );
        }
        let payload = response
            .json::<ImageResponse>()
            .await
            .context("parse OpenAI image response")?;
        let result = Self::decode(payload)?;
        image::load_from_memory(&result).context("OpenAI returned an invalid image")?;
        fs::write(output, result)
            .await
            .context("store OpenAI output")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_the_first_returned_image() {
        let response = ImageResponse {
            data: vec![ImageData {
                b64_json: STANDARD.encode(b"image-bytes"),
            }],
        };
        assert_eq!(OpenAiProvider::decode(response).unwrap(), b"image-bytes");
    }
}
