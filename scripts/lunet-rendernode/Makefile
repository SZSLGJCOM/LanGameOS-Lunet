# Offline build of the render-node preload and its ioctl test.
# Do not run this inside the Mesa product tree. Prefer /tmp.
CC ?= gcc
CFLAGS ?= -O2 -fPIC -Wall -Wextra -D_GNU_SOURCE
# drm.h lives in /usr/include/libdrm on Debian-like trees.
LIBDRM_CFLAGS ?= $(shell pkg-config --cflags libdrm 2>/dev/null || echo -I/usr/include/libdrm)
CFLAGS += $(LIBDRM_CFLAGS)
LDFLAGS_SHIM ?= -shared -ldl
LDFLAGS_TEST ?= -ldrm

.PHONY: all clean test
all: liblunet-rendernode.so test_rendernode

liblunet-rendernode.so: liblunet-rendernode.c
	$(CC) $(CFLAGS) -o $@ $< $(LDFLAGS_SHIM)

test_rendernode: test_rendernode.c
	$(CC) $(CFLAGS) -o $@ $< $(LDFLAGS_TEST)

clean:
	rm -f liblunet-rendernode.so test_rendernode

# NODE is a dummy regular file used as LUNET_RENDERNODE_PATH.
test: all
	@test -n "$(NODE)" || (echo "NODE= path required" >&2; exit 2)
	LD_PRELOAD=$(CURDIR)/liblunet-rendernode.so LUNET_RENDERNODE_PATH=$(NODE) ./test_rendernode
