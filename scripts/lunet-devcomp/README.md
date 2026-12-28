# Lunet 更新与组件发行

## 为 Android 和 Windows 生成双源更新清单

`update_release.py` 在本地生成更新配置、签名清单和待发布文件。每个目标、每个通道各用一个清单文件。两个站点发布完全相同的字节。工具默认离线，不会上传文件、安装应用或运行压缩包内的程序。需要 Python 3.10 或更高版本和支持 Ed25519、`public_bytes_raw()` 的 `cryptography`。使用外部保管的 32 字节原始私钥。私钥和包含凭证的配置均不得放入仓库、载荷目录或站点目录。

下面的 `update.json` 演示字段。将示例域名与路径替换为已核实的 GitHub、GitCode 发行文件地址。清单用稳定地址，安装包和组件用带明确版本的地址。两组地址均按 GitHub、GitCode 的顺序填写。若下载会跳转至 CDN，先核实真实目标，再把每个域名加入 `trustedHosts`。每组允许 2 至 8 个来源，至少两个不同主机。使用 HTTPS 默认端口，域名精确匹配，不支持通配符、账号或临时签名参数。

```json
{
  "target": "android-arm64-v8a", "channel": "stable", "revision": 7,
  "notes": "修正组件安装中断后的恢复。",
  "trustedHosts": ["global.example.org", "cn.example.org", "cdn.example.org"],
  "feeds": {
    "stable": [
      "https://global.example.org/latest/android-arm64-v8a-stable.json",
      "https://cn.example.org/latest/android-arm64-v8a-stable.json"
    ]
  },
  "app": {
    "version": "1.2.0", "versionCode": 12, "file": "Lunet-1.2.0.apk",
    "urls": [
      "https://global.example.org/v1.2.0/Lunet-1.2.0.apk",
      "https://cn.example.org/v1.2.0/Lunet-1.2.0.apk"
    ]
  },
  "components": {
    "file": "setup.json",
    "urls": [
      "https://global.example.org/v1.2.0/setup.json",
      "https://cn.example.org/v1.2.0/setup.json"
    ]
  }
}
```

- Android 支持 `android-arm64-v8a` 和 `android-x86_64`。可单独提供 `app`、单独提供 `components` 或同时提供两者。APK 的 `versionCode` 取 1 至 2100000000，升级时递增。APK 需保持包名 `com.langame.lunet` 和可覆盖安装的发行签名。
- Windows 使用 `windows-x64`，只含 `app`，去掉 `versionCode`。使用无 `v` 前缀的 SemVer。ZIP 根目录只能有 `lunet-host.exe`、`lunet-hostw.exe`、`lunet-host-ui.exe` 三个 AMD64 PE32+ 文件，使用存储或 Deflate。ZIP 及单个程序最大 512 MiB，解压后共不超过 1 GiB。
- `feeds.stable` 必填，可选 `feeds.beta`。Windows 预发布版本使用 `beta`。清单默认名为 `<target>-<channel>.json`，可用 `feedFile` 指定。每组 URL 都必须以对应的文件名结尾。每次更改清单都要递增 `revision`。已有发行版时，在构建和核验命令上加 `--previous /path/to/previous-signed-feed.json`，检查同一目标、通道的修订号和应用版本。
- `app`、`components` 均可预填独立复核的 `size` 和小写 `sha256`。更新清单签名覆盖 `lunet-update-v1\0` 与 UTF-8 清单原文。组件目录另用下文的签名流程，APK 发行证书和两种 Ed25519 公钥各自核对。
- 同时提供 APK 和组件时，工具用 APK 内的 `lunet-setup/trusted_keys.json` 验证组件签名。建议在规格顶层另填 `componentPublicKey`，固定为独立核对的组件公钥。仅发组件且省略此字段时，更新工具只校验 `setup.json` 的封装格式并绑定整份文件的摘要，须用 `release_catalog.py verify` 独立验证内部组件签名。
- 清单可放在仓库，载荷可放在发行版。核对顺序时，工具把 `raw.githubusercontent.com` 和 `github.com` 视为同一来源，把 `api.gitcode.com` 和 `gitcode.com` 视为同一来源。每个实际使用的域名仍须单独加入 `trustedHosts`。

