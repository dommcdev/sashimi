// In-process first-frame benchmark for GStreamer, mirroring Rune's Linux still decoder
// (crates/rune-media/src/video/linux: playbin3/playbin + appsink, preroll in PAUSED).
// Usage: gst_first <video|audio> <file> <iters> [pipeline=playbin3|playbin|decodebin3|decodebin]
// Each iteration: build pipeline -> PAUSED -> wait ASYNC_DONE (preroll) -> pull preroll sample
// -> map buffer -> NULL. Video caps: NV12/BGRA/RGBA (Rune's VIDEO_APPSINK_CAPS); audio: F32LE.
// Iteration 0 also reports gst_init time (init_ms), which is not included in total_ms.
#include <gst/app/gstappsink.h>
#include <gst/audio/audio.h>
#include <gst/gst.h>
#include <gst/video/video.h>
#include <stdio.h>
#include <string.h>
#include <time.h>

static double now_ms(void) {
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return t.tv_sec * 1e3 + t.tv_nsec / 1e6;
}

static unsigned hash(const guint8 *p, gsize n) {
  unsigned h = 2166136261u;
  for (gsize i = 0; i < n; i++) h = (h ^ p[i]) * 16777619u;
  return h;
}

static void find_decoder(GstElement *bin, char *out, size_t n) {
  out[0] = 0;
  GstIterator *it = gst_bin_iterate_recurse(GST_BIN(bin));
  GValue v = G_VALUE_INIT;
  while (gst_iterator_next(it, &v) == GST_ITERATOR_OK) {
    GstElement *e = g_value_get_object(&v);
    GstElementFactory *f = gst_element_get_factory(e);
    const char *klass = f ? gst_element_factory_get_metadata(f, GST_ELEMENT_METADATA_KLASS) : NULL;
    if (klass && strstr(klass, "Decoder") && !strstr(klass, "Bin")) {
      if (out[0]) g_strlcat(out, "+", n);
      g_strlcat(out, GST_OBJECT_NAME(f), n);
    }
    g_value_reset(&v);
  }
  g_value_unset(&v);
  gst_iterator_free(it);
}

