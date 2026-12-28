CC ?= cc
AARCH64_CC ?= aarch64-linux-gnu-gcc
CFLAGS = -O2 -Wall -Wextra -std=gnu11 -fPIC -DPIC -pthread
LDFLAGS_SO = -shared -ldl -pthread
ALSA_INC_STAGE = .alsa-inc

.PHONY: all host aarch64 test clean

all: aarch64

$(ALSA_INC_STAGE)/alsa:
	@mkdir -p $(ALSA_INC_STAGE)
	@ln -sfn /usr/include/alsa $(ALSA_INC_STAGE)/alsa

host: libasound_module_pcm_lunet-host.so test_alsa_lunet

libasound_module_pcm_lunet-host.so: libasound_module_pcm_lunet.c
	$(CC) $(CFLAGS) $(LDFLAGS_SO) -o $@ $<

test_alsa_lunet: test_alsa_lunet.c
	$(CC) -O2 -Wall -Wextra -std=gnu11 -pthread -o $@ $< -lasound

test: host
	@mkdir -p .test-plugindir
	@cp -f libasound_module_pcm_lunet-host.so .test-plugindir/libasound_module_pcm_lunet.so
	./test_alsa_lunet "$$PWD/.test-plugindir"
	@rm -rf .test-plugindir

aarch64: $(ALSA_INC_STAGE)/alsa libasound_module_pcm_lunet.so

libasound_module_pcm_lunet.so: libasound_module_pcm_lunet.c $(ALSA_INC_STAGE)/alsa
	$(AARCH64_CC) $(CFLAGS) -isystem $(ALSA_INC_STAGE) $(LDFLAGS_SO) \
		-Wl,-soname,libasound_module_pcm_lunet.so -o $@ $<

clean:
	rm -rf libasound_module_pcm_lunet.so libasound_module_pcm_lunet-host.so test_alsa_lunet $(ALSA_INC_STAGE) .test-plugindir
