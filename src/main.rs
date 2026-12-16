#[cfg(not(target_os = "linux"))]
compile_error!("Sashimi targets Linux only");

mod bus;
mod loader;
mod media;
mod pdf;
mod picture;
mod preview;
mod remote;
mod ui;
mod word;

use loader::{Job, Loader};
use preview::Content;
use rune::{App, AppSpec, Key, KeyEvent, Tx, Waker};
use std::{path::PathBuf, time::Instant};

#[derive(Default)]
struct State {
    job: Option<Job>,
    loader: Option<Loader>,
    service: Option<bus::Service>,
    waker: Option<Waker>,
    content: Option<Content>,
    thumbnail: Option<rune::Pixels>,
    /// Shown while a slow (usually remote) file loads.
    loading: Option<String>,
    media: Option<media::Media>,
    detail: String,
    page: usize,
    zoom: ui::Zoom,
    scroll: std::rc::Rc<ui::Scroll>,
    track: ui::Track,
    /// Keep `page` through programmatic scrolls (a page jump or zoom), not a drag.
    held: bool,
    /// Renders PDF pages in place of the loader for headless snapshots.
    snapshot: Option<preview::Backend>,
}

impl State {
    fn id(&self) -> u64 {
        self.job.as_ref().map_or(0, |j| j.id)
    }

    fn view_key(&self) -> String {
        format!("pages-{}", self.id())
    }

    fn reset(&mut self) {
        let waker = self.waker.take();
        *self = Self {
            waker,
            ..Self::default()
        };
    }

    fn receive(&mut self, mut content: Content, detail: String) {
        self.loading = None;
        if let (Some(Content::Word(old)), Content::Word(new)) = (&mut self.content, &mut content) {
            new.reuse_images(old);
        }
        if !matches!(content, Content::Playback(true)) {
            self.thumbnail = None;
        }
        self.content = Some(content);
        self.detail = detail;
        self.setup_content();
    }

    fn setup_content(&mut self) {
        let (Some(waker), Some(job)) = (&self.waker, &self.job) else {
            return;
        };
        match &mut self.content {
            Some(Content::Playback(video)) if self.media.is_none() => {
                self.media = Some(media::Media::new(&job.path, *video, waker.clone()));
            }
            Some(Content::Word(doc)) => doc.setup(waker.clone()),
            _ => {}
        }
    }

    fn pages(&self) -> usize {
        match &self.content {
            Some(Content::Word(doc)) => doc.page_count(),
            Some(Content::Pdf { sizes, .. }) => sizes.len(),
            _ => 0,
        }
    }

    /// The document's pages laid out for a view `width` points wide at zoom `zoom`.
    fn layout_at(&self, width: f32, zoom: f32) -> Option<ui::Pages> {
        let sizes = match &self.content {
            Some(Content::Word(doc)) => (0..doc.page_count()).map(|i| doc.size(i)).collect(),
            Some(Content::Pdf { sizes, .. }) => sizes.clone(),
            _ => return None,
        };
        Some(ui::Pages::new(&sizes, width, zoom))
    }

    fn layout(&self, width: f32) -> Option<ui::Pages> {
        self.layout_at(width, self.zoom.factor)
    }

    /// Scrolls the document so `page` shows from its top.
    fn go(&mut self, page: usize, tx: &mut Tx) {
        let page = page.min(self.pages().saturating_sub(1));
        let [x, _, w, _] = self.scroll.at.get();
        if let Some(pages) = self.layout(w) {
            self.page = page;
            self.held = true;
            tx.scroll_to(self.view_key(), x, pages.tops[page]);
        }
    }

    /// Takes the document view's latest report of what it shows.
    fn follow(&mut self) -> bool {
        let Some(track) = self.scroll.report.take() else {
            return false;
        };
        self.page = track.page;
        self.track = track;
        if let Some(Content::Pdf { rendered, .. }) = &mut self.content {
            let (lo, hi) = track.near;
            rendered.retain(|r| (lo..hi).contains(&r.0));
        }
        self.request();
        true
    }

