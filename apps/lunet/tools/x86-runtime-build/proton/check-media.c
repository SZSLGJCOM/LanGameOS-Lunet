/* ARM64 glibc guest check. All three streams are synthesized here. No files,
 * display, sound device, external encoder or network source are required. */
#define _GNU_SOURCE
#include <link.h>
#include <glib/gstdio.h>
#include <stdio.h>
#include <string.h>

#include <gst/app/gstappsrc.h>
#include <gst/app/gstappsink.h>
#include <gst/video/video.h>
#include <libavcodec/avcodec.h>

enum stream { WAV, AAC, H264 };
enum { PCM_SAMPLES = 64, AAC_FRAMES = 3, SIDE = 16 };

static void make_wave(guint8 *wave)
{
    memcpy(wave, "RIFF", 4);
    GST_WRITE_UINT32_LE(wave + 4, 36 + PCM_SAMPLES * 2);
    memcpy(wave + 8, "WAVEfmt ", 8);
    GST_WRITE_UINT32_LE(wave + 16, 16);
    GST_WRITE_UINT16_LE(wave + 20, 1);
    GST_WRITE_UINT16_LE(wave + 22, 1);
    GST_WRITE_UINT32_LE(wave + 24, 8000);
    GST_WRITE_UINT32_LE(wave + 28, 16000);
    GST_WRITE_UINT16_LE(wave + 32, 2);
    GST_WRITE_UINT16_LE(wave + 34, 16);
    memcpy(wave + 36, "data", 4);
    GST_WRITE_UINT32_LE(wave + 40, PCM_SAMPLES * 2);
    for (unsigned int i = 0; i < PCM_SAMPLES; ++i)
        GST_WRITE_UINT16_LE(wave + 44 + i * 2, (i * 257u) ^ 0x5aa5u);
}

static guint8 luma(int x, int y)
{
    return ((x / 4) ^ (y / 4)) & 1 ? 224 : 32;
}

static size_t make_h264(guint8 *frame)
{
    /* Annex B baseline, POC type 2, one IDR I_PCM macroblock. The two
     * chroma planes are neutral. None of the bytes require escaping. */
    static const guint8 header[] = {
        0, 0, 0, 1, 0x67, 0x42, 0x00, 0x0a, 0xda, 0x79,
        0, 0, 0, 1, 0x68, 0xce, 0x38, 0x80,
        0, 0, 0, 1, 0x65, 0xb8, 0x48, 0x68,
    };
    size_t used = sizeof(header);
    memcpy(frame, header, used);
    for (int y = 0; y < SIDE; ++y)
        for (int x = 0; x < SIDE; ++x)
            frame[used++] = luma(x, y);
    memset(frame + used, 128, SIDE * SIDE / 2);
    used += SIDE * SIDE / 2;
    frame[used++] = 0x80;
    return used;
}

static gboolean check_frame(GstSample *sample)
{
    GstVideoInfo info;
    GstVideoFrame frame;
    gboolean match = TRUE;

    if (!gst_video_info_from_caps(&info, gst_sample_get_caps(sample)) ||
        GST_VIDEO_INFO_WIDTH(&info) != SIDE || GST_VIDEO_INFO_HEIGHT(&info) != SIDE ||
        GST_VIDEO_INFO_FORMAT(&info) != GST_VIDEO_FORMAT_I420 ||
        !gst_video_frame_map(&frame, &info, gst_sample_get_buffer(sample), GST_MAP_READ)) return FALSE;
    for (int plane = 0; plane < 3; ++plane)
    {
        int side = plane ? SIDE / 2 : SIDE;
        guint8 *row = GST_VIDEO_FRAME_PLANE_DATA(&frame, plane);
        for (int y = 0; y < side; ++y, row += GST_VIDEO_FRAME_PLANE_STRIDE(&frame, plane))
            for (int x = 0; x < side; ++x)
                if (row[x] != (plane ? 128 : luma(x, y))) match = FALSE;
    }
    gst_video_frame_unmap(&frame);
    return match;
}

static gboolean check_sample(enum stream kind, GstSample *sample, const guint8 *input, size_t *count)
{
    GstMapInfo map;
    GstBuffer *buffer = gst_sample_get_buffer(sample);
    gboolean match = TRUE;

    if (kind == H264)
    {
        ++*count;
        return check_frame(sample);
    }
    if (!gst_buffer_map(buffer, &map, GST_MAP_READ)) return FALSE;
    if (kind == WAV)
    {
        match = !(map.size % 2) && map.size <= 2 * (PCM_SAMPLES - *count)
             && !memcmp(input + 44 + 2 * *count, map.data, map.size);
        *count += map.size / 2;
    }
    else
    {
        match = !(map.size % sizeof(float));
        for (size_t i = 0; i < map.size / sizeof(float); ++i)
        {
            float sample_value;
            memcpy(&sample_value, map.data + i * sizeof(float), sizeof(float));
            if (sample_value != 0.0f) match = FALSE;
        }
        *count += map.size / sizeof(float);
    }
    gst_buffer_unmap(buffer, &map);
    return match;
}

