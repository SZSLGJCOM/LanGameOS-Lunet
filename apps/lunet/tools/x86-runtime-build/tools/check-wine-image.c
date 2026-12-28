/* Real Linux seals, concurrent loaders, cross-process COW and mapping failure paths.
 * The server object doubles only supply Wine's lifetime and device interfaces. */
#define _GNU_SOURCE
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>
#include "wine/list.h"

typedef int BOOL, NTSTATUS;
typedef uintptr_t ULONG_PTR, UINT_PTR;
typedef struct {
    uint32_t VirtualAddress, SizeOfRawData, PointerToRawData, Characteristics;
    struct { uint32_t VirtualSize; } Misc;
} IMAGE_SECTION_HEADER;
#define TRUE 1
#define FALSE 0
#define STATUS_SUCCESS 0
#define STATUS_NO_MEMORY -1
#define IMAGE_FILE_DLL 0x2000
#define IMAGE_FLAGS_ImageMappedFlat 1
#define IMAGE_SCN_MEM_DISCARDABLE 0x02000000
#define IMAGE_SCN_MEM_SHARED 0x10000000
#define IMAGE_SCN_MEM_EXECUTE 0x20000000
#define IMAGE_SCN_MEM_READ 0x40000000
#define IMAGE_SCN_MEM_WRITE 0x80000000
#define FILE_GENERIC_READ 1
#define FILE_GENERIC_WRITE 2
#define ARRAY_SIZE(a) (sizeof(a) / sizeof((a)[0]))
#define min(a,b) ((a) < (b) ? (a) : (b))
#define MiB (1024 * 1024)
#define KiB 1024

struct object;
struct fd { int removable; };
struct file { int fd; };
struct shared_map {
    struct fd *fd;
    struct file *file;
    size_t image_budget;
    struct list entry;
};
struct mapping {
    struct { unsigned int image_charact, image_flags, file_size, map_size; } image;
    struct fd *fd;
    struct shared_map *shared;
};

static struct list shared_map_list = LIST_INIT(shared_map_list);
static size_t lunet_image_reserved, host_page_size, host_page_mask;
#define get_page_size() host_page_size
#define is_same_file_fd(a,b) ((a) == (b))
#define is_fd_removable(f) ((f)->removable)
#define grab_object(p) (p)
#define alloc_object(ops) calloc(1, sizeof(struct shared_map))
#define release_object(p) _Generic((p), struct file *: drop_file, struct fd *: drop_fd)(p)
static void drop_fd(struct fd *f) {}
static void drop_file(struct file *f) { assert(!close(f->fd)); free(f); }

static struct file *create_file_for_fd(int fd, int access, int sharing)
{
    struct file *file = malloc(sizeof(*file));
    assert(file && access == (FILE_GENERIC_READ | FILE_GENERIC_WRITE));
    file->fd = fd;
    return file;
}

#include "store.inc"

static void drop(struct shared_map *shared)
{
    shared_map_destroy((struct object *)shared);
    free(shared);
}

static void test_budget(void)
{
    struct fd files[7] = {{0}};
    struct mapping image = {{IMAGE_FILE_DLL, 0, 40 * MiB, 48 * MiB}, files};
    struct shared_map *stores[6];

    setenv("WINE_IMAGE_MMAP", "1", 1);
    lunet_offer_image_store(&image);
    assert(!image.shared);
    unsetenv("WINE_IMAGE_MMAP");
    setenv("WINE_LUNET_SHARE_IMAGES", "0", 1);
    lunet_offer_image_store(&image);
    assert(!image.shared);
    unsetenv("WINE_LUNET_SHARE_IMAGES");
    files->removable = 1;
    lunet_offer_image_store(&image);
    assert(!image.shared);
    files->removable = 0;
    image.image.file_size = 8 * MiB - 1;
    lunet_offer_image_store(&image);
    assert(!image.shared);
    image.image.file_size = 40 * MiB;

    for (int i = 0; i < 6; ++i)
    {
        image.fd = files + i;
        image.shared = NULL;
        lunet_offer_image_store(&image);
        assert(image.shared && image.shared->image_budget == 32 * MiB);
        assert(!get_shared_file(image.fd, 0));
        stores[i] = image.shared;
    }
    image.fd = files + 6;
    image.shared = NULL;
    lunet_offer_image_store(&image);
    assert(!image.shared);
    image.fd = files;
    lunet_offer_image_store(&image);
    assert(image.shared == stores[0]);
    for (int i = 0; i < 6; ++i) drop(stores[i]);
    assert(!lunet_image_reserved && list_empty(&shared_map_list));
}

