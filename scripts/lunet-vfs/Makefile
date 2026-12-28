CC ?= gcc
AARCH64_CC ?= aarch64-linux-gnu-gcc
CFLAGS := -O2 -Wall -Wextra -Wno-nonnull-compare -std=gnu11 -fPIC -pthread
LDFLAGS := -shared -ldl -pthread
SRCS := liblunet-vfs.c sysvipc.c dns_vfs.c interfaces.c
HDRS := vfs_internal.h

.PHONY: all host aarch64 test clean

all: aarch64

host: liblunet-vfs-host.so liblunet-interfaces-host.so

liblunet-vfs-host.so: $(SRCS) $(HDRS)
	$(CC) $(CFLAGS) $(LDFLAGS) -o $@ $(SRCS)

liblunet-interfaces-host.so: interfaces.c
	$(CC) $(CFLAGS) -DLUNET_INTERFACES_STANDALONE -Wl,-z,defs -o $@ $< $(LDFLAGS)

aarch64: liblunet-vfs.so liblunet-interfaces.so

liblunet-vfs.so: $(SRCS) $(HDRS)
	$(AARCH64_CC) $(CFLAGS) $(LDFLAGS) -Wl,-soname,liblunet-vfs.so -o $@ $(SRCS)

liblunet-interfaces.so: interfaces.c
	$(AARCH64_CC) $(CFLAGS) -DLUNET_INTERFACES_STANDALONE -Wl,-z,defs,-soname,$@ -o $@ $< $(LDFLAGS)

test_vfs: test_vfs.c
	$(CC) -O2 -Wall -Wextra -std=gnu11 -pthread -o $@ test_vfs.c -lrt -ldl

