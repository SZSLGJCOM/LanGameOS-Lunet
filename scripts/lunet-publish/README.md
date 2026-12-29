# Lunet 双源发行

应用与运行组件使用 GitHub Releases 和 GitCode 发行版。每个目标和通道都有一份签名清单。客户端从公开仓库读取清单，按摘要下载指定标签下的文件。只需要两个公开仓库和外部保管的签名材料。客户端不需要平台令牌。这里的命令默认在 `scripts/lunet-publish` 执行，需要 Python 3.10+、支持 Ed25519 和 `public_bytes_raw()` 的 cryptography。组件验收另需 zstd。

GitHub 维护源码和发行标签。GitCode 的默认分支仅维护下载说明和签名更新清单，标签从该仓库自己的默认分支创建。不得将 GitHub 的源码提交、源码标签或 Git 历史同步到 GitCode。两站使用相同的发行附件，保留第三方组件所需的许可和对应源码下载链接。

## 首版前先定好更新身份

- 分别准备 Android 和 Windows 的发布目录、签名配置和版本号。同一版本的 Android、Windows 和运行组件可共用一个标签，例如 `v0.0.1`。各目标分别签名，沿用各自递增的修订号。两边仓库的默认分支名一致。先审阅分支内容和待发布历史。生产密钥、凭证、配置工作目录和回执放在仓库外。
- 启用的通道需要稳定的文件路径。下例中的 `GH_OWNER/GH_REPO`、`GC_OWNER/GC_REPO`、`main` 和标签都要换成真实值。GitCode 原始文件接口使用默认分支。下载时如有跳转，先核实最终 HTTPS 主机，再将其加入 `trustedHosts`。首次发行前要实测两站点匿名读取和分卷的 Range 支持。
- 保持每个目标已安装客户端的更新公钥、通道地址和信任域名有效。更新组件另需已植入的组件公钥。首次发布前备份 Android 正式签名证书与密钥。不要把调试签名当成正式签名使用。

```json
{
  "target": "windows-x64", "channel": "stable", "revision": 12,
  "notes": "修复串流退出时的音频恢复。",
  "trustedHosts": [
    "raw.githubusercontent.com", "api.gitcode.com", "github.com", "gitcode.com",
    "release-assets.githubusercontent.com", "file-cdn.gitcode.com"
  ],
  "feeds": {"stable": [
    "https://raw.githubusercontent.com/GH_OWNER/GH_REPO/main/updates/windows-x64-stable.json",
    "https://api.gitcode.com/api/v5/repos/GC_OWNER/GC_REPO/raw/updates/windows-x64-stable.json"
  ]},
  "app": {
    "version": "0.2.0", "file": "lunet-host.zip",
    "urls": [
      "https://github.com/GH_OWNER/GH_REPO/releases/download/windows-x64-stable-r12/lunet-host.zip",
      "https://gitcode.com/GC_OWNER/GC_REPO/releases/download/windows-x64-stable-r12/lunet-host.zip"
    ]
  }
}
```

Android 用 `android-arm64-v8a` 或 `android-x86_64` 替换目标，并同步修改路径。应用文件用 `.apk`，在 `app` 增加与安装包一致的整数 `versionCode`。仅更新组件时可省略 `app`，提供 `components`，其中 `file` 填 `setup.json`，`urls` 与上例同样指向两边同标签下的该文件。保留需要继续提供的升级项，旧客户端只能发现当前清单列出的版本。组件规格的 `base_url` 与 `mirrors[0]` 是这两条地址去掉 `/setup.json` 后的目录。组件使用各自版本和摘要，按许可审阅通过的范围发布。已内置并固定校验的 Android 原生库通过新版 APK 交付。

## 生成并验证

```sh
python3 -B ../lunet-devcomp/update_release.py config --spec "$SPEC" \
  --public-key "$UPDATE_PUBLIC_KEY" --out "$CONFIG"
```

构建前指定更新配置。Windows 使用 `LUNET_HOST_UPDATE_CONFIG=$CONFIG/assets/lunet-update/config.json`。把同一版本的 `lunet-host.exe`、`lunet-hostw.exe` 和 `lunet-host-ui.exe` 平铺在 ZIP 根目录，版本与 UI 的 Cargo 版本一致。Android 使用 `LUNET_UPDATE_ASSETS=$CONFIG/assets`，另设 `LUNET_SETUP_ASSETS` 指向组件资产目录。Gradle 的 `-PlunetVersionCode` 和 `-PlunetVersionName` 控制版本。Android 同时核对完整组件站点、APK 正式签名和 SDK 版本。组件生成与验包见 Android 源码包的 `scripts/lunet-devcomp/README.md`。

把签名后的应用包和需发布的 `setup.json` 放在载荷目录。每次生成使用新的输出目录。已有发行版本时，给 build、verify 增加 `--previous` 和上版已签名清单的路径。

