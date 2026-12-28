# 为 Lunet Linux 客体构建 PanVK-kbase

产物是面向 `/dev/mali0` 的 ARM64 glibc Vulkan ICD，供 Linux 客体加载。Android 进程使用独立的 bionic 驱动。这个配方只覆盖 `g615-v11-csf` 配置。

## 复现发行包

在专用的 Linux x86_64 构建环境中进入本目录。需要 root、私有挂载命名空间、Python 3.11 或更新版本、Git、curl、dpkg-deb、binutils、GNU tar、gzip、zstd 和 patchelf。复核时使用 GNU tar 1.35、zstd 1.5.5 和 patchelf 0.18.0。工作目录必须不存在。

```sh
work="$(mktemp -d)/panvk"
sudo env LUNET_BUILD_JOBS=4 bash build-release.sh - "$work"
```

将 `-` 换成已有的 `Lunet-0.0.1-Turnip-5a07217f-arm64-Sources.zip` 路径即可复用 [GitHub](https://github.com/SZSLGJCOM/LanGameOS-Lunet/releases/tag/v0.0.1) 或 [GitCode](https://gitcode.com/SZSLGJCOM/LanGameOS-Lunet/releases) 上的 0.0.1 源码附件。脚本只读取其中的原始 Mesa 快照，不应用 Turnip 补丁。

有完整缓存时可离线复现。下例的 `INPUTS` 是保留了固定 kbase 源码归档、干净交叉工具链和运行库的目录。工具链由 `build-panvk-cross.sh rootfs` 创建，必须是未挂载的专用构建系统。脚本复制后再检查版本，原目录不会被用作构建输出。

```sh
sudo env LUNET_BUILD_JOBS=4 \
  LUNET_KBASE_ARCHIVE="$INPUTS/src.tar.gz" \
  LUNET_PANVK_TOOLCHAIN="$INPUTS/rootfs" \
  LUNET_RUNTIME_DEB_DIR="$INPUTS/debs" \
  bash build-release.sh "$INPUTS/Lunet-0.0.1-Turnip-5a07217f-arm64-Sources.zip" "$work"
```

交叉编译在 chroot 中使用固定目录。Mesa 通过 `MESA_GIT_SHA1_OVERRIDE` 取得版本号，源码快照没有 Git 仓库。上游工具如显示 `mesa: MISSING`，可检查构建目录中的 `src/git_sha1.h` 是否含 `git-5a07217f03`。

| `out/` 中的文件 | SHA-256 |
| --- | --- |
| `libvulkan_panfrost.so`，去除符号后，修改 RUNPATH 前 | `b4722ca551b43f40d4580e227b18c9db6e53f3f8a0e94c4e93d5c608d94fad4b` |
| `lunet-panvk-csf-26.3.1-lunet-arm64.tar.zst` | `9291e3cff5da9ad3387212cf41c01f3999472a649921aefecb858dc5c7df35e2` |

## 固定输入与来源

- [Mesa](https://gitlab.freedesktop.org/mesa/mesa/-/tree/5a07217f034b3e50d8c7c7794f97a2df1742613b) 版本为 26.3.0-devel，提交为 `5a07217f034b3e50d8c7c7794f97a2df1742613b`。
- [panvk-kbase-android](https://github.com/zenithblue-oss/panvk-kbase-android/tree/cf70e02b918e1864cbcd746a7fefa57b96c673ce) 固定为 `cf70e02b918e1864cbcd746a7fefa57b96c673ce`。只解出构建工具脚本和所需的补丁目录。原始上游归档只供本地取材，不随发行包转发。
- [交叉工具链](build-panvk-cross.sh) 使用 Debian trixie amd64 快照 `20261026T022331Z` 和安全更新快照 `20261026T041303Z`。[运行库清单](runtime-debs.lock) 锁定 11 份 ARM64 软件包。
- [源码准备脚本](prepare_release.py) 校验两个归档、内嵌 Mesa 快照和[补丁序列](patches/series)。先应用两项 `zb` 修正，选取设备配置中 228 份补丁的 216 份和 10 个直接覆盖文件。排除 `csf-v11/055–064`、`103` 和 `229`。只有 `csf/007` 重算 hunk 行数。
- 上游 `vp_runs.cl` 与 `pan_trace_gate.h` 全程排除。历史序列中的 `0007` 针对已排除的等待路径，本版采用其余 4 份 Mesa 修正和 13 份 Host Export 补丁。7 份上游补丁中需重定位的 10 个片段按目标文件和原始行号精确匹配，由[发行修正](patches/release/0001-rebase-csf-and-jm.patch)恢复。未知失败或非预期的输入树立即终止构建。
- [Lunet 视口实现](patches/release/vp_runs.cl) 受仓库根目录 LICENSE 约束。构建前以相邻的 `tests/vp_runs.c` 运行主机测试。其余代码保留各自条款，见[原补丁通知](patches/NOTICE.txt)、[发行修正通知](patches/release/NOTICE.txt) 和配套的运行库通知、接口头及对应源码。

准备完成的 Mesa 树含 12,967 个文件和链接。按脚本中的 `tree_digest` 检查路径、可执行位、文件内容和链接目标，结果为 `b6256739e68add28493676e31ebed47d164881c5d7ddb9d9ce725f246fc9b5c5`。

## 客体加载

组件挂载在 `/opt/lunet/vulkan`。`icd.json` 引用同目录的 `libvulkan_panfrost.so`，RUNPATH 为 `$ORIGIN/lib`。保留 `lib/` 下的库、版权说明以及组件根目录中的锁文件。

- XCB 核心库与扩展保持同一版本。XCB 1.15 缺少 `xcb_present_pixmap_synced` 和 `xcb_dri3_import_syncobj_checked`，当前锁定 1.17。
- 客体需提供 libwayland-client 1.23 或更新版本以解析 `wl_display_create_queue_with_name`。Ubuntu 24.04 原版的 1.22 缺该符号。之前的 `ubuntu-base-24.04.5-lunet3` 使用 Debian `libwayland-client0 1.23.1-3`。进程已加载同名库时，组件的 RUNPATH 无法替换它。
- 在 Mali-G710 MC10（GPU ID `0xa8620004`）的既有 K50 测试中，`g610-v10-csf` 报 `VK_ERROR_INCOMPATIBLE_DRIVER`，并出现 `KBASE_IOCTL_MEM_EXEC_INIT` 权限错误。该设备继续用 `g615-v11-csf` 做验证。其他设备须按内核、驱动与 GPU 实测。

用 `GUEST_ROOT` 指定独立解压的 ARM64 glibc 客体。检查依赖 `aarch64-linux-gnu-gcc` 和 `qemu-aarch64-static`。

```sh
bash ../lunet-turnip/check-guest-icd.sh "${GUEST_ROOT:?}" \
  "$work/out/lunet-panvk-csf-26.3.1-lunet-arm64.tar.zst" panfrost
```

检查依次让组件库、客体库优先，验证动态链接与加载器接口协商。GPU 设备创建、交换链呈现、同步和持续游戏表现均需另测。

## 离线复核

```sh
bash tests/build_script_test.sh
mesa="$work/rootfs/workspace/panvk/panvk-kbase-android/work/mesa"
for test in tests/run_hexp_*_test.sh; do
  sh "$test" "$mesa" || exit 1
done
```

脚本测试覆盖卸载失败、补丁顺序、重定位片段缺失或重复、未识别的补丁失败、源码摘要与归档变化。四项 Host Export 测试直接使用发行配方准备的 Mesa 树。

历史开发入口 `build-panvk-cross.sh build` 仍使用完整补丁系列。[历史清单](spdx-audit-g615-v11-csf.tsv) 和 `tests/verify_hostexport_series.py` 针对该完整系列，含发行配方排除的输入。复核发行范围请同时检查 `prepare_release.py` 与发行附件中的实际清单。

## 历史基线的读法

开发工作区的 `bench/lunet_bench.py` 按每秒一条的 FPS 推算 `frametime_ms`，`frametime_source` 为 `fps_line`。`max` 对应最低每秒 FPS 的倒数，短时卡顿会被平滑。`first_frame_ms` 以第一条 FPS 记录估计，精度约 1 秒。缺失项为 `null`。启动前整机 CPU 平均占用超过 20% 时该次运行无效。有效运行少于两次时 `pair_valid` 为 `null`，组内平均 FPS 差异超过 10% 时为 `false`。逐帧延迟和热降频应另用设备时间戳与系统指标验证。
