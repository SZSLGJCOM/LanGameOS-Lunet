# Lunet ARM64 移动组件

本配方独立构建 Wine 所用的 FEX 翻译模块、DXVK 和 VKD3D-Proton。上级通用 Wine 和 DXVK 配方仍可单独使用。构建不会安装到设备、写入游戏前缀或清空已有缓存。

## Steam 已安装运行库

新构建的 DXVK 与独立 Wine 配方都应用 [SM3 修正](../patches/dxvk-sm3.patch)。`texkill` 用目的操作数编码读取寄存器。常量分析要计入这次读取，转换器要保留已经解析的分量选择。不能将目的写掩码再解释为源分量选择。可在 Linux 的已打补丁源码上执行 `python3 -B mobile/test-dxvk-sm3.py "$src/dxvk"`，需 Meson、Ninja 和 C++ 编译器。安装 `spirv-val` 时还会验证生成的 SPIR-V。

已安装的 Proton Mobile 11.0-3.1 至 11.0-3.3 以及继续从同一签名目录新装的用户，通过 APK 获取修正。完成下节的 Mobile 构建后，在上级目录运行以下命令。`RUNTIME` 是传给 Android 打包脚本的 `GuestRuntimeLibraryDir`，输出子目录须不存在。

```bash
LLVM_READOBJ="$WORK/tools/llvm-mingw/bin/llvm-readobj" \
  python3 -B mobile/export-d3d9.py "$WORK/mobile" "$RUNTIME/mobile-d3d9"
```

导出器校验构建清单和[应用固定的两个摘要](../../../../../crates/lunet-core/src/steam_proton/mobile-d3d9.json)，并整理许可材料。Steam 使用 ARM64X 和 x32 版本。启动会话前应用核对两份文件，在客体中将它们映射到 Mobile 的 `files/lib/wine/dxvk/{aarch64-windows,i386-windows}/d3d9.dll`。Proton 按原有流程在前缀锁内复制 DLL。应用不会改写工具安装目录、游戏启动项或其他兼容工具。未来工具版本直接使用自身构建的 DLL。核对实物时设置 `LUNET_MOBILE_D3D9` 为导出的目录，运行 `cargo test --locked -p lunet-core --lib mobile_d3d9_maps_real -- --ignored`。

## 构建

使用 x86_64 Linux 和 Linux 文件系统上的全新工作目录。主机沿用[上级依赖](../README.md)，另需 Python 3.11 及以上、CMake 3.28、支持 C++20 的 G++、GNU binutils 的 readelf 和 zstd。交叉编译器、Meson、Ninja、glslang 及 AArch64 glibc sysroot 均由上级锁定。以下命令从 `apps/lunet/tools/x86-runtime-build` 运行。

```bash
export WORK="$(mktemp -d "$HOME/lunet-components.XXXXXXXX")"
export JOBS=6
bash build.sh fetch
bash build.sh tools
bash build.sh sysroot
bash mobile/build.sh all

export LLVM_READOBJ="$WORK/tools/llvm-mingw/bin/llvm-readobj"
python3 -B mobile/verify.py "$WORK/mobile"
python3 -B mobile/test-verify.py "$WORK/mobile"
```

已有相同工具链和 sysroot 时，设置 `WORK` 后可直接运行 `bash mobile/build.sh all`。上级 `fetch` 会检出 DXVK，首次执行宜用独立下载目录。移动配方从 `DL_DIR`（默认 `$WORK/dl`）复用上级 DXVK 对象，按固定提交获取其余 Git 对象。也可将 `FEX_SRC`、`DXVK_SRC`、`VKD3D_SRC` 指向已有的本地 Git 仓库，仓库及相应子模块必须包含锁定对象。脚本只用提交中的内容，在私有目录导出、打补丁和构建。FEX 只取这两个 Windows 目标所需的六个子模块。

启用可选的 AArch64 执行检查时，首次构建使用 `QEMU_AARCH64=qemu-aarch64-static bash mobile/build.sh all`。检查通过目标 sysroot 加载两份刚编出的 UnixLib，实调 `GetPID` 和 `MapFile`，验证结果、内存映射及文件描述符所有权。已有 `$WORK/mobile` 时只复核现有产物。更换配方或重新构建时使用新工作目录。日志首行给出保留的临时目录，可用于检查源码和编译日志。

## 组件与 ABI

所有内容都在 `$WORK/mobile` 下。`stage/` 提供独立 Proton 工具所需的全部 28 个文件。`archives/` 提供三个保持原安装契约的独立组件。归档内路径相对下表对应组件的 `stage/` 子目录。