**先生成应用内的更新配置。** 此步只用独立核对的公钥，可将输入精简至 `feeds` 和 `trustedHosts`。下面各命令在本目录运行，配置与构建命令的输出目录必须是新目录。

```sh
python3 -B update_release.py config --spec update.json --public-key "$UPDATE_PUBLIC_KEY" \
  --out /path/to/config
```

构建 Android 时将 `LUNET_UPDATE_ASSETS` 指向 `/path/to/config/assets`，另将 `LUNET_SETUP_ASSETS` 指向下文 `release_catalog.py` 生成的组件资产目录。两个资产目录保持独立。构建 Windows Host 时将 `LUNET_HOST_UPDATE_CONFIG` 指向对应 Windows 配置的 `assets/lunet-update/config.json`。

**构建后生成签名文件并独立复核。** 把最终签名的 APK 或 Host ZIP 放入 `--payload-dir`。包含组件时将已审核组件站点的 `setup.json` 原样复制到同一目录。按下文的 `check_release.py --production` 另查完整组件载荷、签名和 APK 中的 `lunet-setup` 资产。

```sh
python3 -B update_release.py build --spec update.json --key /path/to/external/update.raw \
  --payload-dir /path/to/payloads --out /path/to/update
python3 -B update_release.py verify --spec update.json --public-key "$UPDATE_PUBLIC_KEY" \
  --out /path/to/update --apk-cert-sha256 "$CERT_SHA256" --sdk-build-tools "$BUILD_TOOLS"
```

上述核验命令针对包含 APK 的发行。指定证书指纹时会用 Android SDK 检查签名、包名、调试标志、版本号、版本名和目标 ABI。无 APK 时去掉 `--apk-cert-sha256`、`--sdk-build-tools`。未提供证书指纹时只核对 APK 内预置更新配置、内测资产隔离及安装包字节，不能证明签名和覆盖安装可用。

仅 `/path/to/update/site` 内的文件属于待发布内容。和组件站点合并时，任何同名文件都要逐字节相同。先在两端准备版本化载荷，最后切换清单。经授权完成发布后，给同一核验命令增加 `--online --expect-plan "$PLAN_SHA256"`，其中摘要来自上述离线核验输出的 `planSha256`。工具会下载并核对两个站点的清单和所有声明的更新文件。请先确认 `plannedBytes` 所示总流量。正式覆盖升级、进程重启和设备回退仍需在实际环境中验证。

## ARM64 内测包的离线首装

仅适用于本地 Debug 构建。使用下节相同的工具和组件字段。离线规格只保留 `"source":"bundled"` 和 `components`，逐项填写已核对的 `size` 和小写 `sha256`，去掉 `base_url` 和 `mirrors`。核查 Vulkan ICD 的动态依赖。依赖 `libc.so.6` 的 AArch64 guest 驱动应使用 `aarch64-glibc`，Android 驱动另行核验。请勿把用户文件、游戏、Steam 登录信息或未审阅的下载缓存打入安装包。

```sh
python3 -B offline_apk.py build --spec offline.json --payload-dir /path/to/payloads --out /path/to/offline-assets
python3 -B offline_apk.py verify --spec offline.json --payload-dir /path/to/payloads \
  --apk /path/to/app-debug.apk --public-key "$KEY_FROM_BUILD_RECEIPT"
```

两条命令之间，给仓库的 `apps/lunet/build.ps1` 增加 `-Variant Debug -OfflineAssetsRoot <offline-assets>`，保留原本的 ARM64 JNI、guest、驱动、Proton 与签名参数。不要同时提供 `LUNET_SETUP_ASSETS`。验包时使用构建回执里的公钥，另外用 Android SDK 的 `apksigner verify --verbose --print-certs` 核对 APK 签名。覆盖安装前应与原安装证书一致。

