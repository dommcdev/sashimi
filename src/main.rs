#[cfg(not(target_os = "linux"))]
compile_error!("Sashimi targets Linux only");

mod bus;
mod preview;

use preview::Content;
use rune::{
    App, AppHandle, AppSpec, Color, Cx, El, Key, KeyEvent, Tx, col, el, row, text, tok::TextStyle,
};
use std::{path::PathBuf, sync::mpsc, time::Instant};

#[derive(Default)]
struct State {
    name: String,
    detail: String,
    content: Option<Content>,
    service: Option<bus::Service>,
    request: u64,
    started: Option<Instant>,
}

fn view(s: &State, _: &mut Cx<State>) -> El {
    let white = Color::srgb(0xf6f6f8);
    let muted = Color::srgb(0xb4bac4);
    let strip = row()
        .h(38.)
        .px(16.)
        .gap(16.)
        .items_center()
        .window_drag()
        .fill(Color::srgb(0x26292e))
        .child(
            text(s.name.clone())
                .font(TextStyle::new(14., 550.))
                .color(white)
                .grow(1.)
                .min_w(0.)
                .truncate(),
        )
        .child(
            text(s.detail.clone())
                .font(TextStyle::new(13., 400.))
                .color(muted),
        )
        .child(
            row()
                .size(26., 26.)
                .center()
                .radius(13.)
                .no_window_drag()
                .hover_fill(Color::srgb(0x41454b))
                .label("Close preview")
                .on_press(|_: &mut State, tx: &mut Tx| tx.close_window())
                .child(text("×").font(TextStyle::new(19., 400.)).color(white)),
        );
    let body = match &s.content {
        Some(Content::Picture(p)) => el().pixels_fit(p, rune::SurfaceFit::Fit),
        Some(Content::Text(t)) => col()
            .key(format!("text-{}", s.request))
            .scroll(rune::ScrollSpec::default())
            .px(24.)
            .py(18.)
            .child(
                text(t.clone())
                    .font(TextStyle::new(16., 400.))
                    .color(white)
                    .wrap(),
            ),
        Some(Content::Message(m)) => col().center().child(text(m.clone()).color(muted).wrap()),
        None => el(),
    };
    col()
        .w_full()
        .h_full()
        .fill(Color::srgb(0x191b1f))
        .child(strip)
        .child(body.w_full().grow(1.).min_h(0.))
}

fn key(s: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if ev.key == Key::Escape || matches!(&ev.key, Key::Text(k) if k==" " || k=="q") {
        tx.close_window();
        return true;
    }
    let Some(service) = &s.service else {
        return false;
    };
    let dir = match ev.key {
        Key::Up => 2,
        Key::Down => 3,
        Key::Left => 4,
        Key::Right => 5,
        _ => return false,
    };
    service.select(dir);
    true
}

struct Job {
    id: u64,
    path: PathBuf,
    start: Instant,
}

impl Job {
    fn name(&self) -> String {
        self.path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }

    fn load(&self) -> (Content, String) {
        let result = preview::load(&self.path)
            .unwrap_or_else(|e| (Content::Message(e.to_string()), String::new()));
        eprintln!(
            "request {}: content ready in {:?}",
            self.id,
            self.start.elapsed()
        );
        result
    }
}

fn worker(app: AppHandle<State>) -> mpsc::Sender<Job> {
    let (send, recv) = mpsc::channel::<Job>();
    std::thread::spawn(move || {
        while let Ok(first) = recv.recv() {
            // Skip superseded selections before doing I/O. Never display a stale result.
            let job = recv.try_iter().last().unwrap_or(first);
            let (content, detail) = job.load();
            app.update_if(move |s, _| {
                if s.request != job.id {
                    return false;
                }
                s.content = Some(content);
                s.detail = detail;
                true
            });
        }
    });
    send
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let start = Instant::now();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let spec = AppSpec {
        on_key: Some(key),
        ..AppSpec::new("Sashimi", (880., 640.), State::default, view)
    };
    let options = rune::WindowOptions::default().borderless(true);
    if args.first().is_some_and(|a| a == "--service") {
        let mut drawn = 0;
        let app = App::new(spec)
            .window_options(options)
            .windowless()
            .on_frame_drawn(move |rt| {
                let s = &rt.state;
                if s.request != drawn
                    && s.content.is_some()
                    && let Some(start) = s.started
                {
                    drawn = s.request;
                    eprintln!("request {drawn}: content drawn in {:?}", start.elapsed());
                }
            })
            .on_close(|s, _| {
                if let Some(service) = &s.service {
                    service.closed(s.request);
                }
                *s = State::default();
            });
        bus::start(app.handle())?;
        app.run();
        return Ok(());
    }
    let Some(file) = args.last().filter(|arg| *arg != "--help" && *arg != "-h") else {
        eprintln!("Usage: sashimi FILE | sashimi --service");
        return Ok(());
    };
    let job = Job {
        id: 1,
        path: file.into(),
        start,
    };
    let mut state = State {
        name: job.name(),
        request: job.id,
        ..State::default()
    };
    let snapshot = args.iter().any(|a| a == "--snap");
    if snapshot {
        let (content, detail) = job.load();
        state.content = Some(content);
        state.detail = detail;
    }
    let app = App::new_with(spec, move || state)
        .window_options(options)
        .on_ready(move |_| eprintln!("first frame ready in {:?}", start.elapsed()));
    if !snapshot {
        worker(app.handle()).send(job)?;
    }
    app.run();
    Ok(())
}