test: host test_vfs
	@set -e; \
	TMP=$$(mktemp -d); \
	trap 'rm -rf "$$TMP"' EXIT; \
	mkdir -p "$$TMP/rootfs/etc" "$$TMP/runtime/shm" "$$TMP/override" "$$TMP/data_app/~~b64==/pkg-pad==/lib"; \
	printf 'hello-rootfs\n' > "$$TMP/rootfs/etc/lunet-test.txt"; \
	printf '127.0.0.1 localhost\n10.20.30.40 vfs-hosts-only.test vfs-alias.test\n' > "$$TMP/rootfs/etc/hosts"; \
	printf 'nameserver 127.0.0.1\n' > "$$TMP/rootfs/etc/resolv.conf"; \
	printf 'root:x:0:0:root:/root:/bin/bash\nlunetuser:x:1337:1337:Lunet Guest:/home/lunetuser:/bin/sh\n' > "$$TMP/rootfs/etc/passwd"; \
	printf 'root:x:0:\nlunetgrp:x:2468:lunetuser,gamer,guest\n' > "$$TMP/rootfs/etc/group"; \
	{ i=0; while [ $$i -lt 900 ]; do printf '# padding services line %04d 0123456789abcdef0123456789abcdef\n' $$i; i=$$((i+1)); done; \
	  printf 'lunet-high-svc 42424/tcp lunet-high-alias\nlunet-high-udp 42425/udp\n'; } > "$$TMP/rootfs/etc/services"; \
	ln -s /etc/lunet-test.txt "$$TMP/rootfs/etc/link-abs"; \
	printf 'from-runtime\n' > "$$TMP/runtime/marker.txt"; \
	printf 'from-override\n' > "$$TMP/override/marker.txt"; \
	printf 'from-apk-lib\n' > "$$TMP/data_app/~~b64==/pkg-pad==/lib/libfake.so"; \
	cp liblunet-vfs-host.so "$$TMP/liblunet-vfs-host.so"; \
	for stats in 0 1; do \
		LUNET_VFS_STATS=$$stats LUNET_VFS_ROOTFS="$$TMP/rootfs" LUNET_VFS_BINDS="$$TMP/runtime=/opt/stats" \
			LD_PRELOAD="$$TMP/liblunet-vfs-host.so" \
			./test_vfs --lookup-stats 2>"$$TMP/stats-$$stats"; \
	done; \
	test ! -s "$$TMP/stats-0"; \
	grep -Eq '^lunet-vfs-stats pid=[0-9]+ paths=[1-9][0-9]* root_walks=[1-9][0-9]* bind_walks=1 readlinks=[1-9][0-9]* redirects=1 leaf_stats=4$$' "$$TMP/stats-1"; \
	echo 'PASS test_lookup_stats'; \
	LUNET_VFS_ROOTFS="$$TMP/rootfs" LUNET_VFS_DISABLE=1 LD_PRELOAD="$$TMP/liblunet-vfs-host.so" ./test_vfs --interfaces-disabled; \
	LUNET_VFS_ROOTFS= LD_PRELOAD="$$TMP/liblunet-vfs-host.so" ./test_vfs --interfaces-disabled; \
	LUNET_VFS_ROOTFS= LD_PRELOAD="./liblunet-interfaces-host.so" ./test_vfs --interfaces-only; \
	LUNET_VFS_ROOTFS="$$TMP/rootfs" LUNET_VFS_SELF_EXE=/opt/steam/linuxarm64/steam-launch-wrapper \
	LD_PRELOAD="$$TMP/liblunet-vfs-host.so" ./test_vfs --steam-wrapper; \
	for args in '3478050 1 4:6,7,0,1 2:6,7 1' '3478050 1 3:4,5,6 3:4,5,6 1' \
	            '4148240 1 4:6,7,0,1 4:6,7,0,1 1' '4148240 0 4:6,7,0,1 4:6,7,0,1 0' \
	            '1384160 1 4:6,7,0,1 4:6,7,0,1 0' '3478050 0 4:6,7,0,1 4:6,7,0,1 0'; do \
		set -- $$args; \
		SteamAppId="$$1" PROTON_USE_ARM64="$$2" WINE_CPU_TOPOLOGY="$$3" \
		LUNET_WINE_AUTO_TOPOLOGY=4:6,7,0,1 LUNET_VFS_ROOTFS="$$TMP/rootfs" \
		LD_PRELOAD="$$TMP/liblunet-vfs-host.so" ./test_vfs --proton-child "$$4" "$$5"; \
	done; \
	$(CC) $(CFLAGS) -shared -Wl,-soname,libnm.so.0 -o "$$TMP/libnm.so.0" test_libnm.c; \
	for exe in steam steamwebhelper; do \
		LUNET_VFS_ROOTFS="$$TMP/rootfs" LUNET_VFS_SELF_EXE="/opt/steam/steamrtarm64/$$exe" \
		LUNET_VFS_BINDS="$$TMP/runtime=/run/lunet" \
		LD_LIBRARY_PATH="$$TMP" LD_PRELOAD="$$TMP/liblunet-vfs-host.so" ./test_vfs --nm "$$exe"; \
	done; \
	LUNET_VFS_ROOTFS="$$TMP/rootfs" \
	LUNET_VFS_SYSVIPC=1 \
	LUNET_VFS_SELF_EXE="/usr/bin/lunet-test-app" \
	TEST_HOST_SHM="$$TMP/runtime/shm" \
	TEST_HOST_ROOTFS="$$TMP/rootfs" \
	LUNET_VFS_BINDS="$$TMP/runtime=/run/lunet;$$TMP/runtime/shm=/dev/shm;$$TMP/override=/run/lunet/override;$$TMP/data_app/~~b64==/pkg-pad==/lib/libfake.so=/usr/lib/lunet/libfake.so" \
	LD_PRELOAD="$$TMP/liblunet-vfs-host.so" \
	./test_vfs

clean:
	rm -f liblunet-vfs.so liblunet-vfs-host.so liblunet-interfaces.so liblunet-interfaces-host.so test_vfs
