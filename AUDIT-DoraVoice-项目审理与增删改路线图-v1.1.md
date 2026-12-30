# DoraVoice 项目审理报告与增删改路线图（v1.1）

| 文档属性 | 定义 |
| :--- | :--- |
| **文档目标** | 对当前已跑通 44/44 验收的 `doravoice` 代码库做一次基于第一性原理与真机实测的全面体检，明确**增、删、改、冻结**清单，作为升级至 `v1.1` 的施工底稿 |
| **审理日期** | `2026-12-27` |
| **审理基线代码** | [doravoice](file:///Users/happy/Desktop/ai%20语音/doravoice)（`v1.1` 演进完成，`bun run verify:atomic` **48/48 PASS**，`p0_blockers=0`） |
| **上位参照文档** | [PRD-DoraVoice-产品级需求与架构规格书-v1.0.md](file:///Users/happy/Desktop/ai%20语音/PRD-DoraVoice-产品级需求与架构规格书-v1.0.md)（只读基线）、[ACCEPTANCE-DoraVoice-原子级验收标准与验证矩阵-v1.0.md](file:///Users/happy/Desktop/ai%20语音/ACCEPTANCE-DoraVoice-原子级验收标准与验证矩阵-v1.0.md)（只读基线） |
| **v1.1 同步产出** | [PRD-DoraVoice-产品级需求与架构规格书-v1.1.md](file:///Users/happy/Desktop/ai%20语音/PRD-DoraVoice-产品级需求与架构规格书-v1.1.md)、[ACCEPTANCE-DoraVoice-原子级验收标准与验证矩阵-v1.1.md](file:///Users/happy/Desktop/ai%20语音/ACCEPTANCE-DoraVoice-原子级验收标准与验证矩阵-v1.1.md)、[ios-shortcut-guide.md](file:///Users/happy/Desktop/ai%20语音/doravoice/docs/ios-shortcut-guide.md) |
| **论文证据库** | [research/研究结论汇总.md](file:///Users/happy/Desktop/ai%20语音/research/研究结论汇总.md)（精选保留 4 篇 arXiv PDF + `RFC 6716` 规范原文，已剔除 2 篇冗余文献） |
| **本次状态** | **Milestone A（`P0-1/0-2/0-3`）、Milestone B（`P1-1/P1-2`）、Milestone C（`P1-3/P2-1`）100% 完成并通过 Gate 1 全绿验收**（`bun run typecheck` 0 errors、`bun run build` PASS、`dist/doravoice` 冷启动 `<= 35ms`、`bun run verify:atomic` `48/48 PASS`、`P2-1` 止血 `~18 <= 30` 行；`v1.0` 基线文档保持只读未改） |

---

## 1. 审理准则与硬件基线更新

### 1.1 最高审理标尺（基于 *The Big Sleep Theory*, `arXiv:2612.38354`）

论文将 AI 时代的工程投入严格分为两类：

- **Portable Work（可迁移资产，复利递增 → 立刻做、优先级最高）**：原始声波、精确物理时间戳 `[t_start, t_end]`、跨模态共享时间轴（与 `DoraZoom` 截图对齐）、零摩擦采集入口、**可重算（Reprocessable）架构**。模型每 ~2.5 个月能力成本腰斩一次，越原始的数据在未来强模型上重算越值钱。
- **Tied Work（绑定当代弱模型的折旧劳动 → 明确冻结/止血，不重投入）**：为弥补当前 24.5 MB 小模型或弱清洗器短板而写的复杂正则树、提示词雕花、手工标点启发式规则、微调权重。

因此本次审理的一票否决原则是：
> **凡是能提升“原始数据纯度、留存可靠性、采集零摩擦、未来无损重算能力”的项排进 P0/P1；凡是只在今天小模型上雕花的项一律压缩为轻量止血或直接冻结。**

### 1.2 真实硬件基线切换

- **旧基线（v1.0）**：假设“红米 K80 Android Chrome + Mac”为主力组合。
- **新基线（v1.1）**：实际主力为 **iPhone（Safari / Chrome PWA + iOS 快捷指令）+ Mac**，代码架构继续保持跨平台兼容（Android / Linux / Windows 可平滑接入，但不再以红米 K80 作为唯一文案与默认假设）。

### 1.3 首条真机样本实证（`utt_98ca146882b0`）

通过 Tailscale Serve 私有 HTTPS（`https://happymacbook-pro.tail7ee21b.ts.net:8443` → `127.0.0.1:47820`）已成功收到第一条真实 iPhone 录音并全链路落盘：

| 字段 | 实测值 |
| :--- | :--- |
| **ID / 时间** | `utt_98ca146882b0`（`2026-12-27 11:53:00.008` → `11:53:13.778`，时长 `13.77s`） |
| **设备** | `mobile_web` / `iPhone Chrome` |
| **`verbatim_raw`** | `你好 [pause:2000ms] 我是 [pause:3300ms] 那个嗯 那个` |
| **`clean_text`** | `你好。我是。那个嗯。那个。`（`removed_fillers: []`） |
| **落盘音频** | [utt_98ca146882b0.opus](file:///Users/happy/.doravoice/hot-audio/2026-12-27/utt_98ca146882b0.opus)（`32.6 KB`，SHA-256 已记录） |
| **共享时间轴** | 已写入 [events.jsonl](file:///Users/happy/.personal-context/events.jsonl#L301) 第 301 行（`modality: "speech"`，`producer: "doravoice"`） |

这条样本直接暴露出 **4 个真实问题**（单元测试全绿时不会显现）：
1. **`zh-14M` 单语中文疑漏英文/轻声词**：`02.1s–04.9s` 出“我是”，紧接着 `04.9s–07.5s` 空白 `2.6s` 无字，随后才出“那个嗯”。
2. **口水词漏洗 + 停顿句号过碎**：`"那个嗯"`、`"那个"` 未被滤除，每个停顿都被硬加句号切成 4 句。
3. **iPhone 网页无法直接播放历史原声**：服务端 `GET /api/v1/audio/:id` 固定返回 `audio/ogg`，iOS Safari/Chrome（WebKit）`<audio>` 原生不播 Ogg。
4. **Tailscale 离线时补传不感知 + iPhone 锁屏断麦**：`tailscale status` 显示 iPhone 于 `18:40` 离线后，新说的话无法实时回传；网页端一旦锁屏或切微信，iOS 会迅速挂起麦克风。

### 1.4 研究资料库（`research/`）维护规则

1. **只下载/保留对本项目直接有用的原文**：仅收录直接锁定或改变 DoraVoice 架构与参数决策的论文/标准，冗余或泛综述文献一律不下载、已覆盖的立即剔除。
2. **有用结论集中写进同一个 `.md`**：`research/` 下仅保留唯一的 [研究结论汇总.md](file:///Users/happy/Desktop/ai%20语音/research/研究结论汇总.md) 汇总原文直采的定量证据与工程落点，不拆分散落笔记或额外 `README.md`；每次增删文献同步留痕。

---

## 2. 全项目现状体检总表

| 模块 | 当前状态 | 已打通（真实可用） | 真实缺陷 / 缺口 |
| :--- | :---: | :--- | :--- |
| **`packages/core/storage`** | **基本打通，缺可重算** | 内置 SQLite `FTS5 trigram`、`JSONL`、字数双账本、词频表、纯 TS `oggOpus.ts` 编解码（无 `ffmpeg`） | 1. 无**衍生层重算写回接口**（改文本不改原声与物理时间）；<br>2. Schema 缺 `derivation` 模型溯源字段；<br>3. [oggOpus.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/core/src/storage/oggOpus.ts#L121-L137) 写死 `sampleRate: 16000`、`bitrate: 24000`、`application: 'voip'` |
| **`packages/core/asr`** | **已跑通，单语短板** | `sherpa-onnx-streaming-zipformer-zh-14M` INT8（24.5 MB）流式首包 `23.4ms`、RSS 增量 `110.4MB`；保留 `SenseVoice` 回退 | 1. 主力单语中文不擅长中英混说；<br>2. 尚未把本机已有的 `SenseVoice`（支持中英混说）接成**事后异步/离线重算引擎** |
| **`packages/core/refine`** | **有缺陷（冻结深挖）** | `DeterministicCleaner` 过单测；`RefineEngine` 兼容 OpenAI SSE + 800ms 超时降级 | 真机样本 `"那个嗯 那个"` 漏洗（[deterministicCleaner.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/core/src/refine/deterministicCleaner.ts#L70-L120) 未覆盖独立 `"那个嗯"` / `"那个"`）；每个端点停顿被强加句号 |
| **`packages/core/github`** | **逻辑完备，未接调度** | `OctokitGitHubColdVault` 分支文本同步、Private Release `.opus` 上传与 SHA-256 校验、>7 天冷驱逐均通过验收 | [app.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/server/src/app.ts#L190-L198) 仅靠构造入参 `opts.githubConfig` 初始化，**未从持久化配置文件读取，也无后台定时同步/驱逐任务** |
| **`packages/server`** | **主链路打通，缺真机便利** | Hono + `ws` 流式网关、Token 鉴权、Tailscale HTTPS 反代、`/api/v1/ingest` 幂等补传、`events.jsonl` 实时追加 | 1. [app.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/server/src/app.ts#L621-L664) `GET /api/v1/audio/:id` 仅返 `audio/ogg`，iOS 无法直接播；<br>2. [app.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/server/src/app.ts#L280-L282) `/api/v1/ingest` 未支持 iPhone 语音备忘录/快捷指令产出的 `m4a/mp4`；<br>3. [index.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/server/src/index.ts#L20-L50) 启动时**未触发首次自动注册 Skill**；<br>4. 无 `launchd` 开机常驻，当前仅靠临时后台会话进程存活 |
| **`packages/web`** | **已适配 iOS，缺原话/原声闭环** | `primeAudioContext()` 手势解锁、跳过 iOS `MediaRecorder` 回退 `pcm_s16le`、WakeLock、IndexedDB 离线队列、`sw.js` `v2` | 1. [App.tsx](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/web/src/App.tsx#L789-L830) 历史卡片**看不到 `verbatim_raw`（含 `[pause]`）**，只能看 `clean_text`；<br>2. [App.tsx](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/web/src/App.tsx#L73-L75) 无云端 API Key 时默认 `cloud_with_local_fallback` 易误导；<br>3. [recorder.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/web/src/audio/recorder.ts#L114-L120) 硬开 `echoCancellation / noiseSuppression / autoGainControl`，会压损部分原始声学信息；<br>4. 文案仍写死“红米 K80” |
| **`packages/desktop`** | **重点缺口：未接真麦** | 状态机、热键防误触、非焦点悬浮胶囊、剪贴板事务原子粘贴、`osascript` 窗口识别均已编写并过单测 | [main.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/desktop/electron/main.ts#L265-L295) 中 `preRollRing.startMicStream()` **尚未接入真实麦克风 PCM 采集流**（`drainPreRoll()` 为空，也无持续 `sendPcm16`），Mac 桌面端当前按热键录不到真声 |
| **`packages/cli`** | **命令可用，未安装注册** | `latest / window / search / timeline / stats / lexicon / export / sync / skills / doctor` 11 条命令均可运行 | `doctor` 实测 `~/.local/bin/doravoice` 及 8 大 AI 宿主 `SKILL.md` 全为 `missing`；缺 `reprocess`、`config`、`service` 命令 |

---

## 3. 按优先级排布的「增 / 删 / 改 / 冻结」总清单

### P0 —— 立刻做（守住原始资产、可重算底座、iPhone 真机闭环）

| 编号 | 动作 | 目标文件 | 具体改动内容 | 验收标准 & 完成状态 |
| :--- | :---: | :--- | :--- | :--- |
| **`P0-1`** | **增 / 改** | [utterance.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/core/src/types/utterance.ts)<br>[localStorageEngine.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/core/src/storage/localStorageEngine.ts)<br>[cli/src/index.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/cli/src/index.ts) | **原始层（Immutable Raw）与衍生层（Disposable Derived）彻底解耦**：<br>1. `DoraVoiceUtterance` 新增可选 `derivation` 字段：`{ asr_model, refine_model, derived_at, revision }`；<br>2. `LocalStorageEngine` 新增 `updateDerivedTranscript(id, patch)`：只更新 `verbatim_raw / clean_text / segments / removed_fillers / counts / derivation` 与 FTS5 索引，**严禁改动 `id / t_start / t_end / device / scene / audio.sha256 / audio.bytes`**；<br>3. CLI 新增 `doravoice reprocess [--id <id> \| --since <window> \| --all] [--asr sensevoice\|online\|auto] [--dry-run]`（由 `reprocessRunner.ts` 子进程执行以保主 CLI 冷启动 `<= 35ms`）。 | **已完成**：`AC-RAW-01` PASS（`t_start/t_end/sha256` 100% 不变、`revision=3`、`fts5_hit=true`）；`AC-ENV-04` PASS（`run2=34.23ms, run3=32.92ms <= 35ms`）。 |
| **`P0-2`** | **改** | [recorder.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/web/src/audio/recorder.ts#L114-L120)<br>[oggOpus.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/core/src/storage/oggOpus.ts#L121-L137)<br>[utterance.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/core/src/types/utterance.ts) | **双路解耦提升声波原始度（已由论文拍板）**：<br>1. **实时流式与归档分离**：实时 ASR 链路维持 `16 kHz`；长期归档 `.opus` 升级为 **`48 kHz` 单声道 + `audio`（Hybrid SILK+CELT）模式 + `48 kbps` VBR**（兼容 `24 / 16 kHz` 终端分档回退）；<br>2. **默认「原声直录」**：`recorder.ts` 默认 `noiseSuppression=false, autoGainControl=false, echoCancellation=false`，设置页保留手动开关；<br>3. `audio.capture_profile` 如实落盘采样率 / 码率 / 应用模式 / DSP 开关。 | **已完成**：`capture_profile` 与 `48 kHz / 48 kbps / audio` 已接入全链路，并通过 `AC-IOS-01`、`AC-IOS-02`、`AC-RAW-01` 验证。 |
| **`P0-3`** | **改** | [app.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/server/src/app.ts#L621-L664)<br>[App.tsx](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/web/src/App.tsx#L73-L75)<br>[App.tsx](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/web/src/App.tsx#L789-L830)<br>[server/src/index.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/server/src/index.ts#L20-L50) | **打通 iPhone 真机 3 处闭环硬伤**：<br>1. `GET /api/v1/audio/:id` 支持 `?format=wav`（复用 `decodeOggOpus` 零依赖封装标准 `RIFF/WAVE` PCM16 返回 `audio/wav`），iPhone 端自动请求 `?format=wav`；<br>2. 历史卡片增加 **“展开原话（verbatim_raw）”** 折叠行（显示 `[pause:*ms]` 与 `derivation.asr_model`）；<br>3. 无 API Key 时默认 `refineMode = 'local_only'`；<br>4. `server/src/index.ts` 启动幂等调用 `SkillSelfRegistrar.sync()` 并维护 `~/.local/bin/doravoice` 软链。 | **已完成**：`AC-IOS-01` PASS（`wav_16k=1.200s`, `wav_48k=1.500s`, `ogg_default=200`）；`AC-SEC-06` PASS（`installed_created=4, uninstalled_dirs=0, user_owned_preserved=true, server_startup_synced=4`）。 |

### P1 —— 第二批（零摩擦长期采集、常驻运行、桌面真麦）

| 编号 | 动作 | 目标文件 | 具体改动内容 | 验收标准 & 完成状态 |
| :--- | :---: | :--- | :--- | :--- |
| **`P1-1`** | **增** | [audioDecode.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/server/src/audioDecode.ts)<br>[app.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/server/src/app.ts#L280-L282)<br>[ios-shortcut-guide.md](file:///Users/happy/Desktop/ai%20语音/doravoice/docs/ios-shortcut-guide.md) | **iPhone 锁屏录音逃生通道（Action Button / 快捷指令直投）**：<br>1. `/api/v1/ingest` 支持 `m4a` / `mp4` 格式识别（macOS 上调用系统原生 `/usr/bin/afconvert` 识别原始采样率并分档转码 `.opus` 归档 + 派生 `16 kHz` PCM16 送入 ASR，非 macOS 返回 `415`，损坏或 0 字节返回 `400`）；<br>2. 交付完整 Apple 快捷指令配置文档 [docs/ios-shortcut-guide.md](file:///Users/happy/Desktop/ai%20语音/doravoice/docs/ios-shortcut-guide.md)（`X-Recorded-At` 锁死原始时间 + `Idempotency-Key` + Tailscale HTTPS 直投）。 | **已完成**：`AC-IOS-02` PASS（`ingest_status=201, t_start_err=0ms, sample_rate=48000, corrupt_m4a=400, invalid_ts=400, empty_m4a=400`）。 |
| **`P1-2`** | **增** | [configStore.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/core/src/privacy/configStore.ts)<br>[app.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/server/src/app.ts#L190-L198)<br>[serviceManager.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/cli/src/serviceManager.ts)<br>[cli/src/index.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/cli/src/index.ts) | **持久化配置 + 后台自动同步 + 开机常驻**：<br>1. 服务端启动自动加载 `~/.doravoice/config.json`（`0600` 权限，硬拒绝密钥类键名）；<br>2. 挂载低频后台定时器（默认每 `15` 分钟同步待归档文本与 `.opus`，每 `24h` 执行 `> retention_days` 已校验冷驱逐）；<br>3. CLI 新增 `doravoice config path\|show\|get\|set` 与 `doravoice service install\|uninstall\|status`（macOS `~/Library/LaunchAgents/com.doravoice.server.plist`）。 | **已完成**：`AC-SVC-01` PASS（`config_mode=0600, secret_rejected=2/2, server_config_asr=mock, plist_isolated=true`）；`AC-OPS-01` PASS（`idle_cpu=0.000%`）。 |
| **`P1-3`** | **改** | [packages/desktop/electron/main.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/desktop/electron/main.ts#L265-L295)<br>[captureBridge.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/desktop/src/audio/captureBridge.ts)<br>[capsule.html](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/desktop/electron/capsule.html) / [preload.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/desktop/electron/preload.ts) | **接通 Mac Electron 桌面端真实麦克风采集流**：<br>1. 在 `capsuleWindow` 中复用 `AudioWorklet`（`pcm-worklet.js`）经 `audio:pcm-chunk` IPC 持续向主进程 `DesktopAudioCaptureBridge` + `PreRollAudioRing` 推 `16 kHz` PCM16 帧，热键按下后将预录帧 + 实时帧经 `DesktopWsClient.sendPcm16()` 上送网关；<br>2. `ElectronOsInputBridge` 对 `osascript` 前台窗口探测增加 `150ms` TTL 缓存 + 并发合并 + `400ms` 超时兜底。 | **已完成**：`AC-DSK-01` PASS（`preroll_retained=20/20 (100%), idle_59s=open, idle_65s=closed, bridge_e2e_ms=650, secure_abort=0_bytes`）。 |

### P2 —— 轻量止血（严格限时，不恋战）

| 编号 | 动作 | 目标文件 | 具体改动内容 | 约束边界 & 完成状态 |
| :--- | :---: | :--- | :--- | :--- |
| **`P2-1`** | **改** | [deterministicCleaner.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/core/src/refine/deterministicCleaner.ts)<br>[streamingSession.ts](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/server/src/streamingSession.ts) | **极简止血两处**：<br>1. 句中短停顿（`< 3000ms` 且非最终收口）不再硬塞句号（改为逗号 `，` / `, `，仅长停顿/句末收口加句号）；<br>2. `DeterministicCleaner` 补充独立无语义短段（`那个嗯+ / 嗯那个 / 那个 / 就是 / 这个`）过滤。<br>（更准的中英混说与润色留给 `P0-1` 的 `SenseVoice` / 未来模型 `reprocess`。） | **已完成**：实际改动 **`~18` 行**（`+5` in `deterministicCleaner.ts`, `~13` in `streamingSession.ts`，严格 `<= 30` 行）；`AC-STR-04`（`23/23, 100.0%`）与 `AC-STR-05`（`0/15` 误删）全绿。 |

### 明确「删除 / 下线」清单

1. **删除/替换过时的“红米 K80 单一主力”硬编码假设**：排查 [App.tsx](file:///Users/happy/Desktop/ai%20语音/doravoice/packages/web/src/App.tsx#L681) 注释、设置页文案及后续 `PRD v1.1`，统一改为通用移动 PWA（优先适配 **iPhone Safari/Chrome**，保留 Android Chrome 识别）。
2. **移除无 Key 状态下的“默认云端优先”配置**：避免未配 Key 时用户误以为在走云端大模型润色（实际上一直在降级本地规则）。
3. **清理零散过时验证假设**：在 `AC-WEB-01` 的独立 `--suite web` 场景下留意首包冷启动抖动（后续如需改写为预热后测量，另行记录，不擅自放宽 P0 延迟阈值）。

### 明确「大睡冻结（Sleep List — 坚决不做）」清单

依据 `arXiv:2612.38354`，以下工作属于典型 **Tied Work**，当前阶段坚决冻结：

1. **冻结复杂口水词/语气词正则规则树扩张**（不追求靠手写规则打到 99.9%）。
2. **冻结手工打磨标点启发式算法、热词偏置调参魔法值与微调小模型权重**。
3. **冻结入库时后台 LLM 预打标、预生成标题摘要、重型本地向量数据库**（坚持 Schema-on-Read）。
4. **冻结过早的 Windows / Linux 桌面安装包打包与多端花哨 UI 雕花**（先把 iPhone + Mac 的日常真实原始数据流稳稳跑满一个月）。

---

## 4. 分阶段实施路线（Milestones）

```mermaid
flowchart LR
    A["Milestone A (P0)<br/>原始层/衍生层解耦 + reprocess<br/>原声直录/32kbps 可配<br/>iPhone WAV 回放 + 看原话<br/>启动自动注册 Skill"] --> B["Milestone B (P1-1 / P1-2)<br/>iPhone 锁屏快捷指令 m4a 直投<br/>config.json + GitHub 后台定时同步<br/>macOS launchd 开机常驻"]
    B --> C["Milestone C (P1-3 / P2-1)<br/>Mac Electron 桌面真麦打通<br/>轻量断句止血 + SenseVoice 重算联调"]
```

- **Milestone A（`P0-1`、`P0-2`、`P0-3`）— `[x] 100% 完成`**：落地 Immutable Raw vs. Disposable Derived 双层解耦与 `doravoice reprocess`、双路音频分离（`48 kHz / audio / 48 kbps` VBR）与网页默认原声直录、iPhone `?format=wav` 回放、历史卡片展开 `verbatim_raw`、默认 `local_only` 精修模式与服务端启动自注册 Skill（`AC-RAW-01`、`AC-IOS-01`、`AC-SEC-06`、`AC-ENV-04` 全绿）。
- **Milestone B（`P1-1`、`P1-2`）— `[x] 100% 完成`**：落地 `/api/v1/ingest` `.m4a`/`.mp4` macOS `/usr/bin/afconvert` 原生解码与 [docs/ios-shortcut-guide.md](file:///Users/happy/Desktop/ai%20语音/doravoice/docs/ios-shortcut-guide.md)、`~/.doravoice/config.json`（`0600`）+ `doravoice config`、后台定时 GitHub 同步/驱逐及 `doravoice service` macOS `LaunchAgent` 常驻管理（`AC-IOS-02`、`AC-SVC-01` 全绿）。
- **Milestone C（`P1-3`、`P2-1`）— `[x] 100% 完成`**：打通 Mac Electron `AudioWorklet` 真麦采集桥 + `PreRollAudioRing` + `BluetoothMicGuard` + `osascript` `150ms` TTL 缓存，完成 `~18` 行轻量 `P2-1` 止血（`<= 30` 行红线）（`AC-DSK-01`、`AC-STR-04`、`AC-STR-05` 全绿）。

### Gate 1 终验实测证据（`2026-12-28T12:51:21Z..12:52:11Z`，`darwin-arm64`）

| 门禁检查项 | 执行命令 / 检查范围 | 实测结果 |
| :--- | :--- | :--- |
| **TypeScript 类型检查** | `bun run typecheck` | Exit `0`（0 errors across `core`, `server`, `cli`, `web`, `desktop`, `tests/acceptance`, `scripts`） |
| **全端构建产物** | `bun run build` | Exit `0`（`packages/web/dist` Vite v8.4.6 `112ms`；CLI & Desktop `tsc --noEmit` PASS） |
| **单二进制冷启动** | `bun build packages/cli/src/index.ts --compile --outfile dist/doravoice` + `./dist/doravoice --version` | `54 modules`（`has_sherpa_onnx=false`, `has_openai_pkg=false`）；冷启动 `run2=34.23ms, run3=32.92ms`（`<= 35ms`） |
| **全量原子验收矩阵** | `bun run verify:atomic`（[acceptance-report.json](file:///Users/happy/Desktop/ai%20语音/doravoice/acceptance-report.json)） | **`total=48, passed=48, failed=0, p0_blockers=0`** |
| **R4 止血行数红线** | `deterministicCleaner.ts`（`+5`）+ `streamingSession.ts`（`~13`） | **`~18` 行 `<= 30` 行预算** |

---

## 5. `PRD v1.1` 与 `ACCEPTANCE v1.1` 同步修订落地总表

已依据本路线图完成文档升级（同时严格保持 `PRD v1.0` 与 `ACCEPTANCE v1.0` 只读不变）：

| 文档 | 原章节 / 条目 | v1.1 已落地修订内容 |
| :--- | :--- | :--- |
| [PRD v1.1](file:///Users/happy/Desktop/ai%20语音/PRD-DoraVoice-产品级需求与架构规格书-v1.1.md) | 表头、§2.1、§2.2 | 主力手机端从“红米 K80 Android Chrome”修订为 **iPhone（Safari/Chrome PWA + Apple 快捷指令 `.m4a` 直投）**，保留 Android Chrome 兼容 |
| [PRD v1.1](file:///Users/happy/Desktop/ai%20语音/PRD-DoraVoice-产品级需求与架构规格书-v1.1.md) | §1.2、§4.3 | 新增 **Immutable Raw vs. Disposable Derived** 双层约束、`derivation` 溯源字段、`capture_profile` 及 `doravoice reprocess` 重算流程 |
| [PRD v1.1](file:///Users/happy/Desktop/ai%20语音/PRD-DoraVoice-产品级需求与架构规格书-v1.1.md) | §4.1 | 明确实时流式 `16 kHz` 与归档 **`48 kHz / audio / 48 kbps` Opus VBR**（含 `24/16 kHz` 分档回退）双路解耦、网页默认原声直录（NS/AGC/AEC 全关，留手动开关）、`~/.doravoice/config.json`、`launchd` 常驻与后台定时同步/冷驱逐 |
| [PRD v1.1](file:///Users/happy/Desktop/ai%20语音/PRD-DoraVoice-产品级需求与架构规格书-v1.1.md) | §5.3 | 在 CLI 命令列表补充 `reprocess`、`config`（`path\|show\|get\|set`）、`service`（`install\|uninstall\|status`） |
| [PRD v1.1](file:///Users/happy/Desktop/ai%20语音/PRD-DoraVoice-产品级需求与架构规格书-v1.1.md) | §1.2 | 纳入 `research/` 准入与单文件 [研究结论汇总.md](file:///Users/happy/Desktop/ai%20语音/research/研究结论汇总.md) 维护规则 |
| [ACCEPTANCE v1.1](file:///Users/happy/Desktop/ai%20语音/ACCEPTANCE-DoraVoice-原子级验收标准与验证矩阵-v1.1.md) | **新增 `AC-RAW-01` (P0)** | `doravoice reprocess` 重算后 `t_start / t_end / audio.sha256` 100% 不变、`derivation.revision` 递增、`FTS5` 立即命中（实测 `PASS`） |
| [ACCEPTANCE v1.1](file:///Users/happy/Desktop/ai%20语音/ACCEPTANCE-DoraVoice-原子级验收标准与验证矩阵-v1.1.md) | **新增 `AC-IOS-01` (P0)** | `GET /api/v1/audio/:id?format=wav` 返回合法 `audio/wav`（`RIFF/WAVE` 头 + `16kHz/48kHz` PCM 时长一致，实测 `PASS`） |
| [ACCEPTANCE v1.1](file:///Users/happy/Desktop/ai%20语音/ACCEPTANCE-DoraVoice-原子级验收标准与验证矩阵-v1.1.md) | **新增 `AC-IOS-02` (P1)** | `POST /api/v1/ingest` 接收 `.m4a` + `X-Recorded-At` 经 macOS `afconvert` 解码入库保留原时间戳，且损坏/非法时间戳/0 字节均返 `400`（实测 `PASS`） |
| [ACCEPTANCE v1.1](file:///Users/happy/Desktop/ai%20语音/ACCEPTANCE-DoraVoice-原子级验收标准与验证矩阵-v1.1.md) | **新增 `AC-SVC-01` (P1)** | `config.json` `0600` 权限 + 密钥硬拒绝 + 服务端自动加载 + 隔离 `$HOME` `LaunchAgent` 生命周期（实测 `PASS`） |
| [ACCEPTANCE v1.1](file:///Users/happy/Desktop/ai%20语音/ACCEPTANCE-DoraVoice-原子级验收标准与验证矩阵-v1.1.md) | **增强 `AC-DSK-01` (P0)** | 扩展为 `PreRollAudioRing` 20/20 首字保留 + `60s` 闲置熄灯 + `DesktopAudioCaptureBridge` + `DesktopWsClient` 真实流式落盘与安全输入态 0 字节拦截（实测 `PASS`） |
| [ACCEPTANCE v1.1](file:///Users/happy/Desktop/ai%20语音/ACCEPTANCE-DoraVoice-原子级验收标准与验证矩阵-v1.1.md) | **增强 `AC-SEC-06` (P0)** | 增加真实启动 `packages/server/src/index.ts` 自动触发 `SkillSelfRegistrar` 与 `~/.local/bin/doravoice` 软链校验（实测 `PASS`） |

---

## 6. 已拍板结论（2026-12-27）

基于精简归档的 [research/研究结论汇总.md](file:///Users/happy/Desktop/ai%20语音/research/研究结论汇总.md)（精选 5 篇核心原文），开工 **Milestone A（P0）** 的两项默认规格已正式定案：

1. **归档 `.opus` 规格 → `48 kHz` 单声道 + `audio`（Hybrid）模式 + `48 kbps` VBR**（与实时 `16 kHz` 流式解耦，保留 `16 kHz` 终端兼容回退）
   - **依据**：`arXiv:2407.15458`（EMO-Codec Table 4 实测 Opus `24 kbps` 仍让情感识别 F1 总体掉 **`7.00%`**，低落 `-23.29%`、恐惧 `-49.64%`）、`arXiv:2410.00037`（Moshi/Mimi 统一使用 `24 kHz` 单声道）及 `RFC 6716`（Opus Fullband `0–20 kHz`）。年存储仅 ~`7.9 GB`（按 1 小时/天），几乎零成本却彻底保留高频辅音与副语言情绪。
2. **默认网页麦克风预处理 → 默认「原声直录」（`noiseSuppression: false`, `autoGainControl: false`, `echoCancellation: false`）**
   - **依据**：`arXiv:2201.06685`（Iwamoto et al., *How Bad Are Artifacts?*）证明真正损害 ASR 的是前端降噪伪影而非背景底噪，且只有保留原始信号才能执行 OA 混回或未来强模型重算；设置页仅保留手动开关以应对“边外放边说话”的少数场景。
