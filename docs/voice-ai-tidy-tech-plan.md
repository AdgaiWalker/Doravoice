# 口喷 AI 整理 + 原文对照：技术方案

记录：2026-12-11。问题定义见 `voice-capture-problem.md`，总体方案见 `voice-capture-plan.md`（Phase 2 的前两项）。本次只做两件：**AI 整理**（raw.txt → processed.md）与**原文/AI 稿对照**（看板里左右对照 + diff 高亮）。不做导出 ZIP、每日总数、标签、协调 agent、接力——那些另起一轮。

## 现状（2026-12-11 实测）

- 录音器已跑通：Mac 服务 `/Users/happy/voice-inbox/server.py`（aiohttp + mlx-whisper large-v3-turbo + Silero VAD），手机走 Tailscale https 录，Mac 浏览器走 `http://127.0.0.1:8899`。
- 会话在 Mac `~/VoiceInbox/YYYY-MM-DD/HHMMSS/`，每会话有 `audio.opus`、`raw.txt`、`meta.json`；2026-12-10 已有 7 个会话。
- `server.py` 里没有任何 processed / diff / export 的代码；`processed.md` 一个都没有。
- Mac 上没有 Ollama（`which ollama` 无结果）；whisper 模型在 `models/whisper-large-v3-turbo`。

## 方案

### 1. 模型：Mac 本地 Qwen2.5-7B，经 Ollama 调

- 在 Mac 上装 Ollama，拉 `qwen2.5:7b`（约 4.7GB；12-10 实测磁盘剩 23GB，够用）。
- 只换调用口，不动录音与转写管线；处理走本地模型，音频与文本不出 Mac。
- 备选：Ollama 装不上或 7B 在 M1 Pro 上太慢，改 MLX 版 Qwen2.5-7B（同样本地），并在汇报里如实写换了什么、为什么。禁止悄悄改云端模型。

### 2. 触发：停录后自动整理，不阻塞录音

- 会话停录落盘后，服务端后台起一个整理任务（与流式转写互不阻塞）；看板会话状态从“未整理”变“整理中”再变“已整理”。
- 每会话一个“重新整理”按钮，可重跑并覆盖更新（保留上一次 processed.md 为 `processed.prev.md`，防丢稿）。
- 整理失败（模型未起、超时）时状态标“整理失败 + 原因”，绝不生成空稿冒充。

### 3. 整理规则：只整理，不编造

- 输入只有 `raw.txt`；输出 `processed.md`，固定结构：标题（≤20 字）→ 摘要（≤3 行）→ 分点正文 → 待办（有则列，无则写“无”）。
- 做四件事：去口头禅与重复、纠正识别错字、按结构分点、提炼摘要与待办。
- 红线：processed.md 里的每一点都必须能在 raw.txt 中找到依据；不确定的词保留原文、不猜；数字、人名、时间照原文抄，不改写。

### 4. 对照：看板里原文与 AI 稿左右对照 + diff 高亮

- 会话页左右两栏：左原文（raw.txt 按句分行），右 AI 稿（processed.md 渲染后）。
- 句级 diff（不做花哨词级对齐）：删掉的口头禅/重复句在原文栏置灰 + 删除线；被纠正的句在原文栏标出、AI 稿对应句标出；AI 新加的结构（标题、分点符号、摘要句）在 AI 稿栏标“AI 加”。
- 对不上的句（AI 稿有、原文无且非结构添加）标红告警——这是编造检查，验收时重点看。

### 5. 存储：与会话放一起

- 每会话新增 `processed.md` 与 `processed.json`（模型名、整理耗时、去口头禅句数、状态）；`meta.json` 补 `processed: true/false` 与 `processed_at`。
- 旧的 7 个 2026-12-10 会话全部补跑一遍整理，作为真实测试数据。

### 6. 实施顺序

1. 装 Ollama + 拉模型，通一个最小调用（用一段真实 raw.txt 跑通，确认出稿格式对）。
2. 接入 server.py：停录后自动整理 + 状态机 + 重新整理接口。
3. 看板会话页：左右对照 + diff 高亮 + 状态显示。
4. 补跑 7 个旧会话；按验收方案自查。
5. 交纠偏 Bot 按验收方案核对（见 `voice-ai-tidy-acceptance.md`）。
