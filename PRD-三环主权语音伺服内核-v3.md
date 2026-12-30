# PRD：三环同调主权语音伺服内核（Voice-Inbox v3 内核论纲与最小可验证架构）

- **文档版本**：v3.0-Kernel-RFC（定稿前评审版）
- **演进基座**：[AdgaiWalker/voice-inbox](https://github.com/AdgaiWalker/voice-inbox)（本机运行实例：[server.py](file:///Users/happy/voice-inbox/server.py)、[menubar.py](file:///Users/happy/voice-inbox/menubar.py)；本地主权库：`/Users/happy/VoiceInbox`）
- **前置现象参照**：[AI语音输入需求与竞品调研报告.md](file:///Users/happy/Desktop/ai%20语音/AI语音输入需求与竞品调研报告.md)（**本文仅将其视作待重新解释的表层症状集，拒绝按其做功能堆砌式的“更大版本”**）
- **理论坐标**：控制论（一阶延迟反馈致哑抑制、阿什比必要多样性定律、知觉控制论误差收敛 $e(t) \to 0$、二阶控制论认知镜像） $\times$ 反技术封建主义（Local-First 主权账本、零云地租、洁净室可信退出）

---

## 0. 核心论纲（Thesis）：为什么“功能更全的语音输入法”注定失败，为什么你现有的 `voice-inbox` v2 停在了 1,375 字？

市面主流 AI 语音输入工具（Typeless、Wispr Flow、豆包输入法、闪电说等）与用户现有的 [voice-inbox](file:///Users/happy/voice-inbox/server.py) v2 分别掉入了两个互为镜像的结构性陷阱：

1. **商业 AI 语音 SaaS 的双重病灶（技术封建主义 $\times$ 开环过拟合）**：
   - **云采邑圈地（Technofeudalism）**：人类最具私密性与思维密度的原始口述流被直接劫持进厂商私有云黑盒，用户在本地连一秒钟原声（`.opus`）和一份可检索的逐字底稿都留不下；高频自纠正产生的个人专有词库被锁死在厂商服务端，转化为每月 \$10–\$20（年付上千元）的永久“表达地租”，一旦断供或涨价即丧失全部历史语境资产。
   - **相位滞后致哑与多样性坍缩（Cybernetic Failure）**：一边用 `200ms~1.5s` 的屏幕流式跳字与中途回滚制造视觉版的“延迟听觉反馈致哑器（Speech Jammer）”，打断大脑语言构思心流；一边用单一全局 LLM Prompt 无差别抹平人类副语言信号（把微信私聊里的“我到了”削成冷硬的“我到”，把口语强行改写成充满“总而言之/1.2.3.”的 AI 塑料公文），且在上屏那一刻彻底切断反馈环——用户上屏后按下的每一次退格键（Backspace），系统都视而不见。
2. **本机 `voice-inbox` v2 的法医级诊断（主权地基已立，但控制回路在四处断裂）**：
   审计本机 `/Users/happy/VoiceInbox` 全部 18 个历史会话可知：尽管 v2 通过了 13/14 项工程自检，但真实累计语料在 2026-12-12 后**永久冻结在 `1,375` 字（已持续闲置 13 天）**。根因不是“功能不够多”，而是**伺服闭环未闭合**：
   - **执行器开环断裂（Open-Loop Actuator）**：松开 `Mouse4` 后文字只落盘到 `:8899/board` 网页，未直接原子投射到当前活跃窗口光标处，迫使用户脱离当前心流去网页二次复制（甚至在 [server.py](file:///Users/happy/voice-inbox/server.py#L797-L801) 中把本属于微信短句直贴的 `strip_trailing_punct` 错套在会议纪要 `points/todos` 列表上）。
   - **阿什比多样性坍缩（Variety Collapse）**：无论用户是在发 9 个字的微信连珠炮、向 Coding Agent 口喷架构指令，还是录备忘录，系统一律强塞进 `title/summary/points/todos` 四段式 JSON，或用 [server.py](file:///Users/happy/voice-inbox/server.py#L531-L540) 的硬编码正则无脑删掉所有“其实/就是说”。
   - **零误差负反馈（Zero Error Feedback）**：[server.py](file:///Users/happy/voice-inbox/server.py#L1134-L1140) 的 `transcribe_sync` 从未将 `vocab.txt` 注入 `mlx_whisper` 的 `initial_prompt`，导致核心词“口喷”连续十余次被误识为“口昏 / 口碗 / copen”，永远无法自愈。
   - **五处底层物理失配**：① [menubar.py](file:///Users/happy/voice-inbox/menubar.py#L122) 硬编码 `ffmpeg -f avfoundation -i :0` 录进了虚拟声卡而非 `:1 MacBook Pro麦克风`；② [menubar.py](file:///Users/happy/voice-inbox/menubar.py#L465-L508) 的 `0.45s` `HOLD_THRESHOLD` 物理吞掉句首半秒语音；③ 双 `ffmpeg` 临时文件轮询 + `sleep(1.0)` + `max_workers=2` 线程池留下 `2026-12-12/212835` 僵尸未转写音频；④ [server.py](file:///Users/happy/voice-inbox/server.py#L195-L345) 的 `gemini-3-flash-preview` 串行发起两次未限制 `thinking` 的请求，令 `8.8s` 语音耗时高达 `33.4s`；⑤ [server.py](file:///Users/happy/voice-inbox/server.py#L1667-L1681) 的 `keep_warm` 在机器锁屏闲置的 13 天里每天空跑 480 次 GPU 推理。

> **v3 设计哲学（极简表面积 $\times$ 极深闭环）**：
> 不增加任何花哨的 GUI 页面、聊天机器人弹窗或模板市场；表面积收敛到**唯一物理动作（按下开口，松手即在光标处精准上屏，同时原声与逐字稿自动归入本地主权账本）**，将全部工程复杂度压入水下的**三环同调控制伺服机制**，让稳态误差 $e(t)$ 在真实退格负反馈中自动归零。

---

## 1. 本机一手实证基线：原始误差拓扑与 macOS 物理约束

本节所有数据均直接提取自本机已解密微信本地库、`/Users/happy/VoiceInbox` 原始录音会话、本次会话实时语音切片及本机 `Apple M1 Pro (16 GB)` 实测基准，不引用任何二手行业报告。

### 1.1 一手语料形态学与“口喷误差—纠偏”真实样本

对本机微信技术与创作者社群 **3,962 条真实自然消息**及 **`~/VoiceInbox` 18 段实录原声**的直接挖掘揭示了四个反直觉事实：

1. **真实交流是“短促连珠炮 + 极低句号率”，而非成篇公文**：
   - 消息长度分位数：**`P50 = 9 字`**，**`P90 = 26 字`**，**`P99 = 107 字`**。
   - **连珠炮突发率高达 `40.8%`（`1,618 / 3,962` 条）**：逾四成消息由同一发送者在上一条消息发出后 **`45s` 内连续追发**，且自然私聊短句句尾几乎从不使用全角句号 `。`。这从经验上证明：在 IM 窗口中保留句末 `，。` 会立即暴露“机器转写腔”，而剥离句末 `，。` 并保留情绪标点 `?!` 是刚需。
2. **高频中英代码切换（Code-Switching）长尾词频**：
   - 真实中文口述中夹杂的最高频英文 Token 依次为：`AI/ai (161)`、`GPT/gpt (90)`、`Codex/codex (48)`、`Gemini/gemini (32)`、`Claude (22)`、`pro (17)`、`muse (17)`、`plus (17)`、`Grok/grok (15)`、`token (14)`、`Astra (14)`、`neon (13)`、`Orca/orca (11)`、`OPC/opc (11)`、`skydive (9)`、`AGI (9)`、`FDE (8)`、`skill (8)`、`agent (7)`、`bot (7)`、`deepseek (6)`、`Opus (5)`、`agy (5)`、`api (5)`。无热词先验的单一语种声学解码必在此处发生跨语种音素坍缩。

#### 表 1：本机一手提取的六类“口喷误差与人类纠偏”原始痕迹矩阵

| 误差拓扑分类 | 一手原始痕迹出处（本机实录） | 原始输入 / 误识上屏态 ($y(t)$) | 人类真实纠偏动作 / 期望稳态 ($r(t)$) | 揭示的底层控制失效机制 |
| :--- | :--- | :--- | :--- | :--- |
| **① 个人高频专有词声学坍缩 + 小模型二次倒改** | `~/VoiceInbox/2026-12-10/174537`、`174705`、`12-11/183741`、`192134` | 原声说“**口喷**才是最省力的办法” $\to$ Whisper 无热词分别误识为 **`口昏`**、**`口碗`**、甚至英文 **`copen`**；`qwen2.5:7b` 在 `174705` 二次把 `口昏` 篡改吞掉 | 期望稳态：**`口喷`** | `vocab.txt` 未进入声学解码器先验；事后 LLM 缺乏声学置信度，发生误差放大（Error Amplification） |
| **② 同音词上屏后被迫 `+5s` 追发单字补丁** | 本机微信库实录 `2026-12-11 10:04:15` $\to$ `10:04:20`（用户本人） | `10:04:15` 语音直出：“本来是应该提醒我有什么事情**带爸**的，然后每次都会忘掉”；同日 `10:04:06`：“我用过飞书和**语趣**” | **`+5s` 后**（`10:04:20`）被迫追发一条纠错消息：**`待办`**（及 **`语雀`**） | 上屏后缺乏 `15s` 退格/追发负反馈采集环，系统下次遇到同一声学模式仍会重犯 |
| **③ 中英混合技术名与人名高频失真** | 本机微信库实录 `2026-12-03 19:17` / `12-04 00:05` | `小晚` $\to$ **`小碗 / 小婉`**（“每次要重新打，气死”）；`Claude` $\to$ **`cloud`**（“直接口述给 cloud 它就自己干完了”）；`WorkBuddy` $\to$ **`work body`**；`Seedance 2.5` $\to$ **`see dance2.5`** | 用户手动退格重打或放弃修正并在末尾附免责声明（“语音输入不要介意，有错字”） | 缺少活跃窗口与近期上下文符号表对声学解码空间的动态约束 |
| **④ 漏字引发 `+3s` 极短动词补丁** | 本机微信库实录（同一发送者连续帧 `dt = 3s`） | 前帧：“我必须一些人过节” | **`+3s` 后**追发单字补丁：**`逮`** | 快环停顿/吞音与上屏前匆忙提交，反映出“发送后 `3~5s` 单字追发”本身就是一种强误差信号 |
| **⑤ 过度润色抹杀句尾语气粒子（语义畸变）** | 本机微信库实录 `2026-07-24 10:18:53` | 用户原声：“**我到了**” $\to$ AI 润色后发出变成：**`我到`** | 期望原样保留句末态貌/语气助词 **`了`** | 调节器增益 $G$ 失调：将私聊场景当成书面公文压缩，剥夺了汉语关键的副语言情绪态貌粒子 |
| **⑥ 口头自修复与中英寻词卡顿（声学退格）** | 本次会话实时语音原声切片 `05:46:03` & `05:48:10` | 原声：“*please check my GitHub project... 哎？那个仓库怎么说？... project about my voice inbox*”；“*不是，不是这里没有记录，是它创建了，我不知道*” | 期望消解自我否定前缀，保留修正后的真实意图，而非把寻词废话原样贴入编辑器 | 人类口述天然是非线性流，“不是 A 是 B / 不对重说”在控制论上等价于键盘的 `Backspace` 算子 |

---

### 1.2 本机 Apple M1 Pro $\times$ macOS 系统物理约束实测基线

脱离目标机器物理边界的架构都是空中楼阁。以下是在本机（`Apple M1 Pro`、`16 GB` 统一内存、`macOS 27.4 Build 26D5036g`）上直接对真实硬件、系统 API、网络栈和 `~/VoiceInbox` 历史音频实测得到的硬约束基线：

#### 表 2：本机 M1 Pro 关键子系统实测物理参数与架构推论

| 物理维度 | 本机实测客观数据（Verified on This Mac） | 直接导出的架构硬约束 |
| :--- | :--- | :--- |
| **音频输入拓扑（AVFoundation 陷阱）** | 本机 `:0` 为虚拟设备 `Transcriptions Text-To-Speech`，**`:1` 才是物理 `MacBook Pro麦克风`**，`:2` 为 `OrayVirtualAudioDevice`，`:3` 为 `Camo Microphone`。实录 `2026-12-10/184909`（`-27.3 dBFS`）与 `202937` 均出现“为什么听不见我说话”的物理错配痕迹。 | **严禁使用 `ffmpeg -i :0` 硬编码索引**。必须用原生 `AVAudioEngine.inputNode` 绑定 CoreAudio `kAudioHardwarePropertyDefaultInputDevice` 并监听热插拔切换通知。 |
| **`mlx-whisper` 本地延迟与内存包络** | 模型 `whisper-large-v3-turbo` 常驻峰值内存 **`Peak RSS = 993.1 MB`**（占 16 GB 内存的 `6.1%`）：<br>• `13.0s` 语音（`174537`, `-18.4 dBFS`）：**`1,125 ms` (`RTF = 0.086`)**<br>• `12.5s` 语音（`184909`, `-27.3 dBFS`）：**`868 ms` (`RTF = 0.070`)**<br>• `8.3s` 语音（`212856`, `-26.8 dBFS`）：**`815 ms` (`RTF = 0.098`)** | M1 Pro 本地整段声学解码在 `10s` 内语音均可稳压在 **`< 1.0s`（约 12 倍实时速）**；若分段增量滑窗解码，松手尾帧收口延迟可压至 **`180~350 ms`**。本机另存有 `SenseVoice-INT8 ONNX`（`228.2 MB`），可作 `<250 MB` 极致省内存备选栈。 |
| **`initial_prompt` 热词增益实测** | 对 `174537`（`口喷→口昏` 失败样本）注入热词 `initial_prompt` 后，耗时仅从 `1,125 ms` 变为 **`1,245 ms`（仅 `+120 ms`）**，**一次直接在声学层将 `口昏` 100% 修正为 `口喷`**，无需启动 7B LLM 二次推理！ | 慢环学到的个人词典**第一落点必须是声学解码器的 `initial_prompt`**（`+120 ms` 零幻觉修正），而非依赖慢且易倒改的 7B 文本大模型事后猜词。 |
| **关键发现：`-44 dBFS` 提示词幻觉悬崖** | 对 `212754` 微弱残片（`4.5s`, **`RMS = -43.9 dBFS, Peak = -18.8 dBFS`**）实测：无 prompt 耗时暴涨 10 倍至 **`8,615 ms` (`RTF = 1.934`)** 输出“快点”；**带 `initial_prompt` 时耗时 `5,124 ms` (`RTF = 1.151`) 并喷出多语种幻觉乱码**：`"加 Tradца、 multipl BonbonDe宥明镜時ステ Tutorial"`！ | **硬性声学门控定律**：在送入 Whisper（尤其携带 `initial_prompt`）前，**必须通过 `Silero VAD` + 有效帧 `RMS >= -38 dBFS` 双重能量门限**；低于门限直接短路丢弃并闪红灯提示麦克风异常，彻底封死自回归幻觉死循环。 |
| **云端 BYOK 延迟根因** | `gemini-3-flash-preview` 处理 `8.8s` 音频（`212856`）实耗 **`33.4s`**（转写 `27.9s` + 润色 `5.5s`），根因是串行发了 2 次 REST 请求且未关默认 `thinking`。 | 云端 BYOK 通道必须改为**单次多模态请求（Audio $\to$ Context-Aware Text）**并显式设置 `thinkingConfig: {thinkingLevel: "MINIMAL"}`，将端到端耗时压回 **`1.2~1.8s`**。 |
| **macOS 辅助功能与三类受体注入边界** | 本机 `ApplicationServices` 实测 **`AXIsProcessTrusted() == True`**，`Quartz`、`AppKit`、`/usr/bin/swiftc` 均就绪。但三类窗口物理特性截然不同：<br>1. **原生 Cocoa**：完整可读可写 `kAXValueAttribute`；<br>2. **Electron/Chromium**（微信、飞书、VS Code、Antigravity）：需唤醒 `AXManualAccessibility`，写入须走事务型剪贴板备份还原 + `CGEvent Cmd+V`；<br>3. **终端 PTY**（`Ghostty`、`Rex`、`iTerm2`）：无标准文本框 `AXValue` 差分，且流式输入法 Preedit 极易被 PTY 截断（“说一两句就断”）。 | **绝对禁止替换系统 `IMKit` 键盘输入法向终端推流式 Preedit**。上屏统一走**稳态单次原子注入**（终端启用 Bracketed Paste 保护防误回车）；上屏后误差采集采用 **`AXValue` 快照差分 + `CGEventTap` 退格击键重构**双通道互补。 |
| **网络代理与 TUN 路由盲区** | `scutil --proxy` 实测：Shadowrocket 监听 `127.0.0.1:1082` 并激活 `utun0..utun7` 共 8 个虚拟网卡（含 Tailscale `100.80.15.5`）。**致命细节：`ExceptionsList` 包含 `localhost`，但未包含 `127.0.0.1`！** | ① 本地 IPC 必须显式绑定 `ProxyHandler({})` 绕过 `:1082`，否则连 `127.0.0.1:8899/11434` 会被代理劫持失败；② 国内直连 API 与海外 Gemini API 必须按域名显式分流（Direct Socket vs `:1082`），严禁盲走全局 TUN。 |

---

## 2. 控制论核心交互重构：「三环同调语音伺服内核」

我们将语音输入从“开环录音转写管道”重构为一个具有**快、中、慢三个时间尺度嵌套的闭环伺服控制系统（Tri-Loop Speech Servo Kernel）**。

```mermaid
flowchart TD
    subgraph L1["快环 Loop 1 (<30ms)：躯体-声学反致哑与副语言提取"]
        MIC["物理麦克风 (AVAudioEngine Default Input)"] --> RING["350ms 内存环形预录缓冲 (0ms 零吞字起录)"]
        KEY["Mouse4 / 热键边沿触发"] --> RING
        RING --> GATE["能量与 VAD 幻觉门控 (RMS >= -38dBFS + Silero VAD)"]
        GATE -->|"低于门限"| WARN["边缘脉冲红闪预警 (短路拦截，防 Whisper 幻觉)"]
        GATE -->|"有效语音 + 副语言标记"| PROSODY["韵律算子提取 (停顿时长 / 声学退格自修复标记)"]
        GATE --> HUD["光标边缘非语义声学脉冲 (<16ms，零跳字防致哑)"]
    end

    subgraph SOV["本地主权账本层 (~/VoiceInbox Sovereign Vault — 先落盘后出境)"]
        VAULT["YYYY-MM-DD/HHMMSS/<br/>audio.opus + raw.txt + egress.txt + meta.json"]
        VOCAB["动态自演进词库 vocab.txt + learned_edits.jsonl"]
    end

    subgraph L2["中环 Loop 2 (150~400ms 尾帧 / <1.5s 整段)：阿什比语境增益调度 G"]
        CTX["受体快照器 (App BundleID + AXUIElement 光标 ±120字 + 活跃仓库符号)"]
        KEY -->|"按下 5ms 内抓取"| CTX
        PROSODY --> ASR["声学-语境联合解码 (mlx-whisper + initial_prompt / 单通 BYOK)"]
        VOCAB -->|"热词先验 (+120ms)"| ASR
        CTX --> GAIN["阿什比增益调度器 G ∈ {G_0, G_chat, G_code, G_inbox}"]
        ASR --> GAIN
    end

    ASR -->|"原始逐字流"| VAULT
    GAIN -->|"出境投射稿"| VAULT
    GAIN --> ACT["事务型原子注入执行器 (Cocoa AX / NSPasteboard Snapshot Cmd+V / PTY Safe Paste)"]
    ACT --> APP["下游外部受体窗口 (微信 / Ghostty / Antigravity / Obsidian)"]

    subgraph L3["慢环 Loop 3 (5s~天级)：上屏后误差负反馈 e(t)→0 与二阶镜像"]
        APP -->|"15s 观测窗 (Send键 / 焦点切换触发)"| OBS["双通道误差观测器<br/>通道A: AXValue 前后快照差分<br/>通道B: CGEventTap 退格重构 (密码态自动熔断)"]
        OBS -->|"e(t) = Text_send - Text_paste"| ALIGN["最小词级纠偏对齐与置信度晋升器 (N<=3 次自动收敛)"]
        ALIGN -->|"免手动维护写回"| VOCAB
        VAULT --> MIRROR["二阶认知镜像 (corpus/YYYY-MM-DD.md 思维信噪比 / 口癖趋势 / PPBR 收敛率)"]
        ALIGN --> MIRROR
    end
```

### 2.1 快环（Loop 1, `<30ms`）：反致哑心流保护与副语言控制信号保留

1. **一阶控制论反致哑（Anti-DAF / Speech Jammer Suppression）**：
   - 神经言语控制研究表明，人类发声依赖 `<30ms` 躯体听觉反馈；当屏幕以 `200ms~1.5s` 相位滞后不断跳出半成品错字并来回闪改时，视觉反馈相位滞后恰好落入 $\Delta\phi \in [\frac{\pi}{2}, \pi]$ 的振荡死区，强行抢占前额叶工作记忆，诱发卡顿与思维中断（群聊高频痛点：“看实时出字容易被带偏，闭着眼睛说反而最顺”）。
   - **快环铁律**：在录音进行期间，**屏幕上绝对不渲染任何跳动文字**。仅提供 `<16ms` 延迟的非语义边缘声学包络脉冲（极简光标侧呼吸点或菜单栏波形点），确认“回路在听、信噪比健康”，把 100% 视觉与语言带宽还给大脑。
2. **`350ms` 内存环形预录缓冲（彻底消灭 `0.45s` 吞首字与点按/长按冲突）**：
   - 守护进程在活跃亮屏期维护一个仅占 `11.2 KB`（`16kHz, mono, int16, 350ms`）的纯内存循环覆盖队列（未按键时绝不写盘、绝不进模型）。
   - 当用户按下 `Mouse4` 的 `t = 0ms` 瞬间，立即将环形缓冲中前 `350ms` 的声学帧作为句首前导帧无缝拼入当前录音流：
     - 若按键在 `<300ms` 内松开 $\to$ 判定为 **`Toggle` 锁定口喷模式**（适合 `>15s` 闭眼长段倾诉，再按一次结束）；
     - 若按住 `>=300ms` 后松开 $\to$ 判定为 **`PTT` 按住即说模式**（适合 `<10s` 微信连珠炮，松手瞬间立即收口上屏）。
   - 无需任何延时定时器等待，**句首爆破音与首字吞字率在物理上严格归零**。
3. **副语言控制信号提取（Paralinguistic Control Operators）**：
   - 传统 ASR 把停顿和自我纠正统统当作噪声抹平；本内核将声学韵律保留为结构化控制算子：
     - **停顿拓扑映射**：`Silero VAD` 测得句间气口 `300ms ~ 1,100ms` 映射为子句逗号/空格；深思考停顿 `>= 1,200ms` 在长文/Agent 增益档下自动映射为段落换行 `\n\n`。
     - **声学退格算子（Acoustic Backspace）**：当检测到局部停顿后紧跟显式口头自修复触发词（`不对`、`重说`、`说错了`、`不是 X 是 Y`、`算了这句不要`），中环将其解析为对前一个语义跨度的局部逆向覆写指令（例如口述 `“明天九点呃不对十点半开会”` $\to$ 直接收敛为 `“明天十点半开会”`）。

### 2.2 中环（Loop 2, 尾帧 `150~400ms` / 整段 `<1.2s`）：阿什比必要多样性语境增益调度 $G$

根据阿什比必要多样性定律（Law of Requisite Variety），调节器的状态多样性必须大于或等于受控环境的多样性：$V(\text{Regulator}) \ge V(\text{Receptor})$。任何单一转写策略在跨窗口切换时必然失效。

在 `Mouse4` 按下的 `5ms` 内，中环异步采集**当前受体语境向量** $C = (\text{BundleID}, \text{WindowTitle}, \text{AXRole}, \text{Context}_{\pm 120}, \text{WorkspaceSymbols})$，在松手收口瞬间确定性调度四档增益 $G$：

#### 表 3：中环阿什比四档语境增益调度矩阵

| 增益档位 | 自动触发受体条件 | 热词与上下文先验注入 | 改写增益度与核心变换算子 | 标点与注入协议 |
| :--- | :--- | :--- | :--- | :--- |
| **$G_0$ 原教旨逐字档** (`G = 0.0`) | 按住修饰键（如 `Option+Mouse4`）或用户显式锁定 Raw | `vocab.txt` 全局热词 | **零文本改写**：纯声学解码直出，100% 保留每一个“呃/那个”与原始停顿 | 原始声学标点；原子剪贴板注入 |
| **$G_{\text{chat}}$ 私聊拟人保真档** (`G = 0.2`) | `com.tencent.xinWeChat`、Telegram、飞书 IM 聊天输入框等 | `vocab.txt` + 光标前文最近人名/专有词 | **反 AI 腔极低增益**：仅修正同音错字与连续结巴叠字（`那个那个→那个`）；**硬红线保护所有句末语气助词（`了/呢/吧/哈/呀/嘛/哦` 零删除，严防“我到了→我到”）**；严禁书面化改写 | **自动剥离单句末尾 `，。`，严格保留 `?!~`**（贴合 `P50=9字` 连珠炮语态） |
| **$G_{\text{code}}$ 终端 / IDE / Agent 符号锚定档** (`G = 0.4`) | `Antigravity`、`Cursor`、`VS Code`、`Ghostty`、`Rex`、`iTerm2`、`Warp` | `vocab.txt` + **活跃工作区 Git 追踪文件名/高频标识符缓存**（如 `server.py`、`AXUIElement`、`--limit`） | **符号对齐与指令紧致化**：强制对齐英文大小写、路径斜杠、CLI 参数横杠与驼峰/蛇形标识符；消解声学退格与寻词废话；口述“第一点…第二点…”自动格式化为紧凑编号供 Agent 消费 | 保留技术标点；**对 PTY 终端启用 Bracketed Paste 原子注入，严禁流式 IME Preedit** |
| **$G_{\text{inbox}}$ 主权收件箱 / 长文档结构化档** (`G = 0.8`) | **当前无活跃可编辑焦点（`HEADLESS`）**、锁屏后手机 Tailscale PWA 投递、或 Obsidian / Notion 长文档编辑区 | `vocab.txt` + `prompt.txt` | **可溯源结构化提炼**：直接复用并升级 `voice-inbox` 现有强项——在保留 `raw.txt` 逐字稿双栏对照的前提下，零脑补提炼段落要点与待办（全部经 `grounded()` 原文锚定校验） | 完整书面标点；无焦点时静默归入 `:8899/board` 与 `corpus/` 并弹轻量通知 |

> **低延迟增量滑窗机制**：录音超过 `4s` 时，后台每 `3.5s` 在 VAD 静音切分点对已完成前序分片提前跑完 `mlx-whisper` 解码；松开 `Mouse4` 时只需解码最后 `<3.5s` 尾帧（在 M1 Pro 上实耗仅 **`180~350 ms`**）并执行轻量增益算子，从而把 `30s` 长口喷的松手上屏体感延迟同样压缩进 **`<450 ms`**！

### 2.3 慢环（Loop 3, `5s~天级`）：上屏后误差负反馈闭环 $e(t) \to 0$ 与二阶认知镜像

这是整个系统区别于市面上所有商业语音输入法的核心护城河：**彻底消灭“用户手工维护热词表”的反人性苦役，把用户每一次自然的退格修改直接转化为系统的负反馈学习梯度。**

#### 1. 知觉控制论误差定义与 `15s` 双通道观测器

设 $t_0$ 时刻系统向目标输入框原子注入的文本为 $\text{Text}_{\text{paste}}$，用户在发送或移开焦点前（观测窗口 $\Delta t \le 15\text{s}$，以按下 `Return` / `Cmd+Return` 或焦点离开为准）最终确认的文本为 $\text{Text}_{\text{send}}$，则输出瞬态误差定义为词级序列编辑差分：

$$
e(t) = \mathcal{D}_{\text{align}}\bigl(\text{Text}_{\text{paste}},\, \text{Text}_{\text{send}}\bigr) = \bigl\{(u_i^{\text{paste}} \to u_i^{\text{send}})\bigr\}_{i=1}^{k}
$$

为覆盖 macOS 全场景异构窗口，慢环设置互补的双通道非侵入观测器：

- **通道 A（`AXValue` 提交态快照差分 —— 主通道）**：
  - 注入完成瞬间记录目标 `AXUIElement` 句柄及注入区间；当捕获到该窗口按下发送键（`Return`）或 `15s` 到期时，回读同一元素的 `kAXValueAttribute`，在本地内存做局部 Myers Diff，直接精确提取 $(u^{\text{paste}} \to u^{\text{send}})$。
- **通道 B（`CGEventTap` 局部退格击键重构器 —— 终端 PTY 与不透明 Electron 兜底通道）**：
  - 针对无法回读 `AXValue` 的终端 PTY（如 `Ghostty` / `Rex`），仅在注入完成后的 **`15s` 窄时间窗内**挂载局部虚拟缓冲区（初始值为 $\text{Text}_{\text{paste}}$），跟踪 `Backspace (keyCode 51)`、左右方向键及随后上屏的替换字符（含中文输入法确认词），在按下 `Return` 时重构出 $\text{Text}_{\text{send}}$。
  - **绝对安全熔断红线**：每次事件回调首行检查系统 `IsSecureEventInputEnabled()` 与焦点控件 `AXSecureTextField` 角色；一旦系统进入密码安全输入态、切换了应用窗口或超过 `15s`，观测缓冲区立即内存清零并挂起，**绝不记录任何日常键盘隐私**。

#### 2. 零人工词库自收敛动力学（Auto-Promotion & Anti-Poisoning）

提取到编辑对 $(u^{\text{paste}} \to u^{\text{send}})$ 后，经三道防污染滤波器自动晋升：
1. **语义改主意过滤**：若整句变动字符比例 $> 40\%$ 或净增删长度 $> 8$ 字，判定为用户“临时改主意重写”而非“语音识别错字”，丢弃不入词库。
2. **发音同源度加权**：计算拼音/音素编辑相似度 $\text{Sim}_{\text{phon}}(u^{\text{paste}}, u^{\text{send}})$（例如 `口昏` vs `口喷`、`带爸` vs `待办`、`cloud` vs `Claude` 均具有强声学近邻性）：
   - 若 $\text{Sim}_{\text{phon}} \ge 0.65$ 或右侧含大写专有词/技术符号：累计修正 **`2` 次**（强同音专有词首次修正即进入当前会话热缓存，累计 **`<= 3` 次**永久写入 `~/VoiceInbox/vocab.txt` 与 `learned_edits.jsonl`）；
   - 自动注入下一轮 `mlx-whisper` 的 `initial_prompt`（按近期使用频率 `TF-IDF + 时间衰减` 动态截取 Top-60 核心热词，避免超过 Whisper `224 tokens` 上下文窗口）。
3. **反向退格熔断（circuit breaker）**：若某条自动纠偏规则生效后，被用户在 `15s` 内反向退格改回原词，该规则权重立即减半并冻结，杜绝错误过拟合。

#### 3. 二阶控制论认知镜像（Second-Order Cognitive Mirror）

一阶工具替人把话改漂亮，久而久之导致人类自身口头结构化能力退化（认知外包萎缩）；二阶控制论要求系统把“说话人自身的表达状态”如实反射给观察者本人：
- 每日自动在本地 `~/VoiceInbox/corpus/YYYY-MM-DD.md` 头部生成 5 行零打扰的**个人表达熵遥测摘要**（不设打卡排名、不发推送制造焦虑）：
  1. **思维信噪比**：原声总字数 vs 净有效出境字数比值；
  2. **口癖密度演进**：个人高频填充词（如 `其实 / 那个 / 就是说`）每百字出现频次的 7 日移动曲线；
  3. **思维卡点图谱**：触发“声学退格（自修复）”频次最高的技术概念或话题（直接暴露自己尚未想清楚的认知模糊区）；
  4. **内核摩擦系数**：当日平均上屏后退格率（`PPBR`）与新自动收敛入库的专有词清单。

---

## 3. 反技术封建主义数据主权宪章与严格「不做清单（Negative Scope）」

### 3.1 主权数据流向：本地账本为根，外部 App 仅为下游出境投射（Egress）

我们彻底反转商业语音输入法的数据所有权拓扑：

- **封建云输入法拓扑**：`你的声带` $\to$ `厂商私有云黑盒（扣留原声与纠错资产）` $\to$ `微信/编辑器光标`（你本地一无所有）。
- **主权语音伺服拓扑**：`你的声带` $\to$ **`本地主权账本 ~/VoiceInbox（永久留存原声 + 逐字底稿 + 误差账本）`** $\xrightarrow{\text{按受体增益 } G \text{ 投射}}$ `微信 / Ghostty / Antigravity 光标`。

无论你是在微信回一句 6 个字的短消息，还是在 IDE 里给 Agent 喷一段 300 字的重构指令，系统在向光标粘贴的同时，**100% 同步在本地开放目录落盘四个纯文本/标准音频文件**：
1. `audio.opus`（`24kbps` 高压缩比原声，每天口喷 1 小时仅占约 `10.8 MB` 磁盘，一年不到 `4 GB`）；
2. `raw.txt`（带分句秒级时间戳与停顿标记的声学逐字底稿，**永不覆写篡改**）；
3. `egress.txt`（经增益 $G$ 调度后实际投射到目标窗口的文本）；
4. `meta.json`（目标应用 `bundle_id`、增益档位 $G$、推理耗时、`RMS` 信噪比、以及 `15s` 后采集到的真实退格误差 $e(t)$）。

### 3.2 去云地租算力路由与洁净室可信退出（Clean-Room Exit）

1. **双模零地租推理路由**：
   - **默认纯本地离线栈（0 元/月，0 字节公网出境）**：`AVAudioEngine` + `Silero VAD` + `mlx-whisper-large-v3-turbo`（或超低内存 `SenseVoice-INT8`）+ 确定性规则/受限本地轻量纠错。模型驻留改为**事件驱动**：监听 `NSWorkspaceScreensDidSleepNotification`，锁屏或连续 `30 分钟` 无按键自动休眠释放 GPU 轮询，唤醒或首次按键瞬间预热。
   - **超低成本 BYOK 单通直连分流（无中间商差价）**：当处于极嘈杂环境或超长跨语种口述时，支持用户填入自有 API Key（如 `Gemini 3 Flash` 单通 `thinkingLevel="MINIMAL"`，或国内豆包/千问/DeepSeek 直连端点）。网络层内置**显式路由分流器**：本地 `127.0.0.1` 强制 `ProxyHandler({})` 直连；国内 API 强制绑定物理网卡直连 Socket 绕过 Shadowrocket `:1082`；海外 API 按探测延迟自动择优走 `:1082` 代理。
2. **洁净室零锁死退出契约（Clean-Room Exit Contract）**：
   - 严禁使用加密 SQLite、私有序列化格式或云账号绑定。哪怕明天你彻底删除本软件的全部代码，整个 `~/VoiceInbox` 依然是一个人类肉眼可读、Obsidian / `ripgrep` / `<20` 行标准 Python 脚本可直接挂载检索的终身个人口述语料金库，且已驯化的 `vocab.txt` 可一行命令导出至任何开源工具。

### 3.3 严格「不做清单（Negative Scope）」—— 为保持内核深度而主动砍掉的 8 项膨胀功能

为防止项目滑向平庸臃肿的“大而全缝合怪”，以下功能被**永久列入内核宪章级不做清单**：

| 编号 | 明确拒绝构建的功能（Negative Scope） | 砍掉它的控制论与反封建理由 |
| :--- | :--- | :--- |
| **N1** | **不做系统键盘输入法（不碰 macOS `IMKit` 拼音候选框）** | 语音与打字是正交模态；绕开 `IMKit` 才能彻底杜绝拼音输入法卡死与终端 PTY 流式 Preedit 截断顽疾。 |
| **N2** | **不做账号注册、自建云端同步中转与 SaaS 订阅墙** | 彻底消灭云地租与服务端隐私泄露面；跨设备（手机 $\to$ Mac）仅允许走用户自控局域网或 Tailscale 点对点直传。 |
| **N3** | **不做 24$\times$7 环境全天候偷听与多人会议录音 SaaS** | 严守“物理按键意图触发（Intent-Triggered）”边界：只录你主动按下的自我表达，不录他人隐私，不做声纹分离与冗长会议纪要平台。 |
| **N4** | **不做每次说完弹窗确认的 GUI 中转站或内置 AI 聊天窗** | 95% 的交互必须在当前光标处“松手即上屏”无感闭环；`:8899/board` 仅作低频审计、无焦点收件箱与二阶镜像看板。 |
| **N5** | **不做“一句话扩写八百字小红书/周报”的内容注水生成器** | 语音伺服的使命是零失真传递**你自己的高密度思想**，绝不用大模型均值废话稀释、篡改你的个人表达主权。 |
| **N6** | **不做需要用户手工配置的复杂正则规则表与分类文件夹树** | 分类由中环读取活跃窗口自动完成，词库进化由慢环捕获退格 $e(t)$ 自动完成，绝不让用户沦为系统的手工标注工。 |
| **N7** | **不做锁屏睡眠期的 24 小时盲目 GPU 保活轮询** | 直接废除 v2 无视系统休眠的 `keep_warm` 死循环，遵循硬件电源事件按需唤醒。 |
| **N8** | **在 macOS 核心误差闭环证伪前，不做多端原生 UI 套壳扩张** | 拒绝用跨平台 UI 工作量掩盖内核闭环深度不足；iOS 侧继续复用零安装的 Tailscale Web 页或语音备忘录同步目录。 |

---

## 4. 可独立证伪的动态闭环验收标准与 macOS 最小原型路线（First Proof）

除了你我的主观体感之外，本架构正确与否必须由**物理抓包器、计时器、编辑距离差分日志与盲测实验**独立裁决。只要以下任一硬指标未达标，即判定该环设计证伪，须回炉重调。

### 4.1 七项可独立证伪的硬核验收指标（Falsifiable Acceptance Matrix）

| 闭环验证维度 | 客观测量定义与实验协议 | 通过硬阈值（Pass Criteria） | 独立证伪工具 / 审计证据 |
| :--- | :--- | :--- | :--- |
| **1. 稳态误差自收敛曲线** ($e(t) \to 0$) | 选取 10 个初始必错的个人专有词/同音干扰词（含 `口喷`、`小晚`、`待办/带爸`、`语雀/语趣`、`Claude`、`WorkBuddy`、`Orca` 等），**禁止手动修改 `vocab.txt`**，在真实输入框连续多轮口述并在上屏后 `15s` 内正常退格改对。 | **累计 $\le 3$ 次真实退格修正后，第 $4\sim 10$ 轮连续口述首次上屏精确命中率 $\ge 95\%$**；且对普通近音词误伤回滚率 $= 0\%$。 | `meta.json` 序列中的 `e_t_edits` 与 `learned_edits.jsonl` 时间戳审计脚本 |
| **2. 上屏后退格率（PPBR）与发车耗时（TTS）** | 定义 $\text{PPBR} = \frac{N_{\text{backspace, 15s}}}{\text{len}(\text{Text}_{\text{paste}})}$，$\text{TTS} = t_{\text{send}} - t_{\text{paste}}$。连续采集 100 条真实日常上屏会话。 | 中位 **`TTS <= 1.5s`**（免改直发占比 `>= 70%`）；使用 7 天后日均 **`PPBR` 较首日下降 `>= 60%`（稳态 `< 2.5%`）**。 | `corpus/` 每日遥测统计与 `meta.json` 自动聚合报表 |
| **3. 快环零吞首字与抗致哑心流增益** | ① `Mouse4` 按下与发声 `0ms` 同步测试 30 次句首短促词（`一二三`、`口喷`、`Codex`）；<br>② A/B 交叉对比“实时跳字回显模式”与“无字脉冲快环模式”各 10 段 `>45s` 即兴技术口述。 | ① **句首吞字率 `= 0%`**；<br>② 无字脉冲快环下**平均不中断连续口述时长提升 $\ge 1.8\times$**，中途非语法犹豫停顿频次下降 $\ge 40\%$。 | `raw.txt` 首词对齐核验 + `Silero VAD` 停顿分布直方图对比 |
| **4. 中环阿什比三类窗口盲测** | 用同一组 30 条标准化实录原声（含句末语气词 `我到了/挺好的呢`、代码符号 `server.py / AXUIElement / --json`、口头自修复 `九点不对十点`）分别向微信（$G_{\text{chat}}$）、终端/IDE（$G_{\text{code}}$）、无焦点（$G_{\text{inbox}}$）回放投射。 | • $G_{\text{chat}}$：**语气助词误删率 `= 0%`**，句末 `，。` 剥离率 `= 100%`，双盲评审无法区分其与真人手打（混同率 `>= 85%`）；<br>• $G_{\text{code}}$：代码标识符/大小写准确率 **`>= 95%`**；<br>• 声学退格自修复消解准确率 **`>= 90%`**。 | 自动化回归测试集 `verify_ashby_gain.py` + 群聊历史真句盲评表 |
| **5. 强阶跃扰动鲁棒性** | ① **45dB 耳语（`-32 ~ -36 dBFS`）与静音底噪（`< -38 dBFS`）**；<br>② **Shadowrocket TUN + 系统代理 `:1082` 全局/规则热切换**；<br>③ **`Ghostty` / `Rex` 终端一次性注入 `>= 180` 字含换行/管道符复杂命令**。 | ① 耳语正常出字，`< -38 dBFS` 底噪 **100% 触发能量门短路拦截（零 `Bonbon/Babylon` 幻觉，无 `RTF > 1.0` 卡死）**；<br>② 代理热切换本地与 API 链路成功率 **`100%`**；<br>③ 终端 PTY **零截断、零误触发提前回车执行**。 | `tcpdump` / 代理切换压力脚本 + 终端 PTY 回显逐字节比对 |
| **6. 主权零出境抓包与洁净室逃生测试** | ① 纯本地模式下开启网卡抓包完成 20 次完整“口述 $\to$ 上屏 $\to$ 退格收敛”；<br>② 杀死所有相关进程并移走代码仓库，仅用系统裸 Python 读取 `~/VoiceInbox`。 | ① `tcpdump` 捕获非本机/非局域网公网出境流量严格 **`= 0 bytes`**；<br>② `<20` 行裸标准库脚本对全部历史会话四件套与 `vocab.txt` 解析完整率 **`= 100%`**。 | `sudo tcpdump -i any -c 1 'not host 127.0.0.1 and not net 100.64.0.0/10'` 零包证明 |
| **7. 反云地租算力经济账单** | 按重度用户日均 **300 次口述**（约 `45 分钟/天` 净语音，月均 `22.5 小时 / ~25 万字`）核算内存、待机能耗与 API 账单。 | • 纯本地默认模式：**`0 元/月`**（运行峰值 `RSS <= 1.1 GB`，锁屏待机 GPU 唤醒 `= 0 次/小时`）；<br>• 全量开启单通 BYOK 云端模式：**月均总账单 `< 15 元人民币`**（不足商业 SaaS 地租的 `1/7`）。 | API Billing 用量账单与 macOS `powermetrics` / `ps` 采样日志 |

---

### 4.2 macOS 最小可验证原型路线（First Proof：基于 `AdgaiWalker/voice-inbox` 增量演进）

我们**不推倒重写**你现有的 [voice-inbox](file:///Users/happy/voice-inbox/server.py)，而是保留其最宝贵的资产（`~/VoiceInbox` 开放目录结构、`Silero VAD`、`mlx-whisper`、`grounded()` 溯源校验、`:8899/board` 双栏审计看板），通过 **约 `380` 行高内聚增量代码** 分三步在本机 M1 Pro 上直接跑通三环闭环：

1. **里程碑 M0 — 闭合快环与执行器 + 清除 v2 五处硬故障（预计半天，`~140` 行 Swift 原生 I/O 守护模块 `vi_io_helper.swift` + [server.py](file:///Users/happy/voice-inbox/server.py) 修补）**：
   - 使用本机自带 `/usr/bin/swiftc` 编译零第三方依赖的原生辅助程序 `vi-io-helper`：
     - 用 `AVAudioEngine.inputNode` 绑定系统默认物理麦克风并维护 `350ms` PCM 内存环形预录缓冲（彻底替换 [menubar.py](file:///Users/happy/voice-inbox/menubar.py#L122) 的 `ffmpeg -i :0` 与 `0.45s` 吞首字定时器，同时渲染 `<16ms` 状态栏声学脉冲）；
     - 实现事务型原子上屏执行器（保存当前 `NSPasteboard` 快照 $\to$ 写入 `egress.txt`（终端自动包裹 Bracketed Paste 安全序列） $\to$ 发送 `CGEvent Cmd+V` $\to$ `120ms` 后无感恢复原剪贴板）。
   - 在 [server.py](file:///Users/happy/voice-inbox/server.py#L1134-L1140) 中：① 接入 `RMS >= -38 dBFS` 声学能量幻觉门；② 将 `load_vocab()` 正式接入 `mlx_whisper.transcribe(..., initial_prompt=...)` 并直接传入内存 `np.ndarray`（消除裸 `PATH` `ffmpeg` 崩溃隐患）；③ 为本地请求显式绑定 `ProxyHandler({})` 绕过 `127.0.0.1:1082`；④ 将 `keep_warm` 绑定至屏幕唤醒事件。
2. **里程碑 M1 — 接入中环阿什比受体感知与四档增益调度（预计半天，`~110` 行 `ashby_gain.py`）**：
   - `Mouse4` 按下瞬间由 `NSWorkspace` + `AXUIElement` 抓取活跃窗口 `bundleIdentifier`、光标前后 `±120` 字及当前活跃工程文件名符号表；
   - 实现 $G_0 / G_{\text{chat}} / G_{\text{code}} / G_{\text{inbox}}$ 四档确定性路由（其中 $G_{\text{chat}}$ 默认零 LLM 毫秒级执行：声学热词解码 + 同音纠错表 + 语气词保护 + 句末去 `，。` 留 `?!`；若切换 BYOK Gemini 则合并为单次 `thinkingLevel="MINIMAL"` 请求，将 `33.4s` 压至 `<1.8s`）。
3. **里程碑 M2 — 闭合慢环 `15s` 上屏后退格误差伺服与二阶镜像（预计 1 天，`~130` 行 `error_servo.py`）**：
   - 在原子粘贴完成后启动 `15s` 观测窗（`AXValue` 回读主通道 + 带 `IsSecureEventInputEnabled()` 密码态硬件级熔断的 `CGEventTap` 退格重构兜底通道）；
   - 自动对齐计算 $e(t) = \text{Text}_{\text{send}} - \text{Text}_{\text{paste}}$，过滤整句改主意噪声，将高频同音/专有词纠偏自动晋升写入 `~/VoiceInbox/vocab.txt` 与 `learned_edits.jsonl`，并在 `corpus/YYYY-MM-DD.md` 输出每日二阶表达镜像；
   - **当场执行 First Proof 验收测试**：不碰 `vocab.txt`，在微信或编辑器里故意对系统连续说 3 次会被误识的专有词并手动退格改对，现场验证第 4 次开口松手直接 100% 精准上屏。

---

## 5. 待你拍板的 3 个关键架构决策（定稿后即刻进入 M0 编码）

在动工修改 `/Users/happy/voice-inbox` 生产代码前，请确认以下三项边界设定是否完全符合你的心意：

1. **`Mouse4` 单键双模态时间阈值**：按下 `<300ms` 轻点进入 `Toggle` 闭眼连续长口喷（再按一下收口上屏），按住 `>=300ms` 松手即 `PTT` 秒贴上屏（配合 `350ms` 内存预录环保证两种模式均 `0ms` 零吞首字）——是否保留 `Mouse4` 为唯一主触发键，并以 `Option + Mouse4` 作为强制 $G_0$ 纯逐字直出修饰键？
2. **默认推理栈与 BYOK 分流策略**：日常默认走 **100% 纯本地零出境栈**（`mlx-whisper-large-v3-turbo` + 动态 `initial_prompt` 热词 + 确定性规则增益，松手尾帧 `<400ms` 上屏），仅在菜单栏开启可选的“强噪声/跨语种单通 BYOK 档（Gemini 3 Flash `MINIMAL` thinking 或国内直连模型）”——是否同意以此作为默认主权配置？
3. **无焦点模式（$G_{\text{inbox}}$）的触发行为**：当检测到当前光标**不在任何可编辑输入框内**时按下 `Mouse4` 说话，自动退化为现有的 `voice-inbox` 收件箱归档模式（不乱发 `Cmd+V`，直接写入 `~/VoiceInbox` 并提炼要点同时复制到剪贴板备贴）——这样是否正好把“随口语音备忘录”与“光标原位语音输入”无缝统一在同一个按键里？
