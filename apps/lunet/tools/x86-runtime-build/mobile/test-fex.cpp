// Minimal Windows callbacks around the actual FEX disk cache and read notifications.
#include <array>
#include <atomic>
#include <barrier>
#include <cassert>
#include <chrono>
#include <cstdint>
#include <cstring>
#include <fcntl.h>
#include <filesystem>
#include <format>
#include <list>
#include <map>
#include <memory>
#include <mutex>
#include <optional>
#include <span>
#include <string_view>
#include <sys/file.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <thread>
#include <unistd.h>
#include <utility>
#include <vector>
#include <FEXCore/Utils/EnumOperators.h>
#define XXH_INLINE_ALL
#include <xxhash.h>

using BOOL = bool;
using HANDLE = void*;
using SIZE_T = size_t;
using NTSTATUS = int;
constexpr NTSTATUS STATUS_SUCCESS = 0;

struct State {
  bool InLockedRWXRead = false;
  State* ThreadState() { return this; }
} state;
State& GetTLS() { return state; }
State& GetCPUArea() { return state; }
State* GetFrontendThreadData(State* s) { return s; }
std::string_view AppConfigName;
struct Context {
  std::mutex lock;
  std::mutex& GetCodeInvalidationMutex() { return lock; }
} context, *CTX = &context;
std::mutex ThreadCreationMutex;
struct Tracker {
  unsigned notifications = 0;
  bool BeginUntrackedWriteLocked(uint64_t, uint64_t length) { assert(length); return true; }
  void InvalidateAlignedInterval(uint64_t addr, uint64_t size, bool) {
    assert(addr && size == 8);
    notifications++;
  }
} tracker, *InvalidationTracker = &tracker;

namespace fextl {
  using namespace std;
  namespace fmt = std;
}
namespace FEXCore::Config {
  std::string GetCacheDirectory() { return "default/"; }
}
namespace FHU::Filesystem {
  void CreateDirectories(const std::string& dir) { std::filesystem::create_directories(dir); }
}
namespace FEXCore::FileUtils {
  std::vector<std::string> pruned;
  void WalkDirectory(std::string_view dir, auto visit, const void* user) {
    if (!std::filesystem::is_directory(dir)) return;
    for (const auto& item : std::filesystem::directory_iterator(dir))
      visit(item.path().filename().string(), item.is_directory(), user);
  }
  void RecursiveRemoveDirectory(const std::string& dir) { pruned.push_back(dir); }
}
uint64_t cacheLimit;
using FileMapperFunc = void* (*)(int, size_t);
#define FEX_CONFIG_OPT(name, option) uint64_t name = option
#define DISKCACHEMAXFILESIZE cacheLimit
#define DISKCACHEPRUNESTALEENTRIES 1
#define FEXCORE_PROFILE_SCOPED(name)
#define LOGMAN_THROW_A_FMT(condition, ...) assert(condition)
#define FEX_UNREACHABLE __builtin_unreachable()

#include "lunet-patched.inc"

static void check_cache_startup() {
  auto start = [](bool expectedOpen, bool expectedWriter) {
    auto BasePathOverride = [] { return std::string("cache"); };
    constexpr uint64_t MachineBucketHash = 1, ProcessBucketHash = 2;
    constexpr uint32_t MemoryLRUMaxSize = 0;
    constexpr bool MapDiskCacheFiles = false;
    bool WritingDiskCache, opened = false;
    std::unique_ptr<IndexedDB> RWCacheDB;
    auto OpenCacheDB = [&](const std::string& name, bool readonly) {
      auto db = std::make_unique<IndexedDB>();
      opened = db->Open(name, readonly);
      if (opened && !readonly) RWCacheDB = std::move(db);
    };
#include "lunet-fex-open.inc"
    assert(opened == expectedOpen && WritingDiskCache == expectedWriter);
  };
  cacheLimit = 0;
  start(false, false);
  assert(!std::filesystem::exists("cache"));
  std::filesystem::create_directories("cache/lunet-sibling");
  std::filesystem::create_directories("cache/000000000000000f");
  cacheLimit = 4096;
  start(true, true);
  assert(std::filesystem::is_regular_file("cache/0000000000000001/RWCacheDB_0000000000000002.foz"));
  auto& pruned = FEXCore::FileUtils::pruned;
  assert(pruned.size() == 1 && pruned.front().ends_with("000000000000000f"));
  pruned.clear();
  cacheLimit = 0;
  start(true, false);
  assert(pruned.empty());
  cacheLimit = 64;
  start(true, false);
}

