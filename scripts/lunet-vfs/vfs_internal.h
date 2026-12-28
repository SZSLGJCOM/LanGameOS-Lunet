#ifndef LUNET_VFS_INTERNAL_H
#define LUNET_VFS_INTERNAL_H

#include <stdbool.h>
#include <stddef.h>
#include <stdio.h>
#include <sys/stat.h>
#include <sys/types.h>

#define LUNET_VFS_HIDDEN __attribute__((visibility("hidden")))

LUNET_VFS_HIDDEN bool lunet_vfs_is_active(void);
LUNET_VFS_HIDDEN bool lunet_vfs_is_steam(void);
LUNET_VFS_HIDDEN bool lunet_vfs_translate_guest(int dirfd, const char *path, bool follow_last,
						char *host_out, size_t out_sz);
LUNET_VFS_HIDDEN int lunet_vfs_raw_openat(int dirfd, const char *host_path, int flags, mode_t mode);
LUNET_VFS_HIDDEN FILE *lunet_vfs_raw_fopen(const char *host_path, const char *mode);
LUNET_VFS_HIDDEN int lunet_vfs_raw_unlinkat(int dirfd, const char *host_path, int flags);
LUNET_VFS_HIDDEN int lunet_vfs_raw_mkdirat(int dirfd, const char *host_path, mode_t mode);
LUNET_VFS_HIDDEN int lunet_vfs_raw_fstatat(int dirfd, const char *host_path, struct stat *st, int flags);

#endif
