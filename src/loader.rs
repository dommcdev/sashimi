use crate::{
    State,
    preview::{self, Backend, Content},
    word,
};
use rune::AppHandle;
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Instant,
};

#[derive(Clone)]
pub struct Job {
    pub service: Option<crate::bus::Service>,
    pub id: u64,
    pub path: PathBuf,
    pub start: Instant,
    pub large: bool,
    /// A GIO URI to copy to `path` first, when there is no usable local path.
    pub remote: Option<String>,
    /// PDF pages to render for an open document, nearest first: (index, large).
    pub pages: Vec<(usize, bool)>,
}

impl Job {
    pub fn new(path: PathBuf, id: u64, start: Instant) -> Self {
        Self {
            service: None,
            path,
            id,
            start,
            large: false,
            remote: None,
            pages: Vec::new(),
        }
    }

    pub fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or(self.path.as_os_str())
            .to_string_lossy()
            .into_owned()
    }
}

type Queue = mpsc::Sender<Option<Job>>;

// Do not make a text preview wait behind a large image, PDF, or Quire layout.
#[derive(Clone)]
pub struct Loader {
    selected: Arc<AtomicU64>,
    quick: Queue,
    images: Queue,
    videos: Queue,
    documents: Queue,
    pdf: Queue,
    remote: Queue,
    app: AppHandle<State>,
}

impl Loader {
    pub fn new(app: AppHandle<State>, prewarm: bool) -> Self {
        let selected = Arc::new(AtomicU64::new(0));
        let lane = |warm| worker(app.clone(), selected.clone(), warm);
        Self {
            quick: lane(false),
            images: lane(false),
            videos: lane(false),
            documents: lane(prewarm),
            pdf: lane(false),
            remote: lane(false),
            selected,
            app: app.clone(),
        }
    }

    pub fn load(&self, job: Job) {
        let ext = preview::extension(&job.path);
        let lane = match ext.as_str() {
            _ if job.remote.is_some() => &self.remote,
            "pdf" => &self.pdf,
            e if preview::is_word(e) => &self.documents,
            e if preview::is_image(e) => &self.images,
            _ if crate::media::kind(&job.path) == Some(true) => &self.videos,
            _ => &self.quick,
        };
        // A new selection releases the previous file's open PDF on whichever lane it isn't using.
        if self.selected.swap(job.id, Ordering::Relaxed) != job.id {
            for other in [&self.pdf, &self.remote] {
                if !std::ptr::eq(other, lane) {
                    let _ = other.send(None);
                }
            }
        }
        // Slow storage (network mounts) would otherwise leave a blank window.
        let (id, app) = (job.id, self.app.clone());
        if job.pages.is_empty() && !job.large {
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(250));
                app.update_if(move |s, _| {
                    let idle = s.id() == id && s.content.is_none() && s.loading.is_none();
                    if idle {
                        s.loading = Some("Loading…".into());
                    }
                    idle
                });
            });
        }
        let _ = lane.send(Some(job));
    }

    pub fn close(&self, id: u64) {
        if self
            .selected
            .compare_exchange(id, 0, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
        {
            let _ = self.pdf.send(None);
            let _ = self.remote.send(None);
        }
    }
}

