# CPS-1 板卡来源与研发记录

`lgemu-cps` 是 LanGame 的 CPS-1 板卡实现。随附的[第三方通知](../../apps/lunet/licenses/arcade-notices.txt)列明引用文件的作者、许可条件和免责声明。项目自有内容适用仓库声明的许可。所列第三方内容继续适用各自的许可。

早期研发记录将 CPS-1 代码、板卡描述、ROM 布局和相关数据归为自研或已获闭源产品复用授权。该记录没有逐项区分两者，也不能证明另有公开源码或再分发授权。下文提到的用户确认记录了当时的研究范围。引用上游材料的依据见逐文件许可。

产品运行时只能通过 [`lgemu-arcade`](../lgemu-arcade/) 的统一 Arcade façade 进入 CPS-1。CPS-1 使用板卡专属的受验证归档介质；产品路径不得将任意二进制、解包 ROM 目录、合成启动向量或开发夹具当作可玩内容。导入、启动、同步与房间路径仍必须分别完成受管路径、归档边界、精确布局、内容摘要与会话身份校验。

这份说明仅涉及 CPS-1。CPS-2 另有[板卡说明](../lgemu-cps2/README.md)和[来源记录](../lgemu-cps2/REFERENCE.md)。板卡源码的许可不授予任何游戏介质的分发权。

[外部观测记录](../../contracts/arcade-oracle-registry-v1.json)约定了 MAME 整体程序的黑盒观测范围。[逐文件登记](../../contracts/arcade-bsd3-source-attribution-v1.json)单独列出 BSD-3-Clause 文件的核验版本、作者、摘要和引用范围。CPS-1 使用了下文所列的特定布局元数据和硬件资料。通用驱动库、整库 XML、游戏 ROM、BIOS、固件、截图、音频捕获和存档均不在这一范围内。

## 生成的布局与设备资料

`src/romdb/sets/` 的 13 个文件注明由 Paul Leaman 的 `cps1.cpp` 和 `cps1_v.cpp` 生成。文件名去掉 `.rs` 后依次为 `cawing`、`dynwar`、`kod`、`megaman`、`mercs`、`msword`、`mtwins`、`nemo`、`pnickj`、`pokonyan`、`sf2hf`、`unsquad`、`varth`。它们涉及成员元数据、装载布局、板卡配置、图形路由和开关默认值。`src/gfx.rs` 另标出了据表生成的路由。具体出处见 `bsd3_capcom_cps1_generated_layouts`。下方逐个列举的克隆布局保留各自的来源说明。

`src/sound/msm6295/resample.rs` 的采样率转换参考 Olivier Galibert 的 `src/emu/resampler.cpp`，见 `bsd3_capcom_cps1_resampling`。

## 其他已记录的布局资料

`src/romdb/sets/three_wonders.rs` 的 `3wonders` 静态成员名、摘要、物理装载和 CPS-B-21/RT24B 资料，在用户确认的查阅范围内参考了 `mame` 中 Paul Leaman 的 CPS-1 参考资料（BSD-3-Clause）。这不是 clean-room 声明，也不扩大到其他 CPS-1 Set 或任何 CPS-2 工作。

`src/romdb/sets/willow.rs` 的 `willow` 静态成员名、摘要、物理装载，以及 CPS-B-03/WL24B 的寄存器和图形路由资料，在同一查阅范围内参考了 `mame/src/mame/capcom/cps1.cpp` 与 `cps1_v.cpp` 中 Paul Leaman 的逐文件 BSD-3-Clause 资料。这个受限例外只覆盖这两个指定 Set 的必要板卡事实；它不授权将 MAME runtime、driver database importer、ROM 字节、生成 XML/哈希数据库带入仓库，也不开放通用 MAME 集合。

