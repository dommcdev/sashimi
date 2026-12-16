use super::preview::Result;
use gio::glib;
use rune::Pixels;
use std::{collections::VecDeque, path::Path};

/// Lives on the PDF worker. Poppler never crosses threads.
pub struct Pdf {
    pub request: u64,
    doc: poppler::Document,
    pages: VecDeque<(usize, bool, Pixels)>,
}

impl Pdf {
    pub fn open(request: u64, path: &Path) -> Result<Self> {
        let doc = // Not gio::File::uri(): on a gvfs FUSE path that is sftp://…, which Poppler rejects.
        poppler::Document::from_file(&glib::filename_to_uri(path, None)?, None)?;
        if doc.n_pages() <= 0 {
            return Err("This PDF has no pages".into());
        }
        Ok(Self {
            request,
            doc,
            pages: VecDeque::new(),
        })
    }

    pub fn len(&self) -> usize {
        self.doc.n_pages() as usize
    }

    pub fn page(&mut self, index: usize, large: bool) -> Result<Pixels> {
        if let Some((_, _, pixels)) = self
            .pages
            .iter()
            .find(|(i, big, _)| *i == index && (*big || !large))
        {
            return Ok(pixels.clone());
        }
        let page = self
            .doc
            .page(index as i32)
            .ok_or("Could not load this page")?;
        let (w, h) = page.size();
        if !(w.is_finite() && h.is_finite() && w > 0. && h > 0.) {
            return Err("Invalid PDF page size".into());
        }
        let edge = if large { 3000. } else { 1440. };
        let scale = edge / w.max(h);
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
        let pixels = Pixels::from_rgba(w as u32, h as u32, rgba);
        // Three normal pages, or one detail render, within ~35 MiB.
        self.pages.retain(|(_, big, _)| !*big && !large);
        self.pages.push_front((index, large, pixels.clone()));
        self.pages.truncate(3);
        Ok(pixels)
    }
}
