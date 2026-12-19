use crate::errors::AppError;
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{DynamicImage, ImageFormat, ImageReader};
use std::io::Cursor;

pub const MAX_BYTES: usize = 8 * 1024 * 1024;

pub fn decode(bytes: &[u8]) -> Result<DynamicImage, AppError> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(image_err)?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(image_err)?;
    if image::ImageDecoder::total_bytes(&decoder) > 96 * 1024 * 1024 {
        return Err(image_err("像素过多"));
    }
    DynamicImage::from_decoder(decoder).map_err(image_err)
}

pub fn png(img: &DynamicImage) -> Result<Vec<u8>, AppError> {
    let mut buffer = Cursor::new(Vec::new());
    img.write_to(&mut buffer, ImageFormat::Png)
        .map_err(image_err)?;
    Ok(buffer.into_inner())
}

pub fn thumbnail(bytes: &[u8]) -> Result<String, AppError> {
    let small = decode(bytes)?.thumbnail(300, 196);
    Ok(data_url(&png(&small)?))
}
pub fn data_url(bytes: &[u8]) -> String {
    format!("data:image/png;base64,{}", STANDARD.encode(bytes))
}
fn image_err(e: impl std::fmt::Display) -> AppError {
    AppError::new("clipboard_image", e.to_string())
}
