use std::{
    io::Cursor,
    path::{Path, PathBuf},
};

use axum::{
    Extension,
    body::Body,
    extract::{Path as AxumPath, Request, State},
    response::Response,
};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use rusqlite::params;
use uuid::Uuid;

use crate::{error::ApiError, models::EditRegion, routes::sessions::Owner, state::AppState};

pub const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;
const MAX_PIXELS: u64 = 24_000_000;

pub fn safe_file_name(url: &str) -> Result<&str, ApiError> {
    let name = url.strip_prefix("/files/").ok_or_else(|| {
        ApiError::bad_request("INVALID_SOURCE", "Use an image uploaded to this service.")
    })?;
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .strip_suffix("-result")
        .unwrap_or_else(|| name.split('.').next().unwrap_or_default());
    if name.contains(['/', '\\', ':', '%', '?', '#'])
        || name.contains("..")
        || Uuid::parse_str(stem).is_err()
        || !["png", "jpg", "webp"].contains(&name.rsplit('.').next().unwrap_or_default())
    {
        return Err(ApiError::bad_request(
            "INVALID_SOURCE",
            "The source image path is invalid.",
        ));
    }
    Ok(name)
}

pub fn require_owned_file(
    db: &rusqlite::Connection,
    owner: &Owner,
    url: &str,
) -> Result<(), ApiError> {
    let name = safe_file_name(url)?;
    let found: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM files WHERE name=?1 AND owner=?2)",
        params![name, owner.0],
        |row| row.get(0),
    )?;
    if !found {
        return Err(ApiError::not_found("The image could not be found."));
    }
    Ok(())
}

pub fn owned_path(state: &AppState, owner: &Owner, url: &str) -> Result<PathBuf, ApiError> {
    require_owned_file(&*state.database()?, owner, url)?;
    Ok(state.media_dir.join(safe_file_name(url)?))
}

pub fn decode_image(bytes: &[u8]) -> anyhow::Result<DynamicImage> {
    anyhow::ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_IMAGE_BYTES,
        "image exceeds byte limit"
    );
    let format = image::guess_format(bytes)?;
    anyhow::ensure!(
        [ImageFormat::Png, ImageFormat::Jpeg, ImageFormat::WebP].contains(&format),
        "unsupported image format"
    );
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let (width, height) = ImageReader::with_format(Cursor::new(bytes), format).into_dimensions()?;
    anyhow::ensure!(
        width > 0
            && height > 0
            && width <= 12_000
            && height <= 12_000
            && u64::from(width) * u64::from(height) <= MAX_PIXELS,
        "image exceeds 24 megapixels or 12000 pixels per dimension"
    );
    let mut limits = Limits::default();
    limits.max_image_width = Some(12_000);
    limits.max_image_height = Some(12_000);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok(image)
}

pub async fn normalize_image(bytes: Vec<u8>, path: &Path) -> anyhow::Result<(u32, u32, u64)> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || save_image(decode_image(&bytes)?, &path)).await?
}

fn region_bounds(region: EditRegion, width: u32, height: u32) -> ([u32; 4], [u32; 4]) {
    let left = (region.left * f64::from(width)).floor() as u32;
    let top = (region.top * f64::from(height)).floor() as u32;
    let right = (region.right * f64::from(width))
        .ceil()
        .min(f64::from(width)) as u32;
    let bottom = (region.bottom * f64::from(height))
        .ceil()
        .min(f64::from(height)) as u32;
    let pad_x = (f64::from(right - left) * 0.35)
        .max(f64::from(width) * 0.04)
        .ceil() as u32;
    let pad_y = (f64::from(bottom - top) * 0.35)
        .max(f64::from(height) * 0.04)
        .ceil() as u32;
    (
        [left, top, right, bottom],
        [
            left.saturating_sub(pad_x),
            top.saturating_sub(pad_y),
            (right + pad_x).min(width),
            (bottom + pad_y).min(height),
        ],
    )
}

pub async fn prepare_region(
    source: &Path,
    region: EditRegion,
    output: &Path,
) -> anyhow::Result<()> {
    let source = source.to_owned();
    let output = output.to_owned();
    tokio::task::spawn_blocking(move || {
        let image = decode_image(&std::fs::read(source)?)?;
        let (_, [left, top, right, bottom]) = region_bounds(region, image.width(), image.height());
        save_image(
            image.crop_imm(left, top, right - left, bottom - top),
            &output,
        )?;
        Ok(())
    })
    .await?
}