离线目录由一次性 Ed25519 密钥签名。私钥只在进程内存中存在，需留存整个生成目录与回执，重复构建复用同一份目录。重新生成会更换内测公钥，原离线清单需在环境管理中重新导入。仅本地来源使用这个公钥，网络源和正式包不信任它。首次进入 Steam 时，应用展示签名与安装计划，用户确认后按摘要读取内置组件。断点复用和最后的 SHA-256 核验与网络安装共用。Steam 客户端的官方更新、登录、游戏授权和下载仍需联网。

按仓库规定使用 Cargo 包装脚本。从仓库根目录设置 `LUNET_OFFLINE_ASSETS` 为生成目录，运行下列测试。在空仓处理两种 GPU 档位的实际 payload，仅验证配置与组件仓，不执行 guest。

```powershell
.\scripts\lunet-cargo.ps1 test --locked -p lunet-core --lib offline_steam_kit_on_empty_stores '--' --ignored --nocapture
```

### 给离线内测包追加 KDE Plasma 桌面

在 Ubuntu 构建环境按 [build-desktop.sh](../lunet-rootfs/build-desktop.sh) 开头的说明准备依赖并运行脚本。保留同一次生成的 `desktop.tar.zst`、`desktop.sha256` 和 `installed-bytes`，核对镜像来源与摘要。准备上一版内测 APK 的完整离线资产目录，核对相应构建回执和 APK 签名。原目录只读，输出使用新目录。

以下两条命令在本目录运行。两步之间用 `apps/lunet/build.ps1` 构建同签名的 ARM64 Debug APK，将 `-OfflineAssetsRoot` 指向第一步的输出目录。第二步使用第一步回执里的 `publicKey`。

```sh
python3 -B offline_apk.py build --previous-assets /path/to/previous-assets \
  --ancestor-assets /path/to/earlier-assets --desktop-dir /path/to/desktop \
  --out /path/to/offline-with-desktop
python3 -B offline_apk.py verify --previous-assets /path/to/previous-assets \
  --ancestor-assets /path/to/earlier-assets --desktop-dir /path/to/desktop \
  --apk /path/to/app-debug.apk --public-key "$KEY_FROM_BUILD_RECEIPT"
```

- `--desktop-dir` 取代 `--spec` 与 `--payload-dir`。工具从已验签的上一版清单恢复所有条目，逐个核对原载荷，追加 `rootfsDesktop`（`aarch64-rootfs`）。旧清单已经有桌面时拒绝重复追加。仅需 Steam 的内测包继续使用上方的规格文件流程。
- 直接前代的完整安装配置指纹仍写入 `lunet-offline/previous-setup.sha256`。需要兼容更早的设备配置时，两条命令都按从近到远的顺序传入相同的 `--ancestor-assets`，最多 16 个。工具逐代验签、检查组件未变并核对直接后继中的前代指纹。通过的额外指纹写入 `lunet-offline/ancestor-setups.sha256`，每行 64 位小写十六进制，行间用 LF，末尾无换行。没有更早版本时两条命令都省略该参数。
- 新清单记录实测压缩包大小、SHA-256 与解压后文件总字节数。工具核验归档中的可执行入口 `/usr/local/bin/lunet-plasma`、Xwayland、KWin、Plasma、D-Bus、Qt 等必要文件，并按 Android 实际复制硬链接的方式复核解压大小。验包时重新核对签名、完整清单、升级指纹与 APK 内每一份载荷。另用 `apksigner` 确认证书。
- 分别在首次安装和保留旧数据覆盖安装的设备上核对桌面准备、进入和退出。保留旧 APK、离线资产、组件和存档，勿通过卸载或清空数据验证升级。正式版的组件仍通过下文的签名目录分发。

