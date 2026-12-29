# Lunet 的 Windows 游戏运行组件

| 用途 | 构建入口 | 运行时依赖 |
| --- | --- | --- |
| Steam 移动版兼容工具 | `bash build.sh proton-full` | `proton-lunet-mobile-arm64` 包含重编的 Valve Wine、FEX 和图形组件。Steam 客户端提供 Proton 11.0-3 ARM64 的匹配桥接库 |
| 已有官方 Proton 的 Steam 库 | `bash build.sh proton-arm64` | `proton-lunet-arm64` 只提供与指定官方版本配套的启动器和 Wine 模块。需要 Steam 安装 Proton 11.0-3 ARM64 和 Steam Linux Runtime 4.0 ARM64 |
| 直接运行 Windows 游戏 | `bash build.sh proton-full` | `lunet-wine-mobile-arm64` 使用同一份 Wine 和 FEX。DXVK 和 VKD3D-Proton 作为单独组件安装 |
| 单独构建移动版 FEX、DXVK 和 VKD3D-Proton | [移动组件配方](mobile/README.md) | 可供独立 Steam 工具打包，也可按组件安装 |

以上目标在 x86_64 Linux 上交叉编译，面向 ARM64 glibc 客体。源码快照不附带上游源码包、预编译运行时、正式组件目录、rootfs、Steam 或游戏。发行所需的对应源码和声明见[分发说明](proton/DISTRIBUTION.md)。

## 从 Valve 源码构建 Lunet Proton Mobile

在本目录运行。使用 Linux 文件系统上的全新工作目录，路径只含英文字母、数字、下划线、连字符、斜杠和点。除下文通用工具外，准备 Python 3.12、CMake 3.28 或更高版本、支持 C++20 的 G++、GNU binutils、Perl、Autoconf、Automake、flock 和 zstd。

锁定的 x86_64 构建工具需要 glibc 2.38 或更高版本。Ubuntu 24.04 上另装 `libglib2.0-dev`、`libfreetype-dev`、`pkg-config` 和 `python3.12-venv`。GStreamer 使用构建机的 GLib 和 `glib-mkenums`，Wine 生成字体需要 FreeType。复核归档时可参考已验证的构建环境，Python 3.12.3、GLib 2.80.0、FreeType 2.13.2、zstd 1.5.5、GNU tar 1.35 和 gzip 1.12。

```bash
export WORK="$(mktemp -d "$HOME/lunet-proton.XXXXXXXX")"
export JOBS=6
bash build.sh proton-full

# 对照 Android 安装器固定的收据，检查本次产物能否随应用安装。
python3 -B proton/verify.py "$WORK/out/proton-lunet-mobile-arm64.tar.zst" \
  ../../../../crates/lunet-core/src/steam_proton/mobile-receipt.json
```

[锁定的源码](proton/sources.lock)对应 Valve Proton 11.0-3 及其 Wine、FFmpeg 和 GStreamer 提交。[构建脚本](proton/build.sh)先准备独立 sysroot 和媒体库，再用同一份 Wine 头文件构建 `steam.exe`、Wayland 和 WineBus。随后构建移动图形组件和 FEX，应用 [Valve 启动器补丁](proton/launcher.patch)，最后打包。可按顺序单独运行 `proton-sdk`、`proton-media`、`proton-wine`、`sysroot`、`bash mobile/build.sh all` 和 `proton-package`。

Wine、FEX、DXVK、VKD3D-Proton、FFmpeg 和 GStreamer 从源码构建。固定版本的 Python、ICU、字体和媒体依赖见[打包脚本](proton/package.py)及[依赖清单](proton/vendor.lock)。两个组件均不分发 Steam 客户端、Steamworks SDK 或 `lsteamclient`。Steam 游戏使用客户端安装的 Proton 11.0 (ARM64) 中的桥接库，启动器会核对版本，再在游戏前缀内创建链接。

离线构建先用 `proton-fetch` 获取并校验源码归档和 SDK 软件包。另用 `FEX_SRC`、`DXVK_SRC`、`VKD3D_SRC` 指定含[固定提交及子模块](mobile/source.py)的本地 Git 目录。媒体探针还需要将 [8 个测试软件包](proton/check-media-debs.lock)放入 `CHECK_MEDIA_DEBS_DIR`。复用独立构建的移动组件时设置 `MOBILE_PREBUILT=1` 和 `MOBILE_ROOT`，打包仍会核对其构建输入和文件。

