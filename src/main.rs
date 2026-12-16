#[cfg(not(target_os = "linux"))]
compile_error!("Sashimi targets Linux only");

mod bus;
mod loader;
mod media;
mod pdf;
mod picture;
mod preview;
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
    media: Option<media::Media>,
    detail: String,
    page: usize,
    zoom: ui::Zoom,
    scroll_delta: f32,
}

impl State {
    fn id(&self) -> u64 {
        self.job.as_ref().map_or(0, |j| j.id)
    }

    fn reset(&mut self) {
        let waker = self.waker.take();
        *self = Self {
            waker,
            ..Self::default()
        };
    }

    fn receive(&mut self, mut content: Content, detail: String) {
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
            Some(Content::Pdf { pages, .. }) => *pages,
            _ => 0,
        }
    }

    fn go(&mut self, page: usize) {
        let page = page.min(self.pages().saturating_sub(1));
        if page == self.page {
            return;
        }
        self.page = page;
        self.zoom.pan = [0.; 2];
        if matches!(self.content, Some(Content::Pdf { .. })) {
            self.render(page, self.zoom.factor > 1.);
        }
    }

    fn render(&mut self, page: usize, large: bool) {
        if let (Some(job), Some(loader)) = (&mut self.job, &self.loader) {
            job.page = page;
            job.large = large;
            loader.load(job.clone());
        }
    }

    fn magnify(&mut self, factor: f32, anchor: [f32; 2]) {
        let old = self.zoom.factor;
        let factor = factor.clamp(1., 8.);
        self.zoom.factor = factor;
        for (offset, point) in self.zoom.pan.iter_mut().zip(anchor) {
            *offset = if factor == 1. {
                0.
            } else {
                point + (*offset - point) * factor / old
            };
        }
        if factor > 1.
            && self.job.as_ref().is_some_and(|j| !j.large)
            && (matches!(&self.content,Some(Content::Picture(p)) if p.reduced())
                || matches!(self.content, Some(Content::Pdf { .. })))
        {
            self.render(self.page, true);
        }
    }

    fn open(&self, tx: &mut Tx) {
        if let Some(job) = &self.job {
            // Spawn without a shell; gio survives standalone viewer shutdown.
            if let Ok(mut child) = std::process::Command::new("gio")
                .arg("open")
                .arg("--")
                .arg(&job.path)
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
        (_, "+" | "=") => s.magnify(s.zoom.factor * 1.25, [0.; 2]),
        (_, "-") => s.magnify(s.zoom.factor / 1.25, [0.; 2]),
        (_, "0") => s.magnify(1., [0.; 2]),
        (Key::PageDown, _) | (_, "]") if s.pages() > 0 => s.go(s.page + 1),
        (Key::PageUp, _) | (_, "[") if s.pages() > 0 => s.go(s.page.saturating_sub(1)),
        (Key::Home, _) if s.pages() > 0 => s.go(0),
        (Key::End, _) if s.pages() > 0 => s.go(s.pages() - 1),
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
                s.go(if dir % 2 == 0 {
                    s.page.saturating_sub(1)
                } else {
                    s.page + 1
                });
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
        poll: Some(|s, _, tx| match &s.content {
            Some(Content::Word(doc)) => doc.poll(),
            _ => s.media.as_mut().is_some_and(|m| m.poll(tx)),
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
        let path = std::path::absolute(PathBuf::from(path))?;
        if args.first().is_some_and(|a| a == "--toggle") {
            return bus::toggle(&path);
        }
        let job = Job::new(path, 1, start);
        if snapshot {
            let mut backend = preview::Backend::default();
            let (content, detail) = backend.load(&job, true, |_| {})?;
            state.receive(content, detail);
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