static int run(int video, const char *path, const char *kind, int iter, double init_ms) {
  double t0 = now_ms();
  GstElement *pipe, *sink;
  const char *caps_s = video ? "video/x-raw,format=(string){NV12,BGRA,RGBA}"
                             : "audio/x-raw,format=F32LE,layout=interleaved";
  if (g_str_has_prefix(kind, "playbin")) {
    pipe = gst_element_factory_make(kind, NULL);
    gchar *uri = gst_filename_to_uri(path, NULL);
    g_object_set(pipe, "uri", uri, NULL);
    g_free(uri);
    sink = gst_element_factory_make("appsink", "sink");
    GstCaps *caps = gst_caps_from_string(caps_s);
    g_object_set(sink, "caps", caps, "sync", FALSE, "max-buffers", 1, NULL);
    gst_caps_unref(caps);
    GstElement *fake = gst_element_factory_make("fakesink", NULL);
    g_object_set(fake, "sync", FALSE, NULL);
    // Same flags Rune uses for headless: only the requested stream type.
    if (video) {
      g_object_set(pipe, "video-sink", sink, "audio-sink", fake, NULL);
      gst_util_set_object_arg(G_OBJECT(pipe), "flags", "video");
    } else {
      g_object_set(pipe, "audio-sink", sink, "video-sink", fake, NULL);
      gst_util_set_object_arg(G_OBJECT(pipe), "flags", "audio");
    }
  } else {
    gchar *desc = g_strdup_printf(
        "filesrc location=\"%s\" ! %s ! %s ! appsink name=sink caps=\"%s\" sync=false max-buffers=1", path,
        kind, video ? "videoconvert" : "audioconvert ! audioresample", caps_s);
    GError *err = NULL;
    pipe = gst_parse_launch(desc, &err);
    g_free(desc);
    if (!pipe) return fprintf(stderr, "parse: %s\n", err->message), 1;
    sink = gst_bin_get_by_name(GST_BIN(pipe), "sink");
    gst_object_unref(sink);  // pipeline keeps it alive
  }
  double t_built = now_ms();

  gst_element_set_state(pipe, GST_STATE_PAUSED);
  GstBus *bus = gst_element_get_bus(pipe);
  int ok = 0;
  for (;;) {
    GstMessage *m = gst_bus_timed_pop_filtered(bus, 15 * GST_SECOND,
                                               GST_MESSAGE_ASYNC_DONE | GST_MESSAGE_ERROR | GST_MESSAGE_EOS);
    if (!m) break;
    GstMessageType t = GST_MESSAGE_TYPE(m);
    if (t == GST_MESSAGE_ERROR) {
      GError *e;
      gst_message_parse_error(m, &e, NULL);
      fprintf(stderr, "gst error: %s\n", e->message);
      g_error_free(e);
    }
    gst_message_unref(m);
    ok = t == GST_MESSAGE_ASYNC_DONE;
    break;
  }
  gst_object_unref(bus);
  double t_preroll = now_ms();
  if (!ok) return fprintf(stderr, "preroll failed\n"), 1;

  GstSample *s = gst_app_sink_try_pull_preroll(GST_APP_SINK(sink), 5 * GST_SECOND);
  if (!s) return fprintf(stderr, "no sample\n"), 1;
  GstBuffer *buf = gst_sample_get_buffer(s);
  GstCaps *caps = gst_sample_get_caps(s);
  char desc[96];
  unsigned h = 0;
  double pts = GST_BUFFER_PTS_IS_VALID(buf) ? GST_BUFFER_PTS(buf) / 1e9 : -1;
  if (video) {
    GstVideoInfo info;
    gst_video_info_from_caps(&info, caps);
    GstVideoFrame vf;
    gst_video_frame_map(&vf, &info, buf, GST_MAP_READ);
    int w = GST_VIDEO_INFO_WIDTH(&info), ht = GST_VIDEO_INFO_HEIGHT(&info);
    int stride = GST_VIDEO_FRAME_PLANE_STRIDE(&vf, 0);
    const guint8 *y = GST_VIDEO_FRAME_PLANE_DATA(&vf, 0);
    h = 2166136261u;
    for (int r = 0; r < ht; r++)
      for (int c = 0; c < w; c++) h = (h ^ y[(gsize)r * stride + c]) * 16777619u;
    gst_video_frame_unmap(&vf);
    snprintf(desc, sizeof desc, "%dx%d %s", w, ht, GST_VIDEO_INFO_NAME(&info));
  } else {
    GstAudioInfo info;
    gst_audio_info_from_caps(&info, caps);
    GstMapInfo mi;
    gst_buffer_map(buf, &mi, GST_MAP_READ);
    h = hash(mi.data, mi.size);
    snprintf(desc, sizeof desc, "%dHz %dch %zu samples %s", info.rate, info.channels,
             mi.size / GST_AUDIO_INFO_BPF(&info), GST_AUDIO_FORMAT_INFO_NAME(info.finfo));
    gst_buffer_unmap(buf, &mi);
  }
  double t_frame = now_ms();
  char dec[160];
  find_decoder(pipe, dec, sizeof dec);
  gst_sample_unref(s);
  double t_c0 = now_ms();
  gst_element_set_state(pipe, GST_STATE_NULL);
  gst_object_unref(pipe);
  double t_end = now_ms();
  printf("{\"engine\":\"gst-%s\",\"iter\":%d,\"total_ms\":%.3f,\"init_ms\":%.3f,\"build_ms\":%.3f,"
         "\"preroll_ms\":%.3f,\"pull_map_ms\":%.3f,\"close_ms\":%.3f,\"pts\":%.4f,\"decoder\":\"%s\","
         "\"desc\":\"%s\",\"hash\":\"%08x\"}\n",
         kind, iter, t_frame - t0, init_ms, t_built - t0, t_preroll - t_built, t_frame - t_preroll,
         t_end - t_c0, pts, dec, desc, h);
  fflush(stdout);
  return 0;
}

int main(int argc, char **argv) {
  if (argc < 4) return fprintf(stderr, "usage: %s <video|audio> <file> <iters> [pipeline]\n", argv[0]), 2;
  double t = now_ms();
  gst_init(NULL, NULL);
  double init_ms = now_ms() - t;
  int video = strcmp(argv[1], "video") == 0;
  const char *kind = argc > 4 ? argv[4] : "playbin3";
  for (int i = 0, n = atoi(argv[3]); i < n; i++)
    if (run(video, argv[2], kind, i, i == 0 ? init_ms : 0)) return 1;
  gst_deinit();
  return 0;
}
