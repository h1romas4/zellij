use std::path::Path;

use anyhow::{bail, Context, Result};
use image::{ImageReader, Limits};
use zellij_utils::input::terminal::{
    BackgroundImage, BackgroundImageFit, BackgroundImageHorizontalAlign,
    BackgroundImageVerticalAlign,
};

use crate::render::image_io::Image;

const MAX_IMAGE_BYTES: u64 = 100 * 1024 * 1024;
const MAX_IMAGE_DIMENSION: u32 = 16384;

pub fn load(path: &str) -> Result<Image> {
    let path = Path::new(path);
    if !path.is_absolute() {
        bail!("background image path must be absolute: {}", path.display());
    }
    let metadata = std::fs::metadata(path)
        .with_context(|| format!("failed to inspect background image {}", path.display()))?;
    if !metadata.is_file() || metadata.len() > MAX_IMAGE_BYTES {
        bail!(
            "background image must be a regular file no larger than {} bytes",
            MAX_IMAGE_BYTES
        );
    }
    let mut reader = ImageReader::open(path)
        .with_context(|| format!("failed to open background image {}", path.display()))?
        .with_guessed_format()
        .context("failed to identify background image format")?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_DIMENSION);
    limits.max_image_height = Some(MAX_IMAGE_DIMENSION);
    limits.max_alloc = Some(MAX_IMAGE_BYTES);
    reader.limits(limits);
    let image = reader
        .decode()
        .context("failed to decode background image")?;
    if u64::from(image.width()) * u64::from(image.height()) * 4 > MAX_IMAGE_BYTES {
        bail!("background image exceeds the decoded size limit");
    }
    let image = image.into_rgba8();
    Ok(Image {
        width: image.width(),
        height: image.height(),
        pixels: image.into_raw(),
    })
}

pub fn bounds(image: (u32, u32), viewport: (u32, u32), options: &BackgroundImage) -> [f32; 4] {
    let (width, height) = (image.0 as f32, image.1 as f32);
    let (target_width, target_height) = (viewport.0 as f32, viewport.1 as f32);
    let (x_scale, y_scale) = (target_width / width, target_height / height);
    let scale = match options.fit {
        BackgroundImageFit::Cover => x_scale.max(y_scale),
        BackgroundImageFit::Contain => x_scale.min(y_scale),
    };
    let (width, height) = (width * scale, height * scale);
    let x = match options.horizontal_align {
        BackgroundImageHorizontalAlign::Left => 0.0,
        BackgroundImageHorizontalAlign::Center => (target_width - width) / 2.0,
        BackgroundImageHorizontalAlign::Right => target_width - width,
    };
    let y = match options.vertical_align {
        BackgroundImageVerticalAlign::Top => 0.0,
        BackgroundImageVerticalAlign::Middle => (target_height - height) / 2.0,
        BackgroundImageVerticalAlign::Bottom => target_height - height,
    };
    [x, y, x + width, y + height]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> BackgroundImage {
        BackgroundImage {
            path: "/image.jpg".into(),
            fit: BackgroundImageFit::Cover,
            horizontal_align: BackgroundImageHorizontalAlign::Center,
            vertical_align: BackgroundImageVerticalAlign::Middle,
            opacity: 1.0,
            brightness: 1.0,
        }
    }

    #[test]
    fn cover_and_contain_preserve_aspect_ratio_and_alignment() {
        let mut options = options();
        assert_eq!(
            bounds((200, 100), (100, 100), &options),
            [-50.0, 0.0, 150.0, 100.0]
        );
        options.fit = BackgroundImageFit::Contain;
        options.vertical_align = BackgroundImageVerticalAlign::Bottom;
        assert_eq!(
            bounds((200, 100), (100, 100), &options),
            [0.0, 50.0, 100.0, 100.0]
        );
        options.fit = BackgroundImageFit::Cover;
        options.horizontal_align = BackgroundImageHorizontalAlign::Right;
        assert_eq!(
            bounds((200, 100), (100, 100), &options),
            [-100.0, 0.0, 100.0, 100.0]
        );
    }

    #[test]
    fn rejects_relative_and_invalid_images() {
        assert!(load("relative.jpg").is_err());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.jpg");
        std::fs::write(&path, b"not an image").unwrap();
        assert!(load(path.to_str().unwrap()).is_err());
    }

    #[test]
    fn loads_full_color_jpeg_and_png() {
        let dir = tempfile::tempdir().unwrap();
        let rgb = image::RgbImage::from_pixel(2, 3, image::Rgb([120, 40, 200]));
        for extension in ["jpg", "png"] {
            let path = dir.path().join(format!("image.{}", extension));
            rgb.save(&path).unwrap();
            let loaded = load(path.to_str().unwrap()).unwrap();
            assert_eq!((loaded.width, loaded.height), (2, 3));
            assert_eq!(loaded.pixels.len(), 24);
            assert_eq!(loaded.pixels[3], 255);
            assert!(loaded.pixels[0] > 100 && loaded.pixels[2] > 180);
        }
    }
}
