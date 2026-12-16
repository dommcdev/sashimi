//! Audio and video previews on Rune's GStreamer-backed `Player` (loaded with `dlopen` on a
//! worker thread per clip). Playback starts at once and unmuted; dropping a `Media` stops its
//! pipeline asynchronously, so switching files never blocks the UI thread. Audio tags and
//! embedded cover art are read with `lofty` on a short-lived thread.

use rune::{
    Color, Drag, El, Icon, Phase, Pixels, Player, PlayerState, SurfaceFit, Tx, col, el, icon, row,
    text, tok::TextStyle,
};
use std::{
    cell::Cell,
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};

use super::State;

const BG: u32 = 0x191b1f;
const CHROME: u32 = 0x26292e;
const HOVER: u32 = 0x41454b;
const TRACK: u32 = 0x3a3e45;
const WHITE: u32 = 0xf6f6f8;
const MUTED: u32 = 0xb4bac4;
const ACCENT: u32 = 0xff977e;
const BAR_H: f32 = 48.;
const SCRUB_H: f32 = 24.;

// Optional first frame while the playback pipeline negotiates codecs. This runs
// on the video lane, so fast scrolling can never create a backlog of processes.
pub fn poster(path: &Path) -> Option<Pixels> {
    let output = std::process::Command::new("timeout")
        .args([
            "-k",
            "0.1",
            "0.5",
            "ffmpeg",
            "-nostdin",
            "-loglevel",
            "quiet",
            "-threads",
            "1",
            "-protocol_whitelist",
            "file",
            "-i",
        ])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-an",
            "-vf",
            "scale=800:600:force_original_aspect_ratio=decrease:flags=fast_bilinear",
            "-threads",
            "1",
            "-c:v",
            "bmp",
            "-f",
            "image2pipe",
            "-",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let img = image::load_from_memory_with_format(&output.stdout, image::ImageFormat::Bmp)
        .ok()?
        .into_rgba8();
    Some(Pixels::from_rgba(img.width(), img.height(), img.into_raw()))
}

const VIDEO: &[&str] = &[
    "mp4", "m4v", "mov", "mkv", "webm", "avi", "wmv", "flv", "mpg", "mpeg", "ts", "m2ts", "mts",
    "3gp", "ogv", "vob",
];
const AUDIO: &[&str] = &[
    "mp3", "m4a", "m4b", "aac", "flac", "wav", "ogg", "oga", "opus", "wma", "aif", "aiff", "ape",
    "wv", "mka", "alac", "mpc", "spx",
];

/// `Some(true)` for video, `Some(false)` for audio, `None` for anything else (by extension).
pub fn kind(path: &Path) -> Option<bool> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    if VIDEO.contains(&ext.as_str()) {
        Some(true)
    } else if AUDIO.contains(&ext.as_str()) {
        Some(false)
    } else {
        None
    }
}

#[derive(Default)]
struct Tags {
    title: Option<String>,
    artist: Option<String>,
    album: Option<String>,
    cover: Option<Pixels>,
}

pub struct Media {
    player: Player,
    video: bool,
    name: String,
    tags: Option<Tags>,
    tags_rx: Option<mpsc::Receiver<Tags>>,
    /// Scrub position while dragging, shown instead of the player's time.
    scrub: Option<f64>,
    /// What the last poll showed, to rebuild the view only when something visible changed.
    shown: Shown,
    /// During rapid file switching, playback (and the video element, whose first draw opens a
    /// pipeline) waits until this deadline so skipped files never spin up GStreamer.
    pending: Option<Instant>,
    autoplay: bool,
}

/// A file opened sooner than this after the previous one is treated as part of a burst.
const BURST: Duration = Duration::from_millis(150);
/// How long a burst's selection must stay put before its pipeline starts.
const SETTLE: Duration = Duration::from_millis(120);

thread_local! {
    static LAST_OPEN: Cell<Option<Instant>> = const { Cell::new(None) };
}

