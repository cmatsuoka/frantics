#![allow(dead_code)]

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub struct Image<'a> {
    pub width: u32,
    pub height: u32,
    pub pixels: &'a [u8],
    pub palette: &'a [[u8; 3]; 16],
}

fn validate(image: &Image<'_>) -> Result<(), &'static str> {
    if image.width == 0 || image.height == 0 {
        return Err("image dimensions must be nonzero");
    }
    if image.width > i32::MAX as u32 || image.height > i32::MAX as u32 {
        return Err("image dimensions exceed BMP limits");
    }
    let expected = image.width as usize * image.height as usize;
    if image.pixels.len() != expected {
        return Err("pixel buffer length does not match dimensions");
    }
    if image.pixels.iter().any(|&pixel| pixel >= 16) {
        return Err("palette index out of range 0..15");
    }
    Ok(())
}

pub fn encode_bmp(image: &Image<'_>) -> Result<Vec<u8>, &'static str> {
    validate(image)?;
    let width = image.width as usize;
    let height = image.height as usize;
    let row_bytes = (width + 1) / 2;
    let row_stride = (row_bytes + 3) & !3;
    let pixel_bytes = row_stride * height;
    let palette_bytes = 16 * 4;
    let offset = 14 + 40 + palette_bytes;
    let file_size = offset + pixel_bytes;

    let mut out = Vec::with_capacity(file_size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(file_size as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(offset as u32).to_le_bytes());

    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(image.width as i32).to_le_bytes());
    out.extend_from_slice(&(image.height as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&4u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&0i32.to_le_bytes());
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&16u32.to_le_bytes());

    for entry in image.palette {
        out.extend_from_slice(&[entry[2], entry[1], entry[0], 0]);
    }

    for y in (0..height).rev() {
        let row_start = out.len();
        let row = &image.pixels[y * width..(y + 1) * width];
        let mut x = 0;
        while x < width {
            let high = row[x] & 0x0F;
            let low = if x + 1 < width { row[x + 1] & 0x0F } else { 0 };
            out.push((high << 4) | low);
            x += 2;
        }
        while out.len() - row_start < row_stride {
            out.push(0);
        }
    }

    Ok(out)
}

pub fn encode_ppm(image: &Image<'_>) -> Result<Vec<u8>, &'static str> {
    validate(image)?;
    let mut out = Vec::new();
    out.extend_from_slice(format!("P6\n{} {}\n255\n", image.width, image.height).as_bytes());
    out.reserve(image.pixels.len() * 3);
    for &pixel in image.pixels {
        out.extend_from_slice(&image.palette[pixel as usize]);
    }
    Ok(out)
}

pub fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

pub fn visual_path(phase: &str, name: &str, extension: &str) -> PathBuf {
    workspace_root()
        .join("local")
        .join("visual")
        .join(phase)
        .join(format!("{name}.{extension}"))
}

fn write_bytes(path: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, bytes)?;
    Ok(path.to_path_buf())
}

pub fn write_bmp(phase: &str, name: &str, image: &Image<'_>) -> io::Result<PathBuf> {
    let bytes = encode_bmp(image).map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, message))?;
    write_bytes(&visual_path(phase, name, "bmp"), &bytes)
}

pub fn write_ppm(phase: &str, name: &str, image: &Image<'_>) -> io::Result<PathBuf> {
    let bytes = encode_ppm(image).map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, message))?;
    write_bytes(&visual_path(phase, name, "ppm"), &bytes)
}

pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    fs::read(path)
}
