#!/usr/bin/env bash
# Builds the in-process first-frame harnesses into ./bin.
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p bin
export TMPDIR=${TMPDIR:-/tmp}
CF="-O2 -Wall -Wno-deprecated-declarations"
cc $CF src/ff_first.c -o bin/ff_first $(pkg-config --cflags --libs libavformat libavcodec libavutil libswscale libswresample)
cc $CF src/gst_first.c -o bin/gst_first $(pkg-config --cflags --libs gstreamer-1.0 gstreamer-app-1.0 gstreamer-video-1.0 gstreamer-audio-1.0)
cc $CF src/mpv_first.c -o bin/mpv_first $(pkg-config --cflags --libs mpv)
ls -la bin