fn feather_alpha(x: u32, y: u32, bounds: [u32; 4], width: u32, height: u32) -> u32 {
    let [left, top, right, bottom] = bounds;
    let feather = ((right - left).min(bottom - top) / 20).min(8);
    let mut distance = feather + 1;
    // Feather inward only, and only where an edge touches preserved pixels.
    if left > 0 {
        distance = distance.min(x - left + 1);
    }
    if top > 0 {
        distance = distance.min(y - top + 1);
    }
    if right < width {
        distance = distance.min(right - x);
    }
    if bottom < height {
        distance = distance.min(bottom - y);
    }
    256 * distance / (feather + 1)
}

pub async fn normalize_edit(
    bytes: Vec<u8>,
    source: &Path,
    region: Option<EditRegion>,
    output: &Path,
) -> anyhow::Result<(u32, u32, u64)> {
    let source = source.to_owned();
    let output = output.to_owned();
    tokio::task::spawn_blocking(move || {
        let mut edited = decode_image(&bytes)?;
        if let Some(region) = region {
            let original = decode_image(&std::fs::read(source)?)?;
            let (width, height) = (original.width(), original.height());
            let (bounds, [context_left, context_top, context_right, context_bottom]) =
                region_bounds(region, width, height);
            let [left, top, right, bottom] = bounds;
            edited = edited.resize_exact(
                context_right - context_left,
                context_bottom - context_top,
                image::imageops::FilterType::Lanczos3,
            );
            // Composite only selected pixels; provider drift can never alter pixels outside this box.
            // Preserve 16-bit source precision as well as alpha instead of silently flattening it.
            if original.color().bits_per_pixel() / u16::from(original.color().channel_count()) > 8 {
                let mut canvas = original.to_rgba16();
                let result = edited.to_rgba16();
                for y in top..bottom {
                    for x in left..right {
                        let alpha = feather_alpha(x, y, bounds, width, height);
                        let patch = result.get_pixel(x - context_left, y - context_top);
                        for (original, generated) in
                            canvas.get_pixel_mut(x, y).0.iter_mut().zip(patch.0)
                        {
                            *original = ((u32::from(*original) * (256 - alpha)
                                + u32::from(generated) * alpha
                                + 128)
                                / 256) as u16;
                        }
                    }
                }
                edited = DynamicImage::ImageRgba16(canvas);
            } else {
                let mut canvas = original.to_rgba8();
                let result = edited.to_rgba8();
                for y in top..bottom {
                    for x in left..right {
                        let alpha = feather_alpha(x, y, bounds, width, height);
                        let patch = result.get_pixel(x - context_left, y - context_top);
                        for (original, generated) in
                            canvas.get_pixel_mut(x, y).0.iter_mut().zip(patch.0)
                        {
                            *original = ((u32::from(*original) * (256 - alpha)
                                + u32::from(generated) * alpha
                                + 128)
                                / 256) as u8;
                        }
                    }
                }
                edited = DynamicImage::ImageRgba8(canvas);
            }
        }
        save_image(edited, &output)
    })
    .await?
}

fn save_image(image: DynamicImage, path: &Path) -> anyhow::Result<(u32, u32, u64)> {
    let size = (image.width(), image.height());
    let mut output = Cursor::new(Vec::new());
    image.write_to(&mut output, ImageFormat::Png)?;
    let bytes = output.into_inner();
    anyhow::ensure!(
        bytes.len() <= MAX_IMAGE_BYTES,
        "normalized image exceeds 20 MB; resize it first"
    );
    // Re-encoding removes uploaded metadata and avoids trusting an extension or MIME header.
    std::fs::write(path, &bytes)?;
    Ok((size.0, size.1, bytes.len() as u64))
}