`src/romdb/sets/dino.rs` 的 `dino` 和 `src/romdb/sets/wof.rs` 的 `wof` 在相同的逐文件范围内引用 CPS-B-21 QS2/CD63B、CPS-B-21 QS1/TK263B、两 bank graphics routing、QSound D-board ROM 路由和 93C46 EEPROM 接线事实。QSound sample ROM 必须保存在独立的 cartridge region，绝不复用普通 CPS-1 的 MSM6295 `oki_rom`。当前仅允许 `Cps1QSoundResearchRuntime` 用精确已校验的本地介质运行双 CPU/Q-RAM 诊断；它没有 DSP、PCM、第三玩家产品输入、存档、统一 Arcade 门面或产品准入路径。

`src/romdb/sets/cps1_1941.rs` 的 `1941`、`1941r1` 与 `1941u` 在同一逐文件范围内引用 CPS-B-05/YI24B 的寄存器、图形路由和 tile/OBJ 层级顺序事实。普通 CPS-1 的显示生命周期是在 vblank 先用稳定视频状态合成完整画面，随后才锁存 live OBJ RAM 供下一帧使用；1941 没有已验证的 partial/raster 显示路径，不能让产品路径逐扫描线读取 Guest 正在写入的 VRAM。渲染器只将紧邻 OBJ 槽位的 tile 层写入精灵优先级位图；不能把更早绘制的 tile 层错误保留为精灵遮挡。B-05/YI24B 的 blocked OBJ 只对根 code 做一次 PAL 路由，随后在物理 code 空间展开；每个非透明 OBJ 像素都占用 priority 31，不能被后续 OBJ 条目重绘。该范围不包含星层资源：这三个 exact layout 都没有 `stars` ROM region，因此不得将它们的普通 graphics ROM 当作星层输入。

`src/romdb/sets/` 中的 `forgottn`、`qad`、`qtono2j`、`wofch`、`punisher`、`slammast` 与 `mbombrd`，按 2026-10-13 逐个 Set 确认的查阅范围，在相同的逐文件范围（`cps1.cpp`、`cps1_v.cpp`、`kabuki.cpp`）内只参考静态成员名、长度、CRC32/SHA-1、物理装载、CPS-B 配置（LW621、BT7/QD22B、TN2292、TK263B、QS3/PS63B、QS4/MB63B、QS5/MB63B）、图形路由与 Kabuki 密钥等事实；代码由 LanGame 自行编写，每个摘要都已用本地 ZIP 复核。`wofch`、`punisher`、`slammast`、`mbombrd` 同样只进入 `Cps1QSoundResearchRuntime` 诊断路径；`slammast`/`mbombrd` 的 QSound sample region 为 0x400000 字节。`pang3` 在同一查阅范围内额外参考了 `init_pang3` 的程序密文位映射（0x80000–0xfffff 每个字的低字节）和 16 位 93C46 挂在 CPS-B 0x80017a 的接线事实；解密在介质装配时由自写代码完成，EEPROM 内容属于非易失存储，不进入 `CpsBusRuntime` 存档（读档时只结束进行中的串行事务）。Kabuki 密钥的来源单独登记为 `bsd3_capcom_kabuki_reference`。

这些资料只用于编译进 `lgemu-cps` 的精确 layout；不因资料、实际诊断或源码参考自动形成画面、音频、输入、存档、稳定性、oracle 等价或发布完成的研发声明。`1941` 的真实严格介质可在当前支持的 profile 下进入产品本地运行；2026-08-25 的外部黑盒启动画面对照已定位并修正四平面图形 byte-lane 反转导致的 Scroll2/调色板偏差。该窄范围修正不替代跨启动相位、输入、音频与游玩状态的独立证据，因此 `1941` 的研发记录仍未达到完整对标；其 revision layout 也必须分别完成研发验收。

## 精确 Set 研发记录

`set_qualification` 记录精确 Set 的研发证据状态，后一级包含前一级：

1. `media_identified`：有可复现的精确介质身份与严格 manifest。
2. `boot_observed`：当前核心已记录有界真实启动观察。
3. `gameplay_verified`：画面、音频、输入、存档重放与稳定性均已验证。
4. `oracle_equivalent_or_better`：语义 checkpoint 与选定成熟模拟器黑盒结果等价或以可复现指标更好。
5. `release_reviewed`：当前候选版本已完成研发发布审阅。