`$WORK/out/lunet-wine-mobile-arm64` 对应本机游戏的 `.tar.zst` 和 `.lock`，使用 `proton/verify.py --wine` 校验。Steam 工具 `$WORK/out/proton-lunet-mobile-arm64` 对应三份文件。

| 后缀 | 内容和用途 |
| --- | --- |
| `.tar.zst` | 组件管理器使用的归档，入口 `lunet-proton` 位于根目录。清单使用 `slot=steamProton` 和 `abi=aarch64-linux` |
| `.tar.gz` | 包含工具目录的独立验证包，供 [设备检查](proton/check-device.py) 使用 |
| `.lock` | [校验器](proton/verify.py)从组件归档计算的收据，包括版本、组件 SHA-256、内部清单 SHA-256、文件数和展开字节数 |

单独运行 `bash build.sh proton-verify` 可离线对照同次生成的 `.lock`，上面的 `verify.py` 命令则核对 Android 实际接受的构建。开发者复核实际归档、收据和 [Android 安装逻辑](../../../../crates/lunet-core/src/steam_proton/mobile.rs) 后再更新应用固定的 [mobile-receipt.json](../../../../crates/lunet-core/src/steam_proton/mobile-receipt.json)。`current` 固定新装归档。`installedOnly` 只识别已安装且逐文件校验完整的旧版本，不能用旧包重新安装。收据与签名组件清单分别核对。构建 arm64 Debug APK 时，可将匹配的 `.tar.zst` 传给 [build.ps1](../../build.ps1) 的 `-GuestProtonMobile`，供本地验证。首次运行在客体中生成 Wine 模板，各游戏使用 Steam 分配的 `compatdata/<AppID>`。升级时保留已有存档和前缀，遇到更高版本的前缀会停止。

### 缓存与内存

- [FEX](mobile/fex.patch) 的 ARM64EC 和 WoW64 前端跳过零字节读取的无效刷新，写入缓存时只取已解码区间。每次追加都在写锁内核对实际文件长度、记录头和数据大小，包括未建立内存映射时的写入。[启动器](proton/lunet_bootstrap.py)默认关闭磁盘缓存和匿名代码缓存。Wine 启动子进程时，后台写线程与 `fork()` 的交互仍需真机验证。设置 `FEX_DISKCACHE=1` 可试用，`FEX_DISKCACHEANONCACHING=1` 单独控制匿名页。
- 需要只读复用时，显式启用磁盘缓存，并把 `FEX_DISKCACHEMAXFILESIZE` 和 `FEX_DISKCACHEMEMORYSIZE` 同时设为 `0`。已预热的条目仍可读取。只读模式不创建目录、不清理目录，也不启动写线程。磁盘达到容量上限且未设置内存缓存时，重新打开也不启动写线程。调整这两项字节预算不会切换缓存目录。手工指定的缓存路径仍由用户管理。
- Mobile 使用工具内的 `files/share/fex-emu/Config.json` 和 Valve 的逐游戏配置。启用磁盘缓存时，应用缓存目录按 Steam 游戏、工具清单和转译选项区分，FEX 再按机器和进程特性分组。显式 `FEX_APP_CONFIG` 保留原有选择。自定 `FEX_DISKCACHEPATH` 时请使用专用目录并以 `/` 结尾。FEX 清理旧条目时会移除目录中其他机器的子目录，启动器对自定路径默认关闭此清理。
- [wineserver](proton/wine.sh) 按包内实际提供的 PE 模块报告架构。当前包不含 32 位 ARM 模块，因此即使设备内核允许切换进程模式，也不发布 ARMNT 支持。x86 由 WoW64 前端单独处理。
- [Wine 的空转处理](patches/lunet-idle-yield.patch)仅在同一线程持续 4 毫秒让出 CPU 未果时短暂休眠。发生实际切换或中断等待后重置。默认 50 微秒，可用 `WINE_IDLE_YIELD_SLEEP_US=0` 关闭。[WineBus](patches/lunet-winebus-idle.patch)在没有 SDL 手柄时降低轮询频率。
- [大型 DLL 映射](patches/lunet-image-share.patch)在常规读取后尝试复用封存的内存页。文件至少 8 MiB，每个映像最多 32 MiB，单个 wineserver 最多预留 192 MiB。只共享完整宿主页。多个加载器可以并发填充，内核封存后各自与原始字节逐段核对，未封存或内容不符的页保持原样。设备拒绝可执行映射时，代码节使用原加载方式，仍可共享只读数据。可写节、页边界和分配失败的区间不参与共享。对照测试使用 `WINE_LUNET_SHARE_IMAGES=0` 关闭共享，`WINE_IMAGE_MMAP=1` 选择上游映射方式。

