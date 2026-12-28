# lgemu-cps2

`lgemu-cps2` 是 LanGame Arcade 的 CPS-2 自研研究核心。当前实现覆盖候选媒体身份、ROM 区域装载、approved profile、带显式 process-local key 的加密 opcode 准备、物理介质到可执行介质的身份边界、基于 `r68k 0.2.2` 的 68000 主 CPU、独立 Z80 音频 CPU、七个 source-bound research layout（`1944`、`19xx`、`ddtod`、`spf2t`、`qndream`、`mvsc`、`ssf2`）的研究帧路径，以及仅由调用方显式固件开启的 QSound 板级研究接线。当前另有 Arcade facade 的精确板卡运行桥与调用方拥有的音视频输出，并提供版本化整机存档；商业 ROM 的主 CPU 全生命周期、完整时序、音画准确性和兼容性仍需独立验证。

## 当前能力

- 调用方必须提供 `selected_set_id`、归档精确长度和整包 SHA-256，解析器才会读取 ZIP。
- 解析器固定单次不可变快照，拒绝大小写不敏感的重复 basename，并要求所选 set 具有同名的 20-byte `.key`。
- `Cps2RegionManifest` 按显式长度、SHA-256、目标区域、偏移和字节变换装载 ROM，拒绝越界、重叠和未声明成员。
- `Cps2PhysicalSetProfile` 把已选定 set 的完整物理成员路径、装载变换、区域地址空洞和柜机输入接线集中为类型化描述；已编译登记 `1944`、`19xx`、`ddtod`、`spf2t`、`qndream`、原始 `mvsc` 与 `ssf2` profile。`mvsc` 的 Z80 ROM backing 在最后一个实际装载字节结束，未装载 bank 保持开放总线，不会用零填充伪造 ROM。profile 不分类 ZIP，也不构成 approved profile、opcode 解密或产品启动资格。
- `Cps2ResearchBoardManifest` 当前只编译登记 `1944`、`19xx`、`ddtod`、`spf2t`、`qndream`、原始 `mvsc` 与 `ssf2` 的研究布局。它把已验证快照、精确 key 成员、物理成员摘要、区域覆盖和输入接线收束为不可替换的 research lease；lease 只能创建有界主/音频 CPU 探针，或与调用方显式提供的固件一起被 development-only 会话驱动消费。该研究 lease 本身不导出原始板卡介质、不持久化固件，也不授予产品设备、房间身份或启动能力；其生成的联合执行实例可由调用方保存版本化状态。
- `infer_unmerged_region_manifest` 仅识别无歧义的物理芯片 ZIP。merged set、clone set、SIMM 板和不同修订必须使用经审核的显式区域清单。
- `Cps2ApprovedSetProfile` 绑定 set、精确候选介质身份（含整包归档与所选 key 摘要）、板卡修订、输入能力、保护模式，以及四个运行区域的尺寸和覆盖范围。替换任意归档内容不能复用原 profile；音频 ROM 的真实地址空洞由规范化 `ExactRanges` 表达，不能用零填充伪装成完整 ROM。
- `Cps2PhysicalMedia` 只有在候选媒体、区域清单和 approved profile 一致时才成立。`Cps2ExecutableMedia::prepare` 只接受显式提供、离开作用域即清零的 20-byte key，并单独保留 data 与 opcode 视图；它没有产品启动 bridge。
- `Cps2BoardMedia` 分别保存 `main_cpu_data` 与可选的 `main_cpu_opcodes`，但公开 assembly 永远只返回物理介质和只读元数据；即使 caller 把清单标成 `PlaintextOpcodes` 也不会获得 opcode view。字段不对 crate 外公开，只有 crate 内的自有 fixture executable boundary 能建立该视图。
- `Cps2Bus` 实现 CPS-2 专用的 `r68k::ram::AddressBus`，并保持 opcode 与 data 两个 68000 ROM 视图。user/supervisor program function code 选择 opcode 视图，data function code 选择原始 data 视图和 MMIO；reset SSP 与 reset PC 因此从 supervisor program 视图读取，普通异常和 IRQ 向量仍从 data 视图读取。CPS-B-21 的两个 16-bit 因子提供实时 32-bit 乘积低/高半字读取，实时 raster 端口保留计数器语义，其余写寄存器读取返回 `0xffff` 开放总线。两段 CPS-A CPU aperture 均为 write-only；对象 RAM 的 `0x700000` write window 与 `0x708000` mirrored read/write window 分别选择 `bank ^ 0` 和 `bank ^ 1`。已登记的原始 CPS-2 板卡把完整 `0xff0000..=0xffffff` 映射为工作 RAM；Phoenix/死板专用的顶端 output alias 不属于这些 profile，不能覆盖 IRQ 栈。`0x8040e0..=0x8040e1` 只接受低字节 bit 0，VBlank 先渲染上一份缓冲状态，再锁存当前 front bank、output 与 OBJ_PRI。未选中总线访问返回对应宽度的全 1、丢弃写入并保留有界诊断，不会把 guest 的开放总线访问升级为 CPU 致命错误。写 CPS-A palette-base 时，总线按 palette-control 的六页选择和前导禁用页压缩规则，把图形 RAM 即时复制到独立调色板快照。
- `Cps2Eeprom93c46` 是研究板内部的 64 × 16 串行状态机。write-only `0x804040..=0x804041` 的高字节 bit 4、5、6 驱动 DI、CLK、CS；IN2 `0x804020..=0x804021` 只覆写 bit 0 为 DO，其他输入位保持原有所有权。该端口的低字节 bit 3 控制 Z80 reset（置位释放、清零保持）；主 CPU 在当前固定音频先于主 CPU 的研究调度中写入后，于下一音频切片可见。状态仅随不透明内存 checkpoint 克隆，没有 NVRAM、配置保存或产品接口；通用 EEPROM 协议和默认 busy 周期不构成完整 CPS-2 板级时序认证。
- `video` 提供来源受限的 `Cps2ResearchVideoRenderer`。七个已登记 layout 各自显式选择当前相同的已归因标准 CPS-2 wiring，规范化每个 2 MiB 图形 bank，解码 8×8、16×16、32×32 planar tile，处理 Scroll1 tilemap index bit 5 的交替 8×8 plane、video-control bit 15 全局翻转，动态读取 CPS-B layer-control，使用 VBlank 锁存的 OBJ_PRI 生成八级对象 mask，并遍历由 8 KiB 对象 RAM 与 terminator 约束的反向对象列表。渲染器支持事务性可见扫描线区间合成；已登记 runtime 在每次实际 IRQ4 交付前，以 IRQ 前寄存器和调色板状态提交到当前 raw VPOS（含当前可见行），VBlank 再提交剩余行并锁存下一帧对象/output 状态。分段报告只统计实际发布的行，像素计数按段累加，对象条目取最大值，图层数按整帧出现过的图层合并。该路径仍仅是 research framebuffer，不是产品 framebuffer 路由。
- `Cps2ExecutionProbe` 接受经过 crate 边界显式准备的 opcode 视图。主 CPU 时钟为 16 MHz；按 8 MHz 像素时钟、512 × 262 raw raster，每帧调度 268,288 个主 CPU 周期，逐扫描线处理 CPS-B IRQ4 延迟并在扫描线 240 触发 IRQ2；两者同周期断言时以 IRQ6 交付。270,000 周期上限只容纳末条指令超调。未选择研究视频 profile 时输出带标签的 384 × 224 黑色占位帧；七个已登记 profile 都在 VBlank 事务性发布已完成的分段 guest framebuffer。IRQ 后寄存器或调色板写入只影响后续未提交行；任一帧执行失败后，探针进入不可继续运行的终止故障态，且 VBlank 前的暂存分段不会泄漏到已发布输出。
- `Cps2AudioCpuExecutionProbe` 使用自研 `lgemu-z80`，实现 8 MHz Z80，并按同一 raw raster 每帧固定调度 134,144 个 T-state；250 Hz 中断相位连续保留。它实现固定与分银行 ROM、`0xc000`/`0xf000` 分段 RAM，以及 `D000..=D003`/`D007` 的 QSound 前端。68K 的 `0x618000..=0x619fff` 以低 8-bit lane 映射到 Z80 的 `0xc000..=0xcfff` 同一段有界 4 KiB Q RAM：读 word 的高字节为 `0xff`，写高字节被忽略且不记为未映射访问；Z80 `0xf000..=0xffff` 独立。`D003` 只选择低四位 ROM bank。默认构造仍是无 DSP 的锁存探针；显式固件构造把 `D000..=D002` 与 `D007` 接到同一个 `Cps2QSoundHle`，sample ROM 只来自已绑定的 `Cps2BoardMedia`。
- `Cps2QSoundHle` 独立实现 DL-1425 的 host 状态、PCM/ADPCM voice、24-bit sample address、device-region 高位镜像与非 2 次幂空洞、FIR、echo、wet/dry delay、DSP rounding、饱和与双声道输出。板级研究路径按 Z80 完整指令粒度推进 QSound 时间，保留跨帧分数相位；每 13 个视频帧依次要求 12 个 403-sample slice 和 1 个 404-sample slice。调用方必须先读取下一帧计划，再提供精确长度的固定双声道 slice；HLE 不扩容，只有主/音频 CPU 整帧成功后才发布 caller slice。固件只能由调用方以合法的完整 dump 或 device-region 长度注入，crate 不包含固件内容、身份、持久化或自动发现；该路径没有 runtime audio sink。
- `Cps2ResearchSessionDriver` 是严格隔离的 development-only 交互测试边界。它只消费已准备的七个编译登记 research lease 与调用方固件，不读取路径、不发现固件，也不连接实际板卡、运行内核或联机房间。进入 allowlist 只表示可进行有界诊断，不表示已启动、可游玩或可产品化。驱动每帧接收所选柜机输入，在固定 404-frame scratch 中推进 QSound，并只在整帧成功后同时发布 384×224 RGBA 与本帧精确双声道样本；故障会终止会话并保留上一份完整发布。能力状态明确把 save/load、rollback、room 标为不支持，把 product launch 标为拒绝。
- `Cps2MainAudioExecutionProbe::save_state/load_state` 通过共用 `ArtifactFormat` 保存版本化整机状态（上限 32 MiB）：68000 寄存器、预取和待处理 IRQ，Z80，主/音频 RAM 和唯一共享 QSound RAM，EEPROM、raster、输入，QSound HLE 滤波/延迟/声部与采样分数相位，以及锁存对象、partial frame 与已发布 RGBA。状态绑定媒体身份、实际 program/opcode/audio/sample ROM 和规范化固件摘要，不嵌入 ROM 或固件。解码先限制集合长度，再检查设备索引、时钟和接线，恢复到独立候选后整体替换；错误不改变活跃实例。旧内存 checkpoint 保留作本地诊断，其同一 firmware backing 限制不适用于独立重建后的便携存档。合成回归覆盖临时文件保存/读回/新实例继续、共享 RAM 隔离、RGBA/PCM/节拍一致及错误媒体、版本、损坏状态拒绝；不代表商业 ROM 存档兼容验收。
- `CPS2_CORE_EVIDENCE_ASSESSMENTS` 分别记录双视图、加密 opcode 准备、完整主 CPU 生命周期、视频、QSound HLE/sample/mix 与版本化整机状态。视频和 QSound 已是有来源边界并具备板级研究接线的实现，但仍缺真实固件音频波形核验与产品兼容性证据；`r68k` 也尚未形成真实板卡完整生命周期证据。

