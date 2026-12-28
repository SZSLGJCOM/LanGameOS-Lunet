// Run against the just-built AArch64 ELF pair with qemu-aarch64(-static).
#include "FEXUnixLib.h"
#include <cassert>
#include <cerrno>
#include <cstdio>
#include <cstring>
#include <dlfcn.h>
#include <fcntl.h>
#include <sys/mman.h>
#include <unistd.h>

int main(int argc, char** argv) {
  assert(argc == 3);
  for (int i = 1; i < argc; i++) {
    void* lib = dlopen(argv[i], RTLD_NOW | RTLD_LOCAL);
    if (!lib) {
      fprintf(stderr, "%s\n", dlerror());
      return 1;
    }
    using Entry = int32_t (*)(void*);
    auto table = static_cast<const Entry*>(dlsym(lib, "__wine_unix_call_funcs"));
    assert(table);
    FEXUnixLib_GetPID pid = {};
    assert(table[static_cast<unsigned>(FEXUnixLibFunctions::GetPID)](&pid) == 0);
    assert(pid.Result == static_cast<uint32_t>(getpid()));

    // The handler owns Wine's duplicated descriptor. Verify the mapping and
    // the descriptor lifetime with a real guest file.
    int fd = open(argv[i], O_RDONLY);
    assert(fd >= 0);
    FEXUnixLib_MapFile map = {fd, 4, nullptr};
    assert(table[static_cast<unsigned>(FEXUnixLibFunctions::MapFile)](&map) == 0);
    assert(map.Result && !memcmp(map.Result, "\177ELF", 4));
    assert(fcntl(fd, F_GETFD) == -1 && errno == EBADF);
    assert(!munmap(map.Result, map.MapSize));
    assert(!dlclose(lib));
    printf("PASS unixlib %s\n", argv[i]);
  }
}