覆盖验证前让设备停留在 Lunet 首页，确认没有游戏、下载或桌面会话。大包传输期间保持设备空闲，提交安装前再次确认。升级后打开「Linux」，观察自动读取与解压。按「进入桌面」，检查屏幕下沿的 Plasma 面板能否点开应用菜单，再通过「退出桌面」回到 Linux 页。对比原有游戏组件的摘要、单游戏配置和存档。不要用清理用户数据的方式重复测试。

已安装同签名的 Android 测试包时，可在空闲测试机上另行执行下面的检查。它会在应用私有目录安装或续装内置桌面，启动真实会话，在独立渲染表面检查首帧、右键响应和注销。日志中的 `offline-desktop-check-*` 目录位于应用缓存下，包含 `desktop.png` 和 `menu.png`。需另行确认菜单内容和真机界面，独立表面无法检测系统导航栏遮挡。

```sh
adb -s "$SERIAL" shell am instrument -w -r -e offlineDesktop true \
  com.langame.lunet.test/com.langame.lunet.ProbeInstrumentation
```

### 保留旧驱动的离线更新

只在内部 ARM64 Debug 设备上使用。先保留能恢复的旧 APK 和离线资产，确认应用证书一致、游戏或存档传输已退出，核对现装组件、游戏绑定与版本锁。Android 使用同包同证书覆盖安装，禁止卸载、清数据或替换整个组件目录。

1. 复制旧规格，保持每一项不变。为每个新驱动新增一项，ID 为旧 ID 加 `-wsi-` 和新载荷 SHA-256 的前八位。沿用该驱动的 GPU 档位，增加优先级，使用 `aarch64-glibc`、`guest-glibc`、`icd.json`。两个离线命令均追加 `--previous-assets /path/to/previous-offline-assets`。工具核验前一套签名和条目，只将旧配置的完整字节指纹放入新 APK。新清单仍由当前 APK 提供的离线公钥验签。无法证明来源的配置不能加入信任范围。
2. 设备私有的旧版无签名开发目录沿用原有配置。应用只将已安装、旧 ID 与摘要匹配的后继驱动加入内存中的启动和管理清单。原有签名网络配置不走此路径。离线资源不参与在线更新。普通使用、首次启动和导入文件均不会发起自动换驱动。
3. 实验室在同一台设备上实际加载新归档中的 guest ICD，进行至少 50 帧、每帧至少 128 × 96 像素的图像回读。把成功回读记录以严格 JSON 放到调试应用私有的 `files/components/driver-readback.json`，用应用身份独占创建，禁止覆盖待处理记录。字段为 `previous`（当前 ID）、`sha256`（新归档完整摘要）、`tier`（本机实测档位）、`frames`、`pixels`、`mismatches`。后面三个字段是实测整数。仅在回读零错色时提交。该记录由操作者提供，仅供内测。此操作没有对外开放的 Intent 入口。
4. 回到主界面后，核对 `LunetDriver` 日志、组件状态和 `vulkanDriver` 选择。再次启动测试程序，核对会话固定的 ID、摘要、进程实际加载的 .so、首帧和连续呈现。单看所选版本不能确认加载成功。工程覆盖文件 `guest/run/vk-icd/enable` 可强制选用别的库。先留存原文件，经确认后才能停用。Turnip 要使用新库实测的 `lunet-gpu-probe vkcollect` 报告，检查 `source live_guest`、`smoke passed` 与实际动态库摘要相符。旧报告与新库不匹配时会被忽略，禁止修改摘要复用。
5. 回退前先退出会话，在组件管理中选回已保留的旧驱动，恢复对应的诊断报告和原有工程开关，复核实际加载路径。单独游戏的显式绑定保持不变。使用包含两代驱动的目录执行以下额外回归。

```powershell
.\scripts\lunet-cargo.ps1 test --locked -p lunet-core --lib offline_driver_promotion_is_additive_and_reversible '--' --ignored
```

