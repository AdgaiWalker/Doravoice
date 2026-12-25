# 口喷 AI 整理 v2（菜单栏形态）——做 Bot 做完汇报

记录：2026-12-11 19:20。做 Bot：按 `voice-ai-tidy-tech-plan-v2.md` 实施，
对照 `voice-ai-tidy-acceptance-v2.md`（14 项）自查。证据以 Mac 真机实测为准。
Thompson 全程未参与；以下两件事需他本人在 Mac 前点一次（见“需他做的两件事”）。

## 结论

- v2 已做完并跑通：菜单栏总台 + 手机录音入口 + 本地 Qwen2.5-7B 整理 + 看板对照。
- 14 项自查：12 项通过，1 项部分通过（第 8 项：首句延迟通过，整理并发未单独实测），
1 项未完全通过（第 11 项：Mouse4 热键待他授权；Mac 麦克风音频流待他在 Mac 前点一次授权后复测）。
- 无 Gemini、无云端调用；音频与文本不出 Mac。

## 交付物（都在 Mac 上，代码另有 VM 副本）

| 东西 | 位置 | 说明 |
|---|---|---|
| 录音 + 整理 + 看板服务 | `/Users/happy/voice-inbox/server.py` | v1 单文件扩展，1265 行→约 1400 行；VM 副本 `workspace/user/voice-v2-work/server.py` |
| 菜单栏总台 | `/Users/happy/voice-inbox/menubar.py` | rumps，VM 副本同目录 |
| 本地模型 | Ollama `qwen2.5:7b`（Q3_K_M，3.8GB） | `http://127.0.0.1:11434`，LaunchAgent `com.thompson.ollama` |
| 服务 | `com.thompson.voice-inbox`（8899）、`com.thompson.ollama`、`com.thompson.voice-menubar` | 全部开机自启，19:16 实测三进程都在跑 |
| 数据 | `~/VoiceInbox/` | 会话、语料 `corpus/`、`settings.json`、`vocab.txt`、`prompt.txt` |
| 测试脚本 | `~/voice-inbox/e2e_test.py`、`latency_probe.py`、`test_menubar_rec.py` | 留在 Mac 上供纠偏复测 |

## 14 项自查

### 1. 新录自动出稿 —— 通过
- 实测：`say` 合成 54.7 秒语音（含口头禅“呃、那个、就是”、重复句“整理要花多长时间”×3、
数字/人名/时间）走真实 WebSocket 流式录入，停录后自动整理。
- 会话 `2026-12-11/183741`：68.6s、266 字，`processed.md` + `processed.json` 齐全，
标题/摘要/分点（5 条）/待办（2 条）齐全；整理耗时 12.7–15.6s。
- server.log：`session done... tidy: queued` → `tidy done:... ollama/qwen2.5:7b 15.6s alerts: 2`（首次），
修复后重跑 `alerts: 0`。

### 2. 无编造 —— 通过
- 抽查 183741 终稿：5 条要点与 2 条待办逐条对原文——“录音存在哪里”“整理要花多长时间”
“下周三前跑通系统”“每天能讲两千字左右”“明天下午三点见张老师讨论学习计划”，
数字（两千、三点、下周三）、人名（张老师）均与原文一致；`alerts: []`。
- 另：7 个旧会话补跑全部 `alerts: 0`。

### 3. 整理有效 —— 通过
- 口头禅（呃、那个、就是）与重复句在 processed.md 里已去掉；纠正实例：
183741 “口碗”→“口喷”（词库命中）、174537 “口昏”→“口喷”（重跑后纠正）。

### 4. 对照显示正确 —— 通过
- `/session?d=2026-12-11&id=183741` 实测：原文栏 13 kept / 3 removed / 1 corrected，
AI 栏 2 条“AI 加”（标题+摘要）/ 3 条“已纠正”；删掉的句置灰+删除线，纠正句标黄，
AI 加结构标蓝。纠正行两边都有（先缺 AI 侧“已纠正”标记，已补上并复测通过）。

### 5. 无编造告警 —— 通过
- 10 个会话 `alerts` 全为 0。告警机制本身已验证能触发：首次整理曾误报 2 条
（grounding 判定太严），修成 bigram 覆盖判定后归零；标红样式与“原文无依据”标记已就绪。

### 6. 旧会话补齐 —— 通过
- 2026-12-10 的 7 个会话全部补跑：`174537/174705/184909/202937/211128/211400/212351`，
逐个 `ollama/qwen2.5:7b`，耗时 2.0–6.5s，`alerts: 0`，`/api/sessions` 全为“已整理”。

### 7. 重新整理可用 —— 通过
- 183741 重整理 3 次：每次旧稿留为 `processed.prev.md` / `processed.prev.json`，
状态与时间更新；`meta.json` 的 `processed_at` 同步更新。