#[derive(PartialEq, Default, Clone, Copy)]
struct Shown {
    presented: bool,
    state: u8,
    playing: bool,
    muted: bool,
    seeking: bool,
    secs: i64,
    permille: i32,
    has_duration: bool,
    has_size: bool,
}

impl Media {
    /// Starts playback (video unmuted) without blocking: the GStreamer pipeline opens on its own
    /// thread and `waker` fires when it loads, ends or fails.
    pub fn new(path: &Path, video: bool, waker: rune::Waker) -> Self {
        let player = if video {
            let p = Player::file(path);
            p.set_muted(false);
            p
        } else {
            Player::audio(path)
        };
        player.set_waker(waker.clone());
        let now = Instant::now();
        let burst = LAST_OPEN
            .replace(Some(now))
            .is_some_and(|last| now.duration_since(last) < BURST);
        let pending = burst.then(|| now + SETTLE);
        if pending.is_none() {
            player.play();
        }
        let tags_rx = (!video).then(|| {
            let (tx, rx) = mpsc::channel();
            let path = path.to_path_buf();
            let _ = std::thread::Builder::new()
                .name("sashimi-tags".into())
                .spawn(move || {
                    // A dropped receiver (file switched) just discards the result.
                    if tx.send(read_tags(&path)).is_ok() {
                        waker();
                    }
                });
            rx
        });
        Self {
            player,
            video,
            name: path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            tags: None,
            tags_rx,
            scrub: None,
            shown: Shown::default(),
            pending,
            autoplay: true,
        }
    }

