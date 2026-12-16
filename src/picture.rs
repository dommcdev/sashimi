use super::preview::Result;
use gio::{glib, prelude::*};
use image::{DynamicImage, ImageDecoder, ImageReader, RgbaImage};
use rune::Pixels;
use std::{
    collections::VecDeque,
    fs::{File, Metadata},
    io::BufReader,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone)]
pub struct Picture {
    pub pixels: Pixels,
    pub dimensions: (u32, u32),
}

impl Picture {
    pub fn reduced(&self) -> bool {
        self.pixels.size() != self.dimensions
    }
}

#[derive(PartialEq)]
struct Stamp {
    path: PathBuf,
    dev: u64,
    ino: u64,
    changed: (i64, i64),
}

impl Stamp {
    fn new(path: &Path, meta: &Metadata) -> Self {
        Self {
            path: path.into(),
            dev: meta.dev(),
            ino: meta.ino(),
            changed: (meta.ctime(), meta.ctime_nsec()),
        }
    }
}

// RAM cache for quick backtracking. Only ordinary stills, never animation buffers.
#[derive(Default)]
pub struct Cache {
    items: VecDeque<(Stamp, Picture)>,
}

impl Cache {
    pub fn get(&mut self, path: &Path, meta: &Metadata) -> Option<Picture> {
        let stamp = Stamp::new(path, meta);
        let pos = self.items.iter().position(|(s, _)| *s == stamp)?;
        let entry = self.items.remove(pos)?;
        let picture = entry.1.clone();
        self.items.push_front(entry);
        Some(picture)
    }

    pub fn insert(&mut self, path: &Path, meta: &Metadata, picture: Picture) {
        self.items.push_front((Stamp::new(path, meta), picture));
        let mut bytes = 0u64;
        self.items.truncate(8);
        self.items.retain(|(_, p)| {
            let (w, h) = p.pixels.size();
            bytes += u64::from(w) * u64::from(h) * 4;
            bytes <= 320 << 20
        });
    }
}

// Use an already generated Nautilus thumbnail only if it still identifies this file.
pub fn thumbnail(path: &Path, meta: &Metadata) -> Option<Pixels> {
    let uri = gio::File::for_path(path).uri();
    let sum = glib::compute_checksum_for_string(glib::ChecksumType::Md5, &uri)?;
    let dir = glib::user_cache_dir().join("thumbnails");
    for class in ["large", "x-large", "normal", "xx-large"] {
        let Ok(file) = File::open(dir.join(class).join(format!("{sum}.png"))) else {
            continue;
        };
        if file.metadata().ok()?.len() > 5 << 20 {
            continue;
        }
        let mut decoder = png::Decoder::new(BufReader::new(file));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().ok()?;
        if reader.info().width > 1024 || reader.info().height > 1024 {
            continue;
        }
        let mut data = vec![0; reader.output_buffer_size()?];
        let output = reader.next_frame(&mut data).ok()?;
        reader.finish().ok()?;
        let field = |key: &str| {
            reader
                .info()
                .uncompressed_latin1_text
                .iter()
                .find(|v| v.keyword == key)
                .map(|v| v.text.as_str())
        };
        if field("Thumb::URI") != Some(uri.as_str())
            || field("Thumb::MTime").and_then(|s| s.parse().ok()) != Some(meta.mtime())
            || field("Thumb::Size").is_some_and(|size| size.parse::<u64>().ok() != Some(meta.len()))
        {
            continue;
        }
        let rgba = match output.color_type {
            png::ColorType::Rgba => data,
            png::ColorType::Rgb => data
                .chunks_exact(3)
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
            _ => continue,
        };
        return Some(Pixels::from_rgba(output.width, output.height, rgba));
    }
    None
}

const MAX_EDGE: u32 = 8192;
/// 16K × 8K: beyond this, even a zoomed view is reduced.
const MAX_PIXELS: usize = 128 << 20;

pub fn load(path: &Path, ext: &str, large: bool) -> Result<Picture> {
    // Native resolution: only very large images (beyond 8K) are reduced, and zooming into
    // one asks for up to twice that. The renderer mipmaps when fitting to the window.
    let edge = if large { MAX_EDGE * 2 } else { MAX_EDGE };
    if matches!(
        ext,
        "gif" | "webp" | "svg" | "svgz" | "apng" | "heif" | "heic"
    ) {
        let cache = rune::ImageCache::new(Arc::new(|| {}));
        // Only SVG uses the size: rasterize sharp for a large window, more when zoomed.
        let image = cache.file(path, if large { 8192. } else { 2560. }, 1.);
        let [w, h] = image
            .wait()
            .map_err(|e| format!("Cannot decode image: {e:?}"))?;
        return Ok(Picture {
            pixels: image.pixels().clone(),
            dimensions: (w, h),
        });
    }
    if ext == "png"
        && let Some(p) = scaled_png(path, edge)?
    {
        return Ok(p);
    }
    let (image, dimensions) = if matches!(ext, "jpg" | "jpeg" | "jpe") {
        jpeg(path, edge)?
    } else {
        let mut decoder = ImageReader::open(path)?
            .with_guessed_format()?
            .into_decoder()?;
        if decoder.total_bytes() > 1 << 30 {
            return Err("Image too large".into());
        }
        let orientation = decoder.orientation()?;
        let full = DynamicImage::from_decoder(decoder)?;
        let dimensions = oriented(full.width(), full.height(), orientation);
        let mut image = if full.width().max(full.height()) > edge {
            full.resize(edge, edge, image::imageops::FilterType::Triangle)
        } else {
            full
        };
        image.apply_orientation(orientation);
        (image, dimensions)
    };
    let buf = image.into_rgba8();
    Ok(Picture {
        pixels: Pixels::from_rgba(buf.width(), buf.height(), buf.into_raw()),
        dimensions,
    })
}

