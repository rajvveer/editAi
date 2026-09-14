use std::path::Path;

use anyhow::{Context, Result};
use async_trait::async_trait;
use image::ImageFormat;

use super::ImageEditProvider;

pub struct DemoProvider;

#[derive(Debug, PartialEq)]
enum EditMode {
    Monochrome,
    Enhance,
    Cinematic,
    Standard,
}

fn edit_mode(prompt: &str) -> EditMode {
    let prompt = prompt.to_lowercase();
    if ["black and white", "monochrome", "grayscale"]
        .iter()
        .any(|word| prompt.contains(word))
    {
        EditMode::Monochrome
    } else if ["enhance", "product", "professional", "clean"]
        .iter()
        .any(|word| prompt.contains(word))
    {
        EditMode::Enhance
    } else if ["cinematic", "sunset", "night", "lighting", "background"]
        .iter()
        .any(|word| prompt.contains(word))
    {
        EditMode::Cinematic
    } else {
        EditMode::Standard
    }
}

#[async_trait]
impl ImageEditProvider for DemoProvider {
    fn name(&self) -> &'static str {
        "demo"
    }

    async fn edit(
        &self,
        source: &Path,
        _reference: Option<&Path>,
        prompt: &str,
        _options: &crate::models::EditOptions,
        output: &Path,
    ) -> Result<()> {
        let source = source.to_owned();
        let output = output.to_owned();
        let mode = edit_mode(prompt);
        tokio::task::spawn_blocking(move || -> Result<()> {
            let image = image::open(&source).context("decode source image")?;
            let result = match mode {
                EditMode::Monochrome => image.grayscale().adjust_contrast(8.0),
                EditMode::Enhance => image.unsharpen(1.2, 1).adjust_contrast(11.0).brighten(4),
                EditMode::Cinematic => image.huerotate(-8).adjust_contrast(14.0).brighten(-5),
                EditMode::Standard => image.adjust_contrast(7.0).unsharpen(0.8, 1),
            };
            result
                .save_with_format(output, ImageFormat::Png)
                .context("save edited image")?;
            Ok(())
        })
        .await??;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_route_to_the_smallest_matching_demo_edit() {
        assert_eq!(edit_mode("make this black and white"), EditMode::Monochrome);
        assert_eq!(
            edit_mode("make this product photo professional"),
            EditMode::Enhance
        );
        assert_eq!(
            edit_mode("cinematic lighting at night"),
            EditMode::Cinematic
        );
        assert_eq!(edit_mode("change the shirt"), EditMode::Standard);
    }
}
