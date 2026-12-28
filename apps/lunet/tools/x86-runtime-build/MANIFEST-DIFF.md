# w11pkg 的历史重建差异

此记录比较早期 w11pkg 基线（1762 项）和当时的 `build.sh all` 产物（1760 项）。当时的工具只检查大小和导出符号，无法据此判断文件逐字节相同。后续新增的 Wine 补丁、移动组件和独立 Proton 工具不在这次对照范围内。

| 类别 | 数量 | 说明 |
|---|---:|---|
| 同大小 | 1698 | wine11 bin/lib/share 其余文件（目录与链接不计入） |
| 缺失 | 2 | `aarch64-windows/libarm64ecfex.dll`、`libwow64fex.dll` |
| 多出 | 0 | |
| 导出符号不同 | 0 | 所有 PE 导出名、ELF 动态符号一致 |
| 大小不同 | 23 | DXVK 6、tri 3、wine 14（见下） |

## FEX 模拟器 DLL（2 项）
二者含 `FEXJIT`、`FEXMem_*` 字符串，是 FEX-Emu 的 ARM64EC/WOW64 模拟层，不是 Wine 源码的产物，
基线单独添加了它们。现在可通过[移动组件配方](mobile/README.md)从固定源码构建两份 DLL 和配套的 UnixLib。历史基线与新组件的字节一致性仍需另验。

## DXVK（6 项，+0.5%～0.8%）
同源（b1a1c99a 及全部子模块 pin）、同 clang 23.1.4、导出与机器类型（ARM64EC 0xA641）一致；
差异集中在 `.text`（约 +0xE880），`.rdata` 略小。开启 d3d8/9/10、换用 `-O2` 均未重现基线尺寸。基线带 PE 时间戳，本配方用 `--no-insert-timestamp`。
推测基线的 meson 选项或环境不同（例如 b_ndebug、LTO），但没有找到可确认的证据。

## tri（3 项，约 470K → 100K）
基线 exe 来自较旧的 d3d11tri.c；现在的源码（加了 common.h）结构不同，属预期差异。

## Wine Unix 侧（3 项，几百字节）
`wineserver`、`win32u.so`、`winewayland.so` 在基线的 Wine 11.21 源码目录内构建，`__FILE__` 和断言包含绝对路径。树外构建使用相对路径 `../../src/wine-11.21/...`，导致 `.rodata` 字符串长度变化。
`winebus.so` 起初少 SDL 支持（38872 vs 63600），sysroot 加入 libsdl2-dev / libsdl2-2.0-0 后已一致。
基线同样没有 udev（字符串 "UDEV support not compiled in!"）。

## Wine i386 PE（11 项，±4KiB 一页）
cfgmgr32、comctl32、mp3dmod、ntdll、quartz、riched20、rpcrt4、rsaenh、xactengine3_5/6/7：
`.text` 大小相同，`.rdata` 不同（例如 ntdll 0x210A1 → 0x20FA1），原因同样是源码路径字符串，
跨过节对齐后表现为整 4KiB 差。

## ntdll.so 补丁核对
新 `ntdll.so` 含 `WINE_IMAGE_MMAP`，大小 561792，与基线相同；`.text` 大小 0x5219c，与
`restored/p26x/ntdll11.so` 完全相同（基线为 0x5215c）。补丁位置与 ntdll11.so 的反汇编一致：
在 virtual_map_image 内联代码中，用静态变量缓存 getenv 的结果，判断首字符是否为 '1'，
否则置 removable=1，然后走 pread 路径。