### 验证范围

构建会运行 [Wine 补丁测试](tools/check-wine-mobile.py)、[移动组件测试](mobile/test-runtime.py)和[启动器测试](proton/check-launcher.py)。启动器测试在临时 Steam 库中执行打包的脚本，用记录环境的程序代替 Wine。设备检查另行执行。

```bash
# 在新的 probes 目录编译检查程序，并通过 QEMU 运行 ARM64 媒体检查。
bash proton/build-probes.sh "$WORK/probes"

# 仅在选定的测试设备上运行。SERIAL 为已授权的 adb 设备序列号。
tool="$WORK/out/proton-lunet-mobile-arm64"
python3 -B proton/check-device.py --serial "$SERIAL" \
    --tool "$tool.tar.gz" --receipt "$tool.lock" --probes "$WORK/probes" \
    --wl-smoke "$WL_SMOKE"
```

主机需要 `qemu-aarch64-static`。设备需已安装允许 `run-as` 的 Lunet arm64 Debug 包和用于 Steam 的 ARM64 根文件系统。多个根目录并存时用 `--rootfs-sha` 选择。脚本在应用缓存中新建检查目录，需容纳压缩包、解压内容和 Wine 前缀。成功时删除该目录，失败时保留用于排查。脚本不会安装应用或启动玩家的 Steam。

将 `$WL_SMOKE` 指向为客体 glibc ARM64 构建的 [wl_smoke](../../../../crates/lunet-wl-compositor/examples/wl_smoke.rs)。Android APK 使用的 bionic 构建不能替代它。脚本先启动显示服务，再检查 Wine 前缀和 ARM64、x64、x86 三种 PE，最后逐像素比对 320 × 200 的窗口内容。没有显示服务时，部分驱动在加载 `dxgi.dll` 时就会等待连接。只在已经验证无显示模式的设备上省略 `--wl-smoke`，此时不做窗口检查。

再加 `--steam-bridge` 会使用设备已安装的官方 `steamclient.so` 离线检查 Steam 桥。正式验收仍需用真实游戏测量冷、热启动、帧时间、内存占用、功耗、温度和退出恢复。

## 直接启动用的 Wine 与 DXVK

```sh
export WORK="$(mktemp -d "$HOME/lunet-wine.XXXXXXXX")"
bash build.sh all
bash build.sh package-components
```

`all` 依次运行 `fetch`、`tools`、`dxvk`、`sysroot`、`wine`、`tri`、`package`。若设置 `TRI_SRC`，`tri` 会构建该目录下的 `d3d11tri.c`。Wine 11.21 构建 `arm64ec,aarch64,i386` 三种 PE 目标，Unix 侧使用 llvm-mingw 的 clang 和 Ubuntu noble arm64 sysroot。DXVK 为 x86_64、i686 和 ARM64EC 分别构建 D3D9、D3D10Core、D3D11 和 DXGI。

## 配合 Steam 已安装的官方 Proton 11 ARM64

这一路径服务已安装官方 Proton 的 Steam 库。先在 x86_64 Linux 准备本配方的 `fetch`、`tools` 和 `sysroot` 产物，另需 zstd、Perl、Autoconf、Automake 和 Python 3.10 以上版本。沿用同一个绝对路径 `WORK`。

```sh
WORK=/abs/work DL_DIR=/abs/dl JOBS=6 bash build.sh proton-arm64
python3 -B tools/check-proton-arm64.py
```

配方按 SHA-256 校验 Valve Proton 11.0-3 对应的 Wine 源码，构建启动器、wineserver、Android PE 载入补丁、Wayland 和 WineBus。WineBus 只为标有 `lunet/inputN` 的虚拟设备启用原生 evdev 读取。归档 `$WORK/out/proton-lunet-arm64.tar.gz` 仅供本地测试，未打包 Steam 客户端、官方 Proton、Steam Linux Runtime、游戏或存档。再分发前仍需单独审阅许可与对应源码。