## 产品边界

原始 CPS-2 程序使用 `EncryptedOpcodes`。当前代码只会通过显式 key 创建与原始 data 视图分离的 opcode view，绝不把原始 data 伪装成 opcode；`CPS2_EXECUTION_ADMISSION_CONTRACT_ID` 允许这条研究准备边界，但不会开放产品启动。research framebuffer 已在 IRQ4 边界保留分段画面状态，但 CPU 仍以完整指令为调度粒度，不模拟扫描线内部的逐像素寄存器效果，也不代表完整总线周期精度。核心 QSound 输出到调用方 slice；Arcade facade 已把它接到产品统一音频输出，音频设备、重采样、队列及背压由输出消费者拥有。因此，真实 CPS-2 ROM 通过媒体、opcode 准备、CPU 推进、研究帧或 QSound 样本输出，都不等于已经可游玩。

本地忽略诊断使用开发者合法持有并显式提供的 source-bound ZIP 完成物理装载和 opcode 准备。`1944`、`19xx`、`ddtod`、`spf2t`、`qndream`、`mvsc` 与 `ssf2` 均已在当前本地快照完成 600 个主/音频 CPU 有界帧的 video-only 回归；这只是研究探针持续推进和产生非透明帧的证据，不是音频、输入响应、完整时序或产品启动认证。带 caller firmware 的独立忽略测试只有在调用方同时设置 `LANGAME_CPS2_QSOUND_FIRMWARE` 时才运行，且完成结果只证明预定数量的 HLE sample slice，不证明真实固件音频、可玩性或产品启动。仓库不包含媒体或固件，默认测试不会读取本地路径。

