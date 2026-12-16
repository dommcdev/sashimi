# Preview research · Linux, 16 December 2026

**Keep one Rune process. Link decoding libraries and reuse Quire.** Build the preview controls, file-manager adapters and request scheduling. A separate desktop application per selection adds a window and startup cost without solving the rendering problem.

## Window path

Nautilus 51.2, Sushi 51.2, Mutter 51.1 headless (1280×900), release Rune `0d44733`. Generated data in tmpfs; warm file cache. We used `ShowFile` directly over an isolated session bus. The test observes client-side Wayland buffer commits and Rune's after-draw callback. Neither measures the physical keypress, Nautilus exporting a parent handle, compositor presentation or monitor scanout. `Visible` alone is not a timing signal: both services can announce it before content.

Warm reopening, three trials each, median ms. **Sashimi drawn** includes the actual content. **First commit** can be a window without the final content; Sushi has no equivalent content hook in this test.

| Input | Sashimi first commit | Sashimi drawn | Sushi first commit | Sashimi drawn on selection change |
|---|---:|---:|---:|---:|
| JPEG 1000×667 | 19.1 | 21.0 | 22.5 | 2.9 |
| JPEG 3840×2560 | 19.3 | 21.3 | 59.8 | 20.6–21.8 |
| PNG 3840×2560 | 19.1 | 59.7 | 77.0 | 60.7–62.7 |
| Simple one-page PDF | 19.8 | 21.9 | 22.1 | 2.8–3.5 |
| Small UTF-8 file | 20.7 | 23.6 | 22.6 | 1.0–5.7 |

Selection changes are separate single or paired observations with the same window open. On Wayland Rune destroys the native surface even on `hide` (`window/host/lifecycle/close.rs`); keep the host alive and change its content while browsing. If every reopen must fit a 16.7 ms frame, profile Rune's Wayland creation/configure path. For slower files, first try a valid freedesktop thumbnail or an embedded preview, then replace it with the final render. Avoid stale imagery, bound caches by decoded bytes, and give stalled work cancellation or an isolated worker.

With a private Wayland profile, three alternating fresh-service runs on the small JPEG took a median 10 ms to ping Sashimi and another ~22 ms to draw content, versus 121 ms to ping Sushi and another 129 ms to its first commit. The first run on a newly started compositor can cost more (68 ms to draw Sashimi in the warm-reopen series above).

The standalone comparison (five fresh processes, first commit median) was 26 ms for Sashimi, 218 ms for Loupe and 730 ms for mpv on the small JPEG; Papers on the small PDF took 200 ms. These numbers depend on desktop configuration. The first series with the shell's inherited `tty` session type and default caches had much slower GTK startup (Loupe 520 ms, Papers 514 ms). The warm reopening table uses that initial environment, not cold process startup.

## What to reuse

### Images

Seven in-memory trials per library, medians including file read, excluding PNG output or window code. Synthetic textured 3840×2560 landscape: 2.76 MB JPEG and 9.90 MB PNG. Different output sizes reflect what each path would hand to the viewer.

| Library | JPEG ms | PNG ms | Output |
|---|---:|---:|---|
| libjpeg-turbo scaled IDCT | 18.5 | — | 960×640 |
| libvips thumbnail, cache disabled | 38.1 | 70.0 | 1024×683 |
| Glycin (Sushi) | 41.7 | 60.5 | full size |
| GdkPixbuf at scale | 80.3 | 101.4 | 1024×683 |

Use TurboJPEG for JPEG and existing Rust image decoders for common formats. The prototype's PNG path takes about 58 ms including downscaling; Glycin is attractive for sandboxed fallback and uncommon formats, not an obvious speed win. Full-resolution PNG inflation is the bottleneck here. Never transcode to a PNG pipe just to pass pixels to Rune.

### Documents