    /// Asks for the PDF pages near the view that are missing, or too coarse when zoomed:
    /// the current page first, then the rest in view, then those below and above.
    fn request(&mut self) {
        let Some(Content::Pdf { rendered, .. }) = &self.content else {
            return;
        };
        let t = self.track;
        let zoomed = self.zoom.factor > 1.;
        let order = std::iter::once(t.page)
            .chain(t.visible.0..t.visible.1)
            .chain(t.visible.1..t.near.1)
            .chain((t.near.0..t.visible.0).rev());
        let mut want = Vec::new();
        for i in order {
            let large = zoomed && (t.visible.0..t.visible.1).contains(&i);
            if !want.iter().any(|w: &(usize, bool)| w.0 == i)
                && !rendered.iter().any(|r| r.0 == i && (r.1 || !large))
            {
                want.push((i, large));
            }
        }
        if want.is_empty() {
            return;
        }
        let Some(job) = &self.job else {
            return;
        };
        let (id, mut job) = (job.id, job.clone());
        if let Some(loader) = &self.loader {
            job.pages = want;
            loader.load(job);
        } else if let Some(mut backend) = self.snapshot.take() {
            for (i, large) in want {
                if let Some(Ok(pixels)) = backend.render(id, i, large) {
                    self.receive_page(i, large, pixels);
                }
            }
            self.snapshot = Some(backend);
        }
    }

    /// Keeps a rendered PDF page if it is still near the view.
    fn receive_page(&mut self, index: usize, large: bool, pixels: rune::Pixels) -> bool {
        let (lo, hi) = self.track.near;
        let Some(Content::Pdf { rendered, .. }) = &mut self.content else {
            return false;
        };
        if !(lo..hi).contains(&index) {
            return false;
        }
        match rendered.iter_mut().find(|r| r.0 == index) {
            Some(r) if r.1 && !large => return false,
            Some(r) => *r = (index, large, pixels),
            None => rendered.push((index, large, pixels)),
        }
        true
    }

    fn magnify(&mut self, factor: f32, anchor: [f32; 2], tx: &mut Tx) {
        let old = self.zoom.factor;
        let factor = factor.clamp(1., 8.);
        self.zoom.factor = factor;
        let [x, y, w, h] = self.scroll.at.get();
        if let (Some(before), Some(after)) = (self.layout_at(w, old), self.layout(w)) {
            let (ax, ay) = (w / 2. + anchor[0], h / 2. + anchor[1]);
            let [nx, ny] = before.map(&after, [x + ax, y + ay]);
            tx.scroll_to_instant(self.view_key(), (nx - ax).max(0.), (ny - ay).max(0.));
            self.held = true;
            self.request();
            return;
        }
        for (offset, point) in self.zoom.pan.iter_mut().zip(anchor) {
            *offset = if factor == 1. {
                0.
            } else {
                point + (*offset - point) * factor / old
            };
        }
        if factor > 1.
            && matches!(&self.content,Some(Content::Picture(p)) if p.reduced())
            && let (Some(job), Some(loader)) = (&mut self.job, &self.loader)
            && !job.large
        {
            job.large = true;
            loader.load(job.clone());
        }
    }

    fn open(&self, tx: &mut Tx) {
        if let Some(job) = &self.job {
            // Spawn without a shell; gio survives standalone viewer shutdown.
            if let Ok(mut child) = std::process::Command::new("gio")
                .arg("open")
                .arg("--")
                .arg(
                    job.remote
                        .as_deref()
                        .map_or(job.path.as_os_str(), std::ffi::OsStr::new),
                )
                .spawn()
            {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                tx.close_window();
            }
        }
    }
}