成功装配 ZIP 只证明该介质通过严格解析；它不构成对画面、音频、输入、存档或兼容性的研发完成声明。CPS-1 运行路径只依赖已注册 layout、成员完整性、受管包摘要与当前核心 runtime profile；开发评估由 `cps1_development_assessment` 和仓库外 oracle 证据单独维护，不能阻止通过这些技术校验的合法自备介质启动。

| 精确 Set | 最高研发状态 | 说明 |
| --- | --- | --- |
| `sf2` | `boot_observed` | 已有严格 ZIP 的启动观察；未声明完整对标或发布审阅 |
| `sf2ua` | `media_identified` | 可严格识别和装配；未声明启动或完整对标 |
| `1941` | `media_identified` | 当前 profile 支持严格介质启动；标题阶段 byte-lane 偏差已修正，但尚未完成完整对标 |
| `1941r1` | `media_identified` | 当前 profile 支持严格介质启动；未声明启动或完整对标 |
| `1941u` | `media_identified` | 当前 profile 支持严格介质启动；未声明启动或完整对标 |
| `dino` | `media_identified` | QSound profile 尚未由当前核心支持；未声明启动、完整对标或发布审阅 |
| `3wonders` | `boot_observed` | 已执行真实 ZIP 启动、渲染与投币/开始输入分支；未声明完整对标或发布审阅 |
| `willow` | `boot_observed` | 已执行真实 ZIP 启动、渲染与投币/开始输入分支；未声明完整对标或发布审阅 |
| `wof` | `media_identified` | QSound profile 尚未由当前核心支持；未声明启动、完整对标或发布审阅 |
| `forgottn` | `media_identified` | 普通 CPS-1 产品路径可启动；旋钮（uPD4701）与星层未建模。 |
| `qad` | `media_identified` | 普通 CPS-1 产品路径可启动；4 个答题键已接线（第 4 键在 IN1 bit 7/15）。 |
| `qtono2j` | `media_identified` | 普通 CPS-1 产品路径可启动；4 个答题键已接线（第 4 键在 IN1 bit 7/15）。 |
| `wofch` | `media_identified` | QSound 诊断路径有画面；缺 DL-1425 固件，无 DSP 音频；Changer 六键已接线，SELECT 键无主机映射。 |
| `punisher` | `media_identified` | QSound 诊断路径有画面；缺 DL-1425 固件，无 DSP 音频。 |
| `slammast` | `media_identified` | QSound 诊断路径有画面（Z80 无固件时以静默 DSP 应答，Q-RAM 保护表可生成）；缺 DL-1425 固件，无音频；P3/P4 未接入。 |
| `mbombrd` | `media_identified` | QSound 诊断路径有画面（同 slammast）；缺 DL-1425 固件，无音频；P3/P4 未接入。 |
| `pang3` | `media_identified` | 普通 CPS-1 产品路径可启动；Mach215 程序解密与 16 位 93C46 EEPROM 已实现；EEPROM 内容不进入存档。 |
| `ffightu` | `media_identified` | MAME `ffightu`（Final Fight USA set 1）克隆：仅替换 5 个程序 ROM（ff_36.11f、ff_42.11h、ff_37.12f、ffu_43.12h、ff-32m.8h），图形/音频/OKI 与父 set 共用；CPS-B-04/S224B；尚未做启动或画面对比。 |
| `willowu` | `media_identified` | MAME `willowu`（Willow (USA)）克隆，父 set `willow`：仅替换 2 个程序 ROM（wlu_30.11f, 35.11h），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `mercsu` | `media_identified` | MAME `mercsu`（Mercs (USA 900608)）克隆，父 set `mercs`：仅替换 4 个程序 ROM（so2_30a.11f, so2_35a.11h, so2_31a.12f, so2_36a.12h），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `mswordu` | `media_identified` | MAME `mswordu`（Magic Sword: Heroic Fantasy (USA 900725)）克隆，父 set `msword`：仅替换 4 个程序 ROM（msu_30.11f, msu_35.11h, msu_31.12f, msu_36.12h），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `nemor1` | `media_identified` | MAME `nemor1`（Nemo (World 901109)）克隆，父 set `nemo`：仅替换 4 个程序 ROM（nme_30.11f, nme_35.11h, nme_31.12f, nme_36.12h），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `kodu` | `media_identified` | MAME `kodu`（The King of Dragons (USA 910910)）克隆，父 set `kod`：仅替换 4 个程序 ROM（kdu_30b.11e, kdu_37b.11f, kdu_31b.12e, kdu_38b.12f），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `captcommu` | `media_identified` | MAME `captcommu`（Captain Commando (USA 910928)）克隆，父 set `captcomm`：仅替换 4 个程序 ROM（ccu_23b.8f, ccu_22c.7f, ccu_24b.9e, ccu_28b.9f），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `knightsu` | `media_identified` | MAME `knightsu`（Knights of the Round (USA 911127)）克隆，父 set `knights`：仅替换 1 个程序 ROM（kr_23u.8f），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `sf2ceua` | `media_identified` | MAME `sf2ceua`（Street Fighter II': Champion Edition (USA 920313)）克隆，父 set `sf2ce`：仅替换 2 个程序 ROM（s92u_23a.8f, s92_22a.7f），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `willowuo` | `media_identified` | MAME `willowuo`（Willow (USA Old Ver.)）克隆，父 set `willow`：仅替换 2 个程序 ROM（wlu_30.11f, wlu_35.11h），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `mercsur1` | `media_identified` | MAME `mercsur1`（Mercs (USA 900302)）克隆，父 set `mercs`：仅替换 1 个程序 ROM（so2_35.11h），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `3wondersu` | `media_identified` | MAME `3wondersu`（Three Wonders (USA 910520)）克隆，父 set `3wonders`：仅替换 6 个程序 ROM（rtu_30a.11f, rtu_35a.11h, rtu_31a.12f, rtu_36a.12h, rtu_29a.10f, rtu_34a.10h），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `captcommj` | `media_identified` | MAME `captcommj`（Captain Commando (Japan 911202)）克隆，父 set `captcomm`：仅替换 1 个程序 ROM（ccj_23f.8f），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `knightsj` | `media_identified` | MAME `knightsj`（Knights of the Round (Japan 911127, B-Board 91634B-2)）克隆，父 set `knights`：仅替换 1 个程序 ROM（kr_23j.8f），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `sf2hfu` | `media_identified` | MAME `sf2hfu`（Street Fighter II': Hyper Fighting (USA 921209)）克隆，父 set `sf2hf`：仅替换 1 个程序 ROM（s2tu_23.8f），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `dinou` | `media_identified` | MAME `dinou`（Cadillacs and Dinosaurs (USA 930201)）克隆，父 set `dino`：仅替换 2 个程序 ROM（cdu_23a.8f, cdu_22a.7f），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `wofu` | `media_identified` | MAME `wofu`（Warriors of Fate (USA 921031)）克隆，父 set `wof`：仅替换 2 个程序 ROM（tk2u_23c.8f, tk2u_22c.7f），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `slammastu` | `media_identified` | MAME `slammastu`（Saturday Night Slam Masters (USA 930713)）克隆，父 set `slammast`：仅替换 2 个程序 ROM（mbu_23e.8f, mbu_20a.5f），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `punisherh` | `media_identified` | MAME `punisherh`（The Punisher (Hispanic 930422)）克隆，父 set `punisher`：仅替换 8 个程序 ROM（psh_26.11e, psh_30.11f, psh_27.12e, psh_31.12f, psh_24.9e, psh_28.9f, psh_25.10e, psh_29.10f），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `sf2ceea` | `media_identified` | MAME `sf2ceea`（Street Fighter II': Champion Edition (World 920313)）克隆，父 set `sf2ce`：仅替换 2 个程序 ROM（s92e_23a.8f, s92_22a.7f），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `sf2ceuc` | `media_identified` | MAME `sf2ceuc`（Street Fighter II': Champion Edition (USA 920803)）克隆，父 set `sf2ce`：仅替换 2 个程序 ROM（s92u_23c.8f, s92_22c.7f），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `sf2cet` | `media_identified` | MAME `sf2cet`（Street Fighter II': Champion Edition (Taiwan 920313)）克隆，父 set `sf2ce`：仅替换 2 个程序 ROM（s92t_23a.8f, s92_22a.7f），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `dinoa` | `media_identified` | MAME `dinoa`（Cadillacs and Dinosaurs (Asia TW 930223)）克隆，父 set `dino`：仅替换 3 个程序 ROM（cdt_23.8f, cdt_22.7f, cdt_21.6f），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `dinoj` | `media_identified` | MAME `dinoj`（Cadillacs: Kyouryuu Shin Seiki (Japan 930201)）克隆，父 set `dino`：仅替换 2 个程序 ROM（cdj_23a.8f, cdj_22a.7f），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `captcommr1` | `media_identified` | MAME `captcommr1`（Captain Commando (World 911014)）克隆，父 set `captcomm`：仅替换 4 个程序 ROM（cce_23d.8f, cc_22d.7f, cc_24d.9e, cc_28d.9f），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `captcommjr1` | `media_identified` | MAME `captcommjr1`（Captain Commando (Japan 910928)）克隆，父 set `captcomm`：仅替换 4 个程序 ROM（ccj_23b.8f, ccj_22c.7f, ccj_24b.9e, ccj_28b.9f），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `mswordr1` | `media_identified` | MAME `mswordr1`（Magic Sword: Heroic Fantasy (World 900623)）克隆，父 set `msword`：仅替换 4 个程序 ROM（ms_30.11f, ms_35.11h, ms_31.12f, ms_36.12h），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |
| `varthr1` | `media_identified` | MAME `varthr1`（Varth: Operation Thunderstorm (World 920612)）克隆，父 set `varth`：仅替换 8 个程序 ROM（vae_30a.11f, vae_35a.11h, vae_31a.12f, vae_36a.12h, vae_28a.9f, vae_33a.9h, vae_29a.10f, vae_34a.10h），图形/音频/OKI 与父 set 共用，板卡与 CPS-B 配置同父 set；尚未做运行对比。 |

