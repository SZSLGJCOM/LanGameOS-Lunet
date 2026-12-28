/* SPDX-License-Identifier: MIT */
#define _GNU_SOURCE
#include "host_stall.h"
#include <assert.h>
#include <string.h>

static void expect_line(FILE *log, long *cursor, const char *expected) {
    char line[256];
    assert(fseek(log, *cursor, SEEK_SET) == 0);
    assert(fgets(line, sizeof(line), log));
    assert(strcmp(line, expected) == 0);
    *cursor = ftell(log);
    assert(fseek(log, 0, SEEK_END) == 0);
}

int main(void) {
    HostStallObserver observer = {.pipe_fd = {-1, -1}};
    FILE *log = tmpfile();
    long cursor = 0;
    assert(log && host_stall_open(&observer));

    host_stall_record(&observer, STALL_SUBMIT_LOCK, 10, 32009);
    host_stall_collect(&observer, 40000, false, log);
    assert(ftell(log) == 0);

    host_stall_record(&observer, STALL_SUBMIT_LOCK, 10000, 42000);
    host_stall_collect(&observer, 43000, false, log);
    expect_line(log, &cursor, "[vk-host] stall reason=submit-lock begin_us=10000 end_us=42000 elapsed_us=32000 count=1 long_count=0\n");

    host_stall_record(&observer, STALL_SUBMIT_LOCK, 50000, 88000);
    host_stall_collect(&observer, 90000, false, log);
    assert(ftell(log) == cursor);
    host_stall_record(&observer, STALL_SUBMIT_LOCK, 100000, 350000);
    host_stall_collect(&observer, 360000, false, log);
    expect_line(log, &cursor, "[vk-host] stall reason=submit-lock begin_us=100000 end_us=350000 elapsed_us=250000 count=2 long_count=1\n");

    host_stall_record(&observer, STALL_SUBMIT_LOCK, 500000, 900000);
    host_stall_record(&observer, STALL_SUBMIT_LOCK, 520000, 820000);
    host_stall_record(&observer, STALL_ACQUIRE_SEQ, 740000, 800000);
    host_stall_collect(&observer, 950000, false, log);
    expect_line(log, &cursor, "[vk-host] stall reason=acquire-sequence begin_us=740000 end_us=800000 elapsed_us=60000 count=1 long_count=0\n");
    assert(ftell(log) == cursor);
    host_stall_collect(&observer, 1360000, false, log);
    expect_line(log, &cursor, "[vk-host] stall reason=submit-lock begin_us=500000 end_us=900000 elapsed_us=400000 count=2 long_count=2\n");

    host_stall_record(&observer, STALL_SUBMIT_LOCK, 1400000, 1500000);
    host_stall_collect(&observer, 1510000, true, log);
    expect_line(log, &cursor, "[vk-host] stall reason=submit-lock begin_us=1400000 end_us=1500000 elapsed_us=100000 count=1 long_count=0\n");

    /* A stalled log sink cannot block a producer. Force a real full, nonblocking pipe. */
    assert(fcntl(observer.pipe_fd[1], F_GETFL) & O_NONBLOCK);
    unsigned attempts = (unsigned)fcntl(observer.pipe_fd[1], F_GETPIPE_SZ) / sizeof(HostStallEvent) + 4;
    for (unsigned i = 0; i < attempts; ++i)
        host_stall_record(&observer, STALL_FENCE_SEQ, 2000000, 2100000);
    assert(atomic_load(&observer.dropped) > 0);
    host_stall_collect(&observer, 2200000, true, log);
    assert(atomic_load(&observer.dropped) == 0);
    assert(fseek(log, cursor, SEEK_SET) == 0);
    char line[256];
    assert(fgets(line, sizeof(line), log) && strstr(line, "reason=fence-sequence"));
    assert(fgets(line, sizeof(line), log) && strstr(line, "observations_dropped="));
    fclose(log);
    close(observer.pipe_fd[0]);
    close(observer.pipe_fd[1]);
    puts("PASS host stall threshold, peak, escalation, independent causes and nonblocking overflow");
    return 0;
}