**从 Lunet 启动。** 在应用内部的 Steam 库安装游戏并登录过一次后，直接点游戏卡片上的「启动」。推荐表 `app/src/main/res/raw/steam_compatibility.json` 包含《罪恶装备 -奋战-》（1384160）、《失落城堡 2》（2445690）和《女王的游戏：盛世天下》的媚娘篇（3478050）、女帝篇（4148240）。自动模式保留用户在 Steam 选定的兼容工具。其他游戏保持原路径，可在「游戏设置 → 启动方式」单独启用或恢复。「组件管理 → Lunet Proton 11 (ARM64)」可提前安装兼容工具。无需填写 Steam 启动参数。直启与 Steam 的本地存档目录可能不同，切换启动方式不会自动迁移存档。

首次启动时，Lunet 检查同一库的官方 `Proton 11.0 (ARM64)`（4628740）和 `Steam Linux Runtime 4.0 - Arm64`（4185400）。用户确认后，由 Steam 客户端处理缺失的下载。通常 Lunet 在这一会话内核对安装状态，两个依赖均可用后再请求启动游戏。取消下载或中途退出时，下次启动重新检测。当前工具只接受 `1795447101 proton-11.0-3-arm64`，版本变更时须重新核对 Wine 源码、ABI 和补丁。

**补齐 ARM64 运行库。** 单独请求安装 4185400 时，Steam 可能返回 `Invalid platform`。使用 Lunet Proton 的游戏缺少这个依赖时，点「打开 Steam 安装」，Lunet 会临时选择官方 Proton 11.0-3 (ARM64)，由 Steam 一并安装运行库。等下载完成后退出 Steam，再从 Lunet 启动。两个组件都就绪后，Lunet 才会切回原来的工具。期间在 Steam 中手动改过的设置优先。

**冷启动。** Lunet 只在玩家同意后，为当前游戏临时选择 Steam 的 Proton。Steam 启动这个游戏时解析并安装所需组件。首次安装后，如果官方容器在出画前立即退出，Lunet 会检查安装状态和工具归属，关闭准备会话，用原有游戏设置重新启动一次。玩家在 Steam 里改过的工具不会被自动替换。

Mobile 在会话内使用 Steam 安装的两个 lsteamclient.dll 和 lsteamclient.so。Rust 核对安装清单、版本及三个文件后，将其映射到对应的 Wine 加载目录。不会向 Mobile 归档添加 Valve 文件，也不会让官方 Proton 的其他库覆盖 Mobile 的图形或媒体栈。

PRoot 和依赖尚未就绪的会话会等待 Steam 登录、手柄提示界面和 Direct3D 探测，再检查 ARM64 运行库，减少两个 Wine 服务争用 Android 子进程配额的机会。等待运行库超过五分钟时保留 Steam 界面。若客户端未执行转发请求，可在下载完成后从 Steam 中启动。验收时分别检查客户端是否执行请求、游戏是否出画和主菜单能否响应输入。

**网络接口枚举。** Android 可能拒绝 glibc 的路由查询。Proton 11 的 `nsiproxy` 在持锁调用 `if_nameindex()` 后直接访问返回值，空指针异常会让后续 IP Helper 调用一直等待。原生模式通过 `liblunet-vfs.so` 加载接口兼容实现，PRoot 通过 `liblunet-interfaces.so` 加载同一份源码。两种模式都优先使用 glibc，只有遇到 `EACCES` 或 `EPERM` 时才通过 IPv4 套接字枚举可见接口。更新运行套件时请同时打包这两个库。

**组件集成。** 配方同时生成 `$WORK/out/proton-lunet-arm64.tar.zst`，入口直接位于归档根目录。在签名组件清单的源 spec 中加入以下条目，由已有工具计算大小、SHA-256 和签名。不要将它选作普通 Wine。

```json
{"id":"proton-lunet-arm64","version":"11.0-3","slot":"steamProton","abi":"aarch64-linux","entry":"lunet-proton","file":"proton-lunet-arm64.tar.zst"}
```

本地验证可在 arm64 Debug 构建向 `apps/lunet/build.ps1` 显式传入 `-GuestProtonArm64` 和已核对的压缩包路径。这个输入只用于未发布的本机测试。每次更新需复核 `crates/lunet-core/src/steam_proton/payload.rs` 中的 11 项文件摘要和本地包摘要。正式分发仍需完成许可与对应源码审阅。

Wayland 驱动保留被 Vulkan 客户端占满的顶层窗口。《盛世天下》两作启动时等待本轮 Steam 设备探测完成。若设备已安装上一版工具，携带本地组件的验证包会先校验两套文件，再将 `winewayland.so` 和 `lunet-proton` 仅绑定到本次访客会话。不会改写原工具目录。请一并重建 VFS、Vulkan 层和 Android 核心，核对 APK 输入。