/* GStreamer is built without gst_parse_launch. Drive the plugins directly
 * through appsrc and appsink, independently of Wine's MFT and rendering path. */
static gboolean decode(enum stream kind, const guint8 *input, size_t bytes, const char *source_caps,
                       const char *parser, const char *decoder, const char *sink_caps, size_t expected)
{
    const char *names[] = {"appsrc", parser, decoder, "appsink"};
    GstElement *pipe = gst_pipeline_new(NULL), *src = NULL, *sink = NULL;
    GstBus *bus = gst_element_get_bus(pipe);
    GstMessage *msg = NULL;
    GstBuffer *buf;
    GstSample *sample;
    GstCaps *caps;
    gboolean ok = FALSE;
    size_t count = 0;

    for (unsigned int i = 0; i < G_N_ELEMENTS(names); ++i)
    {
        GstElement *element;
        if (!names[i]) continue;
        if (!(element = gst_element_factory_make(names[i], NULL)))
        {
            g_printerr("Cannot create %s\n", names[i]);
            goto done;
        }
        gst_bin_add(GST_BIN(pipe), element);
        if (!src) src = element;
        if (sink && !gst_element_link(sink, element))
        {
            g_printerr("Cannot link %s to %s\n", GST_ELEMENT_NAME(sink), names[i]);
            goto done;
        }
        if (i == 2 && g_object_class_find_property(G_OBJECT_GET_CLASS(element), "max-threads"))
            g_object_set(element, "max-threads", 1, NULL);
        sink = element;
    }
    caps = gst_caps_from_string(source_caps);
    gst_app_src_set_caps(GST_APP_SRC(src), caps);
    gst_caps_unref(caps);
    gst_app_src_set_size(GST_APP_SRC(src), bytes);
    if (kind != WAV) g_object_set(src, "format", GST_FORMAT_TIME, NULL);
    caps = gst_caps_from_string(sink_caps);
    gst_app_sink_set_caps(GST_APP_SINK(sink), caps);
    gst_caps_unref(caps);
    g_object_set(sink, "sync", FALSE, "wait-on-eos", FALSE, NULL);

    if (gst_element_set_state(pipe, GST_STATE_PLAYING) == GST_STATE_CHANGE_FAILURE) goto done;
    buf = gst_buffer_new_allocate(NULL, bytes, NULL);
    gst_buffer_fill(buf, 0, input, bytes);
    GST_BUFFER_PTS(buf) = GST_BUFFER_DTS(buf) = 0;
    if (gst_app_src_push_buffer(GST_APP_SRC(src), buf) != GST_FLOW_OK ||
        gst_app_src_end_of_stream(GST_APP_SRC(src)) != GST_FLOW_OK) goto done;

    msg = gst_bus_timed_pop_filtered(bus, 15 * GST_SECOND, GST_MESSAGE_EOS | GST_MESSAGE_ERROR);
    if (!msg) g_printerr("Timed out waiting for EOS\n");
    else if (GST_MESSAGE_TYPE(msg) == GST_MESSAGE_ERROR)
    {
        GError *error = NULL;
        char *debug = NULL;
        gst_message_parse_error(msg, &error, &debug);
        g_printerr("%s (%s)\n", error->message, debug ? debug : "");
        g_clear_error(&error);
        g_free(debug);
    }
    else
    {
        while ((sample = gst_app_sink_try_pull_sample(GST_APP_SINK(sink), 0)))
        {
            gboolean match = check_sample(kind, sample, input, &count);
            gst_sample_unref(sample);
            if (!match) goto done;
        }
        ok = count == expected;
    }
done:
    if (msg) gst_message_unref(msg);
    gst_element_set_state(pipe, GST_STATE_NULL);
    gst_object_unref(bus);
    gst_object_unref(pipe);
    g_print("%s%s%s: %s (%zu/%zu %s)\n", parser, decoder ? " + " : "", decoder ? decoder : "",
            ok ? "OK" : "FAILED", count, expected, kind == H264 ? "frames" : "samples");
    return ok;
}

/* A missing packaged codec must not be silently supplied by the build SDK. */
static int check_library(struct dl_phdr_info *info, size_t size, void *arg)
{
    const char *media = arg, *name = strrchr(info->dlpi_name, '/');
    if (!name) return 0;
    ++name;
    if ((g_str_has_prefix(name, "libgst") || g_str_has_prefix(name, "libavcodec.") ||
         g_str_has_prefix(name, "libavformat.") || g_str_has_prefix(name, "libavfilter.") ||
         g_str_has_prefix(name, "libavutil.") ||
         g_str_has_prefix(name, "libswscale") || g_str_has_prefix(name, "libswresample") ||
         g_str_has_prefix(name, "libvpx") || g_str_has_prefix(name, "libtheora")) &&
        (!g_str_has_prefix(info->dlpi_name, media) || info->dlpi_name[strlen(media)] != '/'))
    {
        g_printerr("Media library resolved outside selected directory: %s\n", info->dlpi_name);
        return 1;
    }
    return 0;
}

