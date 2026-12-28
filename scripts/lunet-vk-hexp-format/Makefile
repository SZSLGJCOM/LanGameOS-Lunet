ifeq ($(origin CC),default)
CC := aarch64-linux-gnu-gcc
endif
CFLAGS ?= -O2 -fPIC -fvisibility=hidden -Wall -Wextra
LDFLAGS ?= -shared -pthread
HOST_CC ?= cc

.PHONY: all test clean
all: liblunet-vk-hexp-format.so

liblunet-vk-hexp-format.so: liblunet-vk-hexp-format.c host_timeline.c host_timeline.h
	$(CC) $(CFLAGS) -o $@ $(filter %.c,$^) $(LDFLAGS)

test_host_timeline: test_host_timeline.c host_timeline.c host_timeline.h
	$(HOST_CC) -O2 -Wall -Wextra -pthread -o $@ $(filter %.c,$^)

test_command_pool: test_command_pool.c liblunet-vk-hexp-format.c host_timeline.c host_timeline.h
	$(HOST_CC) -O2 -Wall -Wextra -pthread -o $@ test_command_pool.c host_timeline.c

test: test_host_timeline test_command_pool
	./test_host_timeline
	./test_command_pool

clean:
	rm -f liblunet-vk-hexp-format.so test_host_timeline test_command_pool