static int deny_exec, fail_fixed, fail_restore, fail_write;
static size_t mapped;
static int protect(void *addr, size_t size, int prot)
{
    return deny_exec ? -1 : mprotect(addr, size, prot);
}

static void *map(void *addr, size_t len, int prot, int flags, int fd, off_t offset)
{
    void *result;
    if (flags & MAP_FIXED)
    {
        assert(!((uintptr_t)addr & host_page_mask) && !(len & host_page_mask));
        if (fd >= 0 && fail_fixed)
        {
            assert(!munmap(addr, len)); /* Model MAP_FIXED losing the previous pages. */
            return MAP_FAILED;
        }
        if (fd < 0 && fail_restore) return MAP_FAILED;
    }
    result = mmap(addr, len, prot, flags, fd, offset);
    if ((flags & MAP_FIXED) && fd >= 0 && result != MAP_FAILED) mapped += len;
    return result;
}

static void child_load(int fd, char *base, IMAGE_SECTION_HEADER *sections, size_t expected);
static struct {
    char *base;
    IMAGE_SECTION_HEADER *sections;
    size_t expected;
} peer;

static ssize_t write_pages(int fd, const void *src, size_t len, off_t offset)
{
    /* Let a second process finish between this loader's first two writes. */
    if (peer.base && offset > 0)
    {
        char *base = peer.base;
        peer.base = NULL;
        child_load(fd, base, peer.sections, peer.expected);
    }
    if (fail_write) { errno = ENOSPC; return -1; }
    return pwrite(fd, src, min(len, 32768), offset); /* force short writes */
}

#define TRACE_(channel) discard_trace
#define discard_trace(...) ((void)0)
#define mmap map
#define pwrite write_pages
#define mprotect protect
#include "image.inc"
#undef mmap
#undef pwrite
#undef mprotect

enum { bytes = 512 * KiB };
static char original[bytes];

static void load(int fd, char *base, const IMAGE_SECTION_HEADER *sections, unsigned int count,
                 size_t expected)
{
    mapped = 0;
    assert(lunet_share_image(fd, base, bytes, sections, count) == STATUS_SUCCESS);
    assert(mapped == expected);
}

static void child_load(int fd, char *base, IMAGE_SECTION_HEADER *sections, size_t expected)
{
    pid_t child = fork();
    int status;
    assert(child >= 0);
    if (!child)
    {
        assert(anon_mmap_fixed(base, bytes, PROT_READ | PROT_WRITE, 0) == base);
        memcpy(base, original, bytes);
        load(fd, base, sections, 3, expected);
        assert(!memcmp(base, original, bytes));
        _exit(0);
    }
    assert(waitpid(child, &status, 0) == child);
    assert(WIFEXITED(status) && WEXITSTATUS(status) == 0);
}