### 8. 不阻塞录音 —— 部分通过（首句延迟通过，并发未单独实测）
- 延迟探针（带 1.2s 停顿的三句话，走真实 WS）：两次测量，首句/各句延迟分别为
2.59s / 1.60s / 2.13s 与 1.84s / 1.51s / 2.19s，全部在 1–3 秒内。
- 并发：整理跑在独立单 worker 线程池 + Ollama 独立进程，与转写（独立 2 worker）互不阻塞——
设计上不阻塞，但“整理进行时再录一段”的 live 并发组合未单独实测，留给纠偏 Bot 复测。

### 9. 数据不出 Mac —— 通过
- 整理只调 `http://127.0.0.1:11434` 的本地 Ollama；`grep` server.py / menubar.py 无
`googleapis / openai / anthropic / gemini`；无 Gemini 选项；key 与费用不涉及（无云端调用）。

### 10. 菜单栏顶行计数实时 —— 通过（无截图）
- menubar.log：`title set: 🎙 今日3条·389字·累计689字`，与 `/api/stats`
`{"today": {"count": 3, "chars": 389}, "total": {"count": 10, "chars": 689}}` 逐字对得上；
新会话停录后 5 秒内刷新（0 条→1 条→3 条均有日志）。
- 截图未拿到：Mac 显示器休眠，SSH 下 `screencapture` 报 `could not create image from display`，
`launchctl asuser` 报 `Operation not permitted`。纠偏 Bot 在 Thompson 用 Mac 时补一张截图。

### 11. 热键录音可用 —— 未完全通过（两点待他本人）
- 手机网页录音入口：通过（全部 WS 实测都走它）。
- 菜单栏点按录音机制：通过——MacRecorder 能建会话、收 `done`、排队整理
（GUI 测试会话 190623 / 191004 / 191113 均建出会话）。
- Mouse4 热键：未通过——`CGEventTapCreate` 返回 NULL，缺“辅助功能”授权。
菜单栏已显示“热键 Mouse4：未授权（点我去授权）”，点它打开系统设置对应页。
需 Thompson：系统设置 → 隐私与安全性 → 辅助功能 → 勾上本程序的 Python 解释器 → 重启菜单栏。
- Mac 麦克风音频流：未通过——GUI 上下文里 ffmpeg 打开 avfoundation 麦克风会卡住
（0 字节，`-9` 被杀；直接跑 ffmpeg 的 LaunchAgent 对照试验同样卡住、无文件生成），
而 SSH 下同一条命令正常出音频文件。极可能是首次使用的麦克风授权弹窗无人点（显示器休眠），
或后台 daemon 上下文拿不到麦克风。需 Thompson 在 Mac 前按一次菜单栏“开始录音”，
看到麦克风授权弹窗点“允许”后复测。已排除的坑：ffmpeg webm 写 pipe 会 0 字节缓冲
（已改走临时文件流式发送）；测试产生的 0 字节空会话已清理。

### 12. 每日语料 + 热加载 —— 通过
- 语料：`corpus/2026-12-11.md` 3 条、`corpus/2026-12-10.md` 7 条；重整理不重复追加
（去重逻辑已修并复测）；页脚合计正确（12-10：`7 条 · 300 字 · 累计 689 字`，
12-11：`3 条 · 389 字 · 累计 689 字`）。
- 热加载：改 `prompt.txt` 追加“标题必须以开头”，**不重启**直接重整理，
标题变为“”，验证通过后已恢复原提示词。`vocab.txt` / `prompt.txt` 每次整理都重新读文件。

### 13. 润色开关与只录模式 —— 通过
- 润色关：`POST /api/settings {"polish": false}` 后重整理，引擎 `rule（润色关）`，
processed.md 只有“正文（仅去口头禅，未重组）”，无摘要/待办；已恢复 `polish: true` 并重整回正常稿。
- 只录模式：`record_only: true` 时新录会话 190029 停录后 `tidy: skipped-record-only`，
只有 audio/meta/raw，无 processed.md；手动点“重新整理”后出稿；已恢复 `record_only: false`。

### 14. AI 稿标为草稿 —— 通过
- 默认全部 `state: undrafted`，processed.md 头标“AI 草稿 · 未打磨”，看板显示“未打磨”芯片。
- `POST /api/session/2026-12-10/202937/polish {"state": "polished"}` →
`{"ok": true, "state": "polished"}`，`/api/sessions` 显示 polished；
带文本的改稿保存同接口已测（processed.md 被改写），随后重整理回真稿并重新标为已打磨。
（小注：标已打磨后 md 头行同步改成“已打磨”，已修。）

## 与方案的偏差（已如实记录）

