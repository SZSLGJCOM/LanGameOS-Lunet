// Qt 5 creates unnamed temporary files, then links /proc/self/fd/N to save
// settings. The guest's hard-link emulation makes that a dangling symlink.
// Advertise the filesystem limitation so Qt uses named files and rename().
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <stdarg.h>
#include <sys/types.h>

int open64(const char *path, int flags, ...) {
    if ((flags & O_TMPFILE) == O_TMPFILE) {
        errno = EOPNOTSUPP;
        return -1;
    }

    int (*next)(const char *, int, ...) = dlsym(RTLD_NEXT, "open64");
    if (!next) {
        errno = ENOSYS;
        return -1;
    }
    if (!(flags & O_CREAT))
        return next(path, flags);

    va_list args;
    va_start(args, flags);
    mode_t mode = va_arg(args, mode_t);
    va_end(args);
    return next(path, flags, mode);
}
