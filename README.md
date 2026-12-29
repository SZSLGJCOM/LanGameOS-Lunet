# LanGameOS Lunet

在 Android 手机上运行自己的电脑游戏、串流家里的 Windows 电脑，或用本地文件玩街机。Lunet 不需要注册账号，平台登录和游戏授权由对应平台处理。

[GitHub 下载](https://github.com/SZSLGJCOM/LanGameOS-Lunet/releases) · [GitCode 下载](https://gitcode.com/SZSLGJCOM/LanGameOS-Lunet/releases) · [反馈问题](https://github.com/SZSLGJCOM/LanGameOS-Lunet/issues)

**0.0.8 是早期版本。** 兼容性取决于游戏、芯片和系统。建议先备份存档，用一款小型游戏试跑。

### 在手机上玩 Steam 游戏

1. 安装 [Lunet 0.0.8 安卓版](https://github.com/SZSLGJCOM/LanGameOS-Lunet/releases/download/v0.0.8/Lunet-0.0.8-arm64-v8a.apk)，也可用[国内下载](https://gitcode.com/SZSLGJCOM/LanGameOS-Lunet/releases/download/v0.0.8/Lunet-0.0.8-arm64-v8a.apk)。
2. 连接 Wi-Fi，进入 Steam 游戏库。首次使用点 **安装驱动并打开 Steam**，已有驱动时点 **打开 Steam**。Lunet 会匹配驱动并准备运行环境和 Windows 游戏所需的兼容工具，首次下载合计约 500 MB，实际大小以手机提示为准。中途返回后，再点 **打开 Steam** 即可续传。随后 Steam 会自行更新客户端，另需数百 MB。
3. 在官方客户端登录，安装自己库里的游戏。下载完成后退出 Steam 会话，回到 Lunet 游戏库，选中游戏并启动。
4. 首次启动 Windows 游戏时，Steam 可能提示安装其他运行组件，按提示完成即可。已在 Steam 中为游戏指定的兼容工具会保留。

Steam 会自动选择游戏下载服务器。下载慢时，在 **设置 → 开发者选项 → 问题与诊断** 查看 Steam 最近记录的速度、下载源数量和超时次数。若持续超时，可在 **Steam → 设置 → 下载** 中检查下载地区和带宽限制。网络速率降到零而磁盘仍在写入时，先等 Steam 完成解包。详见 [Steam 下载帮助](https://help.steampowered.com/zh-cn/faqs/view/5AC5-8056-E88F-F3FF)。

无需手动解压镜像或配置 Wine。请为解压、Steam 更新和游戏留出空间。使用计费网络或空间不足时，先查看应用提示。游戏授权、反作弊和第三方启动器都可能影响兼容性。

### 其他玩法

| 想怎么玩 | 操作 |
| --- | --- |
| 本机 Windows 游戏 | 导入自己的游戏目录并启动。Lunet 会按需准备运行环境、Wine 和图形组件。 |
| 串流电脑 | 在 Windows 电脑解压 Host 并运行 `lunet-host-ui.exe`。让手机和电脑连接同一局域网，在手机上选择电脑并确认配对。 |
| 本地街机 | 导入自己有权使用且受支持的游戏文件。发行包不包含 ROM、BIOS 或存档。 |

### 更新

发现新版本时，设置按钮右上角会出现提示点。选了“稍后”，仍可在 **设置 → 更新中心** 查看并升级。这里也能提前准备 Steam 运行环境。升级正式版时请保留原应用，按系统提示确认安装。驱动只用于 Lunet，不会更换手机的系统驱动。

在 Redmi K50 Pro 上，从 0.0.5 或更早版本升级时，如果还没看到系统确认页就提示“安装已取消，当前版本已保留”，请从[发布页](https://gitcode.com/SZSLGJCOM/LanGameOS-Lunet/releases)下载最新版 APK，用文件管理器打开并确认更新。**不要卸载旧版。** 这次覆盖安装完成后，后续升级可继续使用更新中心。

应用根据手机芯片匹配所需组件，根据当前网络选择下载线路。下载中断可续传。

离线更新时，把新版更新清单和安装包、0.0.2 的 `setup.json` 和所需组件包放到同一文件夹。组件可从 [GitHub](https://github.com/SZSLGJCOM/LanGameOS-Lunet/releases/tag/v0.0.2) 或 [GitCode](https://gitcode.com/SZSLGJCOM/LanGameOS-Lunet/releases/v0.0.2) 下载。Steam 客户端、官方依赖及游戏仍由 Steam 提供。

### 反馈

欢迎在 [GitHub Issues](https://github.com/SZSLGJCOM/LanGameOS-Lunet/issues) 或 [GitCode Issues](https://gitcode.com/SZSLGJCOM/LanGameOS-Lunet/issues) 说明机型、系统版本、游戏、所用组件和复现步骤。分享日志或截图前请移除账号、登录码、配对信息和私人文件路径。

### 开发

Android 界面使用 Kotlin，Rust 负责会话、输入、组件管理、串流和图形呈现。Windows Host 与 Android 共用串流协议。Linux 环境、转译工具和驱动分别构建。

- 本机游戏由 Android 负责界面与生命周期，Rust 管理启动、缓存和回收策略。Lunet 的 Wayland 合成器按设备能力选择画面路径。Proton Mobile 基于 Valve Proton、Wine 和 FEX 构建。
- 串流由手机和配对电脑直连。街机使用本地模拟器。这两条路径都不需要安装 Steam 运行环境。
- 应用和组件通过签名清单更新。应用下载与 Steam 游戏下载相互独立，游戏内容由 Steam 客户端获取。

- [构建 Android 和 Windows Host](BUILDING.md)
- [Windows Host 使用说明](crates/lunet-host/README.md)
- [Linux 运行组件](apps/lunet/tools/x86-runtime-build/README.md)
- [应用与组件发行](scripts/lunet-publish/README.md)

### 许可

Lunet 自有代码允许个人免费使用、学习、修改、非商用分支和原包分享。商用须另行授权。详情见 [LICENSE](LICENSE)。第三方组件保留各自的许可，见 [NOTICE](NOTICE) 和 [第三方声明](apps/lunet/licenses/README.md)。

---

Lunet is an early Android game launcher for local PC games, Windows streaming and arcade games. No Lunet account is required.

Install the ARM64 APK and select **Install driver and open Steam** on Wi-Fi. If the driver is already installed, select **Open Steam**. Lunet downloads the files required for your device. Lunet checks the speed of Valve download servers when fetching the Steam launcher. If you leave during the download, select **Open Steam** again to resume. Steam handles subsequent client updates. Sign in to Steam, install a game you own, then exit the Steam session and launch the game from your Lunet library. Lunet downloads its mobile Proton tool when needed. Steam may ask to install additional dependencies. A dot on Settings indicates an available update. Open Settings → Update Center to review it. Back up your saves before testing.

[Build guide](BUILDING.md) · [Host setup](crates/lunet-host/README.md) · [Report a problem](https://github.com/SZSLGJCOM/LanGameOS-Lunet/issues)

The [Lunet license](LICENSE) allows free personal use, study, modification, noncommercial forks and sharing original packages. Commercial use requires separate permission. Third-party licenses remain in effect.
