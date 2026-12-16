//! Word processor documents (DOCX, DOC, ODT, RTF) laid out and painted by Quire's engine.

use quire_layout::DocLayout;
use quire_model::{Document, ImageAdjust};
use quire_rune::{Host, Pic};
use rune::{El, Image, ImageCache, Pixels, Waker, el};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Keeps fonts and the parsed document warm between a request's first page and its full layout.
#[derive(Default)]
pub struct Engine {
    layout: quire_layout::Engine,
    doc: Option<(PathBuf, Arc<Document>)>,
}

impl Engine {
    pub fn new() -> Self {
        Self::default()
    }

    /// Lays out the first page only (`first_only`, always parsing afresh) or the whole document
    /// (reusing the document and shaped paragraphs from the first-page pass for the same path).
    pub fn load(&mut self, path: &Path, first_only: bool) -> Result<Word, String> {
        let doc = match &self.doc {
            Some((p, doc)) if !first_only && p == path => doc.clone(),
            _ => {
                let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
                let doc = quire_formats::open(&bytes, &path.to_string_lossy())
                    .map_err(|e| format!("{e:?}"))?;
                let doc = Arc::new(doc);
                quire_rune::register_fonts(&doc);
                self.layout.clear_cache();
                self.doc = Some((path.to_owned(), doc.clone()));
                doc
            }
        };
        let layout = if first_only {
            self.layout.layout_upto(&doc, 1)
        } else {
            self.layout.layout(&doc)
        };
        if !first_only || layout.complete {
            self.doc = None;
        }
        if layout.pages.is_empty() {
            return Err("No pages".into());
        }
        Ok(Word {
            doc,
            layout,
            cache: None,
            images: RefCell::default(),
            rasters: Arc::default(),
            waker: None,
            dirty: Arc::default(),
        })
    }
}

/// A laid-out document, ready to paint.
pub struct Word {
    doc: Arc<Document>,
    layout: DocLayout,
    cache: Option<ImageCache>,
    images: RefCell<HashMap<Arc<str>, Image>>,
    /// Metafiles rasterized on workers: `None` while working, then `Some(None)` if they failed.
    rasters: Arc<Mutex<HashMap<Arc<str>, Option<Option<Pixels>>>>>,
    waker: Option<Waker>,
    dirty: Arc<AtomicBool>,
}

impl Word {
    pub fn complete(&self) -> bool {
        self.layout.complete
    }

    pub fn reuse_images(&mut self, previous: &mut Self) {
        if Arc::ptr_eq(&self.doc, &previous.doc) {
            self.cache = previous.cache.take();
            self.images = std::mem::take(&mut previous.images);
            self.rasters = previous.rasters.clone();
            self.dirty = previous.dirty.clone();
        }
    }

    /// Enables pictures: they decode off-thread as pages show them and wake the window.
    pub fn setup(&mut self, waker: Waker) {
        let dirty = self.dirty.clone();
        let waker: Waker = Arc::new(move || {
            dirty.store(true, Ordering::Release);
            waker();
        });
        self.cache
            .get_or_insert_with(|| ImageCache::new(waker.clone()));
        self.waker = Some(waker);
    }

    pub fn poll(&self) -> bool {
        self.dirty.swap(false, Ordering::Acquire)
    }

    pub fn page_count(&self) -> usize {
        self.layout.pages.len()
    }

    /// Page `index`'s size in points.
    pub fn size(&self, index: usize) -> [f32; 2] {
        self.layout
            .pages
            .get(index)
            .map_or([612., 792.], |page| [page.w.max(1.), page.h.max(1.)])
    }

    /// Page `index` (zero-based) scaled to fit `width` × `height`, centred there.
    pub fn view(&self, index: usize, width: f32, height: f32) -> El {
        let Some(page) = self
            .layout
            .pages
            .get(index.min(self.layout.pages.len().saturating_sub(1)))
        else {
            return el();
        };
        let k = (width / page.w).min(height / page.h).max(0.01);
        el().size(width, height).center().child(quire_rune::page_el(
            self,
            page,
            self.doc.settings.page_color(),
            k,
        ))
    }
}

impl Host for Word {
    fn picture(&self, media: &Arc<str>, _adjust: Option<&ImageAdjust>) -> Pic {
        if let Some(img) = self.images.borrow().get(media) {
            return if img.error().is_none() {
                Pic::Ready(img.pixels().clone())
            } else {
                Pic::Missing
            };
        }
        let (Some(cache), Some(m)) = (&self.cache, self.doc.media(media)) else {
            return if self.cache.is_none() {
                Pic::Pending
            } else {
                Pic::Missing
            };
        };
        if quire_formats::metafile::is_metafile(&m.data) {
            let mut rasters = self.rasters.lock().unwrap();
            return match rasters.get(media) {
                Some(Some(Some(px))) => Pic::Ready(px.clone()),
                Some(Some(None)) => Pic::Missing,
                Some(None) => Pic::Pending,
                None => {
                    rasters.insert(media.clone(), None);
                    drop(rasters);
                    let (data, name, rasters, waker) = (
                        m.data.clone(),
                        media.clone(),
                        self.rasters.clone(),
                        self.waker.clone(),
                    );
                    std::thread::spawn(move || {
                        let px = quire_formats::metafile::raster_fallback(&data, 2.0, 1600)
                            .map(|(w, h, px)| Pixels::from_rgba(w, h, px));
                        rasters.lock().unwrap().insert(name, Some(px));
                        if let Some(w) = waker {
                            w();
                        }
                    });
                    Pic::Pending
                }
            };
        }
        let img = cache.load(m.data.as_arc());
        self.images.borrow_mut().insert(media.clone(), img.clone());
        if img.error().is_none() {
            Pic::Ready(img.pixels().clone())
        } else {
            Pic::Missing
        }
    }
}