pub async fn download(
    State(state): State<AppState>,
    Extension(owner): Extension<Owner>,
    AxumPath(name): AxumPath<String>,
    request: Request,
) -> Result<Response, ApiError> {
    let path = owned_path(&state, &owner, &format!("/files/{name}"))?;
    let response = tower_http::services::ServeFile::new(path)
        .try_call(request)
        .await
        .map_err(|_| ApiError::internal())?;
    if response.status() == axum::http::StatusCode::NOT_FOUND {
        return Err(ApiError::not_found("The image could not be found."));
    }
    Ok(response.map(Body::new))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn a_subpixel_region_at_the_image_edge_maps_to_the_correct_context_pixels() {
        let dir = std::env::temp_dir().join(format!("editai-edge-region-{}", Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let source = dir.join("source.png");
        let context = dir.join("context.png");
        let output = dir.join("result.png");
        let original = image::RgbImage::from_fn(80, 80, |x, y| image::Rgb([x as u8, y as u8, 40]));
        original.save(&source).unwrap();
        let region = EditRegion {
            left: 0.4999,
            top: 0.999,
            right: 0.5001,
            bottom: 1.0,
        };
        prepare_region(&source, region, &context).await.unwrap();
        let crop = image::open(&context).unwrap().to_rgb8();
        assert_eq!(crop.dimensions(), (10, 5));
        assert_eq!(crop.get_pixel(0, 0), original.get_pixel(35, 75));
        let mut generated = Cursor::new(Vec::new());
        image::RgbImage::from_fn(10, 5, |x, y| {
            image::Rgb([(x * 20) as u8, (y * 30) as u8, 200])
        })
        .write_to(&mut generated, ImageFormat::Png)
        .unwrap();
        normalize_edit(generated.into_inner(), &source, Some(region), &output)
            .await
            .unwrap();
        let result = image::open(&output).unwrap().to_rgb8();
        for (x, y, pixel) in result.enumerate_pixels() {
            if y == 79 && (39..41).contains(&x) {
                assert_eq!(*pixel, image::Rgb([((x - 35) * 20) as u8, 120, 200]));
            } else {
                assert_eq!(pixel, original.get_pixel(x, y));
            }
        }
        for path in [source, context, output] {
            std::fs::remove_file(path).unwrap();
        }
        std::fs::remove_dir(dir).unwrap();
    }
    #[tokio::test]
    async fn selected_region_preserves_16_bit_pixels_and_alpha_outside_it() {
        let dir = std::env::temp_dir().join(format!("editai-region-{}", Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let source = dir.join("source.png");
        let output = dir.join("result.png");
        let context = dir.join("context.png");
        let original = image::ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_fn(80, 80, |x, y| {
            image::Rgba([1001 + x as u16, 2003 + y as u16, 3007, 32001])
        });
        original.save(&source).unwrap();
        let region = EditRegion {
            left: 0.25,
            top: 0.25,
            right: 0.75,
            bottom: 0.75,
        };
        prepare_region(&source, region, &context).await.unwrap();
        let crop = image::open(&context).unwrap().to_rgba16();
        assert_eq!(crop.dimensions(), (68, 68));
        assert_eq!(crop.get_pixel(0, 0), original.get_pixel(6, 6));
        assert_eq!(crop.get_pixel(67, 67), original.get_pixel(73, 73));
        let mut generated = Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 200, 255]))
            .write_to(&mut generated, ImageFormat::Png)
            .unwrap();
        normalize_edit(generated.into_inner(), &source, Some(region), &output)
            .await
            .unwrap();
        let result = image::open(&output).unwrap().to_rgba16();
        assert_eq!(result.dimensions(), original.dimensions());
        for (x, y, pixel) in result.enumerate_pixels() {
            if (20..60).contains(&x) && (20..60).contains(&y) {
                assert_ne!(pixel, original.get_pixel(x, y));
            } else {
                assert_eq!(pixel, original.get_pixel(x, y));
            }
        }
        assert_eq!(
            result.get_pixel(40, 40)[0],
            65535,
            "Selection center must apply the generated pixel fully"
        );
        assert!(result.get_pixel(20, 40)[0] > original.get_pixel(20, 40)[0]);
        assert!(
            result.get_pixel(20, 40)[0] < result.get_pixel(21, 40)[0],
            "Only the inner border should blend smoothly"
        );
        std::fs::remove_file(source).unwrap();
        std::fs::remove_file(output).unwrap();
        std::fs::remove_file(context).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }
    #[test]
    fn camera_exif_orientation_is_applied_before_metadata_is_removed() {
        let image = image::RgbImage::from_fn(2, 3, |x, y| {
            image::Rgb([(x * 80) as u8, (y * 60) as u8, 100])
        });
        let mut jpeg = Cursor::new(Vec::new());
        image.write_to(&mut jpeg, ImageFormat::Jpeg).unwrap();
        let expected = decode_image(jpeg.get_ref()).unwrap().rotate90().to_rgb8();
        let exif = b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        let mut oriented = vec![0xff, 0xd8, 0xff, 0xe1];
        oriented.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        oriented.extend_from_slice(exif);
        oriented.extend_from_slice(&jpeg.get_ref()[2..]);
        assert_eq!(decode_image(&oriented).unwrap().to_rgb8(), expected);
    }
    #[test]
    fn paths_and_decode_limits_are_enforced() {
        assert!(safe_file_name(&format!("/files/{}.png", Uuid::new_v4())).is_ok());
        for value in [
            "/files/../secret.png",
            "/files/..\\secret.png",
            "https://example.com/photo.png",
            "/files/photo.png",
            "/files/editai.sqlite3",
        ] {
            assert!(safe_file_name(value).is_err());
        }
        assert!(decode_image(b"not an image").is_err());
        let image = image::RgbImage::new(6001, 4000);
        let mut bytes = Cursor::new(Vec::new());
        image.write_to(&mut bytes, ImageFormat::Png).unwrap();
        assert!(decode_image(bytes.get_ref()).is_err());
    }
}
