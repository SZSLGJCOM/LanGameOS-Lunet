# LanGameOS Lunet

在 Android 手机上运行自己的电脑游戏、串流家里的 Windows 电脑，或用本地文件玩街机。Lunet 不需要注册账号，平台登录和游戏授权由对应平台处理。

[GitHub 下载](https://github.com/SZSLGJCOM/LanGameOS-Lunet/releases) · [GitCode 下载](https://gitcode.com/SZSLGJCOM/LanGameOS-Lunet/releases) · [反馈问题](https://github.com/SZSLGJCOM/LanGameOS-Lunet/issues)

**0.0.1 是早期版本。** 兼容性会随游戏、手机、系统和驱动变化。请先备份存档。

| 想怎么玩 | 需要准备什么 |
| --- | --- |
| 在手机上运行电脑游戏 | 安装 ARM64 APK，准备 Linux 环境和游戏需要的运行组件。按提示安装官方客户端或导入本地游戏。仅安装 APK 无法直接运行所有 Steam 游戏。 |
| 串流电脑 | 在 Windows 电脑解压 Host 并运行 `lunet-host-ui.exe`。让手机和电脑连接同一局域网，在手机上选择电脑并确认配对。 |
| 本地街机 | 导入自己有权使用且受支持的游戏文件。发行包不包含 ROM、BIOS 或存档。 |

### 更新

在更新中心检查版本。应用与组件分别验签，下载后还会核对 SHA-256。应用更新保留原来的 Android 包名和签名。离线更新时，把对应的更新清单、安装包、组件目录文件和需要的组件包放到同一文件夹。

0.0.1 提供 FEX 转译库、DXVK、VKD3D-Proton 和适配部分 Adreno 设备的 Turnip 驱动。驱动只作用于 Lunet 内的 Linux 环境。更新前请保留可用的旧版本。

Linux 系统镜像、完整 Proton 环境和游戏平台客户端需要单独准备。首版尚未完成天玑和骁龙真机的长时间游戏测试。

### 反馈

欢迎在 [GitHub Issues](https://github.com/SZSLGJCOM/LanGameOS-Lunet/issues) 或 [GitCode Issues](https://gitcode.com/SZSLGJCOM/LanGameOS-Lunet/issues) 说明机型、系统版本、游戏、所用组件和复现步骤。分享日志或截图前请移除账号、登录码、配对信息和私人文件路径。

### 开发

Android 界面使用 Kotlin，Rust 负责会话、输入、组件管理、串流和图形呈现。Windows Host 与 Android 共用串流协议。Linux 环境、转译工具和驱动分别构建。

- [构建 Android 和 Windows Host](BUILDING.md)
- [Windows Host 使用说明](crates/lunet-host/README.md)
- [Linux 运行组件](apps/lunet/tools/x86-runtime-build/README.md)
- [应用与组件发行](scripts/lunet-publish/README.md)

### 许可

Lunet 自有代码允许个人免费使用、学习、修改、非商用分支和原包分享。商用须另行授权。详情见 [LICENSE](LICENSE)。第三方组件保留各自的许可，见 [NOTICE](NOTICE) 和 [第三方声明](apps/lunet/licenses/README.md)。

---

Lunet is an early Android game launcher for local PC games, Windows streaming and arcade games. Local PC play needs a Linux environment and compatible runtime components. Bring your own games. No Lunet account is required.

Version 0.0.1 offers FEX DLLs, DXVK, VKD3D-Proton and a Turnip driver for supported Adreno devices. The Linux image, full Proton runtime and store clients are separate. Long gameplay sessions on Dimensity and Snapdragon phones remain unverified.

[Build guide](BUILDING.md) · [Host setup](crates/lunet-host/README.md) · [Report a problem](https://github.com/SZSLGJCOM/LanGameOS-Lunet/issues)

The [Lunet license](LICENSE) allows free personal use, study, modification, noncommercial forks and sharing original packages. Commercial use requires separate permission. Third-party licenses remain in effect.
