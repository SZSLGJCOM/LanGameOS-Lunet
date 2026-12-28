# lunet-rendernode (guest ioctl preload)

`liblunet-rendernode.c` is the aarch64 glibc LD_PRELOAD that implements a
minimal DRM stub on the virtual `/dev/dri/renderD128` node (P1). It is a
separate library from `liblunet-evdev.so`. When the gate is on, the launcher
puts this library first in `LD_PRELOAD` and forwards every other path/fd to
`RTLD_NEXT` so the evdev shim keeps working.

The Rust host tree and PRoot binds live in `crates/lunet-guest-launcher/src/rendernode.rs`.
This C file is the compile-able guest side. The intended APK copy has not been
built with cargo in this increment (见提交说明「未编译」).

Offline: compile in `/tmp` or another temporary directory, not in the pool5
Mesa product tree. `make test NODE=/path/to/dummy` runs `drmGetVersion`,
`GET_CAP`, and PRIME import/export.

Driver name reported by `drmGetVersion` is `lunet`.