fn key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let letter = if let Key::Text(t) = &ev.key {
        t.as_str()
    } else {
        ""
    };
    match (&ev.key, letter) {
        (Key::Escape, _) | (_, " " | "q") => tx.close_window(),
        (Key::Enter, _) | (_, "o") => s.open(tx),
        (_, "f") => tx.toggle_full_screen(),
        (_, "+" | "=") => s.magnify(s.zoom.factor * 1.25, [0.; 2], tx),
        (_, "-") => s.magnify(s.zoom.factor / 1.25, [0.; 2], tx),
        (_, "0") => s.magnify(1., [0.; 2], tx),
        (Key::PageDown, _) | (_, "]") if s.pages() > 0 => s.go(s.page + 1, tx),
        (Key::PageUp, _) | (_, "[") if s.pages() > 0 => s.go(s.page.saturating_sub(1), tx),
        (Key::Home, _) if s.pages() > 0 => s.go(0, tx),
        (Key::End, _) if s.pages() > 0 => s.go(s.pages() - 1, tx),
        (_, "k" | "p") if let Some(m) = &mut s.media => m.toggle(),
        (_, "m") if let Some(m) = &mut s.media => m.mute(),
        (_, "j") if let Some(m) = &mut s.media => m.seek_by(-10.),
        (_, "l") if let Some(m) = &mut s.media => m.seek_by(10.),
        _ => {
            let dir = match ev.key {
                Key::Up => 2,
                Key::Down => 3,
                Key::Left => 4,
                Key::Right => 5,
                _ => return false,
            };
            if let Some(service) = &s.service {
                service.select(dir);
            } else if s.pages() > 0 {
                let page = if dir % 2 == 0 {
                    s.page.saturating_sub(1)
                } else {
                    s.page + 1
                };
                s.go(page, tx);
            } else if let Some(m) = &mut s.media {
                m.seek_by(if dir % 2 == 0 { -5. } else { 5. });
            } else {
                return false;
            }
        }
    }
    tx.instant();
    true
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let start = Instant::now();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let service = args.first().is_some_and(|a| a == "--service");
    let snapshot = args.iter().any(|a| a == "--snap");
    let spec = AppSpec {
        on_key: Some(key),
        setup: Some(|s: &mut State, waker| {
            s.waker = Some(waker);
            s.setup_content();
        }),
        poll: Some(|s, _, tx| {
            s.follow()
                | match &s.content {
                    Some(Content::Word(doc)) => doc.poll(),
                    _ => s.media.as_mut().is_some_and(|m| m.poll(tx)),
                }
        }),
        min_size: Some((350., 220.)),
        ..AppSpec::new("Sashimi", (920., 680.), State::default, ui::view)
    };
    let mut state = State::default();
    if !service {
        let Some(path) = args.last().filter(|a| *a != "-h" && *a != "--help") else {
            eprintln!("Usage: sashimi FILE | sashimi --toggle FILE | sashimi --service");
            return Ok(());
        };
        // Accept GIO URIs (smb://, sftp://, …) as well as paths.
        let arg = path.to_string_lossy();
        let uri = if arg.contains("://") {
            arg.into_owned()
        } else {
            let file = gio::File::for_path(std::path::absolute(PathBuf::from(path))?);
            gio::prelude::FileExt::uri(&file).into()
        };
        if args.first().is_some_and(|a| a == "--toggle") {
            return bus::toggle(&uri);
        }
        let (path, remote) = remote::resolve(&uri);
        let mut job = Job::new(path, 1, start);
        job.remote = remote;
        if snapshot {
            if let Some(uri) = &job.remote
                && let Some((content, detail)) =
                    remote::fetch(uri, &job.path, &|| true, &mut |_| {})?
            {
                state.receive(content, detail);
            }
            let mut backend = preview::Backend::default();
            if state.content.is_none() {
                let (content, detail) = backend.load(&job, true, |_| {})?;
                state.receive(content, detail);
            }
            if let (Some(Content::Pdf { sizes, .. }), Some(pdf)) =
                (&mut state.content, &backend.pdf)
            {
                *sizes = pdf.sizes(true);
            }
            state.snapshot = Some(backend);
        }
        state.job = Some(job);
    }
    let first = state.job.clone();
    let mut drawn = 0;
    let mut thumb = 0;
    let app = App::new_with(spec, move || state)
        .app_id("sashimi")
        .window_options(rune::WindowOptions::default().borderless(true))
        .on_frame_drawn(move |rt| {
            let s = &rt.state;
            if let Some(job) = &s.job
                && thumb != job.id
                && s.thumbnail.is_some()
                && s.media.as_ref().is_none_or(|m| !m.ready())
            {
                thumb = job.id;
                eprintln!(
                    "request {thumb}: thumbnail drawn in {:?}",
                    job.start.elapsed()
                );
            }
            if let Some(job) = &s.job
                && drawn != job.id
                && s.content.is_some()
                && s.media.as_ref().is_none_or(|m| m.ready())
            {
                drawn = job.id;
                eprintln!(
                    "request {drawn}: content drawn in {:?}",
                    job.start.elapsed()
                );
            }
        })
        .on_close(|s, _| {
            if let Some(loader) = &s.loader {
                loader.close(s.id());
            }
            if let Some(service) = &s.service {
                service.closed(s.id());
            }
            s.reset();
        });
    if service {
        let app = app.windowless();
        bus::start(app.handle())?;
        app.run();
    } else {
        if !snapshot {
            let handle = app.handle();
            let loader = Loader::new(handle.clone(), false);
            let start_loader = loader.clone();
            handle.update(move |s, _| s.loader = Some(loader));
            start_loader.load(first.unwrap());
        }
        app.run();
    }
    Ok(())
}