```sh
python3 -B ../lunet-devcomp/update_release.py build --spec "$SPEC" --payload-dir "$PAYLOADS" \
  --key "$UPDATE_KEY_FILE" --out "$OUTPUT"
python3 -B ../lunet-devcomp/update_release.py verify --spec "$SPEC" --out "$OUTPUT" \
  --public-key "$UPDATE_PUBLIC_KEY"
python3 -B publish.py --github GH_OWNER/GH_REPO --gitcode GC_OWNER/GC_REPO \
  --branch main --tag windows-x64-stable-r12 --spec "$SPEC" --release "$OUTPUT" \
  --public-key "$UPDATE_PUBLIC_KEY"
```

最后一步离线生成计划，不读平台令牌。Android 含 APK 时增加 `--apk-cert-sha256` 和 `--sdk-build-tools`。含组件时增加 `--components` 指向 release_catalog.py 的完整输出，`--component-spec` 指向组件规格，`--component-key` 指向独立核对的公钥十六进制值。内置组件清单另加 `--bundled`。

同一发行版包含多个目标时，用 `--include "$HOST_SPEC" "$HOST_RELEASE"` 加入 Windows 规格和输出目录。所有目标须使用相同通道、更新公钥和受信域名。每个文件名在两个平台只能对应同一份内容。双站的 `--attachment` 只接受许可包（`*-Notices.zip`）、文本说明和签名校验文件。发布前核对压缩包内容。对应源码单独放在 GitHub，用 `--notes` 在两站说明中提供链接。上述输入及所有目标的摘要都计入计划。预先纳入基线的更新文件若与签名内容逐字节相同，发布时不会追加提交。

## 经授权后发布

执行模式会在两个仓库创建发行版，平台可能同时创建标签，并通过内容接口提交 `updates/<目标>-<通道>.json`。确认获得这三类写操作的授权后，用有对应权限的环境变量 `LUNET_GITHUB_TOKEN` 和 `LUNET_GITCODE_TOKEN`，在同一条 publish 命令上追加 `--execute --expect-plan` 与离线审核的 `planSha256`。不得把令牌放进命令参数或配置。只有在两端附件全部匿名回读并核对成功后才更新签名清单。稳定通道会转为正式版，测试通道保持预发布。

跨站点写入可能中途失败。先查两侧状态，确认后可对同一份计划再次执行。已经存在的同名附件会重新下载核对，工具不覆盖或删除。若摘要冲突，停止并核对现场，必要时提高修订号并用新标签重新准备。旧清单仍受客户端已见版本下限约束。提交已完成但 CDN 缓存尚未刷新时，可用 update_release.py 的 verify 子命令单独做在线复核。

## 沿用已发布的运行组件

只更新应用时，保留上版组件规格、签名的 `setup.json` 和完整组件站点。新清单的 `app.urls` 使用新标签，`components.urls` 仍指向原标签。给 `publish.py` 增加 `--component-tag v0.0.2`（换成实际组件标签）。计划中的 `componentRelease` 会单独列出沿用的文件。两站只上传新附件，更新通道前仍须从两站完整回读组件及分卷。不要删除仍有客户端引用的历史发行版和对应源码。

### Android 首次安装

Android 稳定版可以在专用的构建输入目录中放置 `lunet-setup/trusted_keys.json` 和 `lunet-setup/default-setup.json`，后者为已核对的组件发行版 `site/setup.json` 原始字节。通过 `-PlunetSetupAssets` 指定该目录。不要修改站点输出或同时放入 `remote-catalog.json`。打包后比对 APK 内的公钥和清单。仅 APK 携带这份副本时，原组件站点仍使用原来的打包参数。

尚未配置运行环境的设备可以直接使用 APK 清单。已知的稳定通道清单指向不同组件时，仍须按更新通道核对。在线更新优先复用当前网络上已下载并校验成功的站点，其次参考验签通过的最新清单响应时间，首次使用时参考系统地区。切换网络后重新判断。手动配置、已固定的版本和离线目录需单独验收。

## 离线安装与验收

将更新输出的 `site/` 和对应组件输出的 `site/` 中的文件放入同一个空目录，同名文件必须完全相同。Android 在更新中心的更新方式中选择离线目录，Windows 将文件放到主机界面指定的离线目录。离线文件同样要通过签名和完整性检查。不要向玩家分发签名工作区。

正式发布前用隔离设备核对旧版发现新版、断网续传、镜像故障、拒绝错误签名、用户取消、保留数据、组件回退、串流期间拒绝升级和重启后的实际版本。完成两站点验收后，再以独立网络分别验证匿名下载。离线单测可在本目录执行 `python3 -B -m unittest -v test_publish`。

跨站续传时，选同一版本、同一摘要的附件，在一站只读前 64 KiB，再向另一站请求 `Range: bytes=65536-`。核对 206、`Content-Range` 的起止位置和总长度，拼接后复核 SHA-256。交换两站顺序再测一次。分卷文件使用卷内偏移，若收到 200 就从该卷开头重读。示例列出了实测出现的两家 CDN 域名，正式构建前仍要按实际发行地址复核每一跳。只记录主机、状态码和字节范围，避免记录带临时签名的完整跳转地址。