// Stand in for the JIT's index lookup and writer queue around the real hit path.
struct HotCache {
  IndexEntry& Entry;
  std::mutex IndexLock, MemoryLRULock;
  std::list<MemoryLRUKey> MemoryLRU;
  size_t MemoryLRUCurrentSize = 0, MemoryLRUMaxSize = 4096, MemoryLRUEvictThreshold = 0;
  struct PruneMemoryLRUWorkItem { explicit PruneMemoryLRUWorkItem(HotCache*) {} };
  void QueueWork(std::unique_ptr<PruneMemoryLRUWorkItem>) { assert(false); }
  HotCache* Writer = this;
  IndexEntry* LookupLocked(uint64_t, XXH128_hash_t, uint64_t) { return &Entry; }

  std::optional<CodeHitData> hit(uint64_t GuestRIP) {
    uint64_t LookupKey = 7, LastFootprintHashed = 42;
    std::array<uint64_t, 1> GuestPages{GuestRIP};
    auto BlobRef = Entry.MemoryBlob;
    auto LRUIter = Entry.LRUEntry;
#include "lunet-fex-hit.inc"
    return HitData;
  }
};

static void check_hot_cache() {
  struct Record {
    BlobFixedHeader header{4, 4, 1, 0, 0, {11, 22}};
    uint32_t code = 0xd503201f;
    uint64_t rip = 3;
    uint32_t offset = 0;
    uint32_t guest = 0x90909090;
  } record;
  cacheLimit = 4096;
  IndexedDB db;
  assert(db.Open("hot", false));
  MesaFOZ::mesa_index_db_file_entry entry{};
  IndexExtraBlobHeader extra{record.header.GuestHash, 42, 4, 0};
  assert(db.StoreCacheBlob({}, 7, {reinterpret_cast<uint8_t*>(&record), sizeof(record)}, entry,
                           {reinterpret_cast<uint8_t*>(&extra), sizeof(extra)}));
  Index index;
  bool metadata = false;
  db.PopulateIndex(index, metadata);
  HotCache cache{index.at(7).MainEntry};
  const auto stored = sizeof(record) - sizeof(record.guest);
  cache.Writer = nullptr;
  assert(cache.hit(0x2000) && !cache.Entry.MemoryBlob);
  cache.Writer = &cache;
  const auto first = cache.hit(0x1000);
  assert(first && first->EntryPointRIPs.front() == 0x1003);
  assert(cache.MemoryLRUCurrentSize == stored && cache.Entry.MemoryBlob->size() == stored);
  assert(!memcmp(cache.Entry.MemoryBlob->data(), &record, stored));
  // Rebase from the original bytes, even when the first hit has been relocated.
  const auto second = cache.hit(0x3000);
  assert(second && second->EntryPointRIPs.front() == 0x3003);
  assert(!memcmp(second->HostCode.data(), &record.code, sizeof(record.code)));
  assert(cache.MemoryLRU.size() == 1 && cache.MemoryLRUCurrentSize == stored);
}