1. **模型量化 Q3_K_M 而非 Q4_K_M**：`ollama pull qwen2.5:7b` 两次失败——Mac 的 Shadowrocket
fake-IP DNS 把 registry 的 R2 跳转解析成 `198.18.1.8`，Ollama 的 Go 客户端拒绝非公网 IP。
改走 ModelScope 直下单文件 GGUF（Mac 上 12–14MB/s，HF 直连仅 200KB/s）。
分片版 Q4_K_M 也下完了，但 `ollama create` 不支持分片 GGUF（“has 1 shards, expected 2”），
故用单文件 `qwen2.5-7b-instruct-q3_k_m.gguf` 建出同名模型 `qwen2.5:7b`。
仍是 Qwen2.5-7B-Instruct 本地跑，只是量化低一档；整理质量实测可用（见上）。
磁盘一度满（136MB 剩），已清理分片/残留 blob，现剩 5.9GB。
2. **Q3_K_M 的 JSON 偶发不合法**：含杂音引号的原文会让模型输出截断 JSON（3 次失败记录）。
已修：送模型前把 `"` `\` 换成全角（raw.txt 本身不动）；corrections 改扁平字符串
`"原文句→纠正后"`；失败自动重试一次（temperature 0.2→0.1）；再失败才规则兜底并明标。
修复后 183741 与 7 个旧会话全部一次成功。
3. **系统代理坑**：macOS 系统代理（Shadowrocket `127.0.0.1:1082`）会让 Python urllib 连
`127.0.0.1:8899/11434` 也走代理并被掐断，菜单栏一度连不上服务。server.py 与 menubar.py
的 localhost 调用已全部改走无代理 opener（这是个真 bug，修完菜单栏才通）。
4. **SSH 通道约 60 秒会断**：长命令一律改 nohup 后台 + 轮询日志；VM 的 /tmp 会被清，
`macssh.sh` 中途重建过一次；VM→Mac 的 scp 大文件只有约 75KB/s（改走 ModelScope 直下），
但小文件 scp 正常；修好的 proxycommand 副本在 `workspace/user/voice-v2-work/proxycommand.py`。

## 已修的小问题（纠偏时可抽查）

- grounding 误报：改 bigram 覆盖判定（数字仍须精确命中），“下周三前跑通系统”不再误报。
- `removed` 巨条目会把全部原文句标“已去掉”：加长度 guard。
- 语料重整理重复追加：按会话去重；页脚曾用当天数写到旧日期文件：改按文件日期算。
- `read_raw_clean` 行间无分隔致规则整理粘句：改 `\n` 连接。
- 规则兜底稿句首残留 ASCII 标点：strip 补 ASCII 标点。
- 菜单栏 rumps 子菜单 `clear()` 在 NSMenu 未创建时崩溃：改逐项删除。
- 202937 退整理后状态回到未打磨：polish 接口现在同步改 md 头行。

## 需 Thompson 做的两件事（各一次点击，在 Mac 前）

1. **Mouse4 热键授权**：系统设置 → 隐私与安全性 → 辅助功能 → 勾上菜单栏程序的 Python
（`/Users/happy/voice-inbox/.venv/bin/python`），然后重启菜单栏（或等下次开机）。
未授权前热键不可用，菜单栏点按录音与手机录音不受影响。
2. **菜单栏录音麦克风授权**：在 Mac 前点菜单栏“● 开始录音”一次，若弹出麦克风授权点“允许”，
说一句话停录，看会话是否出字；若仍 0 字，把结果告诉 Muse（可能需另查 daemon 麦克风权限）。

## 实测耗时（Mac 真机）

- Ollama 模型首次加载后整理：短会话 2.0–6.5s，266 字长会话 12.7–15.6s。
- 流式首句延迟（两次探针，共 6 句）：1.51s–2.59s，全部在 1–3 秒内。
- 高精度重转（整段 large-v3-turbo 重跑 + 重新整理）：约 60s 内完成。
- 磁盘：开工前 13GB 空闲，现 5.9GB 空闲（Ollama 模型 blob 3.8GB + 工具）。

## 遗留与提醒

- whisper 尾音幻觉：停录后拖尾静音偶尔转出无意义英文/重复“对了”（如 183741 重转后的
`[54.4s] 请cock让 Babylon seals...`）。整理时已忽略进 removed，但原文里留着；不影响使用，
后续可考虑截掉过短尾音再转。
- Q3_K_M 偶有“想当然”的纠正（如把正确词改错、给无错字加注释），都展示在对照页可复核，
未藏起来；若 Thompson 觉得整理质量不够稳，下一步可换 Q4_K_M 单文件或 MLX 版再测。
- 0 字节测试会话 191004 / 191113 已删；183741 / 185727 / 190029 三个 `say` 合成测试会话留在
今日语料里（均为合成语音，非他本人录音）。

## 交给纠偏 Bot

- 按验收方案 v2 逐项复核，重点复核：第 8 项整理进行时再录的并发延迟、第 10 项菜单栏截图
（需显示器亮着）、第 11 项（两项授权只能 Thompson 本人做，纠偏时确认菜单栏提示是否到位即可，
不要代点授权）、第 14 项改稿保存。
- 复测脚本都在 Mac `~/voice-inbox/`（`e2e_test.py`、`latency_probe.py`；
注意 `latency_probe.py` 直接跑无输出是因缺 `if __name__` 入口，用
`./.venv/bin/python -u -c "import latency_probe; latency_probe.main()"` 跑）。
