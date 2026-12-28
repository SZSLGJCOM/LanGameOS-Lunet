CC      ?= cc
AARCH64 ?= aarch64-linux-gnu-gcc
CFLAGS  := -O2 -Wall -Wextra -std=gnu11 -fPIC -pthread

.PHONY: all host aarch64 test clean

all: aarch64

host: liblunet-egl-hexp-host.so

aarch64: liblunet-egl-hexp.so

liblunet-egl-hexp-host.so: liblunet-egl-hexp.c
	$(CC) $(CFLAGS) -shared -o $@ $< -ldl

liblunet-egl-hexp.so: liblunet-egl-hexp.c
	$(AARCH64) $(CFLAGS) -shared -Wl,-soname,liblunet-egl-hexp.so -o $@ $< -ldl

libmock-egl.so: mock_egl.c
	$(CC) $(CFLAGS) -shared -o $@ $<

test_egl_hexp: test_egl_hexp.c liblunet-egl-hexp-host.so libmock-egl.so
	$(CC) -O2 -Wall -Wextra -std=gnu11 -o $@ test_egl_hexp.c -ldl

test: test_egl_hexp
	./test_egl_hexp

clean:
	rm -f liblunet-egl-hexp.so liblunet-egl-hexp-host.so libmock-egl.so test_egl_hexp