工具安装到 `/opt/steam/compatibilitytools.d/proton-lunet-arm64`。已有目录不匹配时停止，不覆盖文件。单游戏选择在 Steam 停止时写入并保留恢复记录。已有的用户选择优先，恢复时不撤销用户后续在 Steam 里做的修改。两个官方工具、`steamapps/compatdata/<AppID>` 和原 Wine 前缀都应保留，各前缀的本地存档独立，云同步由 Steam 管理。

## Wine 11.21 公共媒体模块

`wine` 和 `wine-ntsync` 使用相同的 Wine 11.21 固定源码及媒体补丁。`wine-ntsync` 额外检查交叉 sysroot 的 Linux NTSync UAPI 并核实 Wine 的 `HAVE_LINUX_NTSYNC_H`。完整组件的 `lib/wine/aarch64-windows/` 包含两个内置媒体 DLL。`package-components` 核对补丁和已安装 DLL 的摘要，必要时从当前源码重建工作目录里的 Wine。

使用已有的 `fetch`、`tools` 和 `sysroot` 产物也可以单独构建两份 builtin ARM64X DLL。两份文件都具有 ARM64EC 入口，并保留 Wine 原有的加载优先级。

```sh
WORK=/abs/work DL_DIR=/abs/dl JOBS=8 bash build.sh wine-media
sha256sum /abs/work/out/aarch64-windows/{mfreadwrite,msvproc}.dll
```

- `mfreadwrite.dll` 应用 `patches/wine11-source-reader-dxgi.patch`。当调用方请求只读 shader 绑定，Source Reader 可直接交付生产者的完整跟踪样本。其纹理必须属于 DXGI 管理器当前设备，满足协商的 RGB 格式、大小和字节数，且已具备有效的传统共享句柄。显式禁用共享、键控同步、保护内容、专门的样本池约束及不匹配的布局使用原分配器。符合条件的普通 DXGI 面可在同设备上复制到分配器的独立纹理。其余样本使用媒体缓冲区复制，失败的复制返回对应 HRESULT。DXGI 交付路径改变时记录 `mf-video route=direct|gpu-copy|cpu-copy reason=...`。
- `msvproc.dll` 应用 `patches/wine11-arm64ec-swscale-rgb.patch`。内置 FFmpeg 的 ARM64EC NEON YUV 转 RGB 内核在输出寄存器被覆写前读取蓝通道的两组中间值。

`WORK=/abs/work DL_DIR=/abs/dl bash build.sh wine-media-check` 运行两组回归。第一组逐字节对比 32 种像素格式组合的真实 ARM64EC 和原生 AArch64 汇编输出，包括 alpha、色度平面和行填充。在 x86_64 Linux 上需要 `aarch64-linux-gnu-gcc` 和 `qemu-aarch64-static` 或 `qemu-aarch64`。第二组用主机 C 编译器执行补丁中的 Source Reader 交付函数，以可控 COM 端点验证设备、布局、共享、样本所有权、分配器和复制失败。

`wine-media-package` 将两个公共 DLL 与可信的既有媒体归档组成 APK 使用的媒体包。

```sh
WORK=/abs/work WINE_MEDIA_BASE=/abs/base/wine-media-arm64ec.tar.zst \
  OUT=/abs/dist bash build.sh wine-media-package
```

输出为 `$OUT/wine-media-arm64ec.tar.zst`，`OUT` 默认为 `$WORK/out`。命令将 `$WORK/out/aarch64-windows/{mfreadwrite,msvproc}.dll` 写入归档中的同名相对路径，替换此前同名成员，并在升级旧实验包时移除其中两份专用 DLL。其他成员保留原有内容及元数据。构建在私有临时目录进行，核对两个 DLL 和 zstd 输出后原子替换目标文件。输入与输出指向同一文件（含硬链接）会报错。

## 直接启动的组件布局

`package` 生成 `$WORK/out/w11pkg.tgz`，保留 `opt/p26/{wine11,dxvk,tri}` 的历史布局。`package-components` 在 `$WORK/out` 生成前两项独立组件。[移动组件配方](mobile/README.md)在 `$WORK/mobile/archives` 生成后两项及移动版 DXVK。具体 ABI 和入口见[组件清单](../../../../crates/lunet-components/src/manifest.rs)。

