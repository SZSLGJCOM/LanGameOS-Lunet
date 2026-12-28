AARCH64_CC ?= aarch64-linux-gnu-gcc
CFLAGS := -O2 -Wall -Wextra -nostdlib -nostartfiles -ffreestanding -fPIE -fvisibility=hidden \
	-fno-stack-protector -fno-asynchronous-unwind-tables -fno-unwind-tables \
	-fno-jump-tables -fno-builtin
LDFLAGS := -static-pie -Wl,--no-dynamic-linker,-e,_start,--build-id=none,-z,noexecstack

.PHONY: all clean check
all: liblunet-native-exec.so

liblunet-native-exec.so: lunet-native-exec.c
	$(AARCH64_CC) $(CFLAGS) $(LDFLAGS) -o $@ $<
	aarch64-linux-gnu-strip --strip-unneeded $@

check: liblunet-native-exec.so
	@aarch64-linux-gnu-readelf -l liblunet-native-exec.so | grep -q INTERP && { echo "ERROR: PT_INTERP found"; exit 1; } || true
	@aarch64-linux-gnu-readelf -d liblunet-native-exec.so | grep -q NEEDED && { echo "ERROR: DT_NEEDED found"; exit 1; } || true
	@aarch64-linux-gnu-readelf -r liblunet-native-exec.so | grep -q R_AARCH64 && { echo "ERROR: dynamic relocs found"; exit 1; } || true
	@echo "OK: freestanding zero-reloc AArch64 PIE liblunet-native-exec.so"

clean:
	rm -f liblunet-native-exec.so
