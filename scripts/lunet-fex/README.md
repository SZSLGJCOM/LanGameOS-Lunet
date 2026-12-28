# Linux FEX 组件

`x86Emulator` 安装 ARM64 的解释器、FEXServer、x86-64 与 ARM64 两端的 OpenGL 和 Vulkan 转接库。`fexRootfsDir` 是 FEX 查找 x86-64 和 i386 库的只读目录。它们服务于运行 Linux x86 程序的会话。原生 ARM64 Steam 客户端、Wine 的 ARM64EC 和 WoW64 转译模块各有独立入口。

## 构建

在 x86-64 Linux 文件系统的新目录执行。需要 Python 3.11 以上、Git、GNU tar、patch、dpkg-deb、zstd、CMake 3.28、Ninja、Clang 和 LLVM 19 开发包、LLD、AArch64 GNU cross libc 与 libstdc++、OpenSSL 3、GL、X11 和 XCB 开发头。运行检查另需 qemu-user-static。设置 `ARM64_ROOT` 指向已解包的同版 Debian ARM64 基础树，保留 `lib` 到 `usr/lib` 的映射。

```bash
export WORK=$(mktemp -d)
export ARM64_GL="$ARM64_ROOT/usr/lib/aarch64-linux-gnu/libGL.so.1"
export LLD=$(command -v ld.lld)
bash build.sh
```

从本仓调用时复用 [移动配方](../../apps/lunet/tools/x86-runtime-build/mobile/source.py) 的精确 Git 对象和缓存补丁。可指定含子模块的 `FEX_SRC` 本地仓库，全程只读。若 OpenSSL 头文件未安装到系统路径，可将 `OPENSSL_HEADERS` 指向临时解包的开发包 `usr/include`。从本发行版的 `lunet-fex-2611.1-sources.tar.zst` 复编时，在其根目录改用 `bash build.sh ./src`。其中 `src` 已应用两个补丁，保留原始补丁以便审阅。

`thunks.sh` 在构建机上运行上游生成器，分别生成两端接口。先按类型名排序再做上游的依赖排序，避免指针地址影响生成文件顺序。ARM64 使用 Linux glibc ABI 和 64 KiB ELF 段对齐。构建只产出应用所需文件，不安装系统服务和 binfmt 规则。

## 打包和检查

从同一发行版的 `lunet-debian-trixie-20261228-indexes.zip` 取出 `locks/fex.json`。按锁定的 `archive` 路径在 `$DEB_CACHE` 放入对应 Debian main 二进制包。目录示例为 `$DEB_CACHE/debian/pool/main/…`。发布打包需在本仓的 `scripts/lunet-fex` 内执行，使用相邻的目录校验器和项目许可文件。

```bash
python3 -B package.py "$WORK" "$INDEXES/locks/fex.json" "$DEB_CACHE" "$WORK/out"
bash smoke.sh "$WORK/out" "$ARM64_ROOT"
```

打包器核对 317 个 Debian 二进制包的版本、大小、路径和 SHA-256，只读取数据归档。它保留所选运行库、基础命令及版权文本，去除不适用于只读覆盖目录的服务和系统配置。安装器不接受上级目录链接和硬链接，因此保留加载器的原始字节，并用同目录别名安装 zipinfo。输出的 `components.json` 可并入发行目录，`payloads` 中的两个归档还须通过应用的统一签名流程。分发时同时提供 FEX 源码归档、Debian 对应的源码包、通知和索引。

运行检查从两个生成归档重新解包，使用独立的 ARM64 FEXServer，经 FEX 运行 x86-64 Bash、uname 和图形转接测试。QEMU user 8.2 缺少 openat2，测试显式指定 x86 库和两个转接库的路径。i386 通过 qemu-i386 单独检查加载器。此检查不覆盖 Android 的路径拦截、FEX 运行 i386、物理 GPU 呈现或 Steam 游戏启动。
