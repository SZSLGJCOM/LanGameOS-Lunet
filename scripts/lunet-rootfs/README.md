# ARM64 Linux 与 Steam 环境

`build_debian.py` 将 Debian 13 的 `trixie`、`trixie-updates` 和 `trixie-security` 中的 `main` 软件包组装成两个独立文件系统。两者都使用 `aarch64-rootfs`，清单的 `entry` 为 `.`。

| 配置 | 安装槽位 | 主要用途 |
| --- | --- | --- |
| `base` | `rootfs` | Linux 游戏、Wine 依赖、Xwayland、Wayland、D-Bus、Python、字体、网络和 Vulkan 工具 |
| `steam` | `rootfsSteam` | 基础环境全部内容，以及 Steam 界面和 CEF 所需的 GTK 2、GTK 3、IBus 等系统库、CJK 字体和桌面集成库 |

Steam 配置可独立安装。Valve 客户端、游戏、用户数据、显卡驱动、FEX 和 Proton 都不在这两个包里。启动器在运行时提供 DNS 配置和机器标识。桌面配置仍由 `build-desktop.sh` 单独处理。

## 构建

在隔离的 x86-64 Linux 构建环境中执行。构建使用 `chroot`，烟雾测试使用私有挂载命名空间，请在有这些权限的专用环境中处理可信的本地构建。需要 Python 3.11 或更新版本、GNU tar、dpkg-deb、OpenSSL、zstd 和 `qemu-aarch64-static`。无需把软件包安装到宿主系统，也无需注册 binfmt。

```sh
cd scripts/lunet-rootfs
python3 -B -m unittest -v test_debian
python3 -B build_debian.py out --cache cache
bash verify-debian.sh out/lunet-rootfs-base-arm64-*.tar.zst base
bash verify-debian.sh out/lunet-rootfs-steam-arm64-*.tar.zst steam
```

输出目录必须是新目录。`--profile base` 或 `--profile steam` 可只构建一种配置。`--offline` 只读取预先下载的缓存。缓存按 `debian-arm64.lock` 的 `archive` 列保存原始 Debian 软件包。若上游已轮换版本，可从 [Debian Snapshot](https://snapshot.debian.org/) 恢复对应的历史文件。脚本在解包前核对每份文件的大小和 SHA-256，拒绝替换版本。

组装过程只提取软件包的数据区，不运行维护脚本。它设置来宾目录、相对链接、公共证书、区域和应用数据库，清除 setuid 与 setgid 位，保留各软件包的原始版权文件。OpenSSL 的 `rehash` 会跳过包含多张证书的聚合文件，单张证书另有独立链接。

输出的 `components.json` 含组件大小、SHA-256 和展开字节数。交付时用仓库的 `scripts/lunet-devcomp/release_catalog.py` 重新检查归档并生成签名清单。压缩字节受工具版本影响，本版复现使用 GNU tar 1.35、zstd 1.5.5、dpkg-deb 1.22.6、OpenSSL 3.0.13、QEMU 8.2.2 和 Python 3.12.3。

## 来源和许可核对

将同一版本的 `lunet-debian-trixie-20261228-indexes.zip`、`lunet-debian-trixie-20261228-sources-a.zip` 和 `lunet-debian-trixie-20261228-sources-b.zip` 一起解压到 `review` 目录。由独立可信来源安装含 Debian 12 和 13 归档签名公钥的 Debian 密钥环，再执行以下命令。

```sh
python3 -B verify_sources.py review --keyring /usr/share/keyrings/debian-archive-keyring.gpg
```

此检查验证冻结版本的 [Debian 签名](https://ftp-master.debian.org/keys.html)、索引、二进制选择、`Built-Using`、源包描述符和对应源码摘要。冻结索引用于复核历史版本，更新软件包时应重新下载处于有效期内的签名元数据并重新审阅锁定清单。x86 软件包的选择与 `scripts/lunet-fex/x86_rootfs.py` 保持一致。

与二进制在同一发行页提供上述三份附件及 `lunet-debian-trixie-20261228-notices.zip`。每个第三方软件包按其各自的许可分发，原文见 `/usr/share/doc/<package>/copyright` 和 `/usr/share/common-licenses`。详见 [Debian 文件说明](https://www.debian.org/doc/debian-policy/ch-docs.html) 和 [本组件说明](NOTICE.txt)。