fn worker(app: AppHandle<State>, selected: Arc<AtomicU64>, warm: bool) -> Queue {
    let (send, recv) = mpsc::channel::<Option<Job>>();
    std::thread::spawn(move || {
        let mut backend = Backend::default();
        if warm {
            backend.engine = Some(word::Engine::new());
        }
        let mut pending = None;
        while let Some(next) = pending.take().or_else(|| recv.recv().ok()) {
            let Some(job) = recv.try_iter().last().unwrap_or(next) else {
                backend.pdf = None;
                continue;
            };
            let id = job.id;
            let current = || selected.load(Ordering::Relaxed) == id;
            if !current() {
                continue;
            }
            if !job.pages.is_empty() {
                pending = pages(&mut backend, &job, &recv, &app);
                continue;
            }
            if let Some(uri) = &job.remote {
                let fetched = crate::remote::fetch(uri, &job.path, &current, &mut |msg| {
                    app.update_if(move |s, _| {
                        let shown = s.id() == id && s.content.is_none();
                        if shown {
                            s.loading = Some(msg);
                        }
                        shown
                    });
                });
                let done = match fetched {
                    Ok(None) => None,
                    Ok(Some(listing)) => Some(listing),
                    Err(_) if !current() => continue,
                    Err(e) => Some((
                        Content::Message(format!("Could not read this file: {e}")),
                        String::new(),
                    )),
                };
                if let Some((content, detail)) = done {
                    app.update_if(move |s, tx| {
                        if s.id() != id {
                            return false;
                        }
                        s.receive(content, detail);
                        tx.instant();
                        true
                    });
                    if let Some(service) = &job.service {
                        service.show(id, &app);
                    }
                    continue;
                }
            }
            // Only the selected file may publish results, including a late full layout.
            for first in [true, false] {
                let mut has_thumb = false;
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    backend.load(&job, first, |thumb| {
                        has_thumb = true;
                        app.update_if(move |s, _| {
                            if s.id() != id || s.content.is_some() {
                                return false;
                            }
                            s.thumbnail = Some(thumb);
                            true
                        });
                        if let Some(service) = &job.service {
                            service.show(id, &app);
                        }
                    })
                }));
                if !current() {
                    break;
                }
                let result = match result {
                    Ok(result) => result,
                    Err(_) => {
                        backend = Backend::default();
                        Err("The file could not be decoded".into())
                    }
                };
                let (content, detail) = match result {
                    Ok(loaded) => loaded,
                    Err(e) if !first || job.large => {
                        eprintln!("Detail preview failed: {e}");
                        break;
                    }
                    Err(e) => (Content::Message(e.to_string()), String::new()),
                };
                let more = first && matches!(&content, Content::Word(doc) if !doc.complete());
                let poster = !has_thumb && matches!(content, Content::Playback(true));
                if first && !job.large {
                    eprintln!("request {id}: content ready in {:?}", job.start.elapsed());
                }
                app.update_if(move |s, tx| {
                    if s.id() != id {
                        return false;
                    }
                    s.receive(content, detail);
                    tx.instant();
                    true
                });
                if let Some(service) = &job.service {
                    service.show(id, &app);
                }
                // The first page went out laid out as if all pages were its size; correct that.
                if first
                    && let Some(pdf) = backend.pdf.as_ref().filter(|p| p.request == id)
                    && let sizes = pdf.sizes(true)
                    && sizes.windows(2).any(|w| w[0] != w[1])
                {
                    app.update_if(move |s, _| match &mut s.content {
                        Some(Content::Pdf { sizes: old, .. })
                            if s.job.as_ref().is_some_and(|j| j.id == id) =>
                        {
                            *old = sizes;
                            true
                        }
                        _ => false,
                    });
                }
                if poster
                    && current()
                    && let Some(frame) = crate::media::poster(&job.path)
                {
                    app.update_if(move |s, _| {
                        if s.id() != id || s.media.as_ref().is_some_and(|m| m.ready()) {
                            return false;
                        }
                        s.thumbnail = Some(frame);
                        true
                    });
                }
                if !more {
                    break;
                }
            }
        }
    });
    send
}

/// Renders a PDF job's pages one by one, posting each as it lands, until a newer job arrives
/// (returned so the worker takes it next).
fn pages(
    backend: &mut Backend,
    job: &Job,
    recv: &mpsc::Receiver<Option<Job>>,
    app: &AppHandle<State>,
) -> Option<Option<Job>> {
    let id = job.id;
    for &(index, large) in &job.pages {
        if let Ok(next) = recv.try_recv() {
            return Some(next);
        }
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            backend.render(id, index, large)
        }));
        match result {
            Ok(Some(Ok(pixels))) => {
                app.update_if(move |s, _| s.id() == id && s.receive_page(index, large, pixels));
            }
            Ok(Some(Err(e))) => eprintln!("Page {} failed: {e}", index + 1),
            Ok(None) => break,
            Err(_) => {
                backend.pdf = None;
                break;
            }
        }
    }
    None
}