This machine lacks the LOKDocView typelib. [Sushi's fallback](https://gitlab.gnome.org/GNOME/sushi/-/blob/51.2/src/viewers/libreoffice-pdf.js) starts LibreOffice and then renders a PDF. With a separate LibreOffice profile reused across invocations, three conversions took 565–1029 ms for `links.docx` and 915–965 ms for `Complex01.docx`, *before* viewing the PDF.

Quire `125399b`, public regression fixtures. Median read+parse and first-page layout stages in ms, five warm runs with `clear_cache` between documents. Full layout is a single comparison; none includes painting, image decoding for display or GPU submission.

| Fixture | Pages | Open | `layout_upto(1)` | Full layout |
|---|---:|---:|---:|---:|
| links | 1 | 0.1 | 0.2 | 0.2 |
| Complex01 | 13 | 3.8 | 0.7 | 11.1 |
| drawing | 20 | 3.8 | 1.0 | 15.3 |
| FDO77715 | 47 | 7.5 | 1.7 | 37.9 |
| bug59058 | 52 | 22.2 | 2.6 | 42.9 |
| bug65649 | 179 | 210.9 | 1.4 | 356.8 |

The first `links` open with a fresh engine took 40.7 ms (27.1 ms engine init, 13.4 ms first layout). Initialize one engine in the background. Share the non-editing page painter from Quire's `app/src/canvas.rs` with Sashimi; use `quire_formats::open`, `Engine::clear_cache` and `layout_upto(&doc, 1)`. Don't export PDF: on `drawing` that stage alone cost another 155 ms. For the outlier, investigate lazy DOCX parsing, not a new layout engine. DOC/ODT need their own fidelity checks.

### PDF

Use Poppler GLib and Cairo directly, with a target-size surface for just page one. Rune's built-in `PdfPreview` is macOS-only at the pinned revision. The simple PDF took 2.3–3.0 ms to open, rasterize and convert to RGBA on warm runs. This is not a worst-case test for scans or complex vector art. Sushi uses the higher-level Papers widget; the warm window measurements don't show much difference for this small file.

### Video and audio

Generated local clips, five processes × six opens. Cold = first use including library setup, warm = subsequent opens. No process exec, display or audio device latency. FFmpeg includes conversion to NV12 and luma hashing; GStreamer uses appsink. These are first-frame tests, not playback throughput.

| Video | FFmpeg 1 thread cold/warm ms | GStreamer playbin3 default | GStreamer software | libmpv |
|---|---:|---:|---:|---:|
| H.264 1080p | 19/16 | 158/95 | 62/16 | 49/18 |
| H.264 4K | 27/21 | 188/119 | 106/46 | 135/58 |
| HEVC 1080p | 15/13 | 181/99 | 64/19 | 48/18 |
| VP9 1080p | 15/14 | 312/18 | 23/9 | 35/19 |
| AV1 1080p | 7/6 | 286/17 | 34/19 | 30/25 |

Use **libavformat/libavcodec** with one thread for the initial poster; FFmpeg auto threading cost 96 ms cold on 4K H.264. Keep **Rune's GStreamer** for playback and A/V sync. The default hardware decoder setup is expensive here, particularly NVIDIA H.264/HEVC. Benchmark handoff before committing to two concurrent decoders. Software GStreamer alone is a reasonable simpler option for warm 1080p.

MP3, FLAC, Vorbis, Opus and AAC/M4A: FFmpeg first samples 0.7–1.4 ms cold, 0.16–0.47 ms warm; GStreamer 13–39 ms cold, 1.6–1.9 ms warm. WAV reverses this (15 ms FFmpeg vs 1.2 ms warm GStreamer). Use the playback stack for audio; show local tags/embedded art first, defer waveform analysis. Don't wait for network art. Skipping stream probing failed on some compressed audio.

## Integration

[Nautilus 51.2](https://github.com/GNOME/nautilus/blob/51.2/src/nautilus-previewer.c) pings the service, sends a URI, parent handle, toggle flag and activation token, and watches properties and signals. [Sushi](https://gitlab.gnome.org/GNOME/sushi/-/blob/51.2/src/core/application.js) maps arrows to GTK directions. Its [service](https://gitlab.gnome.org/GNOME/sushi/-/blob/51.2/src/core/main.js) has a 12-second inactivity timeout. Keep the Sashimi service resident, clear content on close, and use D-Bus activation for Nautilus.

The isolated D-Bus test covered activation, switching, same-file toggle, reopening and closing. In a second test, real Nautilus on headless Mutter activated Sashimi before Space. Space opened the selected PNG (~22 ms from request to content), Left triggered a second request (~7 ms), and Space closed the preview and returned focus to Nautilus. Native transient parenting and the behavior of tiling compositors remain to be tested and implemented.
