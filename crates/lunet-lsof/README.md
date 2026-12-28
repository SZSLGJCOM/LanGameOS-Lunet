# lunet-lsof

Steam 在 Linux 客体内通过 `lsof -P -F upnR -i TCP@host:port` 查询连接。
此工具只实现会话需要的参数和输出字段。

在仓库根目录运行 `powershell -File scripts/lunet-guest-payloads.ps1`。
发行构建加 `-Release`。构建脚本生成静态 AArch64 musl 程序和
`dist/lunet-lsof.sha256`。Android 原生库嵌入这两项，启动 Steam 会话时
校验并将程序安装到客体的 `usr/local/bin/lsof`。

在实测的 Android PRoot 环境中，musl 直接读 TCP 表会返回 EACCES。
当前实现依赖客体的 Bash 读取可访问的连接表，保留 `lsof.bash` 用于恢复。
缺少 Bash 或无法读取所需表时，程序返回非零状态，标准输出保持为空。