研发记录与 ROMDB 注册表由双向唯一集合测试约束。新增 layout 必须同时新增独立研发记录；声明的每条证据都必须具有唯一 evidence ID。

## Runtime profile

每个已注册 layout 必须显式声明主 CPU、像素、音频 CPU、YM2151 和 MSM6295 时钟，以及输入形态、音频板、EEPROM、CPS-B 身份行为、可选外设、视频、显示旋转和 DIP 默认值。

已注册介质构造 `CpsConsole` 时会把 profile 与当前调度器和音频实现的真实参数逐项校验。输入也会按精确 Set 的接线形态过滤；例如两键 profile 不会把第三个主按钮或额外三键端口暴露给 Guest。新增但尚未实现的 EEPROM、保护行为或可选外设必须保持失败关闭。未注册开发夹具仍使用带 `Unverified` 标记的保守 profile，不能通过严格产品启动的 profile 校验。

## CPS-1 QSound DL-1425 HLE path (2026-09-14)

`Cps1QSoundAudioCpuProbe` / `Cps1QSoundResearchRuntime` keep the D-board
Z80 + latch path. Without caller-supplied DL-1425 firmware they act as a silent
DSP: host commands are acknowledged (ready stays high) but no samples are
produced, so Z80 start-up work such as the Slam Masters Q-RAM protection table
completes; sample output still fails closed. With firmware they
route D000-D002 through the shared Capcom QSound HLE owned by `lgemu-cps2`.
Load firmware via competitor-style `qsound.zip` / `dl-1425.bin` beside the
ROM root (`from_verified_cartridge_with_firmware_rom_root`) or an explicit
path. No product audio sink or Arcade fa?ade admission is implied.
