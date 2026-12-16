use super::preview::Result;
use gio::glib;
use rune::Pixels;
use std::{collections::VecDeque, path::Path};

/// Rendered pages kept on the worker for scrolling back: a few normal pages or one or two
/// detail renders.
const BUDGET: usize = 48 << 20;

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

    /// Page sizes in points, for laying out pages before they render: every page's, or (cheap
    /// for long documents) the first page's for all of them.
    pub fn sizes(&self, all: bool) -> Vec<[f32; 2]> {
        let mut last = [612., 792.];
        let n = self.doc.n_pages();
        let mut sizes: Vec<_> = (0..if all { n } else { 1 })
            .map(|i| {
                if let Some((w, h)) = self.doc.page(i).map(|p| p.size())
                    && w.is_finite()
                    && h.is_finite()
                    && w > 0.
                    && h > 0.
                {
                    last = [w as f32, h as f32];
                }
                last
            })
            .collect();
        sizes.resize(n as usize, last);
        sizes
    }

    pub fn page(&mut self, index: usize, large: bool) -> Result<Pixels> {
        if let Some(at) = self
            .pages
            .iter()
            .position(|(i, big, _)| *i == index && (*big || !large))
        {
            let hit = self.pages.remove(at).unwrap();
            let pixels = hit.2.clone();
            self.pages.push_front(hit);
            return Ok(pixels);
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
        self.pages.retain(|(i, _, _)| *i != index);
        self.pages.push_front((index, large, pixels.clone()));
        let mut total = 0;
        self.pages.retain(|(_, _, p)| {
            let (w, h) = p.size();
            total += w as usize * h as usize * 4;
            total <= BUDGET
        });
        Ok(pixels)
    }
}
