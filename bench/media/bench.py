#!/usr/bin/env python3
"""Runs the in-process first-frame matrix and prints a Markdown table + writes results.json.

Usage: python3 -I bench.py [--procs 5] [--iters 6] [--only SUBSTR]

For every fixture x config it launches `procs` fresh processes, each doing `iters` iterations
in one process. "cold" = median over processes of iteration 0 (first use in a fresh process,
including library init such as gst_init / mpv_initialize); "warm" = median of iterations 1..N-1
(same process, decoder plugins / codecs already loaded). Times exclude exec/dynamic-link of the
harness itself. The original measurements used fixtures on tmpfs.
"""

import argparse, json, os, statistics, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
BIN, FIX = os.path.join(HERE, "bin"), os.path.join(HERE, "fixtures")
HW = [
    "nvh264dec",
    "nvh265dec",
    "nvvp9dec",
    "nvav1dec",
    "vah264dec",
    "vah265dec",
    "vavp9dec",
    "vaav1dec",
    "vulkanh264dec",
    "vulkanh265dec",
    "vulkanvp9dec",
    "vulkanav1dec",
    "vulkanh264device1dec",
    "vulkanh265device1dec",
    "vulkanvp9device1dec",
]
SW_ENV = {"GST_PLUGIN_FEATURE_RANK": ",".join(f"{e}:NONE" for e in HW)}

VIDEO = [
    "h264_1080p.mp4",
    "h264_1080p_faststart.mp4",
    "h264_1080p_noaudio.mp4",
    "h264_4k.mp4",
    "hevc_1080p.mp4",
    "vp9_1080p.webm",
    "av1_1080p.mkv",
]
AUDIO = ["audio.wav", "audio.flac", "audio.mp3", "audio.ogg", "audio.opus", "audio.m4a"]

# name -> (argv builder, extra env)
CONFIGS = {
    "ffmpeg (threads=auto)": (lambda k, f, n: [f"{BIN}/ff_first", k, f, n, "0"], {}),
    "ffmpeg (threads=1)": (lambda k, f, n: [f"{BIN}/ff_first", k, f, n, "1"], {}),
    "ffmpeg (slice threads)": (lambda k, f, n: [f"{BIN}/ff_first", k, f, n, "-1"], {}),
    "ffmpeg (slice, no probe)": (
        lambda k, f, n: [f"{BIN}/ff_first", k, f, n, "-1", "0"],
        {},
    ),
    "gst playbin3 (default ranks)": (
        lambda k, f, n: [f"{BIN}/gst_first", k, f, n, "playbin3"],
        {},
    ),
    "gst playbin3 (sw only)": (
        lambda k, f, n: [f"{BIN}/gst_first", k, f, n, "playbin3"],
        SW_ENV,
    ),
    "gst playbin (sw only)": (
        lambda k, f, n: [f"{BIN}/gst_first", k, f, n, "playbin"],
        SW_ENV,
    ),
    "gst decodebin3 (sw only)": (
        lambda k, f, n: [f"{BIN}/gst_first", k, f, n, "decodebin3"],
        SW_ENV,
    ),
    "mpv (hwdec=no)": (lambda k, f, n: [f"{BIN}/mpv_first", k, f, n, "no"], {}),
}
AUDIO_SKIP = {
    "ffmpeg (threads=1)",
    "ffmpeg (slice threads)",
    "gst playbin3 (default ranks)",
}


def run(cmd, env):
    p = subprocess.run(
        cmd, capture_output=True, text=True, env={**os.environ, **env}, timeout=120
    )
    rows = [json.loads(l) for l in p.stdout.splitlines() if l.startswith("{")]
    if p.returncode or not rows:
        return None, (p.stderr.strip().splitlines() or ["?"])[-1]
    return rows, None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--procs", type=int, default=5)
    ap.add_argument("--iters", type=int, default=6)
    ap.add_argument("--only", default="")
    a = ap.parse_args()
    out = []
    for kind, files in (("video", VIDEO), ("audio", AUDIO)):
        print(
            f"\n### {kind}\n\n| fixture | engine | cold ms | warm ms | decoder | frame | hash |\n|---|---|---:|---:|---|---|---|"
        )
        for fx in files:
            for name, (argv, env) in CONFIGS.items():
                if kind == "audio" and name in AUDIO_SKIP:
                    continue
                if a.only and a.only not in fx + " " + name:
                    continue
                cold, warm, err, last = [], [], None, None
                for _ in range(a.procs):
                    rows, err = run(
                        argv(kind, os.path.join(FIX, fx), str(a.iters)), env
                    )
                    if not rows:
                        break
                    cold.append(rows[0]["total_ms"] + rows[0].get("init_ms", 0))
                    warm += [r["total_ms"] for r in rows[1:]]
                    last = rows[-1]
                if not cold:
                    print(f"| {fx} | {name} | FAIL | | {err} | | |")
                    out.append(
                        {"kind": kind, "fixture": fx, "engine": name, "error": err}
                    )
                    continue
                c, w = (
                    statistics.median(cold),
                    statistics.median(warm) if warm else float("nan"),
                )
                print(
                    f"| {fx} | {name} | {c:.1f} | {w:.1f} | {last['decoder']} | {last['desc']} | {last['hash']} |",
                    flush=True,
                )
                out.append(
                    {
                        "kind": kind,
                        "fixture": fx,
                        "engine": name,
                        "cold_ms": c,
                        "warm_ms": w,
                        "cold_all": cold,
                        "warm_all": warm,
                        "last": last,
                    }
                )
    with open(os.path.join(HERE, "results.json"), "w") as f:
        json.dump(out, f, indent=1)


if __name__ == "__main__":
    sys.exit(main())
