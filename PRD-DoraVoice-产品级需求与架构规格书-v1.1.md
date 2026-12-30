# DoraVoice 产品需求与系统架构标准规格书（PRD v1.1）

| 文档属性 | 规格定义 |
| :--- | :--- |
| **产品名称 / CLI 命令** | **`DoraVoice`**（桌面客户端 + Web/PWA 多端应用 + iOS 快捷指令直投通道，内嵌单文件命令行与技能入口 `doravoice`） |
| **文档版本与状态** | `v1.1-Implemented-Verified`（在 [v1.0 基线](file:///Users/happy/Desktop/ai%20语音/PRD-DoraVoice-产品级需求与架构规格书-v1.0.md) 之上依据 [AUDIT-v1.1](file:///Users/happy/Desktop/ai%20语音/AUDIT-DoraVoice-项目审理与增删改路线图-v1.1.md) 全面演进定稿，并经 `48/48` 原子验收与真机门禁全绿验证） |
| **核心技术栈** | **100% 纯 `TypeScript` 同构全栈 Monorepo**（`Node.js 24 / Bun` + `Hono` + `ws` + `React 19 / Vite / Tailwind` + `Electron` 跨三端薄桌面壳 + 原生内置 `SQLite FTS5 trigram` + `sherpa-onnx-node` 三端预编译流式/重算语音 + `@evan/opus` 纯 JS/WASM Opus 编解码 + `OpenAI TS SDK` + `@octokit/rest`） |
| **运行平台矩阵** | **iPhone（Safari / Chrome PWA + Apple 快捷指令 `.m4a` 直投）** ＋ **跨平台移动/桌面 Web（兼容 Android Chrome PWA）** ＋ **macOS（主力桌面壳 + `launchd` 常驻中枢）** ＋ **Linux** ＋ **Windows**（同构可独立运行，多设备并用时走单主中枢汇聚 + 断网单向补传） |
| **存储与生态协同** | **「Immutable Raw 原声与物理时间戳（`48 kHz / audio / 48 kbps` Opus VBR，本地 7 天热窗）＋ Disposable Derived 可重算衍生层 ＋ GitHub 私有库全量冷金库（Git 分支存文本 + Private Release Assets 存 `.opus` 原声）」**；在 Mac 上与 [DoraZoom](file:///Users/happy/Desktop/GitHub%20优化/Dorazoom) 通过 `~/.personal-context/events.jsonl` 零耦合时间轴重合，服务启动自动注册本机 AI Agent Skill |

---

## 1. 产品定位、生态职责边界与第一性设计公理

### 1.1 产品定位与核心目标

`DoraVoice` 是个人多模态上下文体系中的**跨平台听觉与口述流感知清洗内核**，同时提供**对标微信语音输入法的实时流式出字体验**。

它从用户最顺手的任意终端（**iPhone Safari/Chrome 网页 PWA 与锁屏快捷指令直投**、兼容的 Android Chrome 浏览器、Mac / Linux / Windows 电脑，未来平滑扩展至智能眼镜、录音豆、录音笔）采集口述语音，在输入过程中做到**文字显现速度与 AI 去“嗯/啊”清洗纠错速度全程紧跟说话速度**；同时将**高保真原始录音波形、原封不动的逐字原话、清洗后的净文本、模型衍生溯源、个人高频词汇与累计字数**按精确校准的**物理时间线索 `[t_start, t_end]`** 沉淀下来——由 **GitHub 私有仓库**承担全量永久原始资产，各设备本地仅保留轻量近期热窗口与毫秒级检索索引，供上层 AI Agent 与 `DoraZoom` 等数据按时间轴重合，支撑深层意图判断与未来需求预测。

### 1.2 第一性数据公理：Immutable Raw vs. Disposable Derived 与可重算架构

依据模型能力包络演进规律（参见 *The Big Sleep Theory*, `arXiv:2612.38354` 对 **绑定型折旧工作 Tied Work** 与 **跨代保值可移植资产 Portable Work** 的区分）及本地研究库（[research/研究结论汇总.md](file:///Users/happy/Desktop/ai%20语音/research/研究结论汇总.md)）的定量实证，确立三条最高数据架构公理：

1. **原始层（Immutable Raw — Portable Ground Truth）永久不可变**：
   再强的未来模型也无法穿越回过去还原你没录下的声音、说话时的情绪共振/气口重音、发生那一刻的毫秒级绝对物理时刻 `[t_start, t_end]` 以及当时的现场窗口。因此，**原始声波（最高 `48 kHz / audio / 48 kbps` VBR Opus + 原封未加降噪伪影的直录底片）、`id / t_start / t_end / device / scene / audio.sha256 / audio.bytes` 与 `audio.capture_profile`** 一旦落盘即严格冻结不可变，并永久归档至用户的 GitHub 私有冷金库。
2. **衍生层（Disposable Derived）完全可丢弃、可随时重算（`doravoice reprocess`）**：
   今天的流式小模型转写与文本清洗只是当前算力下的临时视图。`DoraVoiceUtterance` 引入 `derivation` 溯源对象（`{ asr_model, refine_model, derived_at, revision }`），并通过 `LocalStorageEngine.updateDerivedTranscript()` 与 `doravoice reprocess` CLI 严格实现**只重算并覆盖衍生层（`verbatim_raw / clean_text / segments / removed_fillers / counts / derivation` 与 `FTS5` 索引），严禁改动任何原始层锚点与 `audio.sha256`**。随着本机 `SenseVoice` 或未来更强模型上线，历史任何录音均可无损升级转写与清洗结果。
3. **严格控制 Tied Work，砍掉入库 LLM 预打标**：
   用当下的小模型在入库时预打 `#主题标签`、预生成标题摘要、维护重型向量库，或为弥补弱模型短板堆砌数百行正则/手工标点启发式规则，本质上都是随模型换代迅速贬值的 Tied Work。持久化层严格遵循 **`Schema-on-Write` 极简客观事实入库（仅建零失真的内置 SQLite `FTS5 trigram` 全文与时间区间索引），`Schema-on-Read` 将跨项目总结、意图推理与需求预测留给读取那一刻最强的上层 AI Agent 现读现算**。

#### `research/` 研究资料库准入与单文件沉淀规则（治理硬约束）

1. **只下载/保留对本项目直接有用的原文**：仅当论文或标准能直接锁定、推翻或改变 DoraVoice 的架构、数据模型或工程参数时才下载入库；泛综述、纯背景科普或已被更新文献覆盖的重复论据一律不下载，已过时或冗余的文献立即剔除。
2. **有用结论集中写进唯一汇总文件**：`research/` 目录下有且仅有唯一的 [研究结论汇总.md](file:///Users/happy/Desktop/ai%20语音/research/研究结论汇总.md) 承担原文直采的定量证据与工程落点沉淀，禁止拆分散落笔记或额外 `README.md`；每次增删文献须同步留痕。

### 1.3 四方系统职责边界矩阵（Responsibility Matrix）

| 系统角色 | 核心生态位 | 严格负责的职责（Must Do） | 严禁越界的禁区（Must NOT Do） |
| :--- | :--- | :--- | :--- |
| **`DoraVoice`<br>（本项目）** | **跨端听觉传感器 ＋ 时间轴清洗、可重算内核与 GitHub 分层知识库** | 1. 跨 iPhone（PWA + 快捷指令 `.m4a`）、通用浏览器（含 Android Chrome）与 Mac/Linux/Win 采集原声并校准**真实发生物理时间 `[t_start, t_end]`**；<br>2. 实时 2-Pass 流式跟嘴出字，同速滤除“嗯/啊”、消解口头改口、修准同音词与标点（`clean_text`），一字不漏保留 `verbatim_raw` 与全频带 `.opus` 原声，并支持 `doravoice reprocess` 跨代重算衍生文本；<br>3. 维护过滤后原始高频词汇记忆表与当次/今日/累计字数双账本；<br>4. 执行「本地 7 天热窗 + GitHub 私有库全量冷归档」分层同步与后台定时驱逐、暴露 FTS5 时间轴检索导出、投递共享时间线并自动注册 Agent Skill。 | • 不读取或耦合 `DoraZoom` 截图代码；<br>• **不在入库时跑后台 LLM 生成摘要、标题或主观标签**；<br>• 不做复杂正则雕花与小模型微调等 Tied Work；<br>• 不做跨项目综合意图猜测弹窗、待办轰炸或任务自动执行。 |
| **`DoraZoom`<br>（平行项目）** | **视觉注意传感器** | 捕获屏幕截图、红圈、箭头标注与局部 OCR 文本，打上精确 `[t_start, t_end]` 与前台窗口场景写入共享时间线并暴露视觉 Skill。 | • 不耦合任何语音采集或音频解码逻辑。 |
| **共享时间线底座**<br>`~/.personal-context/` | **跨模态时间重合坐标系** | 以 **UTC 绝对物理时间 `[t_start, t_end]`** 为唯一主键、POSIX `O_APPEND` 无锁文件为媒介，使同一时段（`±15s` 与 `5 分钟` Episode）的口述与截图自然对齐。 | • 不依赖私有二进制锁或强耦合进程通信。 |
| **上层 AI Agent**<br>*(Antigravity / Claude Code / Codex / 个人助理)* | **推理大脑（跨模态重合、意图判断与未来预测）** | 通过自动注册的 `doravoice` Skill 与 `dorazoom` Skill 按时间窗口与关键词拉取多模态原始上下文：<br>1. **判断当下真实意图**（结合某时刻的红圈截图 + 当下口述原话）；<br>2. **预测未来需求**（基于近期连续口述线索主动筹备资料、方案或代码）。 | • 不介入底层麦克风收音、流式信号处理与 GitHub 归档同步。 |

### 1.4 严格「不做清单（Negative Scope）」

- **N1 不接管操作系统底层拼音输入法（如 macOS `IMKit` / Windows TSF）**：独立运行，彻底规避系统输入法卡死与终端 PTY 预编辑截断。
- **N2 不做“选中文字语音下达改写指令（Command Mode）”**：坚守“按下说话 = 忠实流式输出你自己的话”的微信语音输入法级纯粹直觉。
- **N3 不做后台 LLM 预打标、预摘要、重型向量数据库与多主库双向 CRDT 同步**：用「单主中枢汇聚 + GitHub 冷归档」彻底消灭分布式数据库冲突复杂度。
- **N4 不引入需要跨平台现场编译（`node-gyp` / Rust / C++ 手工构建）的脆弱依赖**：全线选用运行时内置模块、三大系统官方预编译包或 OS 原生能力（如 macOS `/usr/bin/afconvert`），`bun install` 一次即跑通 Mac、Linux、Windows。
- **N5 不做 24×7 全天候无感环境偷听**：严守用户显式触发边界（网页按钮 / 快捷指令 / 桌面快捷键 / 投递接口）。
- **N6 不做 Tied Work 过拟合扩张（大睡冻结清单）**：冻结复杂口水词正则树、手工标点启发式算法、热词魔法调参及微调小模型权重；对口水词与断句问题仅保留 `≤ 30` 行的轻量止血，质量上限由 `reprocess` 交棒给强模型。

---

## 2. 多端体验流程与交互状态机规格

### 2.1 多端部署与组网拓扑（Hub-and-Spoke ＋ 同构独立可跑）

同一套 TypeScript 代码同时支持两种运行方式：
1. **任意单机独立运行**：在 Mac、Linux 或 Windows 任一机器上启动，本机浏览器或 Electron 桌面壳直接闭环完成收音、流式识别、本地热存与 GitHub 冷归档。Mac 端支持 `doravoice service install` 注册 `~/Library/LaunchAgents/com.doravoice.server.plist` 实现开机常驻，不依赖终端会话存活。
2. **多设备日常协同（零冲突单主中枢汇聚）**：指定一台主力节点作为中枢（主力为日常跑在 **Mac** 上的 `127.0.0.1:47820` 服务，通过 Tailscale Serve `:8443` 受信任私有 HTTPS 或局域网暴露端点，亦可部署于 24h 在线的 Linux 主机）：
   - **iPhone（Safari / Chrome PWA ＋ Apple 快捷指令直投）**、兼容的 **Android Chrome PWA**、**Windows 电脑**、**Linux 桌面**、**Mac 本机**扫码或配置同一中枢地址即可接入；
   - 所有终端说的每一句话**实时或离线补传汇入中枢的同一个时间轴知识库**（若中枢在 Mac 上则零延迟同步写入本机 `~/.personal-context/events.jsonl` 与 `DoraZoom` 对齐；若中枢在 Linux 上，Mac 客户端自动增量拉取文本事件补写本机 `events.jsonl`）。

### 2.2 网页端 / iPhone PWA 与快捷指令直投体验规格（`packages/web` + `/api/v1/ingest`）

针对主力移动端 **iPhone（Safari / Chrome PWA + Apple 快捷指令）** 深度优化，同时保持对 **Android Chrome** 与全平台桌面浏览器的完整兼容：

1. **开箱即用与 iOS/WebKit 兼容性**：
   - 支持一键“添加到主屏幕”以独立 PWA 运行（`sw.js` + `manifest.json`），扫码一次即持久化保存高熵 Bearer 鉴权 Token；
   - 针对 iOS Safari / Chrome（WebKit）限制做专项适配：在用户手势点击瞬间同步调用 `primeAudioContext()` 解锁 `AudioContext`；当 `MediaRecorder` 不支持 `webm/ogg`（如 iOS 仅支持 `mp4`）时自动跳过并无缝回退至 `pcm_s16le` 离线打包，避免编码报错。
2. **双路采集、默认原声直录与 iPhone 原声回放**：
   - 按下大录音按钮（或桌面网页按空格/快捷键）通过 `AudioWorklet`（`pcm-worklet.js`）以双路架构采集音频：实时支路降采样为 **`16 kHz` 单声道 PCM16** 经 WebSocket（`100ms` 步进）实时上送；归档支路保留硬件原生采样率（iPhone / Mac 上通常为 **`48 kHz`**）与原始波形；
   - 网页默认采用**「原声直录」**（`noiseSuppression: false`, `autoGainControl: false`, `echoCancellation: false`），并在设置页保留手动回声消除/降噪开关应对“边外放边说话”场景；
   - 录音期间自动激活 `navigator.wakeLock.request('screen')` 防止亮屏状态下自动息屏断麦；
   - 屏幕实时以 `< 180ms` 响应逐字浮现**浅墨草稿字**，随 Pass 2 清洗平滑转为**深墨去“嗯/啊”定稿字**，底部实时跳动「本次字数 · 今日字数 · 累计总字数」；
   - **历史卡片支持展开查看 `verbatim_raw`（含 `[pause:*ms]` 停顿标注与 `derivation.asr_model` 模型溯源）**，并支持点击播放原声：iPhone/WebKit 端自动请求 **`GET /api/v1/audio/:id?format=wav`** 获取标准 `RIFF/WAVE` 音频流，彻底绕过 WebKit 原生不播 Ogg 的限制；
   - 设置页在未配置云端 LLM API Key 时默认落为 `'local_only'`，避免误导用户以为正在走云端大模型润色。
3. **断网离线暂存与真实时间戳单向补传（IndexedDB Offline Queue）**：
   - 当 iPhone 或其他移动设备在电梯/户外断网、Tailscale 离线或中枢未开机时，网页无缝切入**本地离线录音队列**：在按下录音键的同一毫秒锁死设备硬件时钟的 **UTC 真实物理录制时间 `t_start` 与 `t_end`** 连同音频负载（`webm_opus` / `ogg_opus` / `pcm_s16le`）及 `capture_profile` 存入浏览器 `IndexedDB`；
   - 网络恢复后，后台按录制顺序携 `Idempotency-Key` 自动静默幂等补传至中枢转写入库，时间轴精确锚定在**当时说话的那一秒**，绝不误记为补传时刻。
4. **iPhone 锁屏逃生通道（Apple 快捷指令 + Action Button `.m4a` 直投，详见 [docs/ios-shortcut-guide.md](file:///Users/happy/Desktop/ai%20语音/doravoice/docs/ios-shortcut-guide.md)）**：
   - 为彻底规避 iOS 浏览器锁屏或切后台时被系统挂起麦克风的问题，提供标准化 Apple 快捷指令方案（支持绑定 iPhone Action Button、锁屏底部快捷按钮或锁屏小组件）：
     - 动作 1 在录音**之前**读取并格式化 `当前日期`（ISO 8601），通过 `X-Recorded-At` 锁死真实开始时刻 `t_start`；
     - 动作 2 调用系统原生「录制音频」在锁屏下录下 `.m4a`（AAC）；
     - 动作 3 `POST` 至 Tailscale HTTPS `/api/v1/ingest`（携带 `Authorization: Bearer <Token>`、`Idempotency-Key`、`X-Device-Kind: external_ingest` 等请求头）；
   - Mac 服务端零第三方依赖调用 `/usr/bin/afconvert` 识别原生采样率，按分档规格转码为高保真 `.opus` 归档并派生 `16 kHz` PCM16 送入 ASR/清洗引擎。

### 2.3 跨三端桌面增强壳体验规格（`packages/desktop`：Mac / Windows / Linux）

在 Web 核心之上包裹极薄的纯 TypeScript `Electron` 桌面壳，赋能跨软件全局快捷输入：

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> ArmedCapture: 按下全局热键 (0ms 拼接 350ms 预录帧 + 抓取前台窗口与焦点状态)
    ArmedCapture --> Idle: < 120ms 误触且无有效声学能量
    ArmedCapture --> StreamingPTT: 按住 >= 280ms (非焦点悬浮胶囊实时浅墨出字 -> 深墨去嗯啊定稿)
    ArmedCapture --> StreamingLocked: < 280ms 轻点松开 (免按住连续口述态，120s 静默自动封口)
    StreamingPTT --> TailSettling: 松开热键 (锁定原目标窗口，<= 150ms 收口末句)
    StreamingLocked --> TailSettling: 再次点按热键 / 按下 Return / 120s 静默超时
    StreamingPTT --> Cancelled: 按下 Esc (零上屏、零入库污染)
    StreamingLocked --> Cancelled: 按下 Esc
    TailSettling --> PasteAndArchive: 原焦点为可编辑输入框 (一次性原子注入 clean_text + 入库归档)
    TailSettling --> SilentArchiveOnly: 无可编辑焦点 (不发粘贴键、不污染剪贴板，静默入库并更新 latest 供 Agent 秒读)
    TailSettling --> FallbackToast: 原窗口已关闭或 Linux Wayland 受限 (完整入库 + 弹出 4s 轻提示一键复制)
    PasteAndArchive --> PostPasteLearn: 开启 15s 退格纠偏观察窗 (提炼合法修正词入个人词典)
    PostPasteLearn --> Idle
    SilentArchiveOnly --> Idle
    FallbackToast --> Idle
    Cancelled --> Idle
```

- **真麦 `AudioWorklet` + `PreRollAudioRing` + 60s 闲置熄灯**：Mac Electron 桌面壳通过 `capsuleWindow` 内的 `AudioWorklet`（复用 `pcm-worklet.js`）经 `audio:pcm-chunk` IPC 向主进程持续推送 `16 kHz` PCM16 帧喂入 `350ms` `PreRollAudioRing`；热键按下瞬间零吞首字将预录帧与实时帧经 `DesktopWsClient.sendPcm16()` 上送网关；无语音/热键活动超过 `60s` 后自动关闭麦克风硬件流熄灭系统橙色指示灯。
- **双栖全局热键**：通过跨 Mac / Windows / Linux 预编译的 `uiohook-napi` 监听全局按键按下与松开（默认右 `Option / Alt` 或鼠标侧键 `Mouse4`，支持自定义录制）。
- **`osascript` 前台窗口探测短缓存（150ms TTL）**：Mac 上 `ElectronOsInputBridge` 对 `osascript` 前台应用、窗口标题与 `AXFocusedUIElement` 焦点探测引入 **`150ms` TTL 缓存 + 并发合并 + `400ms` 超时兜底**，在热键高频状态切换时消除重复子进程启动开销。
- **非焦点流式胶囊窗**：Electron 透明无边框悬浮面板（macOS `type: 'panel', focusable: false`；Windows/Linux `focusable: false, alwaysOnTop: true`），**全程绝不抢夺当前聊天框或 IDE 的键盘焦点**；已锁定的深墨前缀严禁整行回滚乱闪。
- **保护目标软件 `Cmd/Ctrl+Z` 与蓝牙音质**：说话中途绝不往目标窗口塞半成品字；收口瞬间备份系统剪贴板 $\to$ 一次性原子粘贴 `clean_text`（终端窗口自动剥离末尾换行防误执行） $\to$ 动态延迟还原原剪贴板，确保**按一次 `Cmd/Ctrl+Z` 即可整段干净撤回**；音频采集通过 `BluetoothMicGuard` 默认提供**「连接蓝牙耳机时优先锁定内置物理麦克风」**策略，防止蓝牙切 HFP 窄带通话模式降质。

---

## 3. 纯 TypeScript 全栈架构与双算力 2-Pass 流式引擎

### 3.1 Monorepo 模块架构与零编译坑组件选型表

```mermaid
flowchart TB
    subgraph CLIENTS["全平台客户端层 (100% 共享 React 流式组件)"]
        WEB["网页端 / iPhone PWA (packages/web)<br/>React 19 + Vite + Tailwind · 原声直录 AudioWorklet · WakeLock · IndexedDB 离线补传 · ?format=wav 回放"]
        DESK["跨三端桌面壳 (packages/desktop — Mac / Linux / Win)<br/>Electron + uiohook-napi 全局热键 · AudioWorklet 真实麦克风桥 · 350ms PreRoll · 150ms osascript 缓存 · 剪贴板事务"]
        ING["外部音频投递网关 (POST /api/v1/ingest)<br/>支持 iPhone 快捷指令 .m4a/.mp4 (macOS afconvert 原生解码) + X-Recorded-At + 未来智能眼镜/录音豆"]
    end

    subgraph SERVER["TypeScript 核心中枢服务 (packages/server & packages/core — Node 24 / Bun)"]
        GW["Hono HTTP API + ws 实时音频流网关 (LAN / Tailscale HTTPS + Token 鉴权 + config.json 热加载)"]
        P1["Pass 1 / 重算 ASR 引擎 (sherpa-onnx-node)<br/>实时 16kHz 流式 (80~120ms 步进跟嘴冒字 + lexicon.json 热词) ＋ 离线/重算 SenseVoice 中英混说"]
        P2["Pass 2：句级精修协调器 (编辑距离防篡改护栏 + 轻量停顿止血)<br/>OpenAI TS SDK 统一 SSE 流式路由：外部 API / Magpie ⇄ 本地离线 Ollama / 本地规则<br/>超时 >800ms 或断网无感回退本地底座"]
        HOT["本地极轻热存储层 (~/.doravoice/)<br/>内置 node:sqlite / bun:sqlite (FTS5 trigram) · config.json · 最近 N 天热 .opus (48kHz/48kbps VBR)<br/>Immutable Raw 不可变锚点 ＋ updateDerivedTranscript() 可重算衍生视图"]
        SYNC["GitHub 冷热分层后台调度器 (Octokit 无状态 API，本地零 .git 膨胀)<br/>15min 周期同步 JSONL/MD 与 Private Release .opus (SHA-256 校验) · 24h 周期冷驱逐 >retention_days 音频"]
        GW --> P1 --> P2 --> HOT --> SYNC
    end

    GH[("GitHub 私有冷金库仓库<br/>Git 分支：全量 JSONL / MD / 词库<br/>Private Releases：全量 .opus 原声")]
    CLI["单文件 Agent CLI (packages/cli -> doravoice)<br/>bun build --compile 跨三端单二进制 · 启动自动注册 9 大 AI 宿主 Skill<br/>支持 reprocess / config / service / window / search / timeline"]

    WEB <-->|"WSS 100ms 16kHz 帧流 / 离线补传 / ?format=wav"| GW
    DESK <-->|"AudioWorklet IPC + 本地回环 WSS"| GW
    ING -->|"m4a/mp4/wav/opus + X-Recorded-At"| GW
    SYNC <-->|"HTTPS REST API"| GH
    CLI -->|"只读毫秒查询 FTS5 + 衍生重算 reprocess + 配置/服务管理 + 写审计日志"| HOT
```

| 架构层次 | 选定 TypeScript 技术组件 | 架构选型依据（零编译暗坑验证） |
| :--- | :--- | :--- |
| **运行时与包管理** | `Node.js 24 LTS` / `Bun 1.3+`（Workspace Monorepo） | 本机已实装，前后端、桌面主进程与单文件 CLI 100% 语言统一。 |
| **Web / 流式服务层** | `Hono` + `ws` | 超轻量标准 Web Fetch 架构，同时兼容 Node、Bun 与 Tailscale 反代。 |
| **本地数据库与全文检索** | 运行时原生内置 **`node:sqlite` / `bun:sqlite` (`FTS5 trigram`)** | 真机实测自带 `FTS5 + trigram` 中文全文索引，彻底省掉 `better-sqlite3` 跨三端 `node-gyp` 编译报错。 |
| **Pass 1 & 重算 ASR** | **`sherpa-onnx-node`**（在线流式 `zh-14M` + 离线/重算 `SenseVoice`） | 官方预编译二进制，流式首字 `< 30ms`，并支持 `doravoice reprocess` 使用 `SenseVoice` 重算中英混说历史录音。 |
| **Pass 2 双算力精修层** | **`openai` TS SDK** + `DeterministicCleaner` | 一套标准 OpenAI 兼容 `SSE` 代码无缝切换外部 API 与本地 `Ollama` / 确定性规则；未配 Key 默认 `'local_only'`。 |
| **Opus & WAV & M4A 编解码** | **`@evan/opus`**（纯 TS/WASM）+ 原生 `WAV` 头封装 + macOS **`/usr/bin/afconvert`** | 跨三端零 `ffmpeg` 外部依赖；归档支持 `48 kHz / audio / 48 kbps` VBR（含 `24/16 kHz` 兼容），`?format=wav` 与 `.m4a` 解码全部免装第三方库。 |
| **GitHub 冷热分层引擎** | **`@octokit/rest`**（纯 HTTPS REST 调用） | 无需本地安装 `git` 或拉取庞大 `.git` 历史对象，直接操作私有库分支文件与 Release Assets。 |
| **桌面壳与全局热键** | `Electron` + `uiohook-napi` | 成熟覆盖 Mac / Win / Linux 非焦点悬浮胶囊窗、真实麦克风 `AudioWorklet` 与全局热键状态机。 |
| **Agent Skill 单文件 CLI** | `bun build --compile` $\to$ `doravoice` | 轻量单文件编译冷启动 `≤ 35 ms`，服务启动时自动注册本机 AI 工具 Skill 并维护 `~/.local/bin/doravoice` 软链。 |

### 3.2 对标微信语音输入法的「2-Pass 流式级联」、轻量止血与编辑距离护栏

1. **Pass 1（`<150ms` 跟嘴出字）**：实时支路音频流以 `16 kHz`、`80~120ms` 步进喂入 `sherpa-onnx-node`（挂载 `lexicon.json` 个人高频词汇热词权重），实时向客户端推送 `provisional` 浅墨字流；静音与底噪由 VAD + `-38 dBFS` 持续发声帧门限短路拦截。
2. **Pass 2（句级滑窗精修与轻量止血）**：
   - 每逢语义微停顿（`260~350ms`）或凑满一句，异步将最近 1~2 句未锁定窗口交由用户选定的 **「本地离线底座（默认无 Key 时为 `local_only` / Ollama）」** 或 **「接入 API（SSE 流式）」** 精修，耗时控制在 `80~250ms` 内，实现你说下半句时上半句已无感洗净固化为 `committed` 深墨字。
   - **轻量 `P2-1` 止血边界（严格遵循 Tied Work 冻结原则，`≤ 30` 行改动）**：
     - 句中短停顿（`< 3000 ms` 且非最终收口句）在 `streamingSession.ts` 中将硬句号温柔收敛为逗号 `，` / `, `，仅在 `>= 3000 ms` 长停顿或会话最终收口时保留句号 `。`，避免一句多段被切得支离破碎；
     - `DeterministicCleaner` 补充独立短口水段（`那个嗯+ / 嗯那个 / 那个 / 就是 / 这个`）过滤，同时保持句尾 10 个语义态貌语气词 `{了, 呢, 吧, 吗, 呀, 哈, 嘛, 哦, 啦, 呗}` 零误删不变量（`0.0%`）；
     - 不在正则启发式上继续深挖，更精细的中英混说与润色统一通过 `doravoice reprocess` 交由强模型处理。
   - **严格受限清洗规则（防 AI 改写腔护栏）**：
     - 仅允许：① 剔除无意义发声停顿词（`嗯、啊、呃、唔、噢` 及结巴叠词），100% 保护句尾有语义态貌语气词；② 消解显式口头改口（`“周三，啊不对周四” → “周四”`）；③ 结合语境与词库修正同音错字及 `ITN` 数字规整；④ 动态补齐自然标点；
     - **算法硬护栏**：比对精修输出与声学原词，若剔除语气词与改口区间后的非同音字符篡改率 `> 35%` 或凭空新增子句，立即拦截越界输出并回退至本地确定性去语气词结果；若 API 首包超过 `800ms` 或断网，当句自动无缝降级至本地离线底座。

---

## 4. 双路高保真采集、「本地热窗 ＋ GitHub 冷金库」与可重算存储规格

### 4.1 双路音频分离、默认原声直录、持久化配置与后台冷热分层

1. **实时流式与长期归档双路分离（已由论文定量证据拍板）**：
   - **实时 ASR 支路**：固定 **`16 kHz` 单声道 PCM16**，保证 WebSocket 低带宽与 `< 180ms` 流式识别延迟；
   - **长期归档 `.opus` 支路**：升级为 **`48 kHz` 单声道 + `audio`（Hybrid SILK+CELT）模式 + `48 kbps` VBR**（覆盖完整 `0–20 kHz` Fullband，彻底避免 `24 kbps` 导致情感 F1 整体掉 `7.00%` 的不可逆损失）；对于仅提供 `16 kHz` 或 `24 kHz` 的终端/外部音源，按原生采样率分档匹配（`>= 32 kHz → 48 kHz / 48 kbps / audio`；`>= 20 kHz → 24 kHz / 32 kbps / audio`；`< 20 kHz → 16 kHz / 24 kbps / voip`），绝不盲目上采样；
   - **网页默认「原声直录」**：`WebAudioCapture` 默认下发 `noiseSuppression: false`, `autoGainControl: false`, `echoCancellation: false`（`rawAudioCapture: true`），避免 WebRTC 非线性降噪伪影不可逆污染声学底片；UI 设置页保留手动切换开关应对“边外放边说话”的回声场景；
   - **`capture_profile` 落盘溯源**：每条归档音频在 `audio.capture_profile` 记录 `{ sample_rate, bitrate, application, noise_suppression, auto_gain_control, echo_cancellation }`，供未来模型做声学归一化。
2. **设备本地极轻热区与持久化配置（`~/.doravoice/`，目录 `0700` / 文件 `0600`）**：
   - **`config.json`（`doravoice-config/v1`）**：持久化存储非敏感运维参数（`github.enabled/owner/repo/branch/retention_days/api_base_url/sync_interval_minutes`、`asr.mode`、`audio.opus_bitrate/archive_sample_rate`、`llm.base_url/model/refine_mode`），服务端启动自动加载；**严禁存入密钥或 Token**（`config set` 对 `token/secret/password/api_key/pat/credential/auth` 类键名强制拒绝并返回退出码 `2`，密钥仅存系统 Keychain 或环境变量）；
   - **`index.sqlite`**：内置 SQLite `FTS5 (tokenize='trigram')` 全文虚拟表 + `(t_start_ms, t_end_ms, device_kind, app_id)` 复合时间索引（每年仅 `~4 MB`，确保本机 Agent 查任何历史口述均 **`≤ 10ms` 离线秒出**）；
   - **`lexicon.json` & `stats.json` & `handoff/latest.json`**：高频词汇自记忆表、字数双账本与最新口述快照；
   - **`hot-audio/YYYY-MM-DD/<id>.opus`**：默认保留最近 `7 天`（可在 `config.json` 配置 `3~30 天`；以 `48 kbps` VBR 计，按重度每天 1 小时净说话约 `151 MB / 7 天`、约 `7.9 GB / 年`）。
3. **GitHub 私有库全量冷金库 ＋ 后台定时同步与安全冷驱逐**：
   - 用户通过 `config.json` + Keychain `github_pat` 配置私有仓库（如 `<user>/doravoice-vault`）：
   - **文本时间轴入 Git 分支**：`Octokit` 幂等写入 `utterances/YYYY/MM/YYYY-MM-DD.jsonl`、`daily-md/YYYY-MM-DD.md`、`lexicon.json` 与 `stats.json`（本地零 `.git` 目录膨胀）；
   - **`.opus` 原声挂同库 Private Release Assets**：按月创建私有 Release（Tag `audio-YYYY-MM`），上传 `.opus` 并校验远端字节与本地 `audio.sha256` 完全一致后写回 `github_asset_id`；
   - **后台低频定时器与冷驱逐**：服务端启动后自动挂载后台定时器，默认每 **`15 分钟`**（可配 `github.sync_interval_minutes`）执行一次增量同步，每 **`24 小时`** 扫描驱逐「距今 `> retention_days` 且 `github_asset_id` + `audio_sha256` 已校验归档成功」的本地 `.opus` 文件（未确认归档前绝不误删本地原声！）；
   - **iOS 与全端按需流式回放**：`GET /api/v1/audio/:id` 在本地热存或 GitHub 冷归档拉回音频后，默认返回 `audio/ogg`，传入 **`?format=wav`** 时复用 `decodeOggOpus(..., { sampleRate: 'native' })` 零依赖封装标准 `RIFF/WAVE` PCM16 返回 `audio/wav`（带 `X-Audio-Sample-Rate` 响应头），让 iPhone Safari/Chrome 无缝直听历史原声。

### 4.2 异构设备真实发生时间校准与现场防串台规则

1. **真实物理发生时间死锁**：`[t_start, t_end]` 永远锚定**说话发生那一刻的硬件 UTC 时间**（实时流取首尾帧采集时刻；iPhone/移动 PWA 离线补传取按下按钮瞬间写入 `IndexedDB` 的时刻；iPhone 快捷指令 `/api/v1/ingest` 取录音前锁定的 `X-Recorded-At` 并校验合法 ISO-8601，非法时间戳返回 `400 invalid_timestamp`），上传或同步时刻仅记入 `ingested_at`，确保事后补传的语音仍能与当时的 `DoraZoom` 截图严丝合缝重合。
2. **现场窗口防串台**：仅当音源来自本机桌面快捷键，或来自手机网页且桌面正处于亮屏活跃操作态（`≤ 120s` 内有键鼠活动）时，才记录前台窗口 `app_id / app_name / window_title`；若用户在户外用 iPhone 说话或发快捷指令而电脑处于锁屏或闲置态，`scene.state` 严格标记为 `"remote_mobile"` 且窗口置空，杜绝误挂陈旧电脑窗口名。

### 4.3 极简原始时间轴记录 Schema（`doravoice-utterance/v1`，含 `capture_profile` 与 `derivation`）

```json
{
  "schema": "doravoice-utterance/v1",
  "id": "utt_0195c8a4f210",
  "t_start": "2026-12-28T11:30:10.120Z",
  "t_end": "2026-12-28T11:30:18.450Z",
  "ingested_at": "2026-12-28T11:30:18.520Z",
  "duration_ms": 8330,
  "device": {
    "kind": "mobile_web",
    "model": "iPhone Safari PWA"
  },
  "output_action": "archived_web",
  "scene": {
    "state": "remote_mobile",
    "app_id": "",
    "app_name": "",
    "window_title": ""
  },
  "verbatim_raw": "嗯，这个登录接口，啊不对是刷新 Token 的接口，[pause:1850ms] 每次断网都会死循环。",
  "clean_text": "这个刷新 Token 的接口，每次断网都会死循环。",
  "removed_fillers": ["嗯", "啊"],
  "cues": {
    "self_corrected": true,
    "max_pause_ms": 1850
  },
  "segments": [
    {
      "t0_ms": 0,
      "t1_ms": 4210,
      "t_abs_start": "2026-12-28T11:30:10.120Z",
      "t_abs_end": "2026-12-28T11:30:14.330Z",
      "raw": "嗯，这个登录接口，啊不对是刷新 Token 的接口，",
      "clean": "这个刷新 Token 的接口，"
    },
    {
      "t0_ms": 6060,
      "t1_ms": 8330,
      "t_abs_start": "2026-12-28T11:30:16.180Z",
      "t_abs_end": "2026-12-28T11:30:18.450Z",
      "raw": "每次断网都会死循环。",
      "clean": "每次断网都会死循环。"
    }
  ],
  "counts": {
    "verbatim_chars": 32,
    "clean_chars": 21
  },
  "audio": {
    "tier": "hot_local",
    "local_rel_path": "hot-audio/2026-12-28/utt_0195c8a4f210.opus",
    "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
    "bytes": 49980,
    "github_release_tag": null,
    "github_asset_id": null,
    "capture_profile": {
      "sample_rate": 48000,
      "bitrate": 48000,
      "application": "audio",
      "noise_suppression": false,
      "auto_gain_control": false,
      "echo_cancellation": false
    }
  },
  "derivation": {
    "asr_model": "sherpa-onnx-streaming-zipformer-zh-14M",
    "refine_model": "deterministic",
    "derived_at": "2026-12-28T11:30:18.510Z",
    "revision": 1
  },
  "redacted_count": 0
}
```

> **禁止字段不变量（`AC-DAT-01`）**：所有落盘记录严格禁止出现 `tags`、`summary`、`title` 等后台预生成主观标签字段；重算升级仅递增 `derivation.revision` 并更新衍生文本与 FTS5 索引，`t_start / t_end / audio.sha256` 100% 不可变。

### 4.4 词汇记忆、字数统计与多格式导出

- **词汇自记忆（`lexicon.json`）**：利用 `Intl.Segmenter('zh-CN', { granularity: 'word' })` 原生标准分词器提取 `clean_text` 中的高频实词、中英技术术语与上屏后 `15s` 用户退格修正词（过滤单字虚词与跨词残片），累计词频 `freq` 并实时注入 `sherpa-onnx-node` 热词偏置，越说越准。
- **字数双账本（`stats.json`）**：持久化统计**本次说了多少字（净字数 / 原声毛字数）**、**今日字数**、**历史累计总字数**与累计口述总时长；重算衍生文本时原子刷新统计增量且不发生漏算或重复累加。
- **带时间戳一键导出**：网页端、桌面设置页与 `doravoice export` 均支持按时间范围 / 设备 / 窗口 / 关键词导出为 **Markdown 时间线（`.md`，支持自动镜像至本地 Obsidian 目录）**、**`JSONL`** 与 **`CSV`**。

---

## 5. 跨项目时间轴重合、闭式隐私与首次启动自动注册 Agent Skill

### 5.1 闭式隐私红线（Fail-Closed Privacy）

1. **密码与安全输入态零落盘**：在桌面端检测到系统安全输入态（如 macOS `AXSecureTextField` / `IsSecureEventInputEnabled`）或前台为密码管理器（1Password / Bitwarden / Keychain / KeePassXC 等）时，**强制禁止音频落盘、禁止入库与上传 GitHub**（`0 bytes` 落盘）。
2. **闭式脱敏与读取审计**：在 TypeScript `packages/core` 中完整实现与 `DoraZoom` [SecretTextRedactor.swift](file:///Users/happy/Desktop/GitHub%20优化/Dorazoom/Sources/DoraZoomContextCore/SecretTextRedactor.swift) 同构的正则脱敏器（覆盖 Private Key、JWT、各类 `sk-* / AIza* / ghp_*` API Keys、Bearer Token、`password/token/secret=` 赋值、邮箱与手机号）：
   - 写入 `~/.personal-context/events.jsonl` 前及所有 CLI 向 Agent 返回结果前强制执行 `[REDACTED:*]` 脱敏（`--query` 在脱敏后文本上匹配，防 Zero-Oracle 探测泄露）；
   - 每次 AI Agent 调用 CLI 读取知识库，均以 `0600` 权限向 `~/.personal-context/audit.jsonl` 追加审计记录；
   - 敏感密钥（LLM API Key、GitHub PAT、Gateway Token）严禁写入 `config.json` 或工作目录普通文件，仅存入系统 Keychain 或运行时环境变量。

### 5.2 与 `DoraZoom` 零改动互通 `~/.personal-context/events.jsonl`

在运行 `DoraZoom` 的 Mac 节点上，每条入库语音经脱敏后以 POSIX `O_APPEND`（单次 `fs.writeSync` `≤ 3800 bytes`，权限 `0600`）写入 `~/.personal-context/events.jsonl`：

```json
{
  "schema": "personal-context/v1",
  "id": "evt_0195c8a4f210",
  "t_start": "2026-12-28T11:30:10.120Z",
  "t_end": "2026-12-28T11:30:18.450Z",
  "modality": "speech",
  "producer": "doravoice",
  "scene": {
    "app_id": "com.google.antigravity",
    "app_name": "Antigravity",
    "window_title": "DoraVoice — pipeline.ts"
  },
  "intent": "speech.dictate",
  "focus": {
    "emphasized_text": ["这个刷新 Token 的接口，每次断网都会死循环。"],
    "typed_notes": ["device:mobile_web | chars:21 | utt:utt_0195c8a4f210"],
    "callouts": [],
    "gesture_kinds": ["voice_stream"],
    "surrounding_text": ""
  },
  "redacted_count": 0
}
```

> 已核验本机 `DoraZoom 1.5.0` 的 [TimelineAnalyzer.swift](file:///Users/happy/Desktop/GitHub%20优化/Dorazoom/Sources/DoraZoomContextCore/TimelineAnalyzer.swift#L574-L582) 优先读取 `focus.emphasized_text`：无需修改 `DoraZoom` 任何代码，`dorazoom timeline` 即自动将 `±15s` 内的 iPhone / Mac 口述与屏幕红圈截图关联渲染为 `Aligned speech (±15s)`。

### 5.3 `Auto-register Agent Skill on First Launch` 与跨三端 `doravoice` CLI

1. **首次启动自动注册引擎**（跨 Mac / Linux / Windows 适配）：
   - 通过 `bun build --compile` 产出轻量免运行时依赖的单文件 CLI `doravoice`（排除重型 ASR/LLM 依赖打入主二进制，通过子进程委托重算执行器保持冷启动 `≤ 35 ms`），并自动维护用户 PATH 入口（Mac/Linux 下软链 `~/.local/bin/doravoice`，Windows 下写入 `%USERPROFILE%\.local\bin\doravoice.exe`）；
   - 服务入口（`packages/server/src/index.ts`）或桌面端启动时自动调用 `SkillSelfRegistrar.sync()`，按宿主锚点目录存在性自动向已安装的本地 AI 工具（`~/.agents/skills`、`~/.claude/skills`、`~/.codex/skills`、`~/.cursor/skills`、`~/.gemini/config/skills`、`~/.gemini/skills`、`~/.config/opencode/skills`、`~/.windsurf/skills`、`~/.dsh/skills`）幂等注册带 `managed_by: "doravoice"` 与 `content_sha256` 校验的 Thin-Shell `SKILL.md`（`< 2 KB`，绝不覆盖用户手改文件，绝不为未安装宿主创建空目录）。
2. **`doravoice` CLI 核心命令矩阵（含 v1.1 新增 `reprocess` / `config` / `service`）**：
   - `doravoice skill`：打印实时健康度、配置摘要（ASR / Refine / Bitrate）、GitHub 冷归档同步状态、累计总字数与完整命令手册（末尾哨兵 `[doravoice:skill] end of guide`）；
   - `doravoice latest [--count N] [--verbatim] [--json]`：读取最近口述；
   - **`doravoice window [--around <ISO8601> --radius 30s] | [--from <ISO> --to <ISO>] [--limit N] [--verbatim] [--json]`**：按物理时间窗口精确提取某张截图或某个事件前后的全部分句原话；
   - `doravoice search <query> [--since 24h|7d|30d|all] [--device <kind>] [--app <id>] [--limit N] [--verbatim] [--json]`：基于内置 SQLite `FTS5 trigram` 毫秒级全文检索全量历史口述；
   - `doravoice timeline [--minutes 60] [--with-visual] [--query <text>] [--json]`：按 5 分钟 Episode 输出语音（及关联视觉截图）时间线；
   - `doravoice stats [--json]` / `doravoice lexicon [--top N] [--json]` / `doravoice export --format md|jsonl|csv [--since 7d] [--from <ISO>] [--to <ISO>] [--device <kind>] [--app <id>] [--query <q>] [--out <path>] [--json]`；
   - **`doravoice reprocess [--id <id> | --since <window> | --all] [--asr sensevoice|online|auto] [--dry-run] [--json]`**：从本地热 `.opus`（或 GitHub 冷归档按需拉回）重算衍生文本、更新 `derivation.revision` 与 `FTS5` 索引，保持原始时间锚点与 `audio.sha256` 100% 不变；
   - **`doravoice config path|show|get <key>|set <key> <value> [--json]`**：管理 `~/.doravoice/config.json`（`0600` 权限，白名单校验并硬拒绝明文密钥写入）；
   - **`doravoice service install|uninstall|status [--dry-run] [--port <N>] [--host <addr>] [--skip-launchctl] [--json]`**：管理 macOS `LaunchAgent`（`com.doravoice.server`）开机常驻服务；
   - `doravoice sync [--now] [--json]`、`doravoice skills sync|status|uninstall [--json]`、`doravoice doctor [--rebuild-index] [--json]`。

---

## 6. 交付质量门禁（SLA）与 v1.1 演进实施闭环

### 6.1 核心验收硬指标（Acceptance SLAs — 48 项原子门禁）

详见配套可执行矩阵 [ACCEPTANCE-DoraVoice-原子级验收标准与验证矩阵-v1.1.md](file:///Users/happy/Desktop/ai%20语音/ACCEPTANCE-DoraVoice-原子级验收标准与验证矩阵-v1.1.md)：

1. **多端零编译开箱与 iPhone 全链路验证**：同一套仓库在 Mac / Linux / Windows 零 `node-gyp` 编译报错直接跑通；单二进制 `dist/doravoice` 冷启动 **`≤ 35 ms`**；**iPhone（PWA + 快捷指令 `.m4a`）** 与 **Android Chrome** 均支持实时流式跟嘴、防息屏、断网按真实 `t_start` 补传、历史原声 `?format=wav` 回放及锁屏 `.m4a` 入库。
2. **微信输入法级实时流式与不可变重算底座**：首字上浮 **`P95 ≤ 180ms`**；停嘴收口 **`P95 ≤ 260ms`**（云端 `≤ 320ms`）；无意义语气词滤除 **`≥ 95%`**，句尾语义助词误删 **`= 0`**；`doravoice reprocess` 重算后 `t_start / t_end / audio.sha256` 100% 不变、`derivation.revision` 递增、`FTS5` 立即命中新结果。
3. **Mac 桌面壳与常驻运维**：Mac Electron 通过 `AudioWorklet` + `PreRollAudioRing` + `BluetoothMicGuard` + `osascript` `150ms` 缓存打通真麦流式采集（20/20 首字零吞、60s 闲置熄灯、单步 `Cmd+Z` 撤回）；`~/.doravoice/config.json`（`0600`）与 `doravoice service`（macOS `LaunchAgent`）可独立开机常驻并按周期自动同步/驱逐 GitHub 冷金库。
4. **GitHub 冷热分层与跨模态隐私安全**：配置 GitHub 私有库后自动定时推文本与 `.opus` Asset（SHA-256 100% 一致），`> retention_days` 已验证原声自动冷驱逐（未确认归档前 0 误删）；50,000 条规模 `FTS5` 检索 **`P95 ≤ 10ms`**；`DoraZoom` `±15s` 自动对齐、7 类凭据闭式脱敏、`0700/0600` 权限锁死、服务启动自动注册 AI 宿主 Skill。

### 6.2 v1.1 里程碑闭环状态（全部通过 Gate 1 验收）

- **Milestone A（P0：Immutable Raw / `reprocess` / 双路原声直录 / iPhone WAV 回放与原话展开 / 启动 Skill 自注册）**：**100% 已完成并验证**。
- **Milestone B（P1：iPhone 锁屏快捷指令 `.m4a` 直投 + `docs/ios-shortcut-guide.md` / `config.json` 持久化 / 后台定时同步驱逐 / `launchd` 开机常驻）**：**100% 已完成并验证**。
- **Milestone C（P1/P2：Mac Electron 真麦 `AudioWorklet` 采集桥 + `osascript` 150ms TTL 缓存 / 轻量 `P2-1` 止血 `~18 ≤ 30` 行）**：**100% 已完成并验证**。