## 离线准备发布文件

`release_catalog.py` 从维护者提供的 Linux guest 压缩包和 Ed25519 私钥生成站点文件及 Android 构建资产。工具只写本地新目录，不访问服务器。需要 Python 3.10 或更新版本、支持 `public_bytes_raw()` 的 `cryptography` 和 `zstd` 命令。将原始 32 字节私钥放在仓库、站点、APK 资产和载荷目录之外。请先核对每个组件的来源、许可与再分发条件。

以下 `release.json` 演示字段写法。示例域名、文件名与版本需要替换成实际输入。维护者可以在组件项中写入先前独立核对的 `sha256` 和 `size`，构建时将拒绝不匹配的包。使用根据设备验证过的 `gpuIds` 和 `minKbaseUapi` 缩小驱动适用范围。示例没有限定硬件 ID，不表示已经覆盖所有 Mali 设备。

```json
{
  "source": "main",
  "base_url": "https://components.example.org/lunet/v1",
  "mirrors": ["https://mirror.example.org/lunet/v1"],
  "components": [
    {
      "id": "steam-root", "slot": "rootfsSteam", "version": "1",
      "abi": "aarch64-rootfs", "file": "steam.tar.zst"
    },
    {
      "id": "mali-guest", "slot": "vulkanDriver", "version": "1",
      "abi": "aarch64-glibc", "file": "mali.tar.zst", "entry": "icd.json",
      "gpuTiers": ["mali"], "driverCompat": {"driverKind": "guest-glibc"}
    }
  ]
}
```

在本目录运行下列命令。使用从可信渠道独立取得的 64 位小写十六进制公钥进行复核，并保留已审核的原始 `release.json`。第二步无需私钥。

```sh
python3 -B release_catalog.py build --spec release.json --payload-dir /path/to/payloads \
  --key /path/to/private/ed25519.raw --out /path/to/release-v1
python3 -B release_catalog.py verify --spec release.json --public-key "$REVIEWED_PUBLIC_KEY" \
  --out /path/to/release-v1
```

| 目录 | 用途 |
| --- | --- |
| `release-v1/site` | 对应 `base_url` 的内容，包含清单、分离签名、下载源、`setup.json` 和声明过的载荷。正式发行时，每个 `mirrors` 目录提供同名同内容的全部文件。 |
| `release-v1/assets` | 将此目录的绝对路径传给 Gradle 的 `-PlunetSetupAssets` 或 `LUNET_SETUP_ASSETS`。目录中只有 `lunet-setup/trusted_keys.json` 与一种安装配置。 |

默认配置为 `remote-catalog.json`，地址为 `base_url` 加 `/setup.json`，启用强制验签和精确域名列表。需要把安装配置直接打入 APK 时，在生成和复核两步都加 `--bundled`，此时资产内提供 `default-setup.json`。两种模式的组件均从 HTTPS 目录下载。

要支持发行平台的 CDN 跳转，在组件 `release.json` 顶层增加 `trustedHosts`，同时列出主站、镜像和经核实的 CDN 精确小写域名。将这些域名也列入相应的更新配置。未指定 `trustedHosts` 时，发行核验工具保持直连模式。

单个组件超过平台文件限制时，在该组件项填写 `"partSize": 536870912` 等分卷字节数。输入仍是完整的 `tar.zst`，分卷必须小于原文件和 2 GiB，最多 9999 卷。工具只在站点输出 `原文件名.part0001`、`原文件名.part0002` 等分卷，末卷可短。签名清单记录原文件名、整包长度、整包 SHA-256 和分卷大小。核验时按序拼接数据流，核对分卷边界、整包摘要和压缩包结构。应用内离线首装包使用整包。

