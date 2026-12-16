// In-process first-frame benchmark for libmpv (comparison only).
// Usage: mpv_first <video|audio> <file> <iters> [hwdec=no]
// One mpv handle (vo=null, ao=null, pause=yes); per iteration: loadfile -> wait PLAYBACK_RESTART
// -> (video) screenshot-raw of the decoded frame (BGR0). libmpv exposes no PCM, so audio measures
// time until the audio decoder is ready (restart), not access to samples.
#include <mpv/client.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static double now_ms(void) {
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return t.tv_sec * 1e3 + t.tv_nsec / 1e6;
}

int main(int argc, char **argv) {
  if (argc < 4) return fprintf(stderr, "usage: %s <video|audio> <file> <iters> [hwdec]\n", argv[0]), 2;
  int video = strcmp(argv[1], "video") == 0;
  double t = now_ms();
  mpv_handle *mpv = mpv_create();
  mpv_set_option_string(mpv, "vo", "null");
  mpv_set_option_string(mpv, "ao", "null");
  mpv_set_option_string(mpv, "pause", "yes");
  mpv_set_option_string(mpv, "config", "no");
  mpv_set_option_string(mpv, "terminal", "no");
  mpv_set_option_string(mpv, "hwdec", argc > 4 ? argv[4] : "no");
  mpv_set_option_string(mpv, video ? "aid" : "vid", "no");
  if (mpv_initialize(mpv) < 0) return fprintf(stderr, "mpv init failed\n"), 1;
  double init_ms = now_ms() - t;
  for (int i = 0, n = atoi(argv[3]); i < n; i++) {
    double t0 = now_ms();
    const char *cmd[] = {"loadfile", argv[2], NULL};
    mpv_command(mpv, cmd);
    int ok = 0;
    for (;;) {
      mpv_event *e = mpv_wait_event(mpv, 15);
      if (e->event_id == MPV_EVENT_PLAYBACK_RESTART) { ok = 1; break; }
      if (e->event_id == MPV_EVENT_END_FILE || e->event_id == MPV_EVENT_NONE) break;
    }
    double t_ready = now_ms();
    if (!ok) return fprintf(stderr, "no restart\n"), 1;
    char desc[96] = "";
    unsigned h = 0;
    if (video) {
      mpv_node res;
      const char *sc[] = {"screenshot-raw", "video", NULL};
      if (mpv_command_ret(mpv, sc, &res) < 0) return fprintf(stderr, "screenshot-raw failed\n"), 1;
      int64_t w = 0, ht = 0, stride = 0;
      const char *fmt = "";
      mpv_byte_array *ba = NULL;
      for (int k = 0; k < res.u.list->num; k++) {
        const char *key = res.u.list->keys[k];
        mpv_node *v = &res.u.list->values[k];
        if (!strcmp(key, "w")) w = v->u.int64;
        else if (!strcmp(key, "h")) ht = v->u.int64;
        else if (!strcmp(key, "stride")) stride = v->u.int64;
        else if (!strcmp(key, "format")) fmt = v->u.string;
        else if (!strcmp(key, "data")) ba = v->u.ba;
      }
      h = 2166136261u;
      for (size_t b = 0; ba && b < ba->size; b++) h = (h ^ ((unsigned char *)ba->data)[b]) * 16777619u;
      snprintf(desc, sizeof desc, "%ldx%ld %s stride %ld", (long)w, (long)ht, fmt, (long)stride);
      mpv_free_node_contents(&res);
    }
    double t_frame = now_ms();
    char *dec = mpv_get_property_string(mpv, video ? "current-tracks/video/decoder" : "current-tracks/audio/decoder");
    double c0 = now_ms();
    const char *stop[] = {"stop", NULL};
    mpv_command(mpv, stop);
    for (;;) {
      mpv_event *e = mpv_wait_event(mpv, 5);
      if (e->event_id == MPV_EVENT_IDLE || e->event_id == MPV_EVENT_NONE) break;
    }
    printf("{\"engine\":\"mpv\",\"iter\":%d,\"total_ms\":%.3f,\"init_ms\":%.3f,\"ready_ms\":%.3f,"
           "\"grab_ms\":%.3f,\"close_ms\":%.3f,\"decoder\":\"%s\",\"desc\":\"%s\",\"hash\":\"%08x\"}\n",
           i, t_frame - t0, i == 0 ? init_ms : 0, t_ready - t0, t_frame - t_ready, now_ms() - c0,
           dec ? dec : "", desc, h);
    fflush(stdout);
    mpv_free(dec);
  }
  mpv_terminate_destroy(mpv);
  return 0;
}
