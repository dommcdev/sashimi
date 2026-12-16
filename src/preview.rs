use crate::{
    media,
    pdf::Pdf,
    picture::{self, Picture},
    word,
};
use rune::Pixels;
use std::{
    error::Error,
    fs::{self, File},
    io::Read,
    path::Path,
};

pub type Result<T> = std::result::Result<T, Box<dyn Error>>;

pub enum Content {
    Picture(Picture),
    /// Page sizes in points, and the rendered pages near the view: (index, large, pixels).
    Pdf {
        sizes: Vec<[f32; 2]>,
        rendered: Vec<(usize, bool, Pixels)>,
    },
    Word(Box<word::Word>),
    Playback(bool),
    Text(String),
    Listing(Vec<Entry>),
    Message(String),
}

pub struct Entry {
    pub name: String,
    pub folder: bool,
    pub size: Option<u64>,
}

pub fn extension(path: &Path) -> String {
    path.extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}

pub fn is_word(ext: &str) -> bool {
    matches!(ext, "docx" | "doc" | "odt" | "docm" | "dotx" | "rtf")
}

pub fn is_image(ext: &str) -> bool {
    matches!(
        ext,
        "png"
            | "jpeg"
            | "jpg"
            | "jpe"
            | "bmp"
            | "gif"
            | "webp"
            | "tif"
            | "tiff"
            | "ico"
            | "svg"
            | "svgz"
            | "apng"
            | "heif"
            | "heic"
    )
}

pub fn size(bytes: u64) -> String {
    match bytes {
        0..1000 => format!("{bytes} B"),
        1000..1_000_000 => format!("{:.1} kB", bytes as f64 / 1000.),
        1_000_000..1_000_000_000 => format!("{:.1} MB", bytes as f64 / 1e6),
        _ => format!("{:.2} GB", bytes as f64 / 1e9),
    }
}

pub const ITEMS: usize = 200;
pub fn listing(mut entries: Vec<Entry>, total: usize, limited: bool) -> (Content, String) {
    entries.sort_by_cached_key(|e| (!e.folder, e.name.to_lowercase()));
    let extra = if limited { "+" } else { "" };
    let suffix = if total == 1 { "" } else { "s" };
    (
        Content::Listing(entries),
        format!("{total}{extra} item{suffix}"),
    )
}

fn folder(path: &Path) -> Result<(Content, String)> {
    let mut entries = Vec::new();
    for item in fs::read_dir(path)?.take(ITEMS + 1) {
        let item = item?;
        if entries.len() == ITEMS {
            return Ok(listing(entries, ITEMS, true));
        }
        let kind = item.file_type()?;
        let size = if kind.is_file() {
            item.metadata().ok().map(|m| m.len())
        } else {
            None
        };
        entries.push(Entry {
            name: item.file_name().to_string_lossy().into_owned(),
            folder: kind.is_dir(),
            size,
        });
    }
    let n = entries.len();
    Ok(listing(entries, n, false))
}

fn archive(path: &Path) -> Result<(Content, String)> {
    let mut archive = zip::ZipArchive::new(File::open(path)?)?;
    let total = archive.len();
    let mut entries = Vec::new();
    for i in 0..total.min(ITEMS) {
        let f = archive.by_index_raw(i)?;
        entries.push(Entry {
            name: f.name().chars().take(256).collect(),
            folder: f.is_dir(),
            size: f.is_file().then(|| f.size()),
        });
    }
    Ok(listing(entries, total, false))
}

fn text(path: &Path, bytes: u64) -> Result<(Content, String)> {
    const LIMIT: u64 = 64 * 1024;
    let mut data = Vec::new();
    File::open(path)?.take(LIMIT).read_to_end(&mut data)?;
    let detail = if bytes > LIMIT {
        format!("First 64 KiB of {}", size(bytes))
    } else {
        size(bytes)
    };
    let text = if data.starts_with(&[0xff, 0xfe]) || data.starts_with(&[0xfe, 0xff]) {
        let read = if data[0] == 0xff {
            u16::from_le_bytes
        } else {
            u16::from_be_bytes
        };
        String::from_utf16_lossy(
            &data[2..]
                .chunks_exact(2)
                .map(|b| read([b[0], b[1]]))
                .collect::<Vec<_>>(),
        )
    } else if data.contains(&0)
        || std::str::from_utf8(&data).is_err_and(|e| e.error_len().is_some())
    {
        return Ok((Content::Message("No preview available".into()), size(bytes)));
    } else {
        String::from_utf8_lossy(data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&data)).into_owned()
    };
    let content = if text.is_empty() {
        Content::Message("Empty file".into())
    } else {
        Content::Text(text)
    };
    Ok((content, detail))
}

#[derive(Default)]
pub struct Backend {
    pub engine: Option<word::Engine>,
    pub pdf: Option<Pdf>,
    pictures: picture::Cache,
}

impl Backend {
    /// Renders a page of the PDF that request `id` opened, if it is still open.
    pub fn render(&mut self, id: u64, index: usize, large: bool) -> Option<Result<Pixels>> {
        let pdf = self.pdf.as_mut().filter(|p| p.request == id)?;
        Some(pdf.page(index, large))
    }

    pub fn load(
        &mut self,
        job: &crate::Job,
        first: bool,
        early: impl FnOnce(Pixels),
    ) -> Result<(Content, String)> {
        let path = &job.path;
        let meta = path.metadata()?;
        if meta.is_dir() {
            return folder(path);
        }
        if !meta.is_file() {
            return Err("Select a regular file".into());
        }
        let ext = extension(path);
        let bytes = meta.len();
        let mut detail = size(bytes);
        let content = match ext.as_str() {
            "pdf" => {
                if self.pdf.as_ref().is_none_or(|p| p.request != job.id) {
                    self.pdf = Some(Pdf::open(job.id, path)?);
                }
                let doc = self.pdf.as_mut().unwrap();
                Content::Pdf {
                    rendered: vec![(0, false, doc.page(0, false)?)],
                    sizes: doc.sizes(false),
                }
            }
            e if is_word(e) => {
                let engine = self.engine.get_or_insert_with(word::Engine::new);
                Content::Word(Box::new(engine.load(path, first)?))
            }
            e if is_image(e) => {
                if bytes > 192 << 20 {
                    return Err("Image exceeds the preview size limit".into());
                }
                let picture = if !job.large
                    && let Some(p) = self.pictures.get(path, &meta)
                {
                    p
                } else {
                    if !job.large
                        && bytes >= 512_000
                        && let Some(p) = picture::thumbnail(path, &meta)
                    {
                        early(p);
                    }
                    let p = picture::load(path, &ext, job.large)?;
                    if !job.large
                        && !matches!(ext.as_str(), "gif" | "webp" | "apng" | "svg" | "svgz")
                    {
                        self.pictures.insert(path, &meta, p.clone());
                    }
                    p
                };
                let (w, h) = picture.dimensions;
                detail = format!("{w} × {h}   ·   {detail}");
                Content::Picture(picture)
            }
            "zip" | "jar" | "epub" | "cbz" => return archive(path),
            _ if let Some(video) = media::kind(path) => {
                if video && let Some(p) = picture::thumbnail(path, &meta) {
                    early(p);
                }
                Content::Playback(video)
            }
            _ => return text(path, bytes),
        };
        Ok((content, detail))
    }
}
