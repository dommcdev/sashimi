#define _GNU_SOURCE
#include <gdk-pixbuf/gdk-pixbuf.h>
#include <glib.h>
#include <glycin.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <turbojpeg.h>
#include <vips/vips.h>

#define N 7
#define W 1024
#define H 1024
static double now_ms(void) {
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return t.tv_sec * 1000.0 + t.tv_nsec / 1e6;
}
static int cmp(const void *a, const void *b) {
  double x = *(double *)a, y = *(double *)b;
  return (x > y) - (x < y);
}

int main(int argc, char **argv) {
  if (argc != 2) {
    fprintf(stderr, "usage: %s JPEG-or-PNG\n", argv[0]);
    return 2;
  }
  const char *path = argv[1];
  GError *err = NULL;
  if (vips_init("membench"))
    return 1;
  vips_cache_set_max(0);
  for (int engine = 0; engine < 4; engine++) {
    if (engine == 2 && !g_str_has_suffix(path, ".jpg"))
      continue;
    double times[N] = {0};
    size_t bytes = 0;
    int ow = 0, oh = 0;
    char *data = NULL;
    for (int i = 0; i < N; i++) {
      double t = now_ms();
      if (engine == 0) {
        GdkPixbuf *p =
            gdk_pixbuf_new_from_file_at_scale(path, W, H, TRUE, &err);
        if (!p) {
          fprintf(stderr, "gdk: %s\n", err->message);
          g_clear_error(&err);
          break;
        }
        ow = gdk_pixbuf_get_width(p);
        oh = gdk_pixbuf_get_height(p);
        bytes = (size_t)gdk_pixbuf_get_rowstride(p) * oh;
        data = (char *)gdk_pixbuf_get_pixels(p);
        times[i] = now_ms() - t;
        g_object_unref(p);
      } else if (engine == 1) {
        VipsImage *out = NULL;
        if (vips_thumbnail(path, &out, W, "height", H, "size", VIPS_SIZE_DOWN,
                           NULL)) {
          fprintf(stderr, "vips: %s\n", vips_error_buffer());
          break;
        }
        ow = vips_image_get_width(out);
        oh = vips_image_get_height(out);
        data = vips_image_write_to_memory(out, &bytes);
        times[i] = now_ms() - t;
        g_free(data);
        g_object_unref(out);
      } else if (engine == 2) {
        FILE *f = fopen(path, "rb");
        fseek(f, 0, SEEK_END);
        long len = ftell(f);
        rewind(f);
        unsigned char *src = malloc(len);
        fread(src, 1, len, f);
        fclose(f);
        tjhandle h = tjInitDecompress();
        int iw, ih, subsamp, cs;
        tjDecompressHeader3(h, src, len, &iw, &ih, &subsamp, &cs);
        int num;
        tjscalingfactor *sf = tjGetScalingFactors(&num), chosen = sf[0];
        for (int j = 0; j < num; j++) {
          int sw = TJSCALED(iw, sf[j]), sh = TJSCALED(ih, sf[j]);
          if (sw <= W && sh <= H) {
            chosen = sf[j];
            break;
          }
        }
        ow = TJSCALED(iw, chosen);
        oh = TJSCALED(ih, chosen);
        bytes = (size_t)ow * oh * 3;
        data = malloc(bytes);
        if (tjDecompress2(h, src, len, (unsigned char *)data, ow, 0, oh,
                          TJPF_RGB, TJFLAG_FASTDCT)) {
          fprintf(stderr, "turbojpeg decode error\n");
          return 1;
        }
        times[i] = now_ms() - t;
        free(data);
        free(src);
        tjDestroy(h);
      } else {
        GFile *file = g_file_new_for_path(path);
        GlyLoader *loader = gly_loader_new(file);
        GlyImage *image = gly_loader_load(loader, &err);
        if (!image) {
          fprintf(stderr, "glycin: %s\n", err ? err->message : "load failed");
          g_clear_error(&err);
          break;
        }
        GlyFrame *frame = gly_image_next_frame(image, &err);
        if (!frame) {
          fprintf(stderr, "glycin frame: %s\n", err ? err->message : "failed");
          g_clear_error(&err);
          break;
        }
        ow = gly_frame_get_width(frame);
        oh = gly_frame_get_height(frame);
        GBytes *b = gly_frame_get_buf_bytes(frame);
        data = (char *)g_bytes_get_data(b, &bytes);
        times[i] = now_ms() - t;
        g_object_unref(frame);
        g_object_unref(image);
        g_object_unref(loader);
        g_object_unref(file);
      }
    }
    if (!times[N - 1])
      continue;
    double first = times[0];
    qsort(times, N, sizeof(double), cmp);
    const char *name[] = {"gdk_pixbuf", "libvips_thumbnail_write_to_memory",
                          "turbojpeg_scaled_decode", "glycin"};
    printf("%s median_ms=%.3f first_ms=%.3f output=%dx%d bytes=%zu\n",
           name[engine], times[N / 2], first, ow, oh, bytes);
  }
  vips_shutdown();
  return 0;
}