| 组件 | slot | abi | entry |
| --- | --- | --- | --- |
| `lunet-wine-11.21-arm64ec.tar.zst` | `wine` | `arm64ec-linux` | `bin/wine` |
| `lunet-dxvk-3.1.1-arm64ec.tar.zst` | `dxvk` | `win-dll-arm64ec` | `arm64ec/d3d11.dll` |
| `lunet-fex-2611.1-mobile-arm64ec.tar.zst` | `fexDll` | `win-dll-arm64ec` | `aarch64-windows/libarm64ecfex.dll` |
| `lunet-vkd3d-proton-3.1-mobile-arm64x.tar.zst` | `vkd3d` | `win-dll-arm64x` | `arm64x/d3d12.dll` |

## 固定输入

| 文件 | 内容 |
|---|---|
| `sources.lock` | Wine tarball、llvm-mingw 20261020、glslang、meson/ninja wheel 的 sha256 与 URL |
| `dxvk.pins` | DXVK 及全部子模块 commit；fetch 时逐个校验 |
| `debs.lock` | 主机工具（Debian trixie amd64）与 sysroot（Ubuntu noble arm64）.deb 的版本、sha256、URL |
| `cross/*.ini` | DXVK meson 交叉文件 |
| [proton/sources.lock](proton/sources.lock) 和 [proton/debs.lock](proton/debs.lock) | Valve 源码、媒体源码与额外的 ARM64 库 |
| [mobile/source.py](mobile/source.py) | FEX、DXVK、VKD3D-Proton 与各自的子模块和补丁 |

`tools/resolve-debs.py` 从 Packages 索引重新生成 debs.lock 行（维护用）。
`python3 tools/manifest-diff.py BASE NEW LLVM_BIN` 逐项对照两棵树。文件按字节比较，内容有差异时再检查导出符号。`identical` 表示逐字节一致，`same-size` 表示文件等长但内容不同。历史记录见 [w11pkg 重建差异](MANIFEST-DIFF.md)。

## 主机要求与原则

- x86_64 Linux 需要 bash、coreutils、curl、git、Python 3 及 venv、GNU tar、xz、patch、dpkg-deb、GCC、make、libc6-dev、libexpat1 和 libxml2。组件打包还需要 zstd。
- `.deb` 使用 `dpkg-deb -x` 解到 `$WORK`，不安装到主机系统。QEMU 只用于相关执行检查。
- 下载缓存默认为 `$WORK/dl`，可通过 `DL_DIR` 指定专用目录。归档校验 SHA-256，Git 依赖按提交固定。二进制、下载文件和 sysroot 留在仓库外。

## 可复现要点

- PE：`-Wl,--no-insert-timestamp`；DXVK `-Dbuild_id=true`。
- Wine 采用树外构建，`__FILE__` 为相对路径 `../../src/wine-11.21/...`，与 WORK 位置无关。
- 安装后对 ELF/PE 仅 `llvm-strip --strip-debug`（保留 .symtab，与基线一致）。

## lunet-wine-11.0-x86_64 组件（x86-64 Wine，经 FEX）

以下记录对应独立构建的 `wine` 槽位组件 `11.0-x86_64-imageread`。`build.sh` 不生成这一架构的 Wine。

- 源码：`wine-11.0.tar.xz`，sha256 `c07a6857933c1fc60dff5448d79f39c92481c1e9db5aa628db9d0358446e0701`。
- 补丁：本目录 `patches/wine11-lunet-image-read.patch`（sha256 `e1d43ebacb116be62952337146c2a6ebd63ef362850c49173be2304cfacd9b6d`），`patch -p1` 应用，Hunk #1 在 11.0 上偏移 365 行。
- 构建（x86_64 Ubuntu 24.04，2026-11-09 用 WSL）：`./configure --enable-win64 --prefix=$W/install && make -j$(nproc) && make install`。只有 64 位 PE，没有 i386 部分。
- 打包：`tar --sort=name --mtime='2026-01-13T00:00:00Z' --owner=0 --group=0 --numeric-owner --format=gnu -C $W/install -cf - bin include lib share | zstd -T0 -19 > lunet-wine-11.0-x86_64.tar.zst`。
- 产物：sha256 `8772f40a34c1698aa046bf5c6c7752dc767ae0edd03ff09ebc9cf676b94b1b13`，140615831 字节，2919 个条目；`lib/wine/x86_64-unix/ntdll.so` 含字符串 `WINE_IMAGE_MMAP`。清单条目：`slot` `wine`、`abi` `x86_64-linux`、`entry` `bin/wine`。
- 未做逐字节重建复核；打包未设 `SOURCE_DATE_EPOCH`，构建主机编译器版本未锁定。