int main(int argc, char **argv)
{
    /* ADTS AAC-LC, 44100 Hz mono. One single-channel element with zero
     * scalefactor bands and no prediction, pulse, TNS or gain control. */
    static const guint8 adts[] = {0xff, 0xf1, 0x50, 0x40, 0x01, 0x7f, 0xfc, 0, 0xc8, 0, 7};
    static const char *factories[] = {
        "queue", "capsfilter", "theoradec", "oggdemux", "opusdec", "vorbisdec", "vp9dec", "avdec_h265",
        "qtdemux", "matroskademux", "avidemux", "tsdemux", "decodebin",
        "audioconvert", "audioresample", "videoconvert", "videoscale", "h265parse",
    };
    guint8 wave[44 + 2 * PCM_SAMPLES], aac[AAC_FRAMES * sizeof(adts)], frame[512];
    gboolean ok = TRUE;

    g_autofree char *tmp = NULL, *registry = NULL, *plugins = NULL, *media = NULL, *version = NULL;
    g_autoptr(GError) error = NULL;
    g_autoptr(GDir) folder = NULL;
    const char *entry;
    unsigned int checked = 0;
    unsigned int av_version = avcodec_version();

    if (argc != 2 || !g_file_test(argv[1], G_FILE_TEST_IS_DIR))
    {
        g_printerr("Usage: check-media /absolute/path/to/gstreamer-1.0\n");
        return 2;
    }
    plugins = g_canonicalize_filename(argv[1], NULL);
    media = g_path_get_dirname(plugins);
    if (!(tmp = g_dir_make_tmp("lunet-media-XXXXXX", &error)))
    {
        g_printerr("Cannot create private registry directory: %s\n", error->message);
        return 2;
    }
    registry = g_build_filename(tmp, "registry.bin", NULL);
    g_setenv("GST_REGISTRY_1_0", registry, TRUE);
    g_setenv("GST_PLUGIN_SYSTEM_PATH_1_0", plugins, TRUE);
    g_setenv("GST_PLUGIN_PATH_1_0", "", TRUE);
    g_unsetenv("GST_PLUGIN_PATH");
    g_unsetenv("GST_PLUGIN_SYSTEM_PATH");
    g_setenv("GST_REGISTRY_FORK", "no", TRUE);
    gst_registry_fork_set_enabled(FALSE);
    gst_init(NULL, NULL);
    version = gst_version_string();
    g_print("ARM64 %s, libavcodec %u.%u.%u\n", version,
            av_version >> 16, (av_version >> 8) & 255, av_version & 255);
    folder = g_dir_open(plugins, 0, &error);
    if (!folder)
    {
        g_printerr("Cannot enumerate plugins: %s\n", error->message);
        ok = FALSE;
    }
    while (folder && (entry = g_dir_read_name(folder)))
    {
        if (!g_str_has_prefix(entry, "libgst") || !g_str_has_suffix(entry, ".so")) continue;
        g_autofree char *path = g_build_filename(plugins, entry, NULL);
        GstPlugin *plugin = gst_plugin_load_file(path, &error);
        if (plugin)
        {
            ++checked;
            gst_object_unref(plugin);
        }
        else
        {
            g_printerr("Cannot load %s: %s\n", entry, error ? error->message : "unknown error");
            g_clear_error(&error);
            ok = FALSE;
        }
    }
    g_print("Loaded %u GStreamer plugins\n", checked);
    for (unsigned int i = 0; i < G_N_ELEMENTS(factories); ++i)
    {
        GstElementFactory *factory = gst_element_factory_find(factories[i]);
        if (factory) gst_object_unref(factory);
        else { g_printerr("Missing GStreamer element: %s\n", factories[i]); ok = FALSE; }
    }
    if (!avcodec_find_decoder(AV_CODEC_ID_H264) || !avcodec_find_decoder(AV_CODEC_ID_AAC))
    {
        g_printerr("FFmpeg missing H.264 or AAC decoder\n");
        ok = FALSE;
    }
    make_wave(wave);
    for (int i = 0; i < AAC_FRAMES; ++i) memcpy(aac + i * sizeof(adts), adts, sizeof(adts));
    ok &= decode(WAV, wave, sizeof(wave), "audio/x-wav", "wavparse", NULL,
                 "audio/x-raw,format=S16LE,rate=8000,channels=1", PCM_SAMPLES);
    ok &= decode(AAC, aac, sizeof(aac), "audio/mpeg,mpegversion=4,stream-format=adts", "aacparse", "avdec_aac",
                 "audio/x-raw,format=F32LE,rate=44100,channels=1", AAC_FRAMES * 1024);
    ok &= decode(H264, frame, make_h264(frame), "video/x-h264,stream-format=byte-stream,alignment=au",
                 "h264parse", "avdec_h264", "video/x-raw,format=I420", 1);
    if (dl_iterate_phdr(check_library, media)) ok = FALSE;
    gst_deinit();
    if (g_file_test(registry, G_FILE_TEST_EXISTS) && g_remove(registry)) ok = FALSE;
    if (g_rmdir(tmp)) ok = FALSE;
    return ok ? 0 : 1;
}
