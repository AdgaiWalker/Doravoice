# DoraVoice 产品需求与系统架构标准规格书（PRD v1.0 正式定稿）

| 文档属性 | 规格定义 |
| :--- | :--- |
| **产品名称 / CLI 命令** | **`DoraVoice`**（桌面客户端 + Web/PWA 多端应用，内嵌单文件命令行与技能入口 `doravoice`） |
| **文档版本与状态** | `v1.0-Standard-Final`（经产品流与技术栈两轮完整决策树逐项拍板，作为 Demo 研发、多端验证与商业化演进的唯一基准 SSOT） |
| **核心技术栈** | **100% 纯 `TypeScript` 同构全栈 Monorepo**（`Node.js 24 / Bun` + `Hono` + `ws` + `React 19 / Vite / Tailwind` + `Electron` 跨三端薄桌面壳 + 原生内置 `SQLite FTS5 trigram` + `sherpa-onnx-node` 三端预编译流式语音 + `OpenAI TS SDK` + `Octokit`） |
| **运行平台矩阵** | **Web / 手机 PWA 网页端（红米 K80 Android Chrome 及任意浏览器开箱即用）** ＋ **macOS** ＋ **Linux** ＋ **Windows**（同构可独立运行，多设备并用时走单主中枢汇聚 + 断网单向补传） |
| **存储与生态协同** | **「本地 7 天热窗（`<100MB`）＋ GitHub 私有库全量冷金库（Git 分支存文本 + Private Release Assets 存 `.opus` 原声）」**；在 Mac 上与 [DoraZoom](file:///Users/happy/Desktop/GitHub%20优化/Dorazoom) 通过 `~/.personal-context/events.jsonl` 零耦合时间轴重合，首次启动自动注册本机 AI Agent Skill |

---

## 1. 产品定位、生态职责边界与第一性设计公理

### 1.1 产品定位与核心目标

`DoraVoice` 是个人多模态上下文体系中的**跨平台听觉与口述流感知清洗内核**，同时提供**对标微信语音输入法的实时流式出字体验**。

它从用户最顺手的任意终端（红米 K80 等手机浏览器网页、Mac / Linux / Windows 电脑，未来平滑扩展至智能眼镜、录音豆、录音笔）采集口述语音，在输入过程中做到**文字显现速度与 AI 去“嗯/啊”清洗纠错速度全程紧跟说话速度**；同时将**原始录音波形、原封不动的逐字原话、清洗后的净文本、个人高频词汇与累计字数**按精确校准的**物理时间线索 `[t_start, t_end]`** 沉淀下来——由 **GitHub 私有仓库**承担全量永久原始资产，各设备本地仅保留轻量近期热窗口与毫秒级检索索引，供上层 AI Agent 与 `DoraZoom` 等数据按时间轴重合，支撑深层意图判断与未来需求预测。

### 1.2 第一性数据公理：模型能力包络与「可移植原始资产（Portable Work）」准则

依据模型能力包络演进规律（参见 *The Big Sleep Theory*, `arXiv:2612.38354` 对 **绑定型折旧工作 Tied Work** 与 **跨代保值可移植资产 Portable Work** 的区分），确立两条最高数据架构公理：

1. **全量保留「模型包络永远无法事后无中生有」的第一现场原始资产（Portable Ground Truth）**：
   再强的未来模型也无法穿越回过去还原你没录下的声音、说话时的犹豫停顿与语气重音、发生那一刻的毫秒级绝对物理时刻 `[t_start, t_end]` 以及当时的现场窗口。因此，**`24kbps Opus` 原始录音波形 + `verbatim_raw` 原封不动逐字底稿 + 分句毫秒级物理时间戳 + 客观设备/窗口现场状态**必须 100% 无损创建并永久归档至用户的 GitHub 私有冷金库。
2. **彻底砍掉入库时的「语义预处理（Tied Work）」**：
   用当下的小模型在入库时预打 `#主题标签`、预生成标题摘要或维护重型向量库，本质是有损压缩且随模型换代迅速贬值。持久化层严格遵循 **`Schema-on-Write` 极简客观事实入库（仅建零失真的内置 SQLite `FTS5 trigram` 全文与时间区间索引），`Schema-on-Read` 将一切跨项目总结、意图推理与需求预测留给读取那一刻最强的上层 AI Agent 现读现算**。

### 1.3 四方系统职责边界矩阵（Responsibility Matrix）

| 系统角色 | 核心生态位 | 严格负责的职责（Must Do） | 严禁越界的禁区（Must NOT Do） |
| :--- | :--- | :--- | :--- |
| **`DoraVoice`<br>（本项目）** | **跨端听觉传感器 ＋ 时间轴清洗与 GitHub 分层知识库** | 1. 跨网页（红米 K80 等）与 Mac/Linux/Win 采集语音并校准**真实发生物理时间 `[t_start, t_end]`**；<br>2. 实时 2-Pass 流式跟嘴出字，同速滤除“嗯/啊”、消解口头改口、修准同音词与标点（`clean_text`），一字不漏保留 `verbatim_raw` 与 `.opus` 原声；<br>3. 维护过滤后原始高频词汇记忆表与当次/今日/累计字数双账本；<br>4. 执行「本地 7 天热窗 + GitHub 私有库全量冷归档」分层同步、暴露 FTS5 时间轴检索导出、投递共享时间线并自动注册 Agent Skill。 | • 不读取或耦合 `DoraZoom` 截图代码；<br>• **不在入库时跑后台 LLM 生成摘要、标题或主观标签**；<br>• 不做跨项目综合意图猜测弹窗、待办轰炸或任务自动执行。 |
| **`DoraZoom`<br>（平行项目）** | **视觉注意传感器** | 捕获屏幕截图、红圈、箭头标注与局部 OCR 文本，打上精确 `[t_start, t_end]` 与前台窗口场景写入共享时间线并暴露视觉 Skill。 | • 不耦合任何语音采集或音频解码逻辑。 |
| **共享时间线底座**<br>`~/.personal-context/` | **跨模态时间重合坐标系** | 以 **UTC 绝对物理时间 `[t_start, t_end]`** 为唯一主键、POSIX `O_APPEND` 无锁文件为媒介，使同一时段（`±15s` 与 `5 分钟` Episode）的口述与截图自然对齐。 | • 不依赖私有二进制锁或强耦合进程通信。 |
| **上层 AI Agent**<br>*(Antigravity / Claude Code / Codex / 个人助理)* | **推理大脑（跨模态重合、意图判断与未来预测）** | 通过自动注册的 `doravoice` Skill 与 `dorazoom` Skill 按时间窗口与关键词拉取多模态原始上下文：<br>1. **判断当下真实意图**（结合某时刻的红圈截图 + 当下口述原话）；<br>2. **预测未来需求**（基于近期连续口述线索主动筹备资料、方案或代码）。 | • 不介入底层麦克风收音、流式信号处理与 GitHub 归档同步。 |

### 1.4 严格「不做清单（Negative Scope）」

- **N1 不接管操作系统底层拼音输入法（如 macOS `IMKit` / Windows TSF）**：独立运行，彻底规避系统输入法卡死与终端 PTY 预编辑截断。
- **N2 不做“选中文字语音下达改写指令（Command Mode）”**：坚守“按下说话 = 忠实流式输出你自己的话”的微信语音输入法级纯粹直觉。
- **N3 不做后台 LLM 预打标、预摘要、重型向量数据库与多主库双向 CRDT 同步**：用「单主中枢汇聚 + GitHub 冷归档」彻底消灭分布式数据库冲突复杂度。
- **N4 不引入需要跨平台现场编译（`node-gyp` / Rust / C++ 手工构建）的脆弱依赖**：全线选用运行时内置模块或三大系统官方预编译包，`bun install` / `pnpm install` 一次即跑通 Mac、Linux、Windows。
- **N5 不做 24×7 全天候无感环境偷听**：严守用户显式触发边界（网页按钮 / 桌面快捷键 / 投递接口）。

---

## 2. 多端体验流程与交互状态机规格

### 2.1 多端部署与组网拓扑（Hub-and-Spoke ＋ 同构独立可跑）

同一套 TypeScript 代码同时支持两种运行方式：
1. **任意单机独立运行**：在 Mac、Linux 或 Windows 任一机器上启动，本机浏览器或 Electron 桌面壳直接闭环完成收音、流式识别、本地热存与 GitHub 冷归档。
2. **多设备日常协同（零冲突单主中枢汇聚）**：指定一台主力节点作为中枢（例如日常跑在你的 **Mac** 或 24h 在线的 **Linux** 主机上，通过局域网或 Tailscale 受信任 HTTPS 暴露端点）：
   - **红米 K80（Android Chrome 网页 PWA）**、**Windows 电脑**、**Linux 桌面**、**Mac 本机**扫码或配置同一中枢地址即可接入；
   - 所有终端说的每一句话**实时汇入中枢的同一个时间轴知识库**（若中枢在 Mac 上则零延迟同步写入本机 `~/.personal-context/events.jsonl` 与 `DoraZoom` 对齐；若中枢在 Linux 上，Mac 客户端自动增量拉取文本事件补写本机 `events.jsonl`）。

### 2.2 网页端 / 红米 K80 PWA 体验规格（`packages/web`）

针对 **红米 K80（Android Chrome）** 与全平台桌面浏览器深度优化：
1. **开箱即用与全屏 PWA**：支持一键“添加到主屏幕”独立全屏运行，扫码一次即持久化保存高熵 Bearer 鉴权 Token。
2. **低延迟流式收音与防息屏**：
   - 按下大录音按钮（或桌面网页按空格/快捷键）立即通过 `AudioWorklet` 采集 `16kHz` 单声道音频帧经 WebSocket（`100ms` 步进）实时上送，同时本地录制 `24kbps Opus` 归档流；
   - 录音期间自动激活 `navigator.wakeLock.request('screen')` **防止红米 K80 屏幕自动息屏断麦**；
   - 屏幕实时以 `< 180ms` 响应逐字浮现**浅墨草稿字**，随 Pass 2 清洗平滑转为**深墨去“嗯/啊”定稿字**，底部实时跳动「本次字数 · 今日字数 · 累计总字数」，停录后支持**一键复制净文本**，也可直接在网页内全文检索历史时间线与按需流式回放 GitHub 冷归档录音。
3. **断网离线暂存与真实时间戳单向补传（IndexedDB Offline Queue）**：
   - 当红米 K80 在电梯/户外断网或中枢未开机时，网页无缝切入**本地离线录音队列**：在按下录音键的同一毫秒锁死手机硬件时钟的 **UTC 真实物理录制时间 `t_start` 与 `t_end`** 连同 Opus 音频存入浏览器 `IndexedDB`；
   - 网络一恢复，后台按录制顺序自动静默补传至中枢转写入库，时间轴精确锚定在**当时说话的那一秒**，绝不误记为补传时刻。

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

- **双栖全局热键**：通过跨 Mac / Windows / Linux 预编译的 `uiohook-napi` 监听全局按键按下与松开（默认右 `Option / Alt` 或鼠标侧键 `Mouse4`，支持自定义录制）。
- **非焦点流式胶囊窗**：Electron 透明无边框悬浮面板（macOS `type: 'panel', focusable: false`；Windows/Linux `focusable: false, alwaysOnTop: true`），**全程绝不抢夺当前聊天框或 IDE 的键盘焦点**；已锁定的深墨前缀严禁整行回滚乱闪。
- **保护目标软件 `Cmd/Ctrl+Z` 与蓝牙音质**：说话中途绝不往目标窗口塞半成品字；收口瞬间备份系统剪贴板 $\to$ 一次性原子粘贴 `clean_text`（终端窗口自动剥离末尾换行防误执行） $\to$ 动态延迟还原原剪贴板，确保**按一次 `Cmd/Ctrl+Z` 即可整段干净撤回**；音频采集默认提供**「连接蓝牙耳机时优先锁定内置物理麦克风」**开关防止蓝牙切通话窄带降质。

---

## 3. 纯 TypeScript 全栈架构与双算力 2-Pass 流式引擎

### 3.1 Monorepo 模块架构与零编译坑组件选型表

```mermaid
flowchart TB
    subgraph CLIENTS["全平台客户端层 (100% 共享 React 流式组件)"]
        WEB["网页端 / 红米 K80 PWA (packages/web)<br/>React 19 + Vite + Tailwind · AudioWorklet · WakeLock · IndexedDB 离线补传"]
        DESK["跨三端桌面壳 (packages/desktop — Mac / Linux / Win)<br/>Electron + uiohook-napi 全局热键 · 非焦点流式胶囊 · 剪贴板事务原子粘贴"]
        ING["外部音频投递网关 (POST /api/v1/ingest)<br/>兼容快捷指令及未来智能眼镜 / 录音豆 / 录音笔批量或流式接入"]
    end

    subgraph SERVER["TypeScript 核心中枢服务 (packages/server & packages/core — Node 24 / Bun)"]
        GW["Hono HTTP API + ws 实时音频流网关 (LAN / Tailscale HTTPS + Token 鉴权)"]
        P1["Pass 1：sherpa-onnx-node 流式声学底座 (Mac/Linux/Win 官方预编译)<br/>80~120ms 步进跟嘴冒字 + lexicon.json 热词偏置 (或可选全云端流式语音 API)"]
        P2["Pass 2：句级重打分 + ITN + 滑窗精修协调器 (编辑距离防篡改护栏)<br/>OpenAI TS SDK 统一 SSE 流式路由：外部 API / Magpie ⇄ 本地离线 Ollama / llama.cpp<br/>超时 >800ms 或断网无感回退本地底座"]
        HOT["本地极轻热存储层 (~/.doravoice/)<br/>内置 node:sqlite / bun:sqlite (FTS5 trigram 中文毫秒级检索)<br/>最近 7 天热 .opus 缓存 · lexicon.json 词库 · stats.json 字数账本"]
        SYNC["GitHub 冷热分层同步器 (Octokit 无状态 API，本地零 .git 膨胀)<br/>SHA-256 校验推 JSONL/MD 入私有库分支 + 挂 .opus 入同库 Private Release Assets<br/>上传确认后自动驱逐本地 >7 天旧音频"]
        GW --> P1 --> P2 --> HOT --> SYNC
    end

    GH[("GitHub 私有冷金库仓库<br/>Git 分支：全量 JSONL / MD / 词库<br/>Private Releases：全量 24kbps .opus 原声")]
    CLI["单文件 Agent CLI (packages/cli -> doravoice)<br/>bun build --compile 跨三端单二进制 · 首次启动自动注册 9 大 AI 宿主 Skill"]

    WEB <-->|"WSS 100ms 帧流 / 离线补传"| GW
    DESK <-->|"本地回环 IPC / WSS"| GW
    ING -->|"音频 + X-Recorded-At 物理时间戳"| GW
    SYNC <-->|"HTTPS REST API"| GH
    CLI -->|"只读毫秒查询 FTS5 + 按需拉取冷数据 + 写审计日志"| HOT
```

| 架构层次 | 选定 TypeScript 技术组件 | 架构选型依据（零编译暗坑验证） |
| :--- | :--- | :--- |
| **运行时与包管理** | `Node.js 24 LTS` / `Bun 1.3+`（Workspace Monorepo） | 本机已实装，前后端、桌面主进程与单文件 CLI 100% 语言统一。 |
| **Web / 流式服务层** | `Hono` + `ws` | 超轻量标准 Web Fetch 架构，同时兼容 Node、Bun 与未来边缘部署。 |
| **本地数据库与全文检索** | 运行时原生内置 **`node:sqlite` / `bun:sqlite` (`FTS5 trigram`)** | **已真机实测自带 `FTS5 + trigram` 中文全文索引**，彻底省掉 `better-sqlite3` 跨三端 `node-gyp` C++ 编译报错。 |
| **Pass 1 流式语音识别** | **`sherpa-onnx-node`**（+ 可选云端流式语音 WebSocket） | 官方预编译 `macOS / Linux / Windows` 二进制，`~220MB` 内存跑中英流式 `Paraformer` + `CT-Transformer` 标点 + 热词偏置。 |
| **Pass 2 双算力精修层** | **`openai` TS SDK / Vercel AI SDK** | 一套标准 OpenAI 兼容 `SSE` 流式代码无缝切换 **外部 API（DeepSeek/千问/豆包/Gemini/Magpie）** 与 **本地离线 `Ollama / llama.cpp`**。 |
| **Opus 音频压缩编码** | 网页端原生 `MediaRecorder (opus)` + 服务端 WASM `Opus` | 跨三端零 `ffmpeg` 外部安装依赖，直出 `24kbps` 高清人声 `.opus`（1 小时仅 `10.8 MB`）。 |
| **GitHub 冷热分层引擎** | **`@octokit/rest`**（纯 HTTPS REST 调用） | 无需本地安装 `git` 或拉取庞大 `.git` 历史对象，直接操作私有库分支文件与 Release Assets。 |
| **桌面壳与全局热键** | `Electron` + `uiohook-napi` | 成熟覆盖 Mac / Win / Linux 非焦点悬浮胶囊窗与全局按键按下/松开状态机。 |
| **Agent Skill 单文件 CLI** | `bun build --compile` $\to$ `doravoice` | 直接将 TS 编译为 Mac / Linux / Win 独立原生可执行文件，自动注册至本机 AI 工具。 |

### 3.2 对标微信语音输入法的「2-Pass 流式级联」与编辑距离护栏

1. **Pass 1（`<150ms` 跟嘴出字）**：音频流以 `80~120ms` 步进喂入 `sherpa-onnx-node`（挂载 `lexicon.json` 个人高频词汇热词权重），实时向客户端推送 `provisional` 浅墨字流；静音与底噪由 VAD + `-38 dBFS` 持续发声帧门限短路拦截。
2. **Pass 2（句级滑窗精修：去“嗯/啊”、消解改口、同音纠错、自然标点）**：
   - 每逢语义微停顿（`260~350ms`）或凑满一句，异步将最近 1~2 句未锁定窗口交由用户选定的 **「本地离线 Model（Ollama / 内置 2-Pass 标点+ITN）」** 或 **「接入 API（SSE 流式）」** 精修，耗时控制在 `80~250ms` 内，实现你说下半句时上半句已无感洗净固化为 `committed` 深墨字。
   - **严格受限清洗规则（防 AI 改写腔护栏）**：
     - 仅允许：① 剔除无意义发声停顿词（`嗯、啊、呃、唔、噢` 及结巴叠词），**100% 保护句尾有语义态貌语气词 `{了, 呢, 吧, 吗, 呀, 哈, 嘛, 哦, 啦, 呗}`**；② 消解显式口头改口（`“周三，啊不对周四” → “周四”`）；③ 结合语境与词库修正同音错字及 `ITN` 数字规整；④ 动态补齐自然标点；
     - **算法硬护栏**：比对精修输出与声学原词，若剔除语气词与改口区间后的非同音字符篡改率 `> 35%` 或凭空新增子句，立即拦截越界输出并回退至本地确定性去语气词结果；若 API 首包超过 `800ms` 或断网，当句自动无缝降级至本地离线底座。

---

## 4. 「本地 7 天热窗 ＋ GitHub 私有库冷金库」分层存储与导出规格

### 4.1 冷热分层架构与自动驱逐协议（Local `< 100 MB` Forever）

为同时满足 **“全量最原始数据（原声 + 双轨原话）永久不丢”** 与 **“各台运行设备本地只承担极少数据”**，存储层采用严格的冷热两级生命周期：

1. **第一级：设备本地极轻热区（`~/.doravoice/`，目录 `0700` / 文件 `0600`）**
   - **永久驻留的极轻元数据（每年仅 `~4 MB`）**：
     - `index.sqlite`：内置 SQLite `FTS5 (tokenize='trigram')` 全文虚拟表 + `(t_start_ms, t_end_ms, device_kind, app_id)` 复合时间索引（存全量时间轴文本、时间戳与 GitHub 远程音频指针，确保本机 Agent 查任何历史时期的口述均 **`≤ 10ms` 离线秒出**）；
     - `lexicon.json`（过滤后原始高频词汇记忆表 + 退格纠偏词典）与 `stats.json`（**当次字数 / 今日字数 / 历史累计总字数**双账本）；
     - `handoff/latest.json`（最新口述快照）。
   - **滚动驻留的本地热数据（默认保留最近 `7 天`，可配 `3~30 天`）**：
     - `hot-audio/YYYY-MM-DD/<id>.opus`：最近 7 天的 `24kbps Opus` 原声缓存（约 `10~50 MB`）与本地未同步缓冲队列 `outbox/`。
2. **第二级：GitHub 私有仓库全量冷金库（承担 95%+ 历史原始体积，本地零 `.git` 目录）**
   - 用户在设置中配置私有仓库（如 `<user>/doravoice-vault`）与 Fine-grained GitHub PAT（加密存于系统凭据库 Keychain / Secret Service）：
   - **文本时间轴入 Git 分支**：后台同步器按日聚合新增记录，经 `Octokit` 幂等写入仓库分支的 `utterances/YYYY/MM/YYYY-MM-DD.jsonl`、`daily-md/YYYY-MM-DD.md`、`lexicon.json` 与 `stats.json`（在 GitHub 网页上可直接按日期浏览 Markdown 时间线）；
   - **`.opus` 原声挂同库 Private Release Assets（永不撑爆 Git 仓库）**：后台同步器按月自动创建私有 Release（Tag 如 `audio-2026-12`），将每条 `.opus` 原声作为 Release Asset 上传，校验远端字节数与本地计算的 **`audio_sha256`** 完全一致后，将返回的 `github_asset_id` 写入本地 `index.sqlite`；
   - **安全冷驱逐（Eviction）**：每日定时扫描本地 `hot-audio/`，**凡满足「距今 `> 7 天` 且 `github_asset_id` + `audio_sha256` 已校验归档成功」的本地 `.opus` 文件自动从本机删除**（未完成上传或未配 GitHub 时绝不误删本地原声！）；当用户或未来多模态模型需要重听 7 天前的某条录音时，凭 `github_asset_id` 经 GitHub API 秒级按需流式拉回。

### 4.2 异构设备真实发生时间校准与现场防串台规则

1. **真实物理发生时间死锁**：`[t_start, t_end]` 永远锚定**说话发生那一刻的硬件 UTC 时间**（实时流取首尾帧采集时刻；红米 K80 离线补传取按下按钮瞬间写入 `IndexedDB` 的时刻；`/api/v1/ingest` 取 `X-Recorded-At` 或音频容器创建时间），上传或同步时刻仅记入 `ingested_at`，确保事后补传的语音仍能与当时的 `DoraZoom` 截图严丝合缝重合。
2. **现场窗口防串台**：仅当音源来自本机桌面快捷键，或来自手机网页且桌面正处于亮屏活跃操作态（`≤ 120s` 内有键鼠活动）时，才记录前台窗口 `app_id / app_name / window_title`；若用户在户外用红米 K80 说话而电脑处于锁屏或远程闲置态，`scene.state` 严格标记为 `"remote_mobile"` 且窗口置空，杜绝误挂陈旧电脑窗口名。

### 4.3 极简原始时间轴记录 Schema（`doravoice-utterance/v1`，零 LLM 废标签）

```json
{
  "schema": "doravoice-utterance/v1",
  "id": "utt_0195c8a4f210",
  "t_start": "2026-12-26T11:30:10.120Z",
  "t_end": "2026-12-26T11:30:18.450Z",
  "ingested_at": "2026-12-26T11:30:18.520Z",
  "duration_ms": 8330,
  "device": {
    "kind": "mobile_web",
    "model": "Redmi K80 (Chrome Android)"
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
      "t_abs_start": "2026-12-26T11:30:10.120Z",
      "t_abs_end": "2026-12-26T11:30:14.330Z",
      "raw": "嗯，这个登录接口，啊不对是刷新 Token 的接口，",
      "clean": "这个刷新 Token 的接口，"
    },
    {
      "t0_ms": 6060,
      "t1_ms": 8330,
      "t_abs_start": "2026-12-26T11:30:16.180Z",
      "t_abs_end": "2026-12-26T11:30:18.450Z",
      "raw": "每次断网都会死循环。",
      "clean": "每次断网都会死循环。"
    }
  ],
  "counts": {
    "verbatim_chars": 32,
    "clean_chars": 21
  },
  "audio": {
    "tier": "cold_github",
    "local_rel_path": null,
    "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
    "bytes": 24990,
    "github_release_tag": "audio-2026-12",
    "github_asset_id": 219847512
  },
  "redacted_count": 0
}
```

### 4.4 词汇记忆、字数统计与多格式导出

- **词汇自记忆（`lexicon.json`）**：利用 `Intl.Segmenter('zh-CN', { granularity: 'word' })` 原生标准分词器提取 `clean_text` 中的高频实词、中英技术术语与上屏后 `15s` 用户退格修正词（过滤单字虚词与跨词残片），累计词频 `freq` 并实时注入 `sherpa-onnx-node` 热词偏置，越说越准。
- **字数双账本（`stats.json`）**：持久化统计**本次说了多少字（净字数 / 原声毛字数）**、**今日字数**、**历史累计总字数**与累计口述总时长。
- **带时间戳一键导出**：网页端、桌面设置页与 `doravoice export` 均支持按时间范围 / 设备 / 窗口 / 关键词导出为 **Markdown 时间线（`.md`，支持自动镜像至本地 Obsidian 目录）**、**`JSONL`** 与 **`CSV`**。

---

## 5. 跨项目时间轴重合、闭式隐私与首次启动自动注册 Agent Skill

### 5.1 闭式隐私红线（Fail-Closed Privacy）

1. **密码与安全输入态零落盘**：在桌面端检测到系统安全输入态（如 macOS `IsSecureEventInputEnabled` / 密码框）或前台为密码管理器（1Password / Bitwarden / Keychain / KeePassXC 等）时，**强制禁止音频落盘、禁止入库与上传 GitHub**。
2. **闭式脱敏与读取审计**：在 TypeScript `packages/core` 中完整实现与 `DoraZoom` [SecretTextRedactor.swift](file:///Users/happy/Desktop/GitHub%20优化/Dorazoom/Sources/DoraZoomContextCore/SecretTextRedactor.swift) 同构的正则脱敏器（覆盖 Private Key、JWT、各类 `sk-* / AIza* / ghp_*` API Keys、Bearer Token、`password/token/secret=` 赋值、邮箱与手机号）：
   - 写入 `~/.personal-context/events.jsonl` 前及所有 CLI 向 Agent 返回结果前强制执行 `[REDACTED:*]` 脱敏（`--query` 在脱敏后文本上匹配，防探测泄露）；
   - 每次 AI Agent 调用 CLI 读取知识库，均以 `0600` 权限向 `~/.personal-context/audit.jsonl` 追加审计记录。

### 5.2 与 `DoraZoom` 零改动互通 `~/.personal-context/events.jsonl`

在运行 `DoraZoom` 的 Mac 节点上，每条入库语音经脱敏后以 POSIX `O_APPEND`（单次 `fs.writeSync` `≤ 3800 bytes`，权限 `0600`）写入 `~/.personal-context/events.jsonl`：

```json
{
  "schema": "personal-context/v1",
  "id": "evt_0195c8a4f210",
  "t_start": "2026-12-26T11:30:10.120Z",
  "t_end": "2026-12-26T11:30:18.450Z",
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

> 已核验本机 `DoraZoom 1.5.0` 的 [TimelineAnalyzer.swift](file:///Users/happy/Desktop/GitHub%20优化/Dorazoom/Sources/DoraZoomContextCore/TimelineAnalyzer.swift#L574-L582) 优先读取 `focus.emphasized_text`：无需修改 `DoraZoom` 任何代码，`dorazoom timeline` 即自动将 `±15s` 内的红米 K80 / Mac 口述与屏幕红圈截图关联渲染为 `Aligned speech (±15s)`。

### 5.3 `Auto-register Agent Skill on First Launch` 与跨三端 `doravoice` CLI

1. **首次启动自动注册引擎**（跨 Mac / Linux / Windows 适配）：
   - 通过 `bun build --compile` 产出免运行时依赖的单文件 CLI `doravoice`，并自动维护用户 PATH 入口（Mac/Linux 下软链 `~/.local/bin/doravoice`，Windows 下写入 `%USERPROFILE%\.local\bin\doravoice.exe`）；
   - 服务或桌面端首次正式启动时，按宿主锚点目录存在性自动向已安装的本地 AI 工具（`~/.agents/skills`、`~/.claude/skills`、`~/.codex/skills`、`~/.cursor/skills`、`~/.gemini/config/skills`、`~/.gemini/skills`、`~/.config/opencode/skills`、`~/.windsurf/skills`、`~/.dsh/skills`）幂等注册带 `managed_by: "doravoice"` 与 `content_sha256` 校验的 Thin-Shell `SKILL.md`（`< 2 KB`，绝不覆盖用户手改文件）。
2. **`doravoice` CLI 供 Agent 做跨模态重合与未来需求预测的核心命令**：
   - `doravoice skill`：打印实时健康度、本地热区/GitHub 冷归档同步状态、累计总字数与完整命令手册（末尾哨兵 `[doravoice:skill] end of guide`）；
   - `doravoice latest [--count N] [--verbatim] [--json]`：读取最近口述；
   - **`doravoice window [--around <ISO8601> --radius 30s] | [--from <ISO> --to <ISO>] [--verbatim] [--json]`**：按物理时间窗口精确提取某张截图或某个事件前后的全部分句原话；
   - `doravoice search <query> [--since 24h|7d|30d|all] [--device <kind>] [--app <id>] [--limit 20] [--verbatim] [--json]`：基于内置 SQLite `FTS5 trigram` 毫秒级全文检索全量历史口述；
   - `doravoice timeline [--minutes 60] [--with-visual] [--json]`：按 5 分钟 Episode 输出语音（及关联视觉截图）时间线；
   - `doravoice stats [--json]` / `doravoice lexicon [--top 50] [--json]` / `doravoice export --format md|jsonl|csv --out <path>`；
   - `doravoice sync [--now] [--json]`（手动触发一次 GitHub 冷归档同步与过期热音频清理）与 `doravoice skills sync|status|uninstall`。

---

## 6. Demo 交付质量门禁（SLA）与四步实施路线

### 6.1 核心验收硬指标（Acceptance SLAs）

1. **多端开箱即跑验证**：同一套仓库在 **Mac、Linux、Windows** 上 `bun install && bun run dev` 零 C++ 编译报错直接启动；**红米 K80（Chrome）** 打开局域网 / Tailscale 网页即可流式录音看字、防息屏不断流，断网连录 5 条后恢复网络自动按原始录制时间戳准确补传。
2. **微信输入法级实时流式手感**：首字上浮延迟 **`P95 ≤ 180ms`**；停嘴至定稿输出 **`P95 ≤ 280ms`**；无意义语气词（“嗯/啊/呃”）滤除率 **`≥ 95%`**，句尾有语义语气词（“了/呢/吧/吗”）误删率 **`= 0%`**，AI 擅自扩写改写句式率 **`= 0%`**；桌面焦点粘贴支持**单次 `Cmd/Ctrl+Z` 整段撤回**，无焦点时零盲贴静默入库。
3. **GitHub 冷热分层与零膨胀验证**：配置 GitHub 私有库后，新增口述自动同步 `JSONL/MD` 至仓库分支并挂载 `.opus` 至同库 `Private Release Assets`（SHA-256 一致）；模拟超过 7 天的已同步音频自动从本地磁盘驱逐，本地目录总占用恒定 **`< 100 MB`**（不含离线模型权重），且网页端仍可按需点击流式回放冷归档音频。
4. **跨项目重合与 Agent Skill 验证**：50,000 条记录下 `doravoice search / window` 延迟 **`≤ 10ms`**；首次启动自动注册本机已安装 AI 宿主 `SKILL.md`；在 Mac 上与 `DoraZoom` 截图 `±15s` 自动对齐且凭证文本 100% 闭式脱敏为 `[REDACTED:*]`。

### 6.2 Demo 四步极速落地路线（Implementation Roadmap）

- **Step 1 — TypeScript 核心引擎与 Web/红米 K80 流式闭环（`packages/core` + `packages/server` + `packages/web`）**：
  搭好 Monorepo，接入 `sherpa-onnx-node` 流式声学与 OpenAI 兼容 SSE / 本地 `Ollama` 双算力滑窗精修（含去“嗯/啊”与防篡改护栏），跑通内置 `SQLite FTS5 trigram`、双轨 `JSONL`、词频与累计字数账本，率先在 **电脑浏览器 ＋ 红米 K80 网页端**（含 `WakeLock` 与 `IndexedDB` 离线补传）完整跑通实时边说边显与历史搜索导出。
- **Step 2 — GitHub 私有库冷热分层同步器（`Octokit` Tiered Sync）**：
  实现无 `.git` 本地负担的 GitHub 分支文本同步 + `Private Release Assets` `.opus` 原声归档、SHA-256 校验与本地 `> 7 天` 热音频自动驱逐 + 远程按需回放流。
- **Step 3 — 单文件 `doravoice` CLI、9 宿主自动注册 Skill 与 `DoraZoom` 时间线互通（`packages/cli`）**：
  用 `bun build --compile` 产出跨三端 `doravoice` 二进制，接通 `SecretTextRedactor`、`~/.personal-context/events.jsonl` 原子追加与首次启动自动注册 Skill，在 Antigravity / Claude Code 中实测跨项目时间窗口拉取。
- **Step 4 — 跨 Mac / Linux / Windows 薄 Electron 桌面快捷键与非焦点胶囊壳（`packages/desktop`）**：
  封装 `uiohook-napi` 全局热键、非抢焦点透明流式胶囊窗、前台窗口场景标记与有无焦点智能分流（单步 `Cmd/Ctrl+Z` 原子粘贴），完成四端全链路验收。
