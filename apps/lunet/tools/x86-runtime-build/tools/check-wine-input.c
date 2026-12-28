/* Wine's actual event loop, read completion and initialization gates with
 * deterministic SDL, loader and HID endpoints. */
#define _GNU_SOURCE
#include <assert.h>
#include <pthread.h>
#include <wchar.h>
#include "wine/list.h"

typedef int BOOL, NTSTATUS, INIT_ONCE;
typedef unsigned long ULONG;
typedef wchar_t WCHAR;
#define TRUE 1
#define FALSE 0
#define STATUS_SUCCESS 0
#define STATUS_PENDING 259
#define TRACE(...) ((void)0)
#define ERR(...) assert(0)

struct bus_event { int delivered; };
typedef struct { int type; } SDL_Event;
static pthread_mutex_t sdl_cs = PTHREAD_MUTEX_INITIALIZER;
static struct list device_list = LIST_INIT(device_list), device;
static int quit_event = 8, event_queue, idle, active, effects, processed;
static void *sdl_handle = &event_queue;
#define bus_event_cleanup(result) ((result)->delivered = 0)
#define bus_event_queue_pop(q,result) ((result)->delivered = *(q))
#define bus_event_queue_destroy(q) (*(q) = 0)
#define dlclose(handle) assert((handle) == &event_queue)
#define check_all_devices_effects_state() (++effects)
#define usleep(us) do { assert((us) == 32000); ++idle; } while (0)

static int pSDL_WaitEventTimeout(SDL_Event *event, int timeout)
{
    static int step;
    assert(timeout == (step <= 1 ? 0 : 10));
    if (timeout) ++active;
    switch (step++)
    {
        case 0: event->type = quit_event; return 0; /* never trust the payload on timeout */
        case 1: event->type = 1; return 1;           /* hotplug */
        case 2: return 0;
        case 3: event->type = quit_event; return 1;
        default: assert(0);
    }
}

static void process_device_event(SDL_Event *event)
{
    if (++processed == 1)
    {
        assert(event->type == 1);
        list_add_head(&device_list, &device);
        event_queue = 1;
    }
    else assert(event->type == quit_event);
}

#include "sdl.inc"

#define XUSER_MAX_COUNT 4
#define INIT_ONCE_STATIC_INIT 0
#define ERROR_IO_INCOMPLETE 996
#define ERROR_OPERATION_ABORTED 995
#define ERROR_DEVICE_NOT_CONNECTED 1167
#define ERROR_ACCESS_DENIED 5
#define ERROR_INVALID_HANDLE 6
struct overlapped { int Internal, hEvent; };
struct xinput_controller {
    int device, enabled, crit;
    const WCHAR *device_path;
    struct { struct overlapped read_ovl; } hid;
};
static struct xinput_controller controllers[XUSER_MAX_COUNT];
static int loader_lock, started, resets, raced, polls, delivered, error, destroyed;
#define RtlIsCriticalSectionLockedByThread(lock) loader_lock
#define InitOnceExecuteOnce(once,cb,a,b) do { ++started; *(once) = 1; } while (0)
#define EnterCriticalSection(lock) (++*(lock))
#define LeaveCriticalSection(lock) (--*(lock))
#define wcsicmp wcscasecmp
#define HasOverlappedIoCompleted(ovl) ((ovl)->Internal != STATUS_PENDING)
#define GetLastError() error

static void ResetEvent(int event)
{
    assert(event == 42);
    ++resets;
    if (raced) controllers[0].hid.read_ovl.Internal = 0;
}

static BOOL GetOverlappedResult(int device, struct overlapped *ovl, ULONG *bytes, BOOL wait)
{
    assert(device && !wait);
    ++polls;
    error = ovl->Internal == STATUS_PENDING ? ERROR_IO_INCOMPLETE : ovl->Internal;
    if (error) return FALSE;
    *bytes = 64;
    return TRUE;
}

static void controller_destroy(struct xinput_controller *slot, BOOL disconnected)
{
    if (!disconnected) assert(slot->crit);
    ++destroyed;
    slot->device = 0;
}

#include "xinput.inc"

static int start_event, closed, waited, failed;
static int WaitForSingleObject(int event, unsigned int timeout)
{
    assert(event == 42 && timeout && timeout <= 250);
    ++waited;
    return 258; /* WAIT_TIMEOUT */
}

#undef ERR
#define ERR(...) (++failed)
#define CreateThread(a,b,c,d,e,f) result
#define CloseHandle(h) do { assert((h) == 1); ++closed; } while (0)
static BOOL create_worker(int result)
{
    int thread;
#include "create.inc"
#undef ERR
#define ERR(...) assert(0)

static void read_report(struct xinput_controller *controller)
{
    ULONG read_len;
#include "read.inc"
    assert(read_len == 64);
    ++delivered;
}

int main(void)
{
    struct bus_event event;
    struct xinput_controller *slot = controllers;
    event_queue = 1;
    assert(sdl_bus_wait(&event) == STATUS_PENDING && event.delivered && !idle);
    event_queue = 0;
    assert(sdl_bus_wait(&event) == STATUS_PENDING && event.delivered && idle == 1 && !effects);
    event_queue = 0;
    assert(sdl_bus_wait(&event) == STATUS_SUCCESS && !sdl_handle);
    assert(idle == 1 && active == 2 && effects == 1 && processed == 2);

    loader_lock = 1;
    start_update_thread();
    assert(!started);
    loader_lock = 0;
    start_update_thread();
    assert(started == 1);
    assert(create_worker(1) && closed == 1 && !waited);
    start_event = 42;
    assert(create_worker(0) && failed == 1 && closed == 1 && !waited);
    assert(create_worker(1) && closed == 2 && waited == 1);

    slot->device = 1;
    slot->hid.read_ovl.hEvent = 42;
    slot->hid.read_ovl.Internal = STATUS_PENDING;
    read_report(slot);
    assert(!polls && !resets);
    slot->enabled = TRUE;
    read_report(slot);
    assert(polls == 1 && resets == 1 && !delivered);
    raced = 1;
    read_report(slot);
    assert(polls == 2 && resets == 2 && delivered == 1);
    slot->hid.read_ovl.Internal = ERROR_OPERATION_ABORTED;
    read_report(slot);
    assert(resets == 2 && delivered == 1 && !destroyed);
    slot->hid.read_ovl.Internal = ERROR_DEVICE_NOT_CONNECTED;
    read_report(slot);
    assert(destroyed == 1 && !slot->device);

#ifdef VALVE_XINPUT
    for (int i = 0; i < XUSER_MAX_COUNT; ++i)
    {
        controllers[i].device = i + 1;
        controllers[i].device_path = i == 2 ? L"Target" : L"other";
    }
    try_remove_device(L"\\\\?\\hid#vid_28de&pid_11ff&xi_00#");
    assert(destroyed == 1);
    try_remove_device(L"target");
    assert(destroyed == 2);
    for (int i = 0; i < XUSER_MAX_COUNT; ++i)
    {
        assert(controllers[i].device == (i == 2 ? 0 : i + 1));
        assert(!controllers[i].crit);
    }
#endif
    return 0;
}
