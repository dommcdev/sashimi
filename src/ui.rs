use crate::{
    State,
    preview::{self, Content, Entry},
};
use rune::{
    Color, Cx, Drag, El, Icon, Phase, SurfaceFit, Tx, col, el, icon, row, text,
    tok::{Family, TextStyle},
};

const BAR: f32 = 44.;
const WHITE: u32 = 0xf6f6f8;
const MUTED: u32 = 0xb4bac4;
const ACCENT: u32 = 0xff977e;

macro_rules! symbol {
    ($name:ident,$d:literal) => {
        static $name:Icon=Icon{name:concat!("sashimi-",stringify!($name)),view:24.,body:concat!(
            r#"<path fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" d=""#,
            $d,r#""/>"#)};
    }
}
symbol!(CLOSE, "M6 6l12 12M6 18L18 6");
symbol!(NEXT, "M9 5l7 7-7 7");
symbol!(PREV, "M15 5l-7 7 7 7");
symbol!(
    OPEN,
    "M14 4h6v6M20 4L10 14M10 5H5q-1 0-1 1v13q0 1 1 1h13q1 0 1-1v-5"
);
symbol!(FULL, "M9 4H4v5m11-5h5v5M4 15v5h5m6 0h5v-5");
symbol!(RESTORE, "M4 9h5V4m6 0v5h5M4 15h5v5m6 0v-5h5");
symbol!(MINUS, "M5 12h14");
symbol!(PLUS, "M5 12h14M12 5v14");
symbol!(
    FOLDER,
    "M3 6q0-1 1-1h6l2 2h8q1 0 1 1v10q0 1-1 1H4q-1 0-1-1ZM3 10h18"
);
symbol!(FILE, "M14 3H6q-1 0-1 1v16q0 1 1 1h12q1 0 1-1V8l-5-5v5h5");

pub struct Zoom {
    pub factor: f32,
    pub pan: [f32; 2],
}
impl Default for Zoom {
    fn default() -> Self {
        Self {
            factor: 1.,
            pan: [0.; 2],
        }
    }
}

fn label(value: impl Into<String>, size: f32, weight: f32, color: u32) -> El {
    text(value.into())
        .font(TextStyle::new(size, weight))
        .color(Color::srgb(color))
}

fn button(i: &'static Icon, help: &'static str, action: fn(&mut State, &mut Tx)) -> El {
    row()
        .key(help)
        .size(30., 30.)
        .center()
        .radius(7.)
        .no_window_drag()
        .role("button")
        .label(help)
        .help(help)
        .hover_fill(Color::srgb(0x41454b))
        .on_press(action)
        .child(icon(i, 18.).color(Color::srgb(WHITE)))
}

fn toolbar(s: &State, width: f32, full: bool) -> El {
    let name = s.job.as_ref().map_or_else(String::new, |j| j.name());
    let mut strip = row()
        .h(BAR)
        .px(10.)
        .gap(4.)
        .items_center()
        .fill(Color::srgb(0x26292e))
        .window_drag()
        .child(
            label(name, 14., 550., WHITE)
                .px(6.)
                .grow(1.)
                .min_w(0.)
                .truncate(),
        );
    if width >= 760. && !s.detail.is_empty() {
        strip = strip.child(label(&s.detail, 12., 400., MUTED).px(10.));
    }
    let pages = s.pages();
    if pages > 1 {
        strip = strip
            .child(button(&PREV, "Previous page  ·  PgUp", |s, _| {
                s.go(s.page.saturating_sub(1))
            }))
            .child(label(format!("{} / {pages}", s.page + 1), 13., 500., WHITE))
            .child(button(&NEXT, "Next page  ·  PgDn", |s, _| {
                s.go(s.page + 1)
            }));
    }
    if width >= 530. && (pages > 0 || matches!(s.content, Some(Content::Picture(_)))) {
        strip = strip
            .child(button(&MINUS, "Zoom out  ·  −", |s, _| {
                s.magnify(s.zoom.factor / 1.25, [0.; 2])
            }))
            .child(
                row()
                    .size(50., 28.)
                    .center()
                    .no_window_drag()
                    .radius(6.)
                    .hover_fill(Color::srgb(0x41454b))
                    .label("Fit to window")
                    .help("Fit to window  ·  0")
                    .on_press(|s: &mut State| s.magnify(1., [0.; 2]))
                    .child(label(
                        if s.zoom.factor == 1. {
                            "Fit".into()
                        } else {
                            format!("{:.0}%", s.zoom.factor * 100.)
                        },
                        13.,
                        500.,
                        MUTED,
                    )),
            )
            .child(button(&PLUS, "Zoom in  ·  +", |s, _| {
                s.magnify(s.zoom.factor * 1.25, [0.; 2])
            }));
    }
    strip
        .child(button(&OPEN, "Open in default app  ·  Enter", |s, tx| {
            s.open(tx)
        }))
        .child(button(
            if full { &RESTORE } else { &FULL },
            "Toggle fullscreen  ·  F",
            |_, tx| tx.toggle_full_screen(),
        ))
        .child(button(&CLOSE, "Close preview  ·  Space", |_, tx| {
            tx.close_window()
        }))
}

fn listing(s: &State, items: &[Entry]) -> El {
    if items.is_empty() {
        return message("No items");
    }
    let mut body = col()
        .key(format!("entries-{}", s.id()))
        .scroll(Default::default())
        .px(16.)
        .py(8.);
    for entry in items {
        let mut line = row()
            .h(34.)
            .items_center()
            .gap(10.)
            .child(
                icon(if entry.folder { &FOLDER } else { &FILE }, 17.)
                    .color(Color::srgb(if entry.folder { ACCENT } else { MUTED })),
            )
            .child(
                label(&entry.name, 14., 450., WHITE)
                    .grow(1.)
                    .min_w(0.)
                    .truncate(),
            );
        if let Some(n) = entry.size {
            line = line.child(label(preview::size(n), 13., 400., MUTED));
        }
        body = body.child(line);
    }
    if items.len() == 200 {
        body = body.child(label("Showing the first 200 items", 13., 400., MUTED).py(10.));
    }
    body
}

fn message(msg: &str) -> El {
    col()
        .center()
        .gap(14.)
        .px(24.)
        .child(icon(&FILE, 50.).color(Color::srgb(MUTED)))
        .child(label(msg, 15., 450., MUTED).wrap())
}

fn canvas(s: &State, w: f32, h: f32) -> El {
    let z = s.zoom.factor;
    let (cw, ch) = (w * z, h * z);
    let (page, aspect) = match &s.content {
        Some(Content::Word(doc)) => (doc.view(s.page, cw, ch), doc.aspect(s.page)),
        _ => {
            let pixels = match &s.content {
                Some(Content::Picture(p)) => &p.pixels,
                Some(Content::Pdf { pixels, .. }) => pixels,
                _ => return el(),
            };
            let (iw, ih) = pixels.size();
            (
                el().size(cw, ch).pixels_fit(pixels, SurfaceFit::Fit),
                iw as f32 / ih.max(1) as f32,
            )
        }
    };
    let limit = [
        ((cw.min(ch * aspect) - w) * 0.5).max(0.),
        ((ch.min(cw / aspect) - h) * 0.5).max(0.),
    ];
    let pan = [
        s.zoom.pan[0].clamp(-limit[0], limit[0]),
        s.zoom.pan[1].clamp(-limit[1], limit[1]),
    ];
    el().clip_x()
        .clip_y()
        .child(page.absolute((w - cw) * 0.5 + pan[0], (h - ch) * 0.5 + pan[1]))
        .on_magnify(move |s: &mut State, e, tx| {
            s.magnify(s.zoom.factor * (1. + e.delta), [e.x - w / 2., e.y - h / 2.]);
            tx.instant();
            true
        })
        .on_drag(move |s: &mut State, d: &mut Drag, tx| {
            if d.phase == Phase::Down {
                d.set_data_xy(pan);
                if d.clicks == 2 {
                    s.magnify(
                        if s.zoom.factor > 1. { 1. } else { 2. },
                        [d.x - w / 2., d.y - h / 2.],
                    );
                }
            } else if d.phase == Phase::Move {
                let [x, y] = d.data_xy();
                s.zoom.pan = [
                    (x + d.dx).clamp(-limit[0], limit[0]),
                    (y + d.dy).clamp(-limit[1], limit[1]),
                ];
            }
            tx.instant();
        })
        .on_wheel(move |s: &mut State, e, tx| {
            if e.mods.ctrl {
                return false;
            }
            if s.pages() > 0 && s.zoom.factor == 1. {
                if e.dy == 0. || e.momentum {
                    return true;
                }
                s.scroll_delta += e.dy;
                if !e.precise || s.scroll_delta.abs() >= 90. {
                    s.go(if e.dy < 0. {
                        s.page + 1
                    } else {
                        s.page.saturating_sub(1)
                    });
                    s.scroll_delta = 0.;
                }
            } else if e.precise && z > 1. {
                s.zoom.pan = [
                    (pan[0] + e.dx).clamp(-limit[0], limit[0]),
                    (pan[1] + e.dy).clamp(-limit[1], limit[1]),
                ];
            } else if !e.precise && e.dy != 0. {
                s.magnify(
                    z * if e.dy > 0. { 1.25 } else { 0.8 },
                    [e.x - w / 2., e.y - h / 2.],
                );
            }
            tx.instant();
            true
        })
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let (w, h) = cx.window_size();
    let h = (h - BAR).max(1.);
    let body = match &s.content {
        Some(Content::Playback(_)) => s
            .media
            .as_ref()
            .map_or_else(el, |m| m.view(w, h, s.thumbnail.as_ref())),
        Some(Content::Listing(entries)) => listing(s, entries),
        Some(Content::Text(t)) => col()
            .key(format!("text-{}", s.id()))
            .scroll(Default::default())
            .px(24.)
            .py(18.)
            .child(
                text(t.clone())
                    .font(TextStyle::new(14., 400.).family(Family::Mono).lh(21.))
                    .color(Color::srgb(WHITE))
                    .selectable(true)
                    .wrap(),
            ),
        Some(Content::Message(m)) => message(m),
        Some(_) => canvas(s, w, h),
        None => match (&s.thumbnail, &s.loading) {
            (Some(p), _) => el().pixels_fit(p, SurfaceFit::Fit),
            (None, Some(msg)) => message(msg),
            (None, None) => el(),
        },
    };
    col()
        .w_full()
        .h_full()
        .fill(Color::srgb(0x191b1f))
        .child(toolbar(s, w, cx.is_full_screen()))
        .child(body.w_full().grow(1.).min_h(0.))
}