签名覆盖 `lunet-catalog-v1\0` 与原始清单字节。下载地址单独和已审核的输入比对。工具回读签名、载荷、APK 资产及文件集合，检查 tar.zst 路径、条目类型、声明入口与 rootfs 的 AArch64 加载器等结构，成功后输出包含下载地址、摘要和字节数的 JSON。报告不包含私钥。此检查无法证明远程服务已上线、驱动可用或游戏能玩。两次执行必须使用相同的清单生成器版本和相同的组件顺序。

用临时密钥和测试载荷验证工具时，在此目录执行 `python3 -B -m unittest discover -p 'test_*.py' -v`。缺少 `cryptography` 或 `zstd` 时会跳过依赖它们的测试，请确认签名及压缩包测试实际执行。

## 正式 APK 验收

在已有发行目录且具备独立核验的两项公钥信息后，执行以下检查。组件清单的 Ed25519 公钥和 APK 分发证书指纹用途不同。两个 HTTPS 主机应分别指向已授权的正式分发站点。

```sh
python3 -B check_release.py --production --release "$RELEASE_DIR" --spec "$REVIEWED_SPEC" \
  --public-key "$ED25519_PUBLIC_KEY" --apk "$APK" --apk-cert-sha256 "$CERT_SHA256" \
  --sdk-build-tools "$BUILD_TOOLS"
```

清单随包提供时增加 `--bundled`。工具检查 SDK 验签结果、包名、签名证书、调试标志、内测资产隔离、双主机和组件一致性。默认不访问网络。在线复核沿用下文的 `--online` 流程。两端服务可用性、授权、许可、历史审查、同签名更新和设备实测分别留证。

## 在本机预演组件和社区库发布

在本目录执行下面的单项测试，即可用一次性密钥、两个小型测试压缩包、含安装资产的测试 APK 和经社区库导入导出的单款游戏集合复现完整流程。测试通过进程内的成对套接字进行 TLS 握手，校验 4 个站点文件、主站和镜像各 2 个载荷、1 个社区集合。临时文件由测试清理，全程无需域名、真实密钥、监听端口或对外连接。

```sh
python3 -B -m unittest -v test_check_release.CombinedRelease.test_signed_release_through_https_and_mirrors_without_external_connections
```

维护者可以将已审核的本地发布目录传给 `check_release.py`。下例同时检查组件与社区库，默认离线。社区库目录由 [compat_db.py](../lunet-perf/compat_db.py) 的 `site` 子命令生成，根目录直接包含 `v1`。`COMMUNITY_HTTPS_ROOT` 填写将来在 Android 中输入的站点根地址，不带 `v1`。

```sh
python3 -B check_release.py --release /path/to/release-v1 \
  --spec release.json --public-key "$REVIEWED_PUBLIC_KEY" --apk /path/to/app.apk \
  --compat-site /path/to/community-site --compat-base "$COMMUNITY_HTTPS_ROOT"
```

可以只传组件参数或只传社区库参数。组件检查复用离线签名和载荷复核步骤。使用内置配置时加 `--bundled`。可选的 `--apk` 直接核对 APK 内 `assets/lunet-setup/` 文件的名称、数量和字节，未检查 APK 签名，也不会安装应用。

输出 JSON 列出全部目标 URL、字节数和 SHA-256。`plannedBytes` 包括所有镜像的完整下载量。`planSha256` 绑定上述计划、安装资产摘要以及是否核对 APK 资产，供审核后独立保存。`mode` 为 `offline` 时 `verifiedGets` 为零。

### 站点上线后可选的只读核验

仅在已有可用的站点并确认下载流量后，才在同一条命令末尾加 `--expect-plan "$APPROVED_PLAN_SHA256" --online`。工具先重做离线检查，计划变化会在联网前停止。随后用系统信任的 HTTPS 证书逐一发起 GET，流式核对每个目标和本地审核内容的长度及 SHA-256，包括主站 `setup.json`、签名、清单、下载源、组件载荷、镜像载荷和逐游戏集合。正式模式或显式指定 `trustedHosts` 时还会核对全部镜像的四个元数据文件。只对显式配置 `trustedHosts` 的组件和更新文件允许最多五次 HTTPS 默认端口跳转，每一跳都要匹配预置域名。社区库保持直连。工具不发送账号凭据、不上传数据，也不保存跳转 URL 或响应体。

