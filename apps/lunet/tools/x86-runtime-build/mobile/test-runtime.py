#!/usr/bin/env python3
"""Run the patched functions themselves with constrained guest/WSI endpoints."""

from pathlib import Path
import re
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent


def function(path, symbol, indent=""):
    source = path.read_text(encoding="utf-8")
    start = source.index("\n" + indent + symbol) + 1
    end = source.index("\n" + indent + "}", start) + len(indent) + 2
    return source[start:end]


def run(temp, template, code, *flags):
    cpp = template.endswith(".cpp")
    src = temp / template
    body = (HERE / template).read_text(encoding="utf-8")
    if body.count('#include "lunet-patched.inc"') != 1:
        raise ValueError(f"missing test entry in {template}")
    src.write_text(body.replace('#include "lunet-patched.inc"', "\n".join(code)), encoding="utf-8")
    binary = src.with_suffix("")
    subprocess.run(["g++" if cpp else "gcc", "-std=c++20" if cpp else "-std=gnu11",
                    "-O2", "-Werror", "-pthread", *flags, src, "-o", binary], check=True)
    subprocess.run([binary], cwd=temp, timeout=10, check=True)
    print(f"PASS {template}", flush=True)


def fex_disk_cache(fex, work):
    core = fex / "FEXCore/Source/Interface/Core"
    header = core / "DiskCache.h"
    source = core / "DiskCache.cpp"
    files = (fex / "FEXCore/include/FEXCore/Utils/File.h").read_text(encoding="utf-8")
    types = header.read_text(encoding="utf-8")
    code = source.read_text(encoding="utf-8")
    # Compile the real FOZ reader/writer with FEX's POSIX file locks. Stop the
    # translation path at its first relocation check, before building a snapshot.
    store = function(source, "bool DiskCache::Store(", "  ")
    guards = store[store.index("{") + 1:store.index("    if (RelocationFilter")]
    # Given a matching index entry, read and validate the cached code, promote
    # it to the LRU and rebase the entry points. No ARM JIT required.
    hit = code[code.index("    CodeHitData HitData;"):code.index("    if (!CTX->CodeCache.ApplyPackedCodeRelocations(")]
    (work / "lunet-fex-hit.inc").write_text(hit, encoding="utf-8")
    init = function(source, "void DiskCache::Init(", "  ")
    opening = init[init.index("    fextl::string BasePath ="):init.index("    if (RWCacheDB && !FoundMetadata)")]
    writing = init[init.index("    WritingDiskCache ="):init.index("    ReadingDiskCache =")]
    (work / "lunet-fex-open.inc").write_text(opening + writing, encoding="utf-8")
    return [
        files[files.index("namespace FEXCore::File {"):],
        "namespace File = FEXCore::File;",
        function(header, "namespace MesaFOZ {", "  "),
        function(source, "namespace MesaFOZ {", "  "),
        types[types.index("  class IndexedDB;"):types.index("  using Index = ")],
        "using Index = std::map<uint64_t, IndexCacheHead>;",
        function(source, "struct __attribute__((packed)) IndexExtraBlobHeader {", "  ") + ";",
        function(header, "class FOZFile {", "  ") + ";",
        function(header, "class IndexedDB {", "  ") + ";",
        code[code.index("  static FileMapperFunc FileMapper"):code.index("  bool DiskCache::OpenCacheDB(")],
        function(source, "static inline void PruneStaleEntries(", "  "),
        "bool begin_store(IndexedDB* RWCacheDB, uint32_t MemoryLRUMaxSize) {",
        "  auto IsWritingDiskCache = [=] { return RWCacheDB != nullptr; };",
        "  const bool DecodedBlockInfo = true;",
        guards, "  return true;", "}",
        function(source, "static bool SnapshotGuestExtents(", "  "),
    ]


def check_shaders(build):
    # Vulkan storageBuffer{8,16}BitAccess are optional in the device patch.
    # Reject glslang output that would still require one of those features.
    count = 0
    for header in (build / "src").rglob("*.h"):
        data = header.read_text(encoding="utf-8")
        if "0x07230203" not in data:
            continue
        words = [int(value, 16) for value in re.findall(r"0x[0-9a-fA-F]{8}", data)]
        index = 5  # SPIR-V module header
        while index < len(words):
            length = words[index] >> 16
            if not length or index + length > len(words):
                raise ValueError(f"invalid SPIR-V in {header}")
            # SpvOpCapability, StorageBuffer and UniformAndStorageBuffer
            if words[index] & 0xffff == 17 and words[index + 1] in (4433, 4434, 4448, 4449):
                raise ValueError(f"narrow storage required by {header}")
            index += length
        count += 1
    if not count:
        raise ValueError("no generated DXVK shaders checked")
    print(f"PASS {count} DXVK shaders", flush=True)


def main(src):
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        fex = src / "fex"
        run(work, "test-fex.cpp", [
            *fex_disk_cache(fex, work),
            function(fex / "Source/Windows/ARM64EC/Module.cpp", "void BTCpu64NotifyReadFile("),
            function(fex / "Source/Windows/WOW64/Module.cpp", "void BTCpuNotifyReadFile("),
        ], "-I", fex / "FEXCore/include", "-I", fex / "External/xxhash")
        dxvk = src / "dxvk"
        run(work, "test-dxvk.cpp", [
            function(dxvk / "src/dxvk/dxvk_presenter.cpp", method, "  ") for method in (
                "VkSemaphore Presenter::presentSemaphore(",
                "VkResult Presenter::acquireNextImage(",
                "VkResult Presenter::presentImage(",
                "void Presenter::waitForSwapchainFence(",
                "VkResult Presenter::softError(",
            )
        ], "-I", dxvk / "include/vulkan/include")
        vkd3d = src / "vkd3d"
        run(work, "test-vkd3d.c", [
            function(vkd3d / "libs/vkd3d/swapchain.c", "static void dxgi_vk_swap_chain_" + method + "(")
            for method in ("push_present_id", "drain_waiter", "wait_for_present")
        ], "-I", vkd3d / "khronos/Vulkan-Headers/include")


if __name__ == "__main__":
    if sys.argv[1] == "--shaders":
        check_shaders(Path(sys.argv[2]))
    else:
        main(Path(sys.argv[1]))
