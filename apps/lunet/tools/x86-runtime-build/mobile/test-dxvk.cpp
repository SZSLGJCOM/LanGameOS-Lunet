// Minimal WSI and queue endpoints around the real acquire, present and fence code.
#define VK_NO_PROTOTYPES
#define VK_USE_64_BIT_PTR_DEFINES 0
#include <vulkan/vulkan_core.h>
#include <cassert>
#include <condition_variable>
#include <limits>
#include <mutex>
#include <optional>
#include <queue>
#include <utility>
#include <vector>

template<class T> using Rc = T*;
struct DxvkImage {};
struct DxvkLatencyTracker {};
struct PresenterSync {
  VkSemaphore acquire = 0, present = 0;
  VkFence fence = 0;
  VkBool32 fenceSignaled = VK_FALSE;
};
struct Frame {
  uint64_t frameId;
  DxvkLatencyTracker* tracker;
  VkPresentModeKHR mode;
  VkResult result;
};
struct Logger { static void err(int) {} static void info(auto) {} };
namespace str { template<class... T> int format(T...) { return 0; } }

struct Endpoint {
  struct { bool presentId2 = false; } khrPresentId2;
  bool extHdrMetadata = false;
  struct { int queueHandle = 0; } graphics;
  uint32_t acquireCalls = 0, fenceResets = 0, nextImage = 1;
  VkSemaphore presented = 0;
  VkResult result = VK_SUCCESS;
  int device() { return 0; }
  Endpoint& features() { return *this; }
  Endpoint& queues() { return *this; }
  VkResult getDeviceStatus() { return VK_SUCCESS; }
  void vkSetHdrMetadataEXT(int, int, VkSwapchainKHR*, int*) {}
  void vkSetLatencySleepModeNV(int, VkSwapchainKHR, int*) {}
  VkResult vkWaitForFences(int, int, VkFence*, VkBool32, uint64_t) { return VK_SUCCESS; }
  VkResult vkResetFences(int, int, VkFence*) { ++fenceResets; return VK_SUCCESS; }
  VkResult vkAcquireNextImageKHR(int, VkSwapchainKHR, uint64_t, VkSemaphore, VkFence, uint32_t* index) {
    ++acquireCalls;
    *index = result == VK_SUCCESS || result == VK_SUBOPTIMAL_KHR ? nextImage : UINT32_MAX;
    return result;
  }
  VkResult vkQueuePresentKHR(int, const VkPresentInfoKHR* info) {
    assert(info->waitSemaphoreCount == 1);
    presented = *info->pWaitSemaphores;
    return VK_SUCCESS;
  }
};

struct Presenter {
  Endpoint api;
  Endpoint *m_device = &api, *m_vkd = &api;
  DxvkImage pictures[2];
  std::vector<DxvkImage*> m_images{pictures, pictures + 1};
  std::vector<PresenterSync> m_semaphores{{11, 12, 13, true}, {21, 22, 23, false}};
  std::mutex m_surfaceMutex, m_frameMutex;
  std::condition_variable m_surfaceCond, m_frameCond;
  std::queue<Frame> m_frameQueue;
  std::vector<VkPresentModeKHR> m_dynamicModes;
  VkPresentModeKHR m_presentMode = VK_PRESENT_MODE_FIFO_KHR;
  std::optional<int> m_hdrMetadata, m_latencySleepMode;
  bool m_presentPending = false, m_hdrMetadataDirty = false, m_latencySleepModeDirty = false;
  bool m_latencySleepSupported = false, m_preferredSyncInterval = false, m_dirtySwapchain = false;
  bool m_hasPresentId = false, m_hasSwapchainMaintenance1 = true, m_hasIncrementalPresent = false;
  bool m_presentRepaint = false, m_hasGamescopeFenceSignalBug = false, m_hasPresentWait = false;
  uint32_t m_frameIndex = 0, m_imageIndex = 0, recreations = 0;
  VkSwapchainKHR m_swapchain = 1;
  VkResult m_acquireStatus = VK_NOT_READY;
  void updateSwapChain() {}
  VkResult recreateSwapChain() { ++recreations; m_swapchain = 2; return VK_SUCCESS; }
  VkSemaphore presentSemaphore() const;
  VkResult acquireNextImage(PresenterSync&, DxvkImage*&);
  VkResult presentImage(uint64_t, DxvkLatencyTracker* const&, uint32_t, const VkRectLayerKHR*);
  void waitForSwapchainFence(PresenterSync&);
  static VkResult softError(VkResult);
};

#include "lunet-patched.inc"

int main() {
  for (bool fresh : {false, true}) {
    for (auto transient : {VK_NOT_READY, VK_TIMEOUT}) {
      Presenter p;
      PresenterSync sync;
      DxvkImage* image = nullptr;
      if (fresh) p.m_swapchain = 0;
      p.api.result = transient;
      for (int i = 1; i <= 2; ++i) {
        assert(p.acquireNextImage(sync, image) == VK_NOT_READY);
        assert(p.api.acquireCalls == i && p.recreations == unsigned(fresh));
        assert(!p.m_presentPending && !image && !sync.present);
      }
      p.api.result = VK_SUCCESS;
      assert(p.acquireNextImage(sync, image) == VK_SUCCESS);
      assert(p.api.fenceResets == 1 && p.recreations == unsigned(fresh));
      assert(p.m_presentPending && image == p.pictures + 1 && sync.present == 12);
    }
  }
  for (bool maintenance : {false, true}) {
    Presenter p;
    p.m_hasSwapchainMaintenance1 = maintenance;
    p.m_semaphores.front().fenceSignaled = false;
    PresenterSync sync;
    DxvkImage* image = nullptr;
    assert(p.acquireNextImage(sync, image) == VK_SUCCESS);
    assert(sync.acquire == 11 && sync.present == (maintenance ? 12 : 22));
    p.api.result = VK_TIMEOUT; // next frame's background acquire
    assert(p.presentImage(1, nullptr, 0, nullptr) == VK_SUCCESS);
    assert(p.api.presented == sync.present && !p.m_presentPending);
    p.api.nextImage = 0;
    p.api.result = VK_SUCCESS;
    assert(p.acquireNextImage(sync, image) == VK_SUCCESS);
    assert(!p.recreations && sync.acquire == 21 && sync.present == (maintenance ? 22 : 12));
    assert(image == p.pictures);
  }
  for (auto failure : {VK_ERROR_OUT_OF_DATE_KHR, VK_ERROR_SURFACE_LOST_KHR, VK_ERROR_DEVICE_LOST}) {
    Presenter p;
    PresenterSync sync;
    DxvkImage* image = nullptr;
    p.api.result = failure;
    assert(p.acquireNextImage(sync, image) == (failure == VK_ERROR_DEVICE_LOST ? failure : VK_NOT_READY));
    assert(p.recreations == 1 && !image && !p.m_presentPending);
  }
}