任一响应非 HTTP 200、使用额外内容编码、长度或摘要不符，或社区库未返回 `application/json`，命令均以非零状态退出。只有全部请求通过后才输出 `https-verified`。结果仅覆盖列出的 URL 及核验时刻，无法确认所有地区的 CDN 状态、实际设备安装或游戏表现。

## 生成仅供 debug 使用的安装配置

- `repack_rootfs.py`：往测试 rootfs 追加 guest 侧文件（比如 `lunet-evdevd`、`liblunet-evdev.so`），文件归 root 所有、mtime 固定，然后重新压缩成 zstd。
- `build_catalog.py`：按 `spec.json` 计算 sha256/size，生成 `catalog.json`，用开发 Ed25519 种子签名得到 `catalog.sig`，再生成 `sources.json` 和可在应用中导入的 `setup.json`。
- `spec.example.json`：示例。
- `test_build_catalog.py`：离线测试（临时载荷和一次性密钥），`python3 test_build_catalog.py`；没装 `cryptography` 时跳过签名那一项。

`spec.json` 每个组件可选 `abi`、`priority`，规则跟 `crates/lunet-components/src/manifest.rs` 一致：

- `abi` 缺省 `arm64-v8a`。设备 ABI 须与目标设备一致，同一目录只能出现一种。guest Vulkan 驱动支持 `aarch64-glibc` 和 `aarch64-linux-gnu`。Wine、DXVK、VKD3D、FEX DLL 的 ARM64EC 等标签见 `build_catalog.py` 中各槽位对应的 `FOREIGN_ABIS`。
- `driverCompat` 仅用于 `vulkanDriver`，支持 `driverKind`、`mesaCommit`、`chipIds`、`gpuIds`、`minKbaseUapi`、`dxvkMinVersion` 和 `vkd3dMinVersion`。安卓设备 ABI 对应 `android-bionic`，guest glibc ABI 对应 `guest-glibc`。
- `priority`：0 到 2^32-1 的整数，同槽位同档位里大的优先。不写就不输出，解析端按 0。
- 旧 spec（不写这两项）生成的 `catalog.json` 与以前逐字节相同。

私钥**不入库**，通过 `--key <路径>` 传入。对应的公钥要和 debug 构建里的 `DevComponentConfig` 一致。release 构建不信任开发密钥。

首次使用可在应用的环境安装入口选择 `setup.json`。该文件把原始 `catalog` 和 `sources` 文本作为字符串封装，保留签名字节；只包含 `schema: 1`、`catalog`、`sources`、可选 `signature`，不能携带受信公钥。应用先展示组件数量、下载主机与签名状态，再导入；之后沿用组件的 SHA-256 校验和断点续传。配置限制为 1 MiB。导入只原子替换配置，保留已安装组件、选择和存档；Linux 会话运行时不能更换配置。

```
python3 repack_rootfs.py base.tar.zst out/new.tar.zst lunet-evdevd:/usr/lib/lunet/lunet-evdevd:755 liblunet_evdev.so:/usr/lib/liblunet-evdev.so:644
python3 build_catalog.py --key /path/to/dev_ed25519.raw --spec spec.json --payload-dir out --out cat/v3
```

x86-64 Wine 组件的写法：`{"id": "lunet-wine-11.0-x86_64", "slot": "wine", "version": "11.0-x86_64-imageread", "file": "lunet-wine-11.0-x86_64.tar.zst", "entry": "bin/wine", "abi": "x86_64-linux", "priority": 200}`。

组件 `version` 只能递增，要和 store 里已安装的版本区分开。