static void check_cache_budget() {
  // FOZ v6 uses a 16-byte file prefix, then a 40-byte key and 16-byte header.
  const std::array<uint8_t, 8> payload{1, 2, 3, 4, 5, 6, 7, 8};
  auto append = [&](IndexedDB& db) {
    MesaFOZ::mesa_index_db_file_entry entry{};
    return db.StoreCacheBlob({}, 1, payload, entry, {});
  };
  assert(!begin_store(nullptr, 0));
  cacheLimit = 0;
  IndexedDB disabled;
  assert(disabled.Open("zero", false) && !begin_store(&disabled, 0));
  assert(begin_store(&disabled, 4096) && !append(disabled));

  cacheLimit = 80;
  IndexedDB exact;
  assert(exact.Open("exact", false) && begin_store(&exact, 0));
  assert(!append(exact) && exact.Full());
  assert(std::filesystem::file_size("exact.foz") == 16);
  assert(std::filesystem::file_size("exact_idx.foz") == 16);
  assert(!begin_store(&exact, 0) && begin_store(&exact, 4096));

  cacheLimit = 81;
  IndexedDB unmapped;
  assert(unmapped.Open("plain", false) && append(unmapped));
  assert(!append(unmapped) && unmapped.Full());
  assert(std::filesystem::file_size("plain.foz") == 80);
  std::array<uint8_t, 8> readback{};
  assert(unmapped.ReadCacheBlob(72, readback) && readback == payload);
  IndexedDB reopened;
  assert(reopened.Open("plain", false) && !begin_store(&reopened, 0));

  // Both handles observe an empty file. Only one record fits, even if a
  // second writer checked the size before the first released its lock.
  IndexedDB a, b;
  assert(a.Open("shared", false) && b.Open("shared", false));
  std::barrier ready(2);
  bool storedA = false;
  std::thread writer([&] { ready.arrive_and_wait(); storedA = append(a); });
  ready.arrive_and_wait();
  bool storedB = append(b);
  writer.join();
  assert(storedA != storedB && (storedA ? b : a).Full());
  assert(std::filesystem::file_size("shared.foz") == 80);
  assert(std::filesystem::file_size("shared_idx.foz") == std::filesystem::file_size("plain_idx.foz"));

  cacheLimit = 4096;
  IndexedDB growing;
  assert(growing.Open("plain", false));
  static void* mapping;
  FileMapper = [](int fd, size_t size) {
    mapping = mmap(nullptr, size, PROT_READ, MAP_SHARED, fd, 0);
    assert(mapping != MAP_FAILED);
    return mapping;
  };
  IndexedDB reader;
  assert(reader.Open("plain", true) && !append(reader));
  readback.fill(0);
  assert(reader.ReadCacheBlob(72, readback) && readback == payload);
  assert(append(growing));
  readback.fill(0);
  assert(reader.ReadCacheBlob(136, readback) && readback == payload);
  assert(!reader.ReadCacheBlob(144, readback));
  assert(munmap(mapping, 80) == 0);
}

int main() {
  check_cache_startup();
  check_hot_cache();
  check_cache_budget();
  for (auto notify : { BTCpu64NotifyReadFile, BTCpuNotifyReadFile }) {
    tracker.notifications = 0;
    notify(nullptr, nullptr, 0, false, 0);
    notify(nullptr, nullptr, 0, true, 0);
    notify(nullptr, &state, 8, false, 0);
    notify(nullptr, &state, 8, true, -1);
    assert(tracker.notifications == 0);
    notify(nullptr, &state, 8, true, 0);
    assert(tracker.notifications == 1);
  }
  // A read can complete with no payload after a non-zero request.
  AppConfigName = "P5R.exe";
  BTCpu64NotifyReadFile(nullptr, nullptr, 0, false, 0);
  assert(!state.InLockedRWXRead);
  BTCpu64NotifyReadFile(nullptr, &state, 8, false, 0);
  assert(state.InLockedRWXRead);
  BTCpu64NotifyReadFile(nullptr, &state, 0, true, 0);
  assert(!state.InLockedRWXRead);
  std::scoped_lock unlocked(ThreadCreationMutex, context.lock);

  // A decoded block on either side of an inaccessible page. A whole-span
  // snapshot would fault, and copying any non-decoded bytes would leak 0xab.
  auto page = uint32_t(sysconf(_SC_PAGESIZE));
  auto size = 3u * page;
  auto source = static_cast<uint8_t*>(mmap(nullptr, size, PROT_READ | PROT_WRITE,
      MAP_PRIVATE | MAP_ANONYMOUS, -1, 0));
  assert(source != MAP_FAILED);
  memset(source, 0xab, size);
  assert(mprotect(source + page, page, PROT_NONE) == 0);
  std::vector<uint8_t> blob(size);
  uint32_t extents[] = {page - 1, 1, page * 2, 3, size, 0};
  assert(SnapshotGuestExtents(blob.data(), {source, size}, extents));
  for (uint32_t i = 0; i < size; ++i)
    assert(blob[i] == ((i == page - 1 || (i >= 2 * page && i < 2 * page + 3)) ? 0xab : 0));
  uint32_t bad[] = {size - 1, UINT32_MAX};
  assert(!SnapshotGuestExtents(blob.data(), {source, size}, bad));
  assert(munmap(source, size) == 0);
}
