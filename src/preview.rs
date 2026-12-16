use gio::prelude::*;
use image::{DynamicImage, ImageDecoder, ImageReader, RgbaImage};
use rune::Pixels;
use std::{error::Error, fs::File, io::Read, path::Path};

pub enum Content {
    Picture(Pixels),
    Text(String),
    Message(String),
}

type Result<T> = std::result::Result<T, Box<dyn Error>>;

pub fn load(path: &Path) -> Result<(Content, String)> {
    let info = path.metadata()?;
    if !info.is_file() {
        return Err("Select a regular file".into());
    }
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let size = info.len();
    let detail = match size {
        0..1000 => format!("{size} B"),
        1000..1_000_000 => format!("{:.1} kB", size as f64 / 1000.),
        _ => format!("{:.1} MB", size as f64 / 1e6),
    };
    let content = match ext.as_str() {
        "pdf" => Content::Picture(pdf(path)?),
        "png" | "jpeg" | "jpg" | "bmp" | "gif" | "webp" => {
            if size > 64 << 20 {
                return Err("Image too large".into());
            }
            let image = if matches!(ext.as_str(), "jpg" | "jpeg") {
                jpeg(path)?
            } else {
                let mut decoder = ImageReader::open(path)?.into_decoder()?;
                let orientation = decoder.orientation()?;
                if decoder.total_bytes() > 128 << 20 {
                    return Err("Image too large".into());
                }
                let full = DynamicImage::from_decoder(decoder)?;
                let mut image = if full.width() > 1500 || full.height() > 1200 {
                    full.resize(1200, 900, image::imageops::FilterType::Nearest)
                } else {
                    full
                };
                image.apply_orientation(orientation);
                image
            };
            let rgba = image.into_rgba8();
            Content::Picture(Pixels::from_rgba(
                rgba.width(),
                rgba.height(),
                rgba.into_raw(),
            ))
        }
        _ => {
            let mut buf = Vec::new();
            File::open(path)?.take(16384).read_to_end(&mut buf)?;
            if buf.contains(&0) || std::str::from_utf8(&buf).is_err_and(|e| e.error_len().is_some())
            {
                Content::Message("No preview for this file type yet".into())
            } else {
                Content::Text(String::from_utf8_lossy(&buf).into_owned())
            }
        }
    };
    Ok((content, detail))
}

fn jpeg(path: &Path) -> Result<DynamicImage> {
    use turbojpeg::{Decompressor, Image, PixelFormat, ScalingFactor};
    let data = std::fs::read(path)?;
    let mut decoder = Decompressor::new()?;
    decoder.set_scan_limit(128)?;
    decoder.set_max_memory(Some(128 << 20))?;
    let header = decoder.read_header(&data)?;
    // Ask the IDCT for preview-size pixels instead of allocating a full photo.
    let factor = [
        ScalingFactor::ONE,
        ScalingFactor::ONE_HALF,
        ScalingFactor::ONE_QUARTER,
        ScalingFactor::ONE_EIGHTH,
    ]
    .into_iter()
    .find(|f| f.scale(header.width) <= 1500 && f.scale(header.height) <= 1200)
    .ok_or("Image too large")?;
    decoder.set_scaling_factor(factor)?;
    let (width, height) = (factor.scale(header.width), factor.scale(header.height));
    let mut pixels = RgbaImage::new(width as u32, height as u32);
    decoder.decompress(
        &data,
        Image {
            pixels: pixels.as_mut(),
            width,
            height,
            pitch: width * 4,
            format: PixelFormat::RGBA,
        },
    )?;
    let mut image = DynamicImage::ImageRgba8(pixels);
    let mut metadata = zune_jpeg::JpegDecoder::new(zune_core::bytestream::ZCursor::new(&data));
    if metadata.decode_headers().is_ok()
        && let Some(exif) = metadata.exif()
        && let Some(orientation) = image::metadata::Orientation::from_exif_chunk(exif)
    {
        image.apply_orientation(orientation);
    }
    Ok(image)
}

fn pdf(path: &Path) -> Result<Pixels> {
    let doc = poppler::Document::from_file(&gio::File::for_path(path).uri(), None)?;
    let page = doc.page(0).ok_or("No pages")?;
    let (w, h) = page.size();
    if !(w.is_finite() && h.is_finite() && w > 0. && h > 0.) {
        return Err("Invalid page size".into());
    }
    let scale = (1200. / w).min(900. / h);
    let (w, h) = ((w * scale).ceil() as i32, (h * scale).ceil() as i32);
    let mut surface = cairo::ImageSurface::create(cairo::Format::Rgb24, w, h)?;
    let ctx = cairo::Context::new(&surface)?;
    ctx.set_source_rgb(1., 1., 1.);
    ctx.paint()?;
    ctx.scale(scale, scale);
    page.render(&ctx);
    ctx.status()?;
    drop(ctx);
    let mut rgba = surface.data()?.to_vec();
    for pixel in rgba.chunks_exact_mut(4) {
        let rgb = u32::from_ne_bytes(pixel.try_into().unwrap());
        pixel.copy_from_slice(&[(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255]);
    }
    Ok(Pixels::from_rgba(w as u32, h as u32, rgba))
}
