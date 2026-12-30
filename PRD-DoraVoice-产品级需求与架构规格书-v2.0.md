# DoraVoice 产品级需求与架构规格书（PRD v2.0）

| 文档属性 | 规格定义 |
| :--- | :--- |
| **产品名称** | **`DoraVoice`**（本地主权 AI 语音输入与个人听觉记忆底座） |
| **文档版本与状态** | `v2.0-Spec`（在只读基线 [PRD v1.1](file:///Users/happy/Desktop/ai%20%E8%AF%AD%E9%9F%B3/PRD-DoraVoice-%E4%BA%A7%E5%93%81%E7%BA%A7%E9%9C%80%E6%B1%82%E4%B8%8E%E6%9E%B6%E6%9E%84%E8%A7%84%E6%A0%BC%E4%B9%A6-v1.1.md) ＋ 双轨引擎 `48/48` 验收通过之上演进；配套路线图见 [PLAN v2.0](file:///Users/happy/Desktop/ai%20%E8%AF%AD%E9%9F%B3/PLAN-DoraVoice-%E4%BA%A7%E5%93%81%E8%A7%84%E5%88%92%E8%B7%AF%E7%BA%BF%E5%9B%BE-v2.0.md)） |
| **编制日期** | `2026-12-29` |
| **核心技术栈** | 纯 `TypeScript` 同构 Monorepo（`Bun / Node 24` + `Hono` + `ws` + `React 19 / Vite / Tailwind` + 内置 `SQLite FTS5 trigram` + `@evan/opus`）＋ **原生 Swift macOS 菜单栏 App（`/Applications/DoraVoice.app`）** ＋ **Apple Silicon MLX 侧边车（`Qwen3-ASR-0.6B-6bit`）** ＋ **阿里云百炼 `qwen-audio-3.1-asr-flash-message` 可选极速通道** |
| **运行平台** | **主力**：macOS Apple Silicon + iPhone（Safari/Chrome PWA + Apple 快捷指令 `.m4a` 直投）；**兼容与规划**：Linux / Windows / 随身录音豆 / 智能眼镜 |
| **证据溯源** | [107 群微信调研报告](file:///Users/happy/Desktop/ai%20%E8%AF%AD%E9%9F%B3/AI%E8%AF%AD%E9%9F%B3%E8%BE%93%E5%85%A5%E9%9C%80%E6%B1%82%E4%B8%8E%E7%AB%9E%E5%93%81%E8%B0%83%E7%A0%94%E6%8A%A5%E5%91%8A.md) ＋ [25 篇本地论文与 6 大 GitHub 标杆汇总](file:///Users/happy/Desktop/ai%20%E8%AF%AD%E9%9F%B3/research/%E7%A0%94%E7%A9%B6%E7%BB%93%E8%AE%BA%E6%B1%87%E6%80%BB.md) |

---

## 1. 产品北极星、第一性公理与严格边界

### 1.1 产品北极星（一句话定位）
> **面向创作者、开发者与 AI 重度用户的「本地主权 AI 语音输入与个人听觉记忆底座」**：不抢系统键盘、不乱改原话、断网也能离线秒转、所有 `48 kHz` 原声永久只归用户自己，并通过共享时间轴与 `DoraZoom` 截图及上层 AI Agent 自然联通。

### 1.2 三层差异化护城河

| 维度 | 商业输入法（豆包 / 微信 / Typeless） | 开源听写（Handy / VoiceInk / CapsWriter） | 穿戴云硬件（Plaud / 飞书录音豆 / Omi） | **`DoraVoice v2.0`** |
| :--- | :--- | :--- | :--- | :--- |
| **触发形态** | 绑死系统键盘或高价年费 | 独立后台，不抢键盘 | 不做日常输入法 | **独立后台（右 Option / 鼠标侧键 / PWA / 快捷指令）** |
| **数据主权** | 上云、丢原声、隐私顾虑 | 多仅临时上屏 | 绑死云订阅与硬件生态 | **`48 kHz` 原声 + 毫秒时间戳 100% 本地永久保存，可跨代无损重算** |
| **纠错与风格** | 过度润色、吞语气词、写对改错 | 词典偏手动维护 | 偏长篇事后总结 | **克制弃权（零退化）+ 可读 `memory.md` 自进化 + 按软件自动切 4 档风格** |
| **跨模态与 Agent** | 封闭孤岛 | 无长期共享时间轴 | 缺桌面光标与截图对齐 | **与 `DoraZoom` `±15s` 对齐，自动注册 8+ AI 宿主 Skill** |

### 1.3 第一性公理与四方职责边界

1. **原始层不可变（Immutable Raw）vs 衍生层可重算（Disposable Derived）**：依据 *The Big Sleep Theory*（`arXiv:2612.38354`），`48 kHz / audio / 48 kbps` Opus 原声直录波形、`[t_start, t_end]` 绝对物理时间、`audio.sha256` 与 `capture_profile` 落盘即冻结；一切转写、热词替换、去口水词与标点都是可随时用更强模型重算的可丢弃视图。
2. **非技术用户零命令行体验**：所有日常操作（引擎切换、Key 录入、词库管理、风格规则、快捷键、重贴、提示音、重算历史）均须通过 Mac 菜单栏或 Web 图形面板完成，禁止要求用户打开终端敲命令。
3. **四方职责边界矩阵**：
   - **`DoraVoice`（本项目）**：负责收音、流式/定稿识别、克制清洗、个人 `memory.md` 词库、字数双账本、本地热存与私有冷金库归档、暴露检索与 Agent Skill；
   - **`DoraZoom`（平行项目）**：负责屏幕截图、红圈标注与 OCR；
   - **共享时间轴底座（`~/.personal-context/events.jsonl`）**：以 UTC 物理时间实现语音与截图 `±15s` 自然对齐（POSIX `O_APPEND`、`0600` 权限）；
   - **上层 AI Agent**：读取对齐后的原始上下文，承担跨项目总结、意图判断、PRD 生成与需求预测。

### 1.4 严格「不做清单」（Negative Scope）

- **N1**：不接管操作系统底层输入法（不写 `IMKit` / Windows TSF）。
- **N2**：不做后台 LLM 入库预打标、预摘要或重型本地向量数据库（严守 Schema-on-Read，禁止落盘 `tags` / `summary` / `title` 字段）。
- **N3**：不堆砌数百条脆弱口水词正则树，不微调绑定旧小模型的权重（质量上限交由 `memory.md` 与 `reprocess` 新模型承接）。
- **N4**：不做 24×7 全天候无感偷听（严守显式触发边界；未来穿戴模式仅限用户主动开启并具备场景隐私护栏）。
- **N5**：不做绑死云端的封闭生态或高价年费墙（卸载软件后硬盘里的 `.opus`、`.jsonl` 与 `memory.md` 必须 100% 可读、可带走）。
- **N6**：在 Phase 1–2 验收完成前，不提前分心做多端重 UI 雕花或自研硬件。

---

## 2. 已落地基线架构与 v2.0 管线总览（严禁回退）

v2.0 在已经通过 `48/48` 原子验收的 v1.1 + 双轨引擎基线上增量演进：

```mermaid
flowchart TB
    subgraph CLIENTS["多端采集层（零命令行）"]
        MB["Mac 原生菜单栏 DoraVoice.app<br/>右 Option / 鼠标侧键 / Esc / Option+Shift+V 重贴<br/>提示音 + 非焦点引擎/风格胶囊"]
        WEB["Web / iPhone PWA (packages/web)<br/>48kHz 原声直录 + ?format=wav 回放 + 断网队列<br/>统一「引擎·词库·风格·快捷键」图形面板"]
        IOS["Apple 快捷指令 (/api/v1/ingest)<br/>锁屏 .m4a 直投 + X-Recorded-At"]
        DESK["Electron 跨端薄壳 (packages/desktop)<br/>AudioWorklet + 350ms PreRoll"]
    end

    subgraph GW["核心中枢 (packages/server · 127.0.0.1:47820 / Tailscale :8443)"]
        API["Hono HTTP + ws 流式网关 + config.json 热加载"]
        ASR["SwitchableAsrProvider（双轨一键切换 + 断网兜底）<br/>A: 本地免费 Qwen3-ASR-0.6B-6bit (MLX 0.66-1.03s)<br/>B: 云端极速 阿里百炼 qwen-audio-3.1-asr-flash-message"]
        MEM["v2.0 新增: MemoryPhoneticAligner<br/>memory.md 热词/精准规则 + 拼音音素模糊纠错 + 简繁统一"]
        STY["v2.0 新增: SceneStyleRouter + Abstain Gate<br/>4 档按 App 自动切换 + 克制弃权防误改护栏"]
        STO["LocalStorageEngine (~/.doravoice/)<br/>Immutable 48kHz .opus + SQLite FTS5 + memory.md + stats.json"]
        SYNC["GitHubColdVault (Octokit 后台定时同步 + 冷驱逐)"]
        API --> ASR --> MEM --> STY --> STO --> SYNC
    end

    DIFF["15s 粘贴后退格改字观察窗<br/>（非密码框最小 diff → Pending Suggestions）"]
    CTX[("~/.personal-context/events.jsonl<br/>与 DoraZoom ±15s 时间轴对齐")]
    CLI["单文件 doravoice CLI (<=35ms)<br/>syncRunner / reprocessRunner 隔离<br/>自动注册 8+ AI 宿主 Skill"]

    MB <-->|"WSS / HTTP"| API
    WEB <-->|"WSS / HTTP"| API
    IOS -->|"POST m4a"| API
    DESK <-->|"WSS"| API
    MB --> DIFF --> MEM
    STO --> CTX
    CLI --> STO
```

### 已验证基线清单（v2.0 必须 100% 保持绿灯）
- `bun run verify:atomic` **`48/48 PASS`**（`failed = 0`, `p0_blockers = 0`），`dist/doravoice` 冷启动 **`<= 35 ms`**（当前 `27.2 ms`）。
- 本地 MLX **`Qwen3-ASR-0.6B-6bit`** 常驻侧边车（`/Users/happy/.doravoice/models/qwen3-asr-0.6b-6bit`，`818 MB`）断网可用；阿里百炼 Key 仅存 macOS Keychain（`com.doravoice.secret.dashscope_api_key`）。
- 已修复 `DeterministicCleaner` 误删「我已经想要睡觉了，这个不对呀。」前半句的 Bug。
- 旧项目 `/Users/happy/voice-inbox` 与用户历史原声（`utt_98ca146882b0` 等）严格零污染、零改动。

---

## 3. Phase 1 核心产品需求规格（v2.0 首发交付 · 彻底替代微信/豆包输入法）

### FR-201：可读 `memory.md` 个人词库 ＋ 拼音/音素模糊纠错 ＋ 简繁统一 ＋ 15 秒改字自学习闭环

- **目标**：彻底解决 `Qwen → 千万`、`小晚 → 小碗/小婉`、`DoraVoice → 多拉声音` 等专有名词“先验压制”谐音错词，同时不用用户苦哈哈手工维护词典。
- **核心设计（融合 `PronCFT` `2610.25766`、`KeyASRBench` `2611.10852`、`Voice Memory` `2607.26410`、`CapsWriter-Offline` 与 `Handy`）**：
  1. **统一单一真源 `~/.doravoice/memory.md`（权限 `0600`）**：人类可读、任意文本编辑器可改、卸载软件 100% 可带走，与内部 `lexicon.json` 保持双向同步，分为 3 个明确分区：
     - `## Hotwords`：个人高频人名/品牌词/英文术语（含可选别名与拼音提示）；
     - `## Exact Rules`：精准强制替换规则（`错词 => 正词`）；
     - `## Pending Suggestions`：系统从粘贴后 15 秒改字中提议的候选规则，等待用户一键确认或忽略。
  2. **三道纠错闸门（推理前 + 推理后 + 简繁归一）**：
     - **闸门 1 · 推理期热词注入**：取权重最高的 Top-30 热词传给 `qwen3_mlx_worker.py`（`hotwords`）或百炼云端热词列表；
     - **闸门 2 · 后置拼音/音素模糊对齐（`MemoryPhoneticAligner`）**：对识别结果执行轻量中文拼音/音素模糊匹配（支持声母/韵母容错如 `n/l`、`zh/z`、`ch/c`、`sh/s`、`en/eng`、`in/ing` 与中英音近映射），仅当目标词在 `memory.md` 中且音素编辑距离 `<=` 安全阈值时替换为规范写法；短常用双字词（如日常高频动词/代词）设置防误伤白名单/精确度保护；
     - **闸门 3 · 简繁统一（`zh-Hans`）**：默认开启，消除本地模型偶发的繁体混出（可在设置中关闭）。
  3. **15 秒粘贴后改字自学习观察窗（Post-Paste Diff Observer）**：
     - 仅在**非密码框、可读取焦点值**的应用中，在自动粘贴后 `15 s` 内观察用户最小编辑差分 `e(t) = Text_after - Text_pasted`；
     - 过滤掉整句重写、纯标点调整、跨词残片与任何匹配敏感凭据正则的内容；
     - 仅将干净的词级替换对（如用户把 `千万` 改成了 `Qwen`）写入 `Pending Suggestions`（含出现次数与来源应用类别），**绝不未经确认静默篡改已有规则**。用户可在面板或菜单栏一键「采纳 / 忽略」。

### FR-202：「克制优先 / 零误改」按当前应用自动切换 4 档输出风格引擎（Scene Style Router + Abstain Gate）

- **目标**：彻底消灭「写对了却给我改错」「把“我到了”删成“我到”」「对 AI 说话被过度压缩丢掉关键条件」。
- **4 档场景风格规格表（默认按前台应用 `bundleId` / 窗口类型自动匹配，支持用户在图形面板覆写）**：

| 档位 ID | 展示名 | 默认命中应用 | 清洗与标点规则 | 严守不变量 |
| :--- | :--- | :--- | :--- | :--- |
| **`chat_casual`** | **私聊自然** | 微信（`com.tencent.xinWeChat`）、飞书聊天、Telegram、Discord、Slack、Messages | 轻去独立无意义口水词（`嗯/啊/那个嗯`）；**自动去掉句末生硬句号 `。`**（保留 `？ ！ ～`） | **100% 保留句尾态貌语气词 `{了, 呢, 吧, 吗, 呀, 哈, 嘛, 哦, 啦, 呗}`** |
| **`agent_code`** | **AI 保真** | Antigravity、Cursor、VS Code、Xcode、Terminal、iTerm2、Warp、Ghostty、Rex、Claude / Codex / ChatGPT | **严禁压缩、总结或改写措辞**；仅做 `memory.md` 专有名词纠偏与最轻停顿断句；终端类应用自动剥离末尾换行防误执行 | **关键实体、数字、文件名、路径与约束条件 100% 保留**（遵循 `arXiv:2608.03970` & `2609.38867`） |
| **`document_formal`** | **文档规范** | Notion、Obsidian、Pages、Word、WPS、Mail、飞书文档 | 保留完整标点与合理分段；启用轻量中文数字 `ITN` 规整（如「十五六个」→「15~16个」） | 不得编造原话未说过的结论或子句 |
| **`raw_verbatim`** | **原样直出** | 用户手动切换或纯存档场景 | 零清洗、零改写、直接输出 ASR 原始识别结果 | 与 `verbatim_raw` 完全一致 |

- **Abstain Gate（克制弃权硬护栏，源自 `Voice Memory` `arXiv:2607.26410`）**：
  - 凡是后置纠错或可选 LLM 润色步骤，**必须内置显式 `ABSTAIN`（弃权保留 1-best 原文）通路**；
  - 确定性安全门禁校验输出：除白名单口水词、`memory.md` 命中词与 `ITN` 数字外，若非同音字符变动率超阈值或丢失保护实体/数字，强制丢弃改写结果并回退原识别文本，确保**已说对的边界语句零退化（误改率 = `0%`）**。
- **底层不变**：不管上屏选了哪一档风格，数据库与 `.opus` 永远同时保留未加工的 `verbatim_raw` 与原始波形。

### FR-203：盲操救场体验与零命令行统一图形界面

- **`Option + Shift + V` 一键重新粘贴上一句（源自 `Hex`）**：
  - 读取最新定稿记录（`handoff/latest.json`），走与正常上屏完全相同的**事务级剪贴板备份 → 粘贴 → 还原**流程（不重新录音、不重新计费、不破坏原剪贴板内容）；
  - 悬浮胶囊轻提示「已重新粘贴上一句」，遇密码框仍按安全规则拦截。
- **轻巧起止提示音（Audio Feedback，源自 `Handy`）**：
  - 为 `开始录音`、`识别完成上屏`、`按 Esc 取消`、`异常/兜底回本地` 4 个事件配置克制、低延迟的原生系统提示音（`< 5 ms` 触发）；
  - 在 Mac 菜单栏与网页设置面板提供一键「提示音开关」（默认开启）。
- **非焦点悬浮胶囊状态徽章**：
  - 录音与收口期间，悬浮胶囊角落用极简标签显示当前**引擎**（`本地 Qwen3` / `云端 3.1`）与**风格档位**（`私聊` / `AI保真` / `文档` / `原样`），绝不抢夺输入框焦点。
- **统一图形化「设置与词库」面板（零命令行）**：
  - 在 `packages/web` 新增清爽的抽屉/弹窗面板，整合 5 个分页标签：
    1. **引擎**：本地免费 `Qwen3-ASR-0.6B` / 云端阿里 `Qwen-Audio-3.1-ASR` 一键切换、百炼 Key 状态与说明、健康状态；
    2. **词库（`memory.md`）**：热词增删、精准替换规则编辑、待确认改字建议一键「采纳 / 忽略」、简繁统一开关；
    3. **风格**：默认档位与常用软件覆写表；
    4. **手感**：提示音开关、快捷键说明（右 Option / 鼠标侧键 / `Option+Shift+V` 重贴）；
    5. **重算与导出**：一键用最新引擎重算选中历史录音（保持原声与时间戳不变）、多格式导出（Markdown / JSONL / CSV）。
  - Mac 原生菜单栏 `DoraVoice.app` 保留高频一键入口（切换引擎、填 Key、重贴上一句、打开词库与设置面板、静音提示音、授权辅助功能引导）。

---

## 4. Phase 2–4 演进产品需求规格（FR-204 ~ FR-210）

### Phase 2（第 3–4 周 · 全场景无死角可用）

- **FR-204 办公室/图书馆「耳语与极小声模式」＋ 防底噪幻觉门控**（源自 `Whisper-Aware LLM` `2608.10836` & `CPUTalks` `2612.41603`）：
  - 新增手动/按环境切换的「轻声耳语模式」开关：仅在送给实时识别的分支启用**条件混合强度前处理**（保留原始信号混合比例，不破坏未降噪 `.opus` 归档底片）；
  - 加入低能量/纯底噪静音段置信度门控，防止把空调声/键盘声幻觉成文字（目标：纯底噪静音段幻觉率 `< 5%`）。
- **FR-205 「语音极速起稿 + 极低摩擦快改」双模流**（源自 `Say What?` `2607.05808` & `Rambler` `2401.10838`）：
  - 针对长段写文章或复杂 AI 指令，提供可选「发前预览快改」模式：高亮低置信度专有名词/数字供 1 秒点改；并保留要旨锚点支持整段重说、拆分或合并，避免精确拖光标改单字。
- **FR-206 云端国内直连绕梯子路由 ＋ 手机→Mac 实时文字直投**：
  - 为 `dashscope.aliyuncs.com` 提供直连绕过代理策略与连通性自检，解决“开梯子后云端变慢”痛点；
  - 增强 iPhone PWA → Mac 光标处实时文字直投（`POST /api/v1/bridge/type`，须显式开启 + 设备鉴权），并针对手机远程控终端（Rex）提供快捷换行/Tab/发送辅助按钮。

### Phase 3（第 2 个月 · 个人多模态第二大脑底座）

- **FR-207 线下长对话 / 录音豆模式（本地 0.9B 说话人分离 → 直出 PRD）**（源自 `MOSS-Transcribe-Diarize` `2601.01554`）：
  - 支持录制或导入 `30–90 min` 线下访谈/需求讨论音频，后台调用本地离线 `MOSS-Transcribe-Diarize`（0.9B）输出带 `segments[].speaker_id` 的时间线；
  - `DoraVoice` 只负责保真沉淀带说话人标记的时间线，通过标准 Skill 一键交给上层 AI Agent 生成结构化 PRD 与行动项。
- **FR-208 `DoraZoom` 深度 `±15s` 跨模态联动 ＋ 口喷复盘看板 ＋ 个人语音语料导出**：
  - 在网页历史时间轴可视化展示对应时段关联的 `DoraZoom` 截图/红圈摘要线索；
  - 新增每日/每周口喷字数、时长、平均语速、高频词趋势看板（个人认知镜像）；
  - 支持一键导出用户授权范围的纯净「原声 + 逐字稿 + 时间戳」数据集，用于未来按需训练个人语音模型。
- **FR-209 随身录音的场景自适应隐私保护**（源自 `Mind the Gap` `2603.04930`，中国 N=525 实证）：
  - 提供三档明确可见度与保护策略：`public_solo`（单人记录）/ `semi_public_notice`（会议明确提示）/ `sensitive_pause_local_only`（敏感场合一键暂停或强制纯本地零外发）；
  - 新增单条永久物理销毁能力（同步删 `.opus`、SQLite 行与 `events.jsonl` 索引引用）。

### Phase 4（第 3 个月+ · 产品化封装与双轨商业化）

- **FR-210 零配置安装包、可视化模型商店、开放硬件接入与双轨商业化**：
  - **macOS 签名公证 `.dmg`**：拖入「应用程序」即用，内嵌首次引导（权限授权 + 选引擎 + 试说第一句）；后续对齐 Windows 客户端体验；
  - **可视化模型卡片商店**：每张卡片清晰标注体积、速度、离线/云端、隐私等级与预估费用，点一下下载或切换；
  - **开放硬件接入层**：统一音频导入适配器，逐步兼容飞书录音豆、钉钉 A1、Plaud、影石 Mic Pro 与未来智能眼镜；
  - **反技术封建主义双轨商业化**：① 极客版（核心开源或低价一次性买断 + BYOK / 本地免费离线）；② 小白省心版（零配置轻量包月，内置多线直连极速识别与词库同步）——坚决拒绝高价年费锁定。

---

## 5. 核心数据契约、文件格式与 API 接口规格

### 5.1 个人记忆词库 `~/.doravoice/memory.md` 标准格式（权限 `0600`）

```markdown
# DoraVoice Personal Memory (memory.md)

## Hotwords
- Qwen | pinyin: kwen,qianwen | aliases: 千问,千万
- DoraVoice | pinyin: duolavoice | aliases: 多拉声音,朵拉语音
- Antigravity | aliases: 反重力
- 小晚 | aliases: 小碗,小婉

## Exact Rules
- 千万asr => Qwen-ASR
- 哈基米一 => 哈基米一号远征队

## Pending Suggestions
<!-- 由 15s 改字观察窗自动追加，确认后移入 Hotwords / Exact Rules -->
- [pending] "星沉" => "星辰" | count: 2 | app: chat_casual | id: sug_a1b2c3d4
```

解析规则：忽略注释与空行；支持无 `pinyin`/`aliases` 的极简条目（如 `- Typeless`）；解析失败容错降级不阻塞主识别链路；任何包含凭据特征的行强制丢弃不落盘。

### 5.2 配置文件 `config.json` 增量键位（`doravoice-config/v2`，完全兼容 `v1`）

| 键路径 | 类型 | 默认值 | 说明 |
| :--- | :--- | :--- | :--- |
| `styles.default_mode` | `'chat_casual' \| 'agent_code' \| 'document_formal' \| 'raw_verbatim'` | `'agent_code'` | 未命中应用规则时的兜底风格 |
| `styles.app_overrides` | `Record<string, StyleMode>` | 内置微信/IDE/文档映射 | 用户自定义某 App 对应的风格档位 |
| `memory.phonetic_enabled` | `boolean` | `true` | 是否启用拼音/音素模糊热词对齐 |
| `memory.simplified_chinese` | `boolean` | `true` | 是否统一转为简体中文（`zh-Hans`） |
| `memory.auto_learn_suggestions` | `boolean` | `true` | 是否开启粘贴后 15s 改字提议（仅进待确认） |
| `audio.quiet_whisper_mode` | `boolean` | `false` | Phase 2：耳语/极小声模式开关 |
| `ui.sound_feedback` | `boolean` | `true` | 是否播放轻巧起止提示音 |

> 硬约束不变：`config.json` 保持 `0600` 权限，继续硬拒绝任何 `api_key / token / secret / password / pat` 类键名写入。

### 5.3 Utterance Schema 向后兼容扩展（`doravoice-utterance/v1`）

在保留全部 v1.1 必填字段与不可变锚点的前提下，允许新增以下可选字段：
- `style_mode?: 'chat_casual' | 'agent_code' | 'document_formal' | 'raw_verbatim'`
- `memory_replacements?: Array<{ from: string; to: string; kind: 'exact' | 'phonetic' }>`
- `segments[].speaker_id?: string`（Phase 3 说话人分离使用）
- **禁止字段不变量维持不变**：严禁出现 `tags`、`summary`、`title`（保障 `AC-DAT-01` 100% 绿灯）。

### 5.4 REST API 增量清单（全部须 Bearer Token 鉴权，除 `/healthz`）

| 方法 & 路径 | 阶段 | 功能说明 |
| :--- | :---: | :--- |
| `GET /healthz` | 已有 | 健康状态、当前引擎模式与模型名 |
| `GET / POST /api/v1/settings/asr` | 已有 | 双轨引擎查询与一键切换 / 阿里百炼 Key（存 Keychain） |
| `POST /api/v1/reprocess/:id` | 已有 | 单条录音按新模型无损重算衍生文本 |
| **`GET / PUT /api/v1/memory`** | **Phase 1** | 读取或更新 `memory.md`（热词、精准规则、待确认列表及实时生效） |
| **`POST /api/v1/memory/suggestions`** | **Phase 1** | 上报 15s 改字观察窗提炼的非敏感候选词对 |
| **`POST /api/v1/memory/suggestions/:id/approve`** | **Phase 1** | 一键采纳候选建议移入 `Hotwords` 或 `Exact Rules` |
| **`POST /api/v1/memory/suggestions/:id/dismiss`** | **Phase 1** | 忽略并移除候选建议 |
| **`GET / POST /api/v1/settings/styles`** | **Phase 1** | 查询/更新 4 档风格默认项、App 覆写表、简繁统一与提示音开关 |
| **`POST /api/v1/bridge/type`** | **Phase 2** | 手机→Mac 光标处实时文字直投（默认关闭，须显式开启） |
| **`DELETE /api/v1/utterances/:id`** | **Phase 3** | 单条录音彻底物理销毁（含 `.opus`、SQLite 与索引） |

---

## 6. 非功能指标、隐私安全红线与 16 GB Mac 性能预算

| 指标 | 硬门槛 | 说明 |
| :--- | :--- | :--- |
| **实时预览延迟** | `P95 <= 180 ms` | 流式首字跟嘴体验 |
| **定稿延迟** | 本地 `<= 1.0 s`（30s 内语音）；云端 `<= 0.6 s` | 当前真机 Qwen3-0.6B 实测 `0.66 s / 1.03 s` |
| **CLI 冷启动** | **`<= 35 ms`** | 当前 `27.2 ms`（重逻辑继续走子进程委托） |
| **常驻内存预算（16 GB Mac）** | 网关 `<= 150 MB`；单套本地 Qwen3 Worker 活跃 `<= 1.1 GB` | 菜单栏检测到 `voice-inbox` 等冲突老进程占大内存时提供友好退出提示 |
| **闲置 CPU 占用** | **`< 0.5%`** | 零后台轮询空转与零闲置 LLM 调用 |
| **隐私安全红线** | 100% Keychain 存密钥；密码框 `0 bytes` 落盘；7 类凭据闭式脱敏；读取全审计；默认纯本地零出境 | 卸载后所有本地文件 100% 可读可逃生 |

---

## 7. v2.0 原子级验收标准扩展矩阵（48 项基线 + 12 项新增 = 60 项门禁）

> **铁律**：现有 `48/48` 项原子验收标准（`AC-ENV`, `AC-STR`, `AC-WEB`, `AC-IOS`, `AC-DSK`, `AC-DAT`, `AC-RAW`, `AC-GH`, `AC-SEC`, `AC-OPS`, `AC-SVC`）**严禁放宽任何阈值**，在此之上新增以下 12 项 v2.0 门禁：

| 验收编号 | 阶段 | 优先级 | 验收标准与通过门槛 |
| :--- | :---: | :---: | :--- |
| **`AC-MEM-01`** | Phase 1 | P0 | `memory.md`（`0600`）读写往返无损、支持手改热加载、解析出错降级不崩溃且硬拒绝凭据行。 |
| **`AC-MEM-02`** | Phase 1 | P0 | 导入 20 个个人高频中英词后，拼音/音素模糊纠错测试集（含 `千万→Qwen`、`小碗/小婉→小晚`）`KER <= 5%`，且 20 个日常常用短词**误替换 = `0`**。 |
| **`AC-MEM-03`** | Phase 1 | P0 | 15s 改字观察窗能精准捕获非密码框词级修改并写入 `Pending Suggestions`；密码框 `0` 采集；未经用户批准绝不静默改写 `Exact Rules`。 |
| **`AC-STY-01`** | Phase 1 | P0 | `chat_casual` 档自动去掉句末 `。`，保留 `？ ！ ～` 及 10 个句尾态貌语气词（`误删 = 0`）。 |
| **`AC-STY-02`** | Phase 1 | P0 | `agent_code` 档对测试集关键实体、路径、版本号与数字保留率 **`100%`**，终端类应用末尾自动剥离换行防误执行。 |
| **`AC-STY-03`** | Phase 1 | P0 | `Abstain Gate` 在 15 条“已说对”的边界语句上 **误改率 = `0%`**，且任意越界改写 100% 回退原识别文本。 |
| **`AC-UX-01`** | Phase 1 | P0 | `Option + Shift + V` 一键重贴上一句 20/20 成功且完整备份/还原原剪贴板，遇密码框安全拦截。 |
| **`AC-UX-02`** | Phase 1 | P1 | 起止/取消/错误提示音开关生效且触发延迟 `< 5 ms`；非焦点胶囊准确显示当前引擎与风格徽章且 `target_blurs = 0`。 |
| **`AC-UX-03`** | Phase 1 | P0 | 非技术用户仅用图形面板完成「切引擎 + 加热词 + 采纳建议 + 切风格 + 导出」，全程零命令行依赖。 |
| **`AC-WSP-01`** | Phase 2 | P1 | 耳语模式下 `45 dB` 轻声样本可用率显著提升，纯环境底噪静音段幻觉率 **`< 5%`**，且不污染原始 `.opus` 底片。 |
| **`AC-BRG-01`** | Phase 2 | P1 | 代理开启状态下云端百炼直连路由正常；手机→Mac 直投默认关闭，显式开启后端到端上屏 `<= 1.0 s` 且未鉴权请求 `401`。 |
| **`AC-DIA-01`** | Phase 3 | P1 | 30 分钟双人录音经本地 `MOSS-Transcribe-Diarize` 离线分离输出有效 `speaker_id` 时间线，原声 `sha256` 与 `t_start/t_end` 不变。 |

---

## 8. 需求溯源矩阵与关联文档

| 需求编号 | 微信群一手证据 | 核心论文支撑 | GitHub 标杆参考 |
| :--- | :--- | :--- | :--- |
| **FR-201** | `小晚不在答疑群`（小碗/小婉痛点）+ `哈基米`（`12-29` 打字记关键词洞察） | `arXiv:2610.25766`（PronCFT）、`arXiv:2611.10852`（KeyASRBench）、`arXiv:2607.26410`（Voice Memory） | `CapsWriter-Offline`、`Hex`、`Handy` |
| **FR-202** | `聪明蛋仔(1/2群)`（吞语气词/阿里黑话）+ `TATALAB`（`12-26` 写对改错） | `arXiv:2607.26410`、`arXiv:2606.29534`、`arXiv:2608.03970`、`arXiv:2609.38867` | `Hex`、`VoiceInk` |
| **FR-203** | 用户明确拒绝命令行界面 + `小晚` 盲操流畅度诉求 | — | `Hex`（重贴）、`Handy`（提示音）、`OpenWhispr` |
| **FR-204** | 54 群 + `聪明蛋仔(3群)`（`12-29` 上班太安静不敢说） | `arXiv:2608.10836`（Whisper-Aware LLM）、`arXiv:2612.41603`（CPUTalks） | 近场外接麦实测方案 |
| **FR-205** | 部分群友反馈口喷出错/占带宽 | `arXiv:2607.05808`（Say What?）、`arXiv:2401.10838`（Rambler） | — |
| **FR-206** | `聪明蛋仔(2群)` 开梯子慢 + `哈基米` Rex 远程控终端 | `arXiv:2607.28878`（YazSes 命令路由） | `VibeCast` |
| **FR-207/208** | `海哥会员群` 聊需求出 PRD + `天才少年团` 留语料训练模型 | `arXiv:2601.01554`（MOSS-Transcribe-Diarize） | `BasedHardware/omi` |
| **FR-209** | `TATALAB` 饭局挂录音豆尴尬 | `arXiv:2603.04930`（Mind the Gap, N=525） | — |
| **FR-210** | 抵触 Typeless 高价年费 + 小白零门槛 | `arXiv:2612.38354`（The Big Sleep Theory） | `VoiceInk`、`OpenWhispr` |

### 关联文档索引
- 产品规划路线图：[PLAN-DoraVoice-产品规划路线图-v2.0.md](file:///Users/happy/Desktop/ai%20%E8%AF%AD%E9%9F%B3/PLAN-DoraVoice-%E4%BA%A7%E5%93%81%E8%A7%84%E5%88%92%E8%B7%AF%E7%BA%BF%E5%9B%BE-v2.0.md)
- 微信 107 群需求与竞品调研报告：[AI语音输入需求与竞品调研报告.md](file:///Users/happy/Desktop/ai%20%E8%AF%AD%E9%9F%B3/AI%E8%AF%AD%E9%9F%B3%E8%BE%93%E5%85%A5%E9%9C%80%E6%B1%82%E4%B8%8E%E7%AB%9E%E5%93%81%E8%B0%83%E7%A0%94%E6%8A%A5%E5%91%8A.md)
- 论文与 GitHub 唯一汇总文档：[研究结论汇总.md](file:///Users/happy/Desktop/ai%20%E8%AF%AD%E9%9F%B3/research/%E7%A0%94%E7%A9%B6%E7%BB%93%E8%AE%BA%E6%B1%87%E6%80%BB.md)
- 只读历史基线：[PRD v1.1](file:///Users/happy/Desktop/ai%20%E8%AF%AD%E9%9F%B3/PRD-DoraVoice-%E4%BA%A7%E5%93%81%E7%BA%A7%E9%9C%80%E6%B1%82%E4%B8%8E%E6%9E%B6%E6%9E%84%E8%A7%84%E6%A0%BC%E4%B9%A6-v1.1.md) · [ACCEPTANCE v1.1（48/48 PASS）](file:///Users/happy/Desktop/ai%20%E8%AF%AD%E9%9F%B3/ACCEPTANCE-DoraVoice-%E5%8E%9F%E5%AD%90%E7%BA%A7%E9%AA%8C%E6%94%B6%E6%A0%87%E5%87%86%E4%B8%8E%E9%AA%8C%E8%AF%81%E7%9F%A9%E9%98%B5-v1.1.md) · [AUDIT v1.1](file:///Users/happy/Desktop/ai%20%E8%AF%AD%E9%9F%B3/AUDIT-DoraVoice-%E9%A1%B9%E7%9B%AE%E5%AE%A1%E7%90%86%E4%B8%8E%E5%A2%9E%E5%88%A0%E6%94%B9%E8%B7%AF%E7%BA%BF%E5%9B%BE-v1.1.md)
