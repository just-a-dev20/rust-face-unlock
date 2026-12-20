//! Ephemeral, reduced-size preview sent only to the settings process.
use anyhow::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use facecore::BgrImage;
use image::{ExtendedColorType, codecs::jpeg::JpegEncoder};

pub fn frame(image: &BgrImage, accepted: usize) -> Result<()> {
    let width = image.width.min(320);
    let height = image.height * width / image.width;
    let mut small = facecore::resize::resize_area(image, width, height);
    for pixel in small.data.as_chunks_mut::<3>().0 {
        pixel.swap(0, 2);
    }
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, 75).encode(
        &small.data,
        width as u32,
        height as u32,
        ExtendedColorType::Rgb8,
    )?;
    super::prompt(&format!("@frame {accepted} {}", STANDARD.encode(bytes)))
}
