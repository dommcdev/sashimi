// In-process first-frame benchmark for FFmpeg (libavformat/libavcodec).
// Usage: ff_first <video|audio> <file> <iters> [threads=0] [probe=1]
//   threads: 0 = auto (frame threading), 1 = single thread, -1 = slice-only auto
//   probe:   1 = avformat_find_stream_info, 0 = skip it (decoder opened from container params)
// Each iteration: open -> (probe) -> open decoder -> decode first frame -> convert to the format
// Rune consumes (video: NV12, audio: interleaved F32) -> close. Prints one JSON line per iteration.
#include <libavcodec/avcodec.h>
#include <libavformat/avformat.h>
#include <libavutil/opt.h>
#include <libavutil/pixdesc.h>
#include <libswresample/swresample.h>
#include <libswscale/swscale.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static double now_ms(void) {
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return t.tv_sec * 1e3 + t.tv_nsec / 1e6;
}

static unsigned hash(const uint8_t *p, int n) {
  unsigned h = 2166136261u;
  for (int i = 0; i < n; i++) h = (h ^ p[i]) * 16777619u;
  return h;
}

static int run(int video, const char *path, int threads, int probe, int iter) {
  double t0 = now_ms(), t_open, t_probe, t_dec_open, t_frame, t_conv;
  AVFormatContext *fmt = NULL;
  if (avformat_open_input(&fmt, path, NULL, NULL) < 0) return fprintf(stderr, "open failed\n"), 1;
  t_open = now_ms();
  if (probe && avformat_find_stream_info(fmt, NULL) < 0) return fprintf(stderr, "probe failed\n"), 1;
  t_probe = now_ms();
  const AVCodec *codec = NULL;
  int si = av_find_best_stream(fmt, video ? AVMEDIA_TYPE_VIDEO : AVMEDIA_TYPE_AUDIO, -1, -1, &codec, 0);
  if (si < 0) return fprintf(stderr, "no stream\n"), 1;
  AVCodecContext *dec = avcodec_alloc_context3(codec);
  avcodec_parameters_to_context(dec, fmt->streams[si]->codecpar);
  if (threads == -1) {
    dec->thread_count = 0;
    dec->thread_type = FF_THREAD_SLICE;
  } else {
    dec->thread_count = threads;
  }
  if (avcodec_open2(dec, codec, NULL) < 0) return fprintf(stderr, "codec open failed\n"), 1;
  t_dec_open = now_ms();

  AVPacket *pkt = av_packet_alloc();
  AVFrame *frm = av_frame_alloc();
  int got = 0, packets = 0;
  while (!got) {
    int r = av_read_frame(fmt, pkt);
    if (r < 0) {
      avcodec_send_packet(dec, NULL);
    } else if (pkt->stream_index != si) {
      av_packet_unref(pkt);
      continue;
    } else {
      packets++;
      avcodec_send_packet(dec, pkt);
      av_packet_unref(pkt);
    }
    if (avcodec_receive_frame(dec, frm) == 0) got = 1;
    else if (r < 0) break;
  }
  t_frame = now_ms();
  if (!got) return fprintf(stderr, "no frame\n"), 1;

  unsigned h = 0;
  char desc[96];
  if (video) {
    // Convert to NV12 (what Rune's NativeSurface path samples).
    int w = frm->width, ht = frm->height;
    struct SwsContext *sws = sws_getContext(w, ht, frm->format, w, ht, AV_PIX_FMT_NV12, SWS_POINT, NULL, NULL, NULL);
    uint8_t *buf = malloc((size_t)w * ht * 3 / 2);
    uint8_t *dst[4] = {buf, buf + (size_t)w * ht, NULL, NULL};
    int ls[4] = {w, w, 0, 0};
    sws_scale(sws, (const uint8_t *const *)frm->data, frm->linesize, 0, ht, dst, ls);
    h = hash(buf, w * ht);
    sws_freeContext(sws);
    free(buf);
    snprintf(desc, sizeof desc, "%dx%d %s->nv12", w, ht, av_get_pix_fmt_name(frm->format));
  } else {
    SwrContext *swr = NULL;
    swr_alloc_set_opts2(&swr, &frm->ch_layout, AV_SAMPLE_FMT_FLT, frm->sample_rate, &frm->ch_layout,
                        frm->format, frm->sample_rate, 0, NULL);
    swr_init(swr);
    int n = frm->nb_samples, ch = frm->ch_layout.nb_channels;
    float *buf = malloc(sizeof(float) * n * ch + 64);
    uint8_t *out[1] = {(uint8_t *)buf};
    int got_s = swr_convert(swr, out, n, (const uint8_t **)frm->extended_data, n);
    h = hash((uint8_t *)buf, got_s * ch * 4);
    swr_free(&swr);
    free(buf);
    snprintf(desc, sizeof desc, "%dHz %dch %d samples %s->f32", frm->sample_rate, ch, n,
             av_get_sample_fmt_name(frm->format));
  }
  t_conv = now_ms();
  double pts = frm->best_effort_timestamp == AV_NOPTS_VALUE
                   ? -1
                   : frm->best_effort_timestamp * av_q2d(fmt->streams[si]->time_base);
  av_frame_free(&frm);
  av_packet_free(&pkt);
  avcodec_free_context(&dec);
  avformat_close_input(&fmt);
  double t_end = now_ms();
  printf("{\"engine\":\"ffmpeg\",\"iter\":%d,\"total_ms\":%.3f,\"open_ms\":%.3f,\"probe_ms\":%.3f,"
         "\"dec_open_ms\":%.3f,\"decode_ms\":%.3f,\"convert_ms\":%.3f,\"close_ms\":%.3f,"
         "\"packets\":%d,\"pts\":%.4f,\"decoder\":\"%s\",\"desc\":\"%s\",\"hash\":\"%08x\"}\n",
         iter, t_conv - t0, t_open - t0, t_probe - t_open, t_dec_open - t_probe, t_frame - t_dec_open,
         t_conv - t_frame, t_end - t_conv, packets, pts, codec->name, desc, h);
  fflush(stdout);
  return 0;
}

int main(int argc, char **argv) {
  if (argc < 4) return fprintf(stderr, "usage: %s <video|audio> <file> <iters> [threads] [probe]\n", argv[0]), 2;
  int video = strcmp(argv[1], "video") == 0;
  int iters = atoi(argv[3]);
  int threads = argc > 4 ? atoi(argv[4]) : 0;
  int probe = argc > 5 ? atoi(argv[5]) : 1;
  av_log_set_level(AV_LOG_ERROR);
  for (int i = 0; i < iters; i++)
    if (run(video, argv[2], threads, probe, i)) return 1;
  return 0;
}
