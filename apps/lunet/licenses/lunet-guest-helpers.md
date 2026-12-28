# Lunet Linux 客体组件声明 / Linux guest component notices

## NT 同步接口

Linux v6.14 include/uapi/linux/ntsync.h

Copyright (C) 2021-2022 Elizabeth Figura <zfigura@codeweavers.com>

SPDX-License-Identifier: GPL-2.0 WITH Linux-syscall-note

原始文件见 [Linux v6.14 的 ntsync.h](https://github.com/torvalds/linux/blob/v6.14/include/uapi/linux/ntsync.h)。原许可与例外见 [GPL 第 2 版](Linux-6.14-GPL-2.0.txt) 和 [Linux 系统调用例外](Linux-6.14-syscall-note.txt)。

项目中的两个接口头保留上述许可标识。scripts/lunet-ntsync/lunet_ntsync_uapi.h 供客体同步库使用，采用独立的头文件保护宏并添加了 linux/ioctl.h 引用。apps/lunet/tools/x86-runtime-build/patches/linux-uapi-ntsync.h 为 Wine 交叉编译提供接口定义。

The two NT synchronization interface headers retain the GPL-2.0 WITH Linux-syscall-note identifier. The first uses local include guards and adds linux/ioctl.h. The second supplies the Linux UAPI declarations to the Wine cross-build. The accompanying Linux license text and syscall note apply to the headers.

## Vulkan 桥

scripts/lunet-vk-bridge 下的源码、构建脚本、着色器及其生成头明确标注 MIT。由这套源码构建的客体库 liblunet-vk-bridge.so 和 Android 宿主程序 liblunet-vk-host.so 沿用 [MIT 许可与署名](lunet-vk-bridge-MIT.txt)。BCn 计算着色器参考 [Khronos 数据格式规范](https://registry.khronos.org/DataFormat/specs/1.3/dataformat.1.3.html) 中的格式定义。

The source files and scripts under scripts/lunet-vk-bridge, including the compute shaders and generated SPIR-V header, carry the MIT identifier. The accompanying MIT notice covers the guest and Android host components built from this source.

各个组件是否包含在安装包中取决于实际版本。设备提供的 Vulkan 驱动和独立安装的 Linux 运行库分别沿用各自条款。
