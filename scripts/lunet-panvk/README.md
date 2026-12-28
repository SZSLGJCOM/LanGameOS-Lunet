# 为 Lunet Linux 客体构建 PanVK-kbase

面向使用 `/dev/mali0` 的 Mali 设备。产物为 ARM64 glibc Vulkan ICD，供 Linux 客体加载。Android 进程使用独立的 bionic 驱动。组件仍在开发验证阶段，分发许可待审。

## 固定输入

| 输入 | 版本或来源 |
|---|---|
| [Mesa](https://gitlab.freedesktop.org/mesa/mesa) | `5a07217f034b3e50d8c7c7794f97a2df1742613b`，26.3.0-devel |
| [panvk-kbase-android](https://github.com/zenithblue-oss/panvk-kbase-android) | `cf70e02b918e1864cbcd746a7fefa57b96c673ce`，标签 `panvk-kbase-v26.3.1-3` |
| 设备配置 | `g615-v11-csf`，按 [补丁序列](patches/series) 先调整上游的两份补丁，再应用设备配置的 228 份补丁，最后应用 5 份 Mesa 修正与 13 份 Host Export 补丁 |
| 交叉工具链 | Debian trixie amd64，Debian 快照 `20261026T022331Z`、安全更新快照 `20261026T041303Z`。版本与输入摘要见 [构建脚本](build-panvk-cross.sh) |
| 运行库 | [runtime-debs.lock](runtime-debs.lock) 记录 11 个 ARM64 包的版本、下载路径和摘要 |

补丁序号用于确定应用顺序和追踪来源。[补丁说明](patches/README.md) 给出适用源码树、修改原因和验证范围。同一份补丁只应用一次。

## 构建与打包

在本目录运行以下命令。使用专用的 Linux x86_64 构建环境，准备 `debootstrap.deb` 和上述 kbase 提交的 GitHub 源码归档 `src.tar.gz`。将 `INPUTS` 指向它们所在的目录。脚本会核对两个文件的 SHA-256，在线获取 Debian 软件包和固定的 Mesa 提交。

**请使用新建的工作目录。** `rootfs` 会重建目录中的工具链系统，`build` 会重建同名的 `run-<name>`。两步均在 chroot 中绑定挂载系统目录，需要 root 权限。请勿指向玩家的客体系统或已有游戏目录。

```sh
work=$(mktemp -d)
cp "${INPUTS:?}/debootstrap.deb" "$INPUTS/src.tar.gz" aarch64-gnu.ini "$work/"
sudo env LUNET_PANVK_WORK_ROOT="$work" bash build-panvk-cross.sh rootfs
sudo env LUNET_PANVK_WORK_ROOT="$work" bash build-panvk-cross.sh build hostexport

EXPECT_SO=df4c9acd2f39ef8169e684bec869d05a9b23ce447bab27b8a7271d9f704b7f55 \
  bash pack_component.sh "$work/out-hostexport/libvulkan_panfrost.so" \
    runtime-debs.lock "$work/panvk-kbase-g615-v11-csf-hexp.tar.zst"
```

`rootfs` 已包含版本校验。单独的 `verify` 用于复查现有工具链，输出 `rootfs-dpkg.txt` 和 `rootfs-debs-sha256.txt`。使用本地依赖包时，把 `LUNET_RUNTIME_DEB_DIR` 指向锁定的 deb 目录。打包需要 GNU tar、zstd、dpkg-deb、patchelf 和 binutils，联网下载还需 curl。

`EXPECT_SO` 是移除调试信息、修改 RUNPATH 前的输入摘要。示例对应上表中的完整补丁集。省略时仍校验旧内测构建 `1b57d135e3b60f8ca898233fc0ff6ed3d25fe40aad220f60948aa0839feafc2f`。出现差异时应先核对源码、配置与工具链。新构建通过加载测试后，仍需单独做真机验证。

## 客体加载

组件挂载在 `/opt/lunet/vulkan`。`icd.json` 引用同目录的 `libvulkan_panfrost.so`，RUNPATH 为 `$ORIGIN/lib`。保留 `lib/` 下的库、版权说明以及组件根目录中的锁文件。

- XCB 核心库与扩展保持同一版本。XCB 1.15 缺少 `xcb_present_pixmap_synced` 和 `xcb_dri3_import_syncobj_checked`，当前锁定 1.17。
- 客体需提供 libwayland-client 1.23 或更新版本以解析 `wl_display_create_queue_with_name`。Ubuntu 24.04 原版的 1.22 缺该符号。之前的 `ubuntu-base-24.04.5-lunet3` 使用 Debian `libwayland-client0 1.23.1-3`。进程已加载同名库时，组件的 RUNPATH 无法替换它。
- 在 Mali-G710 MC10（GPU ID `0xa8620004`）的既有 K50 测试中，`g610-v10-csf` 报 `VK_ERROR_INCOMPATIBLE_DRIVER`，并出现 `KBASE_IOCTL_MEM_EXEC_INIT` 权限错误。该设备继续用 `g615-v11-csf` 做验证。其他设备须按内核、驱动与 GPU 实测。

用 `GUEST_ROOT` 指定独立解压的 ARM64 glibc 客体。检查依赖 `aarch64-linux-gnu-gcc` 和 `qemu-aarch64-static`。

```sh
bash ../lunet-turnip/check-guest-icd.sh "${GUEST_ROOT:?}" \
  "$work/panvk-kbase-g615-v11-csf-hexp.tar.zst" panfrost
```

检查依次让组件库、客体库优先，验证动态链接与加载器接口协商。GPU 设备创建、交换链呈现、同步和持续游戏表现均需另测。

## 离线复核

```sh
bash tests/build_script_test.sh
python3 spdx_audit.py "$work/run-hostexport/workspace/panvk/panvk-kbase-android" \
  g615-v11-csf > "$work/audit.tsv"
diff -u spdx-audit-g615-v11-csf.tsv "$work/audit.tsv"
```

脚本测试模拟挂载，覆盖清理失败、补丁顺序和文件识别。[来源清单](spdx-audit-g615-v11-csf.tsv) 按补丁与文件记录 721 条变更，另列 10 个直接复制文件。`modified` 中的 `-` 仅表示未在新增行找到声明。23 个新增文件和 1 个复制文件未标注 SPDX，7 个复制头文件声明 `GPL-2.0 WITH Linux-syscall-note`。这些文件及修改前的许可、来源和分发义务仍需人工审阅。

检查 Host Export 时，将 `PROFILE_MESA` 指向仅应用完上游设备配置、尚未应用 Lunet 的 18 份 Mesa 补丁的源码树。检查工具只复制涉及的文件。

```sh
python3 tests/verify_hostexport_series.py --mesa-tree "${PROFILE_MESA:?}" --destination "$work/check"
for test in tests/run_hexp_*_test.sh; do
  sh "$test" "$work/check" || exit 1
done
```

## 历史基线的读法

开发工作区的 `bench/lunet_bench.py` 按每秒一条的 FPS 推算 `frametime_ms`，`frametime_source` 为 `fps_line`。`max` 对应最低每秒 FPS 的倒数，短时卡顿会被平滑。`first_frame_ms` 以第一条 FPS 记录估计，精度约 1 秒。缺失项为 `null`。启动前整机 CPU 平均占用超过 20% 时该次运行无效。有效运行少于两次时 `pair_valid` 为 `null`，组内平均 FPS 差异超过 10% 时为 `false`。逐帧延迟和热降频应另用设备时间戳与系统指标验证。
