CC ?= gcc
AARCH64_CC ?= aarch64-linux-gnu-gcc
CFLAGS := -O2 -Wall -Wextra -std=gnu11 -fPIC -pthread
LDFLAGS := -shared -ldl -pthread

.PHONY: all host aarch64 test clean

all: aarch64

host: liblunet-ntsync-host.so

liblunet-ntsync-host.so: liblunet-ntsync.c lunet_ntsync_uapi.h
	$(CC) $(CFLAGS) $(LDFLAGS) -o $@ liblunet-ntsync.c

aarch64: liblunet-ntsync.so

liblunet-ntsync.so: liblunet-ntsync.c lunet_ntsync_uapi.h
	$(AARCH64_CC) $(CFLAGS) $(LDFLAGS) -Wl,-soname,liblunet-ntsync.so -o $@ liblunet-ntsync.c

test_ntsync: test_ntsync.c lunet_ntsync_uapi.h
	$(CC) -O2 -Wall -Wextra -std=gnu11 -pthread -o $@ test_ntsync.c

test: liblunet-ntsync-host.so test_ntsync
	LUNET_NTSYNC_FORCE_USERSPACE=1 LD_PRELOAD=./liblunet-ntsync-host.so ./test_ntsync

clean:
	rm -f liblunet-ntsync.so liblunet-ntsync-host.so test_ntsync