    /// Call from `AppSpec::poll`. Returns whether the view needs rebuilding.
    pub fn poll(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        if let Some(at) = self.pending {
            let now = Instant::now();
            if now < at {
                tx.wake_after(at - now);
                return false;
            }
            self.pending = None;
            if self.autoplay {
                self.player.play();
            }
            changed = true;
        }
        if let Some(rx) = &self.tags_rx {
            match rx.try_recv() {
                Ok(tags) => {
                    self.tags = Some(tags);
                    self.tags_rx = None;
                    changed = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.tags_rx = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        let p = &self.player;
        let state = p.state();
        let playing = p.is_playing();
        let seeking = p.is_seeking();
        if playing || seeking || matches!(state, PlayerState::Loading) {
            tx.wake_after(Duration::from_millis(100));
        }
        let time = self.time();
        let duration = p.duration().filter(|d| *d > 0.);
        let shown = Shown {
            presented: p.presented_time().is_some(),
            state: state_id(&state),
            playing,
            muted: p.muted(),
            seeking,
            secs: time.floor() as i64,
            permille: duration.map_or(0, |d| (time / d * 1000.) as i32),
            has_duration: duration.is_some(),
            has_size: p.natural_size().is_some(),
        };
        changed |= shown != self.shown;
        self.shown = shown;
        changed
    }

    pub fn toggle(&mut self) {
        if self.pending.is_some() {
            self.autoplay = !self.autoplay;
        } else if self.player.is_playing() {
            self.player.pause();
        } else {
            self.player.play();
        }
    }

    pub fn seek_by(&mut self, seconds: f64) {
        let mut to = (self.player.time() + seconds).max(0.);
        if let Some(d) = self.player.duration().filter(|d| *d > 0.) {
            to = to.min(d);
        }
        self.player.seek(to);
    }

    pub fn mute(&mut self) {
        self.player.set_muted(!self.player.muted());
    }

    /// Whether the first video frame is on screen (or audio is playing, or the clip failed):
    /// handy for logging time-to-content.
    #[allow(dead_code)]
    pub fn ready(&self) -> bool {
        match self.player.state() {
            PlayerState::Failed(_) | PlayerState::Ended => true,
            _ if self.video => self.player.presented_time().is_some(),
            s => matches!(s, PlayerState::Playing) && self.player.time() > 0.,
        }
    }

    #[doc(hidden)]
    #[allow(dead_code)]
    pub fn debug(&self) -> String {
        let p = &self.player;
        format!(
            "state={:?} playing={} muted={} seeking={} t={:.3} shown={:?} dur={:?} size={:?} tags={}",
            p.state(),
            p.is_playing(),
            p.muted(),
            p.is_seeking(),
            p.time(),
            p.presented_time(),
            p.duration(),
            p.natural_size(),
            self.tags.as_ref().map_or("pending".into(), |t| format!(
                "{:?}/{:?}/{:?} cover={:?}",
                t.title,
                t.artist,
                t.album,
                t.cover.as_ref().map(Pixels::size)
            )),
        )
    }

    fn time(&self) -> f64 {
        self.scrub.unwrap_or_else(|| self.player.time()).max(0.)
    }

    pub fn view(&self, width: f32, height: f32, poster: Option<&Pixels>) -> El {
        let body_h = (height - BAR_H).max(0.);
        let body = if let PlayerState::Failed(err) = self.player.state() {
            col().center().px(24.).child(
                text(err)
                    .font(TextStyle::new(14., 400.))
                    .color(Color::srgb(MUTED))
                    .wrap(),
            )
        } else if self.pending.is_some() {
            el()
        } else if self.video {
            el().key("media-video")
                .video(&self.player, SurfaceFit::Fit)
                .on_press(|s: &mut State| {
                    if let Some(m) = s.media.as_mut() {
                        m.toggle();
                    }
                })
        } else {
            self.audio_body(width, body_h)
        };
        let body = if self.video
            && !self.ready()
            && let Some(p) = poster
        {
            el().child(body.size(width, body_h)).child(
                el().size(width, body_h)
                    .absolute(0., 0.)
                    .pixels_fit(p, SurfaceFit::Fit),
            )
        } else {
            body
        };
        col()
            .w_full()
            .h_full()
            .fill(Color::srgb(BG))
            .child(body.w_full().grow(1.).min_h(0.))
            .child(self.controls(width))
    }

    fn audio_body(&self, width: f32, height: f32) -> El {
        let tags = self.tags.as_ref();
        let side = (width * 0.6).min(height - 120.).clamp(0., 420.);
        let art = match tags.and_then(|t| t.cover.as_ref()) {
            Some(cover) => el()
                .size(side, side)
                .clip_rounded(10.)
                .pixels_fit(cover, SurfaceFit::Fit),
            None => row()
                .size(side, side)
                .center()
                .radius(10.)
                .fill(Color::srgb(CHROME))
                .child(icon(&NOTE, (side * 0.35).max(1.)).color(Color::srgb(MUTED))),
        };
        let title = tags
            .and_then(|t| t.title.clone())
            .unwrap_or_else(|| self.name.clone());
        let sub = tags
            .map(|t| {
                [&t.artist, &t.album]
                    .into_iter()
                    .flatten()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" — ")
            })
            .unwrap_or_default();
        let mut info = col().items_center().gap(4.).w(width - 48.).child(
            text(title)
                .font(TextStyle::new(18., 600.))
                .color(Color::srgb(WHITE))
                .truncate(),
        );
        if !sub.is_empty() {
            info = info.child(
                text(sub)
                    .font(TextStyle::new(14., 400.))
                    .color(Color::srgb(MUTED))
                    .truncate(),
            );
        }
        let mut body = col().center().gap(18.);
        if side >= 48. {
            body = body.child(art);
        }
        body.child(info)
    }

    fn controls(&self, width: f32) -> El {
        let p = &self.player;
        let duration = p.duration().filter(|d| *d > 0.);
        let time = self.time();
        let progress = duration.map_or(0., |d| (time / d).clamp(0., 1.) as f32);
        let clock = match duration {
            Some(d) => format!("{} / {}", clock(time), clock(d)),
            None => clock(time),
        };
        let has_sound = p.has_sound() != Some(false);
        let button = |ic: &'static Icon, label: &'static str| {
            row()
                .size(32., 32.)
                .center()
                .radius(16.)
                .hover_fill(Color::srgb(HOVER))
                .role("button")
                .label(label)
                .child(icon(ic, 18.).color(Color::srgb(WHITE)))
        };
        let play = if p.is_playing() {
            button(&PAUSE, "Pause")
        } else {
            button(&PLAY, "Play")
        }
        .on_press(|s: &mut State| {
            if let Some(m) = s.media.as_mut() {
                m.toggle();
            }
        });
        let mute = if p.muted() || !has_sound {
            button(&MUTED_ICON, "Unmute")
        } else {
            button(&SOUND, "Mute")
        }
        .on_press(|s: &mut State| {
            if let Some(m) = s.media.as_mut() {
                m.mute();
            }
        });
        let scrub_w = (width - 32. * 2. - 120. - 16. * 2. - 12. * 3.).max(40.);
        let scrub = el()
            .key("media-scrub")
            .role("slider")
            .label("Playback position")
            .size(scrub_w, SCRUB_H)
            .on_drag(|s: &mut State, d: &mut Drag, tx: &mut Tx| {
                let Some(m) = s.media.as_mut() else { return };
                let Some(dur) = m.player.duration().filter(|d| *d > 0.) else {
                    return;
                };
                let target = f64::from((d.x / d.w.max(1.)).clamp(0., 1.)) * dur;
                match d.phase {
                    Phase::Down => {
                        d.data = m.player.time() as f32;
                        m.scrub = Some(target);
                        m.player.seek_fast(target);
                    }
                    Phase::Move => {
                        m.scrub = Some(target);
                        m.player.seek_fast(target);
                        tx.instant();
                    }
                    Phase::Up => {
                        m.scrub = None;
                        m.player.seek(if d.cancelled() {
                            f64::from(d.data)
                        } else {
                            target
                        });
                    }
                }
            })
            .child(
                el().size(scrub_w, 4.)
                    .absolute(0., (SCRUB_H - 4.) / 2.)
                    .radius(2.)
                    .fill(Color::srgb(TRACK)),
            )
            .child(
                el().size((progress * scrub_w).max(4.), 4.)
                    .absolute(0., (SCRUB_H - 4.) / 2.)
                    .radius(2.)
                    .fill(Color::srgb(ACCENT)),
            )
            .child(
                el().size(12., 12.)
                    .absolute(progress * (scrub_w - 12.), (SCRUB_H - 12.) / 2.)
                    .radius(6.)
                    .fill(Color::srgb(ACCENT)),
            );
        row()
            .h(BAR_H)
            .w_full()
            .px(16.)
            .gap(12.)
            .items_center()
            .fill(Color::srgb(CHROME))
            .child(play)
            .child(scrub)
            .child(
                text(clock)
                    .font(TextStyle::new(13., 450.))
                    .color(Color::srgb(MUTED))
                    .w(120.)
                    .truncate(),
            )
            .child(mute)
    }
}

impl Drop for Media {
    fn drop(&mut self) {
        // Silence at once; the pipeline itself tears down on its worker thread.
        self.player.set_muted(true);
        self.player.pause();
    }
}

fn state_id(s: &PlayerState) -> u8 {
    match s {
        PlayerState::Loading => 0,
        PlayerState::Ready => 1,
        PlayerState::Playing => 2,
        PlayerState::Ended => 3,
        PlayerState::Failed(_) => 4,
        #[allow(unreachable_patterns)]
        _ => 5,
    }
}

fn clock(t: f64) -> String {
    let t = t.max(0.) as u64;
    let (h, m, s) = (t / 3600, t / 60 % 60, t % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn read_tags(path: &PathBuf) -> Tags {
    use lofty::{config::ParseOptions, picture::PictureType, prelude::*, probe::Probe};
    let Ok(file) = Probe::open(path)
        .and_then(|p| p.options(ParseOptions::new().read_properties(false)).read())
    else {
        return Tags::default();
    };
    let tag = file.primary_tag().or_else(|| file.first_tag());
    let clean =
        |v: Option<std::borrow::Cow<str>>| v.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
    let cover = file
        .tags()
        .iter()
        .flat_map(|t| t.pictures())
        .max_by_key(|p| p.pic_type() == PictureType::CoverFront)
        .and_then(|p| decode_cover(p.data()));
    Tags {
        title: clean(tag.and_then(|t| t.title())),
        artist: clean(tag.and_then(|t| t.artist())),
        album: clean(tag.and_then(|t| t.album())),
        cover,
    }
}

/// Decodes cover art to at most ~800 px, using turbojpeg's scaled IDCT for JPEG.
fn decode_cover(data: &[u8]) -> Option<Pixels> {
    if data.starts_with(&[0xff, 0xd8]) {
        use turbojpeg::{Decompressor, Image, PixelFormat, ScalingFactor};
        let mut d = Decompressor::new().ok()?;
        d.set_max_memory(Some(64 << 20)).ok()?;
        let header = d.read_header(data).ok()?;
        let factor = [
            ScalingFactor::ONE,
            ScalingFactor::ONE_HALF,
            ScalingFactor::ONE_QUARTER,
            ScalingFactor::ONE_EIGHTH,
        ]
        .into_iter()
        .find(|f| f.scale(header.width) <= 1000 && f.scale(header.height) <= 1000)?;
        d.set_scaling_factor(factor).ok()?;
        let (w, h) = (factor.scale(header.width), factor.scale(header.height));
        let mut pixels = vec![0; w * h * 4];
        d.decompress(
            data,
            Image {
                pixels: pixels.as_mut_slice(),
                width: w,
                height: h,
                pitch: w * 4,
                format: PixelFormat::RGBA,
            },
        )
        .ok()?;
        return Some(Pixels::from_rgba(w as u32, h as u32, pixels));
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(data))
        .with_guessed_format()
        .ok()?;
    reader.limits({
        let mut l = image::Limits::default();
        l.max_alloc = Some(64 << 20);
        l
    });
    let mut img = reader.decode().ok()?;
    if img.width() > 1000 || img.height() > 1000 {
        img = img.resize(800, 800, image::imageops::FilterType::Triangle);
    }
    let rgba = img.into_rgba8();
    Some(Pixels::from_rgba(
        rgba.width(),
        rgba.height(),
        rgba.into_raw(),
    ))
}

static PLAY: Icon = Icon {
    name: "sashimi-play",
    view: 24.,
    body: r#"<path d="M8 5.5v13a1 1 0 0 0 1.5.86l10.5-6.5a1 1 0 0 0 0-1.72L9.5 4.64A1 1 0 0 0 8 5.5Z" fill="currentColor"/>"#,
};
static PAUSE: Icon = Icon {
    name: "sashimi-pause",
    view: 24.,
    body: r#"<rect x="6" y="5" width="4" height="14" rx="1" fill="currentColor"/><rect x="14" y="5" width="4" height="14" rx="1" fill="currentColor"/>"#,
};
static SOUND: Icon = Icon {
    name: "sashimi-sound",
    view: 24.,
    body: r#"<path d="M4 9.5v5h3.5L12 19V5L7.5 9.5Z" fill="currentColor"/><path d="M15.5 8.5a5 5 0 0 1 0 7M18 6a8.5 8.5 0 0 1 0 12" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#,
};
static MUTED_ICON: Icon = Icon {
    name: "sashimi-muted",
    view: 24.,
    body: r#"<path d="M4 9.5v5h3.5L12 19V5L7.5 9.5Z" fill="currentColor"/><path d="M16 9.5l5 5M21 9.5l-5 5" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/>"#,
};
static NOTE: Icon = Icon {
    name: "sashimi-note",
    view: 24.,
    body: r#"<path d="M9 17.5V6l10-2v11.5" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linejoin="round"/><circle cx="6.5" cy="17.5" r="2.5" fill="currentColor"/><circle cx="16.5" cy="15.5" r="2.5" fill="currentColor"/>"#,
};
