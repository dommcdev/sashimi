#!/usr/bin/env bash
# Generates deterministic video/audio fixtures with ffmpeg into ./fixtures.
# Usage: ./make_fixtures.sh   (idempotent; delete fixtures/ to regenerate)
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p fixtures
F=fixtures
ff() { ffmpeg -nostdin -hide_banner -loglevel error -y "$@"; }
need() { [[ -s "$1" ]] && { echo "have $1"; return 1; }; echo "make $1"; return 0; }

V1080="testsrc2=size=1920x1080:rate=30:duration=10"
V4K="testsrc2=size=3840x2160:rate=30:duration=5"
A="sine=frequency=440:sample_rate=48000:duration=10"

# --- video (+ audio track) ---
need $F/h264_1080p.mp4 && ff -f lavfi -i "$V1080" -f lavfi -i "$A" -ac 2 \
  -c:v libx264 -preset veryfast -pix_fmt yuv420p -g 60 -c:a aac -b:a 128k $F/h264_1080p.mp4
need $F/h264_1080p_faststart.mp4 && ff -i $F/h264_1080p.mp4 -c copy -movflags +faststart $F/h264_1080p_faststart.mp4
need $F/h264_4k.mp4 && ff -f lavfi -i "$V4K" -f lavfi -i "$A" -ac 2 -shortest \
  -c:v libx264 -preset ultrafast -pix_fmt yuv420p -g 60 -c:a aac $F/h264_4k.mp4
need $F/hevc_1080p.mp4 && ff -f lavfi -i "$V1080" -f lavfi -i "$A" -ac 2 \
  -c:v libx265 -preset ultrafast -x265-params log-level=error -pix_fmt yuv420p -g 60 -tag:v hvc1 -c:a aac $F/hevc_1080p.mp4
need $F/vp9_1080p.webm && ff -f lavfi -i "$V1080" -f lavfi -i "$A" -ac 2 \
  -c:v libvpx-vp9 -deadline realtime -cpu-used 8 -row-mt 1 -b:v 4M -g 60 -c:a libopus $F/vp9_1080p.webm
need $F/av1_1080p.mkv && ff -f lavfi -i "$V1080" -f lavfi -i "$A" -ac 2 \
  -c:v libsvtav1 -preset 12 -g 60 -pix_fmt yuv420p -c:a libopus $F/av1_1080p.mkv
need $F/h264_1080p_noaudio.mp4 && ff -i $F/h264_1080p.mp4 -an -c copy -movflags +faststart $F/h264_1080p_noaudio.mp4

# --- audio only (30 s stereo 48 kHz) ---
AS="sine=frequency=440:sample_rate=48000:duration=30"
need $F/audio.wav  && ff -f lavfi -i "$AS" -ac 2 -c:a pcm_s16le $F/audio.wav
need $F/audio.flac && ff -i $F/audio.wav -c:a flac $F/audio.flac
need $F/audio.mp3  && ff -i $F/audio.wav -c:a libmp3lame -b:a 192k $F/audio.mp3
need $F/audio.ogg  && ff -i $F/audio.wav -c:a libvorbis -q:a 5 $F/audio.ogg
need $F/audio.opus && ff -i $F/audio.wav -c:a libopus -b:a 128k $F/audio.opus
need $F/audio.m4a  && ff -i $F/audio.wav -c:a aac -b:a 192k -movflags +faststart $F/audio.m4a
ls -la $F