CPS-2 已注册为 `ArcadeBoardId::CapcomCps2`，`ArcadeMachine` 在 Lunet 中支持严格匹配 `ssf2` / `vsav` 的本地运行、QSound 输出与整机状态。`cps2_product_status()` 统一表达本地允许、LINK 未开放；研究会话的七个 layout allowlist 仍是独立入口。当前登记和本地许可不代表已通过商业可玩性、真实音频波形或完整板级时序认证；来源、内容、生命周期、状态与联机证据继续分项记录，缺失项不被本地许可清除。

本 crate 不包含 MAME 源码、XML、ROM/hash 数据库、固件、ROM、密钥或外部模拟器输出向量。研究边界见 [`REFERENCE.md`](REFERENCE.md)。

### 取指边界诊断

`last_instruction_next_fetch_target_facts` 仅在已有最近一次取指上下文时返回两个只读事实：目标是否字对齐，以及按 CPS-2 24-bit 地址掩码后是否容纳一条完整 opcode word。它不返回目标地址、opcode 或程序字节；不读取总线、不改变错误文本，也不切换 data/opcode view。发生控制转移或异常时，这些事实只能关联既有的最后取指上下文，不能证明数据解引用、真实硬件异常行为或可执行性正确。

## 验证

~~~powershell
powershell -File scripts/lunet-cargo.ps1 test --locked -p lgemu-cps2 --lib
~~~

以上研究记录来自分叉基线。Lunet 的安卓适配须单独验证，不包含桌面研究宿主或捕获工具。