// Sample straight from decoded rows rather than allocating and resizing a full raster.
fn scaled_png(path: &Path, edge: u32) -> Result<Option<Picture>> {
    use image::metadata::Orientation;
    let mut decoder = png::Decoder::new(BufReader::with_capacity(65536, File::open(path)?));
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info()?;
    let info = reader.info();
    let (w, h) = (info.width, info.height);
    if w.max(h) <= edge || info.interlaced || info.animation_control.is_some() {
        return Ok(None);
    }
    let channels = match reader.output_color_type().0 {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        _ => return Ok(None),
    };
    if reader
        .output_buffer_size()
        // Rows stream through, so only the (bounded) output is allocated.
        .is_none_or(|len| len > 4 << 30)
    {
        return Err("Image too large".into());
    }
    let scale = edge as f64 / w.max(h) as f64;
    let scaled = |n| ((n as f64 * scale).round() as u32).max(1);
    let (ow, oh) = (scaled(w), scaled(h));
    let sample = |i: u32, n: u32, m: u32| ((2 * i + 1) as u64 * n as u64 / (2 * m) as u64) as usize;
    let xs: Vec<_> = (0..ow).map(|x| sample(x, w, ow) * channels).collect();
    let mut buf = RgbaImage::new(ow, oh);
    let mut dest = 0;
    for y in 0..h {
        let row = reader.next_row()?.ok_or("Incomplete PNG")?;
        if dest >= oh || sample(dest, h, oh) != y as usize {
            continue;
        }
        let data = row.data();
        for (out, &x) in buf.rows_mut().nth(dest as usize).unwrap().zip(&xs) {
            out.0 = [
                data[x],
                data[x + 1],
                data[x + 2],
                if channels == 4 { data[x + 3] } else { 255 },
            ];
        }
        dest += 1;
    }
    reader.finish()?;
    let orientation = reader
        .info()
        .exif_metadata
        .as_deref()
        .and_then(Orientation::from_exif_chunk)
        .unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::ImageRgba8(buf);
    image.apply_orientation(orientation);
    Ok(Some(Picture {
        dimensions: oriented(w, h, orientation),
        pixels: Pixels::from_rgba(image.width(), image.height(), image.into_rgba8().into_raw()),
    }))
}

fn oriented(w: u32, h: u32, orientation: image::metadata::Orientation) -> (u32, u32) {
    if orientation.to_exif() >= 5 {
        (h, w)
    } else {
        (w, h)
    }
}

fn jpeg(path: &Path, edge: u32) -> Result<(DynamicImage, (u32, u32))> {
    use image::metadata::Orientation;
    use turbojpeg::{Decompressor, Image, PixelFormat, ScalingFactor};
    let data = std::fs::read(path)?;
    let mut decoder = Decompressor::new()?;
    decoder.set_scan_limit(128)?;
    decoder.set_max_memory(Some(1 << 30))?;
    let header = decoder.read_header(&data)?;
    let factor = [
        ScalingFactor::ONE,
        ScalingFactor::ONE_HALF,
        ScalingFactor::ONE_QUARTER,
        ScalingFactor::ONE_EIGHTH,
    ]
    .into_iter()
    .find(|f| {
        f.scale(header.width.max(header.height)) <= edge as usize
            && f.scale(header.width) * f.scale(header.height) <= MAX_PIXELS
    })
    .unwrap_or(ScalingFactor::ONE_EIGHTH);
    decoder.set_scaling_factor(factor)?;
    let (width, height) = (factor.scale(header.width), factor.scale(header.height));
    if width * height > MAX_PIXELS {
        return Err("Image too large".into());
    }
    let mut pixels = RgbaImage::new(width as u32, height as u32);
    let cmyk = matches!(
        header.colorspace,
        turbojpeg::Colorspace::CMYK | turbojpeg::Colorspace::YCCK
    );
    decoder.decompress(
        &data,
        Image {
            pixels: pixels.as_mut(),
            width,
            height,
            pitch: width * 4,
            format: if cmyk {
                PixelFormat::CMYK
            } else {
                PixelFormat::RGBA
            },
        },
    )?;
    if cmyk {
        // Adobe CMYK stores the inverse ink coverage, including the black channel.
        let inverted = data
            .windows(7)
            .take(65536)
            .any(|s| s == b"\xff\xee\x00\x0eAdo");
        for p in pixels.chunks_exact_mut(4) {
            if !inverted {
                for v in p.iter_mut() {
                    *v = 255 - *v;
                }
            }
            let k = u16::from(p[3]);
            for v in &mut p[..3] {
                *v = ((u16::from(*v) * k + 127) / 255) as u8;
            }
            p[3] = 255;
        }
    }
    let mut image = DynamicImage::ImageRgba8(pixels);
    let mut metadata = zune_jpeg::JpegDecoder::new(zune_core::bytestream::ZCursor::new(&data));
    let orientation = metadata
        .decode_headers()
        .ok()
        .and_then(|_| metadata.exif())
        .and_then(|b| Orientation::from_exif_chunk(b))
        .unwrap_or(Orientation::NoTransforms);
    image.apply_orientation(orientation);
    Ok((
        image,
        oriented(header.width as u32, header.height as u32, orientation),
    ))
}
