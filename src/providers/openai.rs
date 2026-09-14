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
                .connect_timeout(Duration::from_secs(10))
                .timeout(Duration::from_secs(240))
                .redirect(reqwest::redirect::Policy::none())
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

    async fn edit(
        &self,
        source: &Path,
        reference: Option<&Path>,
        prompt: &str,
        options: &crate::models::EditOptions,
        output: &Path,
    ) -> Result<()> {
        let bytes = fs::read(source).await.context("read OpenAI input")?;
        let format = image::guess_format(&bytes).context("detect OpenAI input format")?;
        let (file_name, mime) = match format {
            image::ImageFormat::Jpeg => ("source.jpg", "image/jpeg"),
            image::ImageFormat::WebP => ("source.webp", "image/webp"),
            _ => ("source.png", "image/png"),
        };
        let mut instruction = format!(
            "Edit image 1: {prompt}\nKeep the original composition, camera angle, style, and all unrelated details unless the request changes them."
        );
        if options.preserve_identity {
            instruction.push_str(" Preserve each person's facial identity, age, skin tone, and natural texture unless explicitly requested otherwise.");
        }
        if reference.is_some() {
            instruction.push_str(" Image 2 is a visual reference only for the requested change. Return the edited image 1 with its original framing.");
        }
        if let Some(region) = options.region {
            instruction.push_str(&format!(" Apply the change within the rectangle from ({:.1}%, {:.1}%) to ({:.1}%, {:.1}%), measured from the top-left. Keep the entire image aligned with image 1.", region.left * 100.0, region.top * 100.0, region.right * 100.0, region.bottom * 100.0));
        }
        let mut form = Form::new()
            .text("model", self.model.clone())
            .text("prompt", instruction)
            .text(
                "quality",
                match options.quality {
                    crate::models::EditQuality::Quick => "low",
                    crate::models::EditQuality::Standard => "medium",
                    crate::models::EditQuality::Detail => "high",
                },
            )
            .part(
                "image[]",
                Part::bytes(bytes).file_name(file_name).mime_str(mime)?,
            );
        if let Some(reference) = reference {
            form = form.part(
                "image[]",
                Part::bytes(fs::read(reference).await?)
                    .file_name("reference.png")
                    .mime_str("image/png")?,
            );
        }
        let mut response = self
            .client
            .post("https://api.openai.com/v1/images/edits")
            .bearer_auth(&self.api_key)
            .multipart(form)
            .send()
            .await
            .context("call OpenAI image edit")?;
        let status = response.status();
        if !status.is_success() {
            bail!("OpenAI image edit failed ({status})");
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.context("read OpenAI response")? {
            anyhow::ensure!(
                body.len() + chunk.len() <= 30 * 1024 * 1024,
                "OpenAI response exceeds image size limit"
            );
            body.extend_from_slice(&chunk);
        }
        let payload = serde_json::from_slice::<ImageResponse>(&body)
            .context("parse OpenAI image response")?;
        let result = Self::decode(payload)?;
        anyhow::ensure!(
            result.len() <= crate::storage::MAX_IMAGE_BYTES,
            "OpenAI output exceeds image size limit"
        );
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
