#include "gralloc4_query.h"

#include <android/hardware_buffer.h>
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

/* AHardwareBuffer_getNativeHandle is exported by libandroid (API 26+) but is
 * not declared in the public NDK 30 <android/hardware_buffer.h>. The helper
 * already links -landroid, which provides the symbol. */
extern "C" const void *AHardwareBuffer_getNativeHandle(const AHardwareBuffer *buffer);

static void json_escape(FILE *out, const char *s) {
    fputc('"', out);
    if (s == NULL) {
        fputc('"', out);
        return;
    }
    for (; *s != '\0'; ++s) {
        unsigned char ch = (unsigned char)*s;
        if (ch == '"' || ch == '\\') {
            fputc('\\', out);
            fputc((char)ch, out);
        } else if (ch < 0x20) {
            fprintf(out, "\\u%04x", ch);
        } else {
            fputc((char)ch, out);
        }
    }
    fputc('"', out);
}

static int parse_fd(int argc, char **argv) {
    for (int i = 1; i < argc; ++i) {
        if (strcmp(argv[i], "--fd") == 0 && i + 1 < argc) {
            return atoi(argv[i + 1]);
        }
    }
    return -1;
}

int main(int argc, char **argv) {
    int fd = parse_fd(argc, argv);
    if (fd < 0) {
        fprintf(stderr, "liblunet_gralloc4_helper: missing --fd\n");
        return 2;
    }

    AHardwareBuffer *ahb = NULL;
    int recv_rc = AHardwareBuffer_recvHandleFromUnixSocket(fd, &ahb);
    if (recv_rc != 0 || ahb == NULL) {
        fprintf(stderr, "liblunet_gralloc4_helper: recv AHB rc=%d errno=%d\n", recv_rc, errno);
        FILE *out = fdopen(dup(fd), "w");
        if (out != NULL) {
            fprintf(out, "{\"ok\":false,\"rc\":%d,\"error\":\"recv AHB rc=%d\"}\n", recv_rc, recv_rc);
            fclose(out);
        }
        return 3;
    }

    const void *handle = AHardwareBuffer_getNativeHandle(ahb);
    lunet_gralloc_meta meta;
    memset(&meta, 0, sizeof(meta));
    int rc = lunet_gralloc4_query(handle, &meta);
    const char *err = lunet_gralloc4_last_error();
    if (err == NULL) {
        err = "";
    }

    FILE *out = fdopen(dup(fd), "w");
    if (out == NULL) {
        fprintf(stderr, "liblunet_gralloc4_helper: fdopen failed errno=%d\n", errno);
        AHardwareBuffer_release(ahb);
        return 4;
    }

    if (rc != 0 || meta.has_modifier == 0 || meta.has_fourcc == 0 ||
        meta.has_alloc_size == 0 || meta.num_planes == 0) {
        fprintf(out, "{\"ok\":false,\"rc\":%d,\"error\":", rc);
        json_escape(out, err);
        fprintf(out, "}\n");
        fclose(out);
        AHardwareBuffer_release(ahb);
        return 1;
    }

    uint32_t n = meta.num_planes;
    if (n > LUNET_GRALLOC_MAX_PLANES) {
        n = LUNET_GRALLOC_MAX_PLANES;
    }
    fprintf(
        out,
        "{\"ok\":true,\"width\":%u,\"height\":%u,\"fourcc\":%u,\"modifier\":%llu,"
        "\"alloc_size\":%llu,\"usage\":%llu,\"planes\":[",
        meta.width,
        meta.height,
        meta.fourcc,
        (unsigned long long)meta.modifier,
        (unsigned long long)meta.alloc_size,
        (unsigned long long)meta.usage);
    for (uint32_t i = 0; i < n; ++i) {
        if (i != 0) {
            fputc(',', out);
        }
        fprintf(
            out,
            "{\"offset\":%llu,\"stride\":%llu,\"size\":%llu}",
            (unsigned long long)meta.planes[i].offset_in_bytes,
            (unsigned long long)meta.planes[i].stride_in_bytes,
            (unsigned long long)meta.planes[i].size_in_bytes);
    }
    fprintf(out, "]}\n");
    fclose(out);
    AHardwareBuffer_release(ahb);
    return 0;
}