/* Deterministic Wine 100 ns clock and scheduler accounting for the real NtYieldExecution. */
#define _GNU_SOURCE
#include <assert.h>
#include <pthread.h>
#include <stdlib.h>
#include <sys/resource.h>
#include <time.h>

typedef unsigned long long ULONGLONG;
typedef int BOOL, NTSTATUS;
#define WINAPI
#define TRUE 1
#define FALSE 0
#define HAVE_SCHED_YIELD 1
#define STATUS_SUCCESS 0
#define STATUS_NO_YIELD_PERFORMED 0x40000024

static ULONGLONG ticks = 1;
static unsigned int sleeps, delay_us, yields, switches;
static int handoff, fail;
static ULONGLONG monotonic_counter(void) { return ticks; }

static int account(int who, struct rusage *usage)
{
    assert(who == RUSAGE_THREAD);
    usage->ru_nvcsw = switches;
    usage->ru_nivcsw = 0;
    return fail ? -1 : 0;
}

static void schedule(void)
{
    ++yields;
    switches += handoff;
}

static int pause_thread(const struct timespec *ts, struct timespec *unused)
{
    assert(ts->tv_sec == 0 && ts->tv_nsec == delay_us * 1000);
    ++sleeps;
    ticks += ts->tv_nsec / 100;
    return 0;
}

#define nanosleep pause_thread
#define sched_yield schedule
#define getrusage account
#include "yield.inc"

static void spin(unsigned int calls)
{
    unsigned int before = yields;
    for (unsigned int i = 0; i < calls; ++i)
    {
        ticks += 200;
        assert(NtYieldExecution() == STATUS_NO_YIELD_PERFORMED);
    }
    assert(yields == before + calls);
}

static void *other_thread(void *arg)
{
    spin(1);
    return NULL;
}

int main(int argc, char **argv)
{
    pthread_t thread;
    delay_us = argc == 2 ? atoi(argv[1]) : 50;
    spin(200);
    assert(!sleeps);
    spin(1);
    assert(sleeps == !!delay_us);
    spin(1);
    assert(sleeps == 2 * !!delay_us);
    if (!delay_us) return 0;

    assert(!pthread_create(&thread, NULL, other_thread, NULL));
    assert(!pthread_join(thread, NULL));
    assert(sleeps == 2);
    /* The main thread now has a 40 us gap. Its own spin budget restarts. */
    spin(200);
    assert(sleeps == 2);
    handoff = 1;
    assert(NtYieldExecution() == STATUS_SUCCESS);
    handoff = 0;
    spin(200);
    assert(sleeps == 2);
    fail = 1;
    assert(NtYieldExecution() == STATUS_SUCCESS);
    fail = 0;
    spin(200);
    assert(sleeps == 2);
    spin(1);
    assert(sleeps == 3);
    return 0;
}