static void test_pages(size_t page)
{
    IMAGE_SECTION_HEADER sections[] = {
        {4 * KiB, 240 * KiB, 512, IMAGE_SCN_MEM_READ},
        {256 * KiB, 64 * KiB, 256 * KiB, IMAGE_SCN_MEM_READ | IMAGE_SCN_MEM_WRITE},
        {320 * KiB, 192 * KiB, 320 * KiB, IMAGE_SCN_MEM_READ, {128 * KiB}},
    };
    struct fd file = {0};
    struct mapping image = {{IMAGE_FILE_DLL, 0, 8 * MiB, bytes}, &file};
    char *raw, *base;
    size_t expected;
    int fd;

    host_page_mask = (host_page_size = page) - 1;
    expected = ((244 * KiB) & ~host_page_mask) - page + 128 * KiB;
    lunet_offer_image_store(&image);
    assert(image.shared);
    fd = image.shared->file->fd;
    raw = mmap(NULL, bytes + page, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    assert(raw != MAP_FAILED);
    base = (char *)(((uintptr_t)raw + host_page_mask) & ~host_page_mask);
    memcpy(base, original, bytes);

    setenv("WINE_LUNET_SHARE_IMAGES", "0", 1);
    load(fd, base, sections, 3, 0);
    unsetenv("WINE_LUNET_SHARE_IMAGES");
    load(fd, base, sections, 97, 0);
    sections[1].Characteristics |= IMAGE_SCN_MEM_SHARED;
    load(fd, base, sections, 3, 0);
    sections[1].Characteristics &= ~IMAGE_SCN_MEM_SHARED;
    sections[2].VirtualAddress = 4 * KiB;
    load(fd, base, sections, 3, 0);
    sections[2].VirtualAddress = UINT32_MAX;
    load(fd, base, sections, 3, 0);
    sections[2].VirtualAddress = 320 * KiB;
    /* An Android host can reject executable mappings of relocated code
     * while still allowing ordinary read-only data pages to be shared. */
    deny_exec = 1;
    sections[0].Characteristics |= IMAGE_SCN_MEM_EXECUTE;
    sections[2].Characteristics |= IMAGE_SCN_MEM_EXECUTE;
    load(fd, base, sections, 3, 0);
    assert(!(fcntl(fd, F_GET_SEALS) & F_SEAL_WRITE));
    sections[2].Characteristics &= ~IMAGE_SCN_MEM_EXECUTE;
    load(fd, base, sections, 3, 128 * KiB);
    child_load(fd, base, sections, 128 * KiB);
    assert(!memcmp(base, original, bytes));
    deny_exec = 0;
    drop(image.shared);
    image.shared = NULL;
    lunet_offer_image_store(&image);
    assert(image.shared);
    fd = image.shared->file->fd;
    fail_write = 1;
    load(fd, base, sections, 3, 0);
    fail_write = 0;
    assert(!(fcntl(fd, F_GET_SEALS) & F_SEAL_WRITE));
    assert(!memcmp(base, original, bytes));

    peer.base = base;
    peer.sections = sections;
    peer.expected = expected;
    load(fd, base, sections, 3, expected);
    assert(!peer.base);
    assert(!memcmp(base, original, bytes));
    assert(fcntl(fd, F_GET_SEALS) & F_SEAL_WRITE);
    assert(pwrite(fd, "x", 1, 0) == -1 && errno == EPERM);
    assert(ftruncate(fd, bytes - 1) == -1 && errno == EPERM);
    base[page] ^= 0x55;
    child_load(fd, base, sections, expected);
    /* A newer source may differ in just one span. Never replace those bytes. */
    load(fd, base, sections, 3, 128 * KiB);
    assert(base[page] != original[page]);
    base[page] = original[page];
    fail_fixed = 1;
    load(fd, base, sections, 3, 0);
    assert(!memcmp(base, original, bytes));
    fail_restore = 1;
    assert(lunet_share_image(fd, base, bytes, sections, 3) == STATUS_NO_MEMORY);
    fail_restore = fail_fixed = 0;
    assert(!munmap(raw, bytes + page));
    drop(image.shared);
}

int main(void)
{
    host_page_size = sysconf(_SC_PAGESIZE);
    test_budget();
    for (size_t i = 0; i < bytes; ++i) original[i] = (i * 7 + i / 4096) & 0xff;
    for (size_t page = host_page_size; page <= 64 * KiB; page *= 4) test_pages(page);
    return 0;
}
