# SPDX-License-Identifier: MIT
# Build Lunet's Zero-Copy Vendor-Vulkan Bridge (`lunet-vk-bridge`):
#   - build/liblunet-vk-bridge.so : glibc AArch64 Vulkan 1.1+ ICD (guest)
#   - build/liblunet-vk-host.so   : Android Bionic AArch64 PIE server (host)
#   - build/test_spirv_patch      : host unit test for SPIR-V Clip/Cull patcher

BUILD_DIR ?= build
GLIBC_CC  ?= aarch64-linux-gnu-gcc
HOST_CC   ?= gcc
NDK_CC    ?= aarch64-linux-android31-clang
VULKAN_INC_SRC ?= /usr/include/vulkan

CFLAGS_COMMON := -O2 -Wall -Wextra -Werror

CLIENT_OUT := $(BUILD_DIR)/liblunet-vk-bridge.so
HOST_OUT   := $(BUILD_DIR)/liblunet-vk-host.so
TEST_SPV   := $(BUILD_DIR)/test_spirv_patch
TEST_RX    := $(BUILD_DIR)/test_vk_bridge_rx
TEST_CLIENT := $(BUILD_DIR)/test_vk_bridge_client
TEST_HEXP  := $(BUILD_DIR)/test_hexp_client
TEST_STALL := $(BUILD_DIR)/test_host_stall

.PHONY: all client host test check clean

all: client host test

$(BUILD_DIR):
	mkdir -p $(BUILD_DIR)

$(BUILD_DIR)/vkinc/vulkan: | $(BUILD_DIR)
	mkdir -p $(BUILD_DIR)/vkinc
	ln -sfn $(VULKAN_INC_SRC) $(BUILD_DIR)/vkinc/vulkan

client: $(CLIENT_OUT)

$(CLIENT_OUT): vk_bridge_client.c vk_bridge_proto.h $(BUILD_DIR)/vkinc/vulkan
	$(GLIBC_CC) $(CFLAGS_COMMON) -Wno-unused-function -fPIC -shared -fvisibility=hidden \
		-I$(BUILD_DIR)/vkinc -o $@ vk_bridge_client.c -pthread

host: $(HOST_OUT)

$(HOST_OUT): vk_bridge_host.c vk_bridge_proto.h host_stall.h spirv_patch.c spirv_patch.h \
             lunet_hexp_client.c lunet_hexp_client.h lunet_acquire.h \
             bcn/bcn_decode.c bcn/bcn_decode.h bcn/bcn_spv.h | $(BUILD_DIR)
	$(NDK_CC) $(CFLAGS_COMMON) -Wno-unused-function -fPIE -pie \
		-o $@ vk_bridge_host.c spirv_patch.c lunet_hexp_client.c bcn/bcn_decode.c \
		-ldl -landroid -pthread

test: $(TEST_SPV) $(TEST_RX) $(TEST_CLIENT) $(TEST_HEXP) $(TEST_STALL)
	$(TEST_SPV)
	$(TEST_RX)
	$(TEST_CLIENT)
	$(TEST_HEXP)
	$(TEST_STALL)
	CC="$(HOST_CC)" VULKAN_INC="$(abspath $(BUILD_DIR))/vkinc" sh ./run_acquire_deadline.sh

$(TEST_SPV): spirv_patch.c spirv_patch.h test_spirv_patch.c | $(BUILD_DIR)
	$(HOST_CC) $(CFLAGS_COMMON) -o $@ spirv_patch.c test_spirv_patch.c

$(TEST_RX): test_vk_bridge_rx.c vk_bridge_proto.h | $(BUILD_DIR)
	$(HOST_CC) $(CFLAGS_COMMON) -Wno-unused-function -o $@ test_vk_bridge_rx.c -pthread

$(TEST_CLIENT): test_vk_bridge_client.c vk_bridge_client.c vk_bridge_proto.h $(BUILD_DIR)/vkinc/vulkan
	$(HOST_CC) $(CFLAGS_COMMON) -Wno-unused-function -I$(BUILD_DIR)/vkinc -o $@ test_vk_bridge_client.c -pthread -Wl,--wrap=sendmsg

$(TEST_HEXP): test_hexp_client.c lunet_hexp_client.c lunet_hexp_client.h lunet_acquire.h $(BUILD_DIR)/vkinc/vulkan
	$(HOST_CC) $(CFLAGS_COMMON) -I$(BUILD_DIR)/vkinc -o $@ test_hexp_client.c -pthread

$(TEST_STALL): test_host_stall.c host_stall.h | $(BUILD_DIR)
	$(HOST_CC) $(CFLAGS_COMMON) -o $@ test_host_stall.c

check: client test
	aarch64-linux-gnu-readelf -d $(CLIENT_OUT) | grep NEEDED

clean:
	rm -rf $(BUILD_DIR)