| 源码与改动 | 独立组件布局 | 独立 Proton 工具还可用 |
| --- | --- | --- |
| [FEX-2611.1](https://github.com/FEX-Emu/FEX/tree/4f9c1f1e36443d22d7655477e34f51b95b685bf1) / [fex.patch](fex.patch) | `fexDll` 下 `aarch64-windows/lib{arm64ec,wow64}fex.dll` 和 `aarch64-unix/lib{arm64ec,wow64}fex.so` | 同一套 PE 和 ELF |
| [DXVK v3.1.1](https://github.com/doitsujin/dxvk/tree/b1a1c99ab52b687cf950d62c88bc2fa316b41663) / [dxvk.patch](dxvk.patch) | `dxvk` 下 `{arm64ec,x32,x64}/{d3d9,d3d10core,d3d11,dxgi}.dll` | `arm64x/` 的四份 DLL 和 `{arm64x,x32}/d3d8.dll` |
| [VKD3D-Proton v3.1](https://github.com/HansKristian-Work/vkd3d-proton/tree/4522cc1a8b1347f1ab1b0f7b14a23ed9444d95d1) / [vkd3d.patch](vkd3d.patch) | `vkd3d` 下 `{arm64x,x86,x64}/{d3d12,d3d12core}.dll` | 同一套 DLL |

FEX 的组件槽位为 `fexDll`，暂存目录为 `stage/fex`。两个 PE 分别为 ARM64EC 和 ARM64，必须保留 Wine builtin 标记和同名 UnixLib。ELF 使用 glibc，LOAD 段对齐至少 16 KiB。DXVK 和 VKD3D 的 ARM64X 均用 `-march=armv8.2-a -marm64x` 构建。验证时借助 LLVM 检查两份 PE 视图和各自导出，单看磁盘 PE 机器号无法区分 AMD64 与 ARM64EC 或 ARM64 与 ARM64X。

直接运行 Wine 时，[Rust 会话配置](../../../../../crates/lunet-components/src/fex_config.rs)生成 FEX 的 `Config.json`。通过 [Lunet Proton Mobile](../README.md#缓存与内存) 启动时，Valve 使用工具内的配置文件和逐游戏设置。两种启动方式都默认关闭磁盘缓存。关闭匿名代码缓存只影响写入范围，仍需单独验证后台写线程与 Wine 的 `fork()` 交互。

`manifest.json` 记录三个源提交、构建输入摘要、全部暂存文件、许可证材料和归档的长度与 SHA-256。`verify.py` 还逐字节比对解压后的 tar 和按契约从暂存文件生成的 tar，不解包到用户目录。此清单用于检查构建一致性，不能代替分发目录签名。`notices/` 收集源树、所用子模块和 LLVM-MinGW 的许可材料。FEX 顶层为 MIT、DXVK 为 zlib、VKD3D-Proton 为 LGPL-2.1-or-later。对外分发前仍需逐项审阅相关许可，准备对应源码、改动及构建说明。

## 补丁依据和验证边界

参考 [DroidDeck 0.9.0](https://github.com/Droid-Deck/DroidDeck/releases/tag/0.9.0) 和 [DroidDeck-Proton 11-19.9](https://github.com/Droid-Deck/DroidDeck-Proton/tree/DroidDeck-Proton-11-19.9/patches) 的问题记录，针对上述锁定版本实现以下改动。不会从 DroidDeck 下载运行时或覆盖游戏配置。

- FEX 参考 [Dmage22 的 0039 和 virtudude 的 0056](https://github.com/Droid-Deck/DroidDeck-Proton/tree/DroidDeck-Proton-11-19.9/patches/fex) 及 [PR 98](https://github.com/Droid-Deck/DroidDeck-Proton/pull/98)。磁盘缓存仅复制实际解码区间，从同一份快照计算摘要再发布。默认关闭匿名代码缓存，仍允许通过 `FEX_DISKCACHEANONCACHING` 覆盖。两个前端均跳过零字节读取引发的无效刷新，保留已有的成对加锁与解锁。
- DXVK 参考 [0002、0014、0018](https://github.com/Droid-Deck/DroidDeck-Proton/tree/DroidDeck-Proton-11-19.9/patches/dxvk)（GloriousEggroll、The412Banner、StevenMX 等）。窗口暂时无可用缓冲时保留交换链并返回 `VK_NOT_READY`。无 present fence 时按重新拿到的图像复用呈现信号量。8 位和 16 位存储缓冲访问改为根据实际支持启用，构建还检查内置 SPIR-V 的能力声明。不修改设备身份和 D3D 功能等级。
- VKD3D-Proton 参考 [GloriousEggroll 的 0001](https://github.com/Droid-Deck/DroidDeck-Proton/blob/DroidDeck-Proton-11-19.9/patches/vkd3d-proton/0001-bound-present-waits-during-swapchain-drain.patch)。正常呈现继续等待，两个 KHR 接口每次给驱动 100 ms 等待预算。超时时在队列锁下检查是否正在清空或退出，调用 Vulkan 时不持有该锁。驱动不遵守超时约定时无法保证退出时长。

构建先用 `test-runtime.py` 提取补丁后的真实函数，配合不可读内存页、受控 Vulkan 返回值和 pthread 测试缓存、读通知、呈现和退出路径。`test-verify.py` 在副本中验证会拒绝多余文件、链接、缺少声明、错误架构、错误归档和过时输入。主机测试、QEMU 和静态检查都无法证明具体设备、驱动或游戏兼容。端到端仍需验证 ARM64EC 与 WoW64 启动、D3D9 至 D3D12 画面、运行中缩放与切后台恢复、反复退出和重新进入。
