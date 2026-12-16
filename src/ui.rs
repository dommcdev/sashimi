use crate::{
    State,
    preview::{self, Content, Entry},
};
use rune::{
    Color, Cx, Drag, El, GrowthSpec, Icon, Phase, ScrollSource, SurfaceFit, Tx, col, el, icon, row,
    text,
    tok::{Family, TextStyle},
};
use std::{cell::Cell, rc::Rc};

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
            .child(button(&PREV, "Previous page  ·  PgUp", |s, tx| {
                s.go(s.page.saturating_sub(1), tx)
            }))
            .child(label(format!("{} / {pages}", s.page + 1), 13., 500., WHITE))
            .child(button(&NEXT, "Next page  ·  PgDn", |s, tx| {
                s.go(s.page + 1, tx)
            }));
    }
    if width >= 530. && (pages > 0 || matches!(s.content, Some(Content::Picture(_)))) {
        strip = strip
            .child(button(&MINUS, "Zoom out  ·  −", |s, tx| {
                s.magnify(s.zoom.factor / 1.25, [0.; 2], tx)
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
                    .on_press(|s: &mut State, tx: &mut Tx| s.magnify(1., [0.; 2], tx))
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
            .child(button(&PLUS, "Zoom in  ·  +", |s, tx| {
                s.magnify(s.zoom.factor * 1.25, [0.; 2], tx)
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
    let Some(Content::Picture(p)) = &s.content else {
        return el();
    };
    let z = s.zoom.factor;
    let (cw, ch) = (w * z, h * z);
    let (iw, ih) = p.pixels.size();
    let aspect = iw as f32 / ih.max(1) as f32;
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
        .child(
            el().size(cw, ch)
                .pixels_fit(&p.pixels, SurfaceFit::Fit)
                .absolute((w - cw) * 0.5 + pan[0], (h - ch) * 0.5 + pan[1]),
        )
        .on_magnify(move |s: &mut State, e, tx| {
            s.magnify(
                s.zoom.factor * (1. + e.delta),
                [e.x - w / 2., e.y - h / 2.],
                tx,
            );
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
                        tx,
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
            if e.precise && z > 1. {
                s.zoom.pan = [
                    (pan[0] + e.dx).clamp(-limit[0], limit[0]),
                    (pan[1] + e.dy).clamp(-limit[1], limit[1]),
                ];
            } else if !e.precise && e.dy != 0. {
                s.magnify(
                    z * if e.dy > 0. { 1.25 } else { 0.8 },
                    [e.x - w / 2., e.y - h / 2.],
                    tx,
                );
            }
            tx.instant();
            true
        })
}

/// Space above each page and below the last.
pub const GAP: f32 = 12.;
/// Side margin.
const SIDE: f32 = 24.;

/// Where each page of a document sits in the continuous view, in content points.
pub struct Pages {
    /// Each page's drawn size.
    pub sizes: Vec<[f32; 2]>,
    /// Each row's top (a row is the gap and its page below), then the end of the last row.
    pub tops: Vec<f32>,
    pub width: f32,
}

/// Which pages the view shows: the most visible one, those in view, and those within about a
/// screen of it (to render ahead). Ranges are half-open.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Track {
    pub page: usize,
    pub visible: (usize, usize),
    pub near: (usize, usize),
}

/// Where the document view is scrolled, and its latest report for `poll`.
#[derive(Default)]
pub struct Scroll {
    /// x and y offsets, then the view's width and height.
    pub at: Cell<[f32; 4]>,
    pub report: Cell<Option<Track>>,
}

impl Pages {
    /// Pages of `raw` size in points, fit to `view` points wide but no larger than actual size
    /// (96 dpi), times `zoom`. Pages scale alike, by the first page's fit, but none grows wider
    /// than the fit width.
    pub fn new(raw: &[[f32; 2]], view: f32, zoom: f32) -> Self {
        let first = raw.first().map_or(612., |r| r[0]);
        let fit = (view - 2. * SIDE).clamp(120., first * 4. / 3.) * zoom;
        let k = fit / first;
        let sizes: Vec<_> = raw
            .iter()
            .map(|&[w, h]| {
                let k = k.min(fit / w);
                [w * k, h * k]
            })
            .collect();
        let mut tops = Vec::with_capacity(sizes.len() + 1);
        let mut y = 0.;
        tops.push(y);
        for [_, h] in &sizes {
            y += GAP + h;
            tops.push(y);
        }
        let widest = sizes.iter().fold(0f32, |m, s| m.max(s[0]));
        Self {
            sizes,
            tops,
            width: view.max(widest + 2. * SIDE),
        }
    }

    fn left(&self, i: usize) -> f32 {
        (self.width - self.sizes[i][0]) * 0.5
    }

    /// Rows overlapping `a..b`.
    fn rows(&self, a: f32, b: f32) -> (usize, usize) {
        let n = self.sizes.len();
        let lo = self.tops[1..].partition_point(|&t| t <= a).min(n - 1);
        let hi = self.tops[..n].partition_point(|&t| t < b).clamp(lo + 1, n);
        (lo, hi)
    }

    pub fn track(&self, y: f32, h: f32) -> Track {
        let visible = self.rows(y, y + h);
        let shown = |i: usize| (self.tops[i + 1].min(y + h) - (self.tops[i] + GAP).max(y)).max(0.);
        let mut page = visible.0;
        for i in visible.0..visible.1 {
            if shown(i) > shown(page) + 0.5 {
                page = i;
            }
        }
        Track {
            page,
            visible,
            near: self.rows(y - h, y + 2. * h),
        }
    }

    /// Where content point `[x, y]` here lies in `to`, the same pages at another zoom.
    pub fn map(&self, to: &Pages, [x, y]: [f32; 2]) -> [f32; 2] {
        let i = self.rows(y, y).0;
        let ([w, h], [w2, h2]) = (self.sizes[i], to.sizes[i]);
        [
            to.left(i) + (x - self.left(i)) / w * w2,
            to.tops[i] + GAP + (y - self.tops[i] - GAP) / h * h2,
        ]
    }
}

fn sheet(s: &State, i: usize, [w, h]: [f32; 2]) -> El {
    match &s.content {
        Some(Content::Word(doc)) => doc.view(i, w, h),
        Some(Content::Pdf { rendered, .. }) => {
            let page = el().size(w, h).fill(Color::srgb(0xffffff));
            match rendered.iter().find(|r| r.0 == i) {
                Some((_, _, pixels)) => page.pixels_fit(pixels, SurfaceFit::Fit),
                None => page,
            }
        }
        _ => el(),
    }
}

/// PDF and word processor pages in one column that scrolls, rendering only what is near view.
fn document(s: &State, w: f32, h: f32) -> El {
    let Some(pages) = s.layout(w) else {
        return el();
    };
    let pages = Rc::new(pages);
    let (rows, heights) = (pages.clone(), pages.clone());
    let (scroll, waker, track, page, held) =
        (s.scroll.clone(), s.waker.clone(), s.track, s.page, s.held);
    let key = s.view_key();
    let view = col()
        .key(key.clone())
        .scroll_xy()
        .w_full()
        .h_full()
        .on_scroll_offset(move |at| {
            let [x, y] = at.offset;
            scroll.at.set([x, y, w, at.viewport[1]]);
            let mut next = pages.track(y, at.viewport[1]);
            if held && at.source == ScrollSource::Programmatic {
                next.page = page;
            }
            if next != track || next.page != page {
                scroll.report.set(Some(next));
                if let Some(wake) = &waker {
                    wake();
                }
            }
        })
        .child(
            col()
                .key("pages")
                .w(rows.width)
                .pb(GAP)
                .growth(GrowthSpec::default())
                .virtual_rows_version(rows.sizes.len())
                .virtual_rows(
                    rows.sizes.len(),
                    rows.tops[1],
                    |_: &State, i| format!("p{i}").into(),
                    move |s: &State, i| {
                        let size = rows.sizes[i];
                        row()
                            .w_full()
                            .h(GAP + size[1])
                            .pt(GAP)
                            .justify_center()
                            .child(sheet(s, i, size))
                    },
                )
                .virtual_row_heights(move |_: &State, i| heights.tops[i + 1] - heights.tops[i]),
        );
    el().child(view)
        .on_magnify(move |s: &mut State, e, tx| {
            s.magnify(
                s.zoom.factor * (1. + e.delta),
                [e.x - w / 2., e.y - h / 2.],
                tx,
            );
            tx.instant();
            true
        })
        .on_drag(move |s: &mut State, d: &mut Drag, tx| {
            let [x, y, ..] = s.scroll.at.get();
            if d.phase == Phase::Down {
                d.set_data_xy([x, y]);
                if d.clicks == 2 {
                    s.magnify(
                        if s.zoom.factor > 1. { 1. } else { 2. },
                        [d.x - w / 2., d.y - h / 2.],
                        tx,
                    );
                }
            } else if d.phase == Phase::Move {
                let [x, y] = d.data_xy();
                s.held = false;
                tx.scroll_to_instant(key.clone(), x - d.dx, y - d.dy);
            }
        })
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    // A previewer should feel instant: no travel animations (scrolling still follows input).
    cx.reduced_motion(true);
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
        Some(Content::Pdf { .. } | Content::Word(_)) => document(s, w, h),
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

#[cfg(test)]
mod tests {
    use super::*;

    const A4: [f32; 2] = [595., 842.];

    #[test]
    fn pages_fit_width_up_to_actual_size() {
        let pages = Pages::new(&[A4; 3], 600., 1.);
        assert_eq!(pages.sizes[0][0], 600. - 2. * SIDE);
        let wide = Pages::new(&[A4; 3], 3000., 1.);
        assert_eq!(wide.sizes[0][0], 595. * 4. / 3.);
        assert_eq!(wide.width, 3000.);
        let zoomed = Pages::new(&[A4; 3], 600., 2.);
        assert_eq!(zoomed.width, zoomed.sizes[0][0] + 2. * SIDE);
        assert_eq!(pages.tops.len(), 4);
        assert_eq!(pages.tops[1], GAP + pages.sizes[0][1]);
    }

    #[test]
    fn track_picks_the_most_visible_page() {
        let pages = Pages::new(&[A4; 10], 600., 1.);
        let row = pages.tops[1];
        let t = pages.track(0., 500.);
        assert_eq!((t.page, t.visible, t.near), (0, (0, 1), (0, 2)));
        // Mostly page 2 (index 1) in view, with page 1's bottom above it.
        let t = pages.track(row * 1.3, row);
        assert_eq!((t.page, t.visible), (1, (1, 3)));
        assert_eq!(t.near, (0, 4));
        let end = pages.track(pages.tops[10] - 300., 300.);
        assert_eq!((end.page, end.visible, end.near), (9, (9, 10), (9, 10)));
    }

    #[test]
    fn zoom_keeps_a_point_on_its_page() {
        let fit = Pages::new(&[A4; 5], 800., 1.);
        let zoomed = Pages::new(&[A4; 5], 800., 2.);
        let point = [fit.left(2) + fit.sizes[2][0] / 4., fit.tops[2] + GAP + 100.];
        let [x, y] = fit.map(&zoomed, point);
        assert!((x - (zoomed.left(2) + zoomed.sizes[2][0] / 4.)).abs() < 0.01);
        assert!((y - (zoomed.tops[2] + GAP + 200.)).abs() < 0.01);
        let back = zoomed.map(&fit, [x, y]);
        assert!((back[0] - point[0]).abs() < 0.01 && (back[1] - point[1]).abs() < 0.01);
    }
}
