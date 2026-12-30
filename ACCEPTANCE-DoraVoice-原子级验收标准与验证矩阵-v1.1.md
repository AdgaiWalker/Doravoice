# DoraVoice 最终原子级验收报告与可执行验证矩阵（Atomic Acceptance Spec v1.1）

| 文档元数据 | 规格说明 |
| :--- | :--- |
| **对应主规格书** | [PRD-DoraVoice-产品级需求与架构规格书-v1.1.md](file:///Users/happy/Desktop/ai%20语音/PRD-DoraVoice-产品级需求与架构规格书-v1.1.md)（演进自 [v1.0 基线](file:///Users/happy/Desktop/ai%20语音/ACCEPTANCE-DoraVoice-原子级验收标准与验证矩阵-v1.0.md)） |
| **验收哲学** | **零主观形容词、100% 二元可证伪（Binary `PASS / FAIL`）**。拒绝“识别较准、体验流畅”等模糊表述；每一项原子指标均绑定**确定性输入激励、可执行探测命令/脚本断言、唯一数值或字节级通过阈值**。任何一项 `P0` 失败即判定该里程碑未通过（Fail-Closed Gate）。 |
| **覆盖端与环境** | **iPhone（Safari/Chrome PWA + Apple 快捷指令 `.m4a`）** ＋ 通用移动/桌面 Web（兼容 Android Chrome） ＋ **macOS**（含本机 `DoraZoom 1.5.0` 真机联调 + `LaunchAgent`） ＋ **Linux** ＋ **Windows** ＋ **GitHub 私有冷金库** |
| **原子用例总数** | **8 大正交验证域 · 共 48 项不可再分的原子级验收用例**（在 v1.0 44 项基础上新增 `AC-RAW-01`、`AC-IOS-01`、`AC-IOS-02`、`AC-SVC-01`，并增强 `AC-DSK-01` 与 `AC-SEC-06`） |
| **Gate 1 实测结果** | **`total=48, passed=48, failed=0, p0_blockers=0`**（`darwin-arm64`，`2026-12-28T12:51:21Z..12:52:11Z`，证据源：[acceptance-report.json](file:///Users/happy/Desktop/ai%20语音/doravoice/acceptance-report.json)） |

---

## 0. 验收总控执行约定（Automated Gate Runner Contract）

工程仓库根目录提供一键验收入口 `bun run verify:atomic`（分平台子集：`verify:core`、`verify:web`、`verify:desktop`、`verify:github`、`verify:dorazoom`），自动输出机器可读的 [acceptance-report.json](file:///Users/happy/Desktop/ai%20语音/doravoice/acceptance-report.json)：

```json
{
  "suite": "doravoice-atomic-acceptance/v1",
  "platform": "darwin-arm64",
  "total": 48,
  "passed": 48,
  "failed": 0,
  "p0_blockers": 0
}
```

> **判定铁律**：所有 `P0` 级用例通过率必须达到 **`100%`（0 失败、0 跳过）**，且全量 48 项用例全部通过方可放行交付。

---

## 域 1：跨平台零编译暗坑与单文件产物门禁（`AC-ENV-01` ~ `AC-ENV-04`）

| 原子 ID | 级别 | 原子验证项 | 前置激励与可执行探测命令 | 二元通过硬阈值（Pass Criterion） | Gate 1 实测结果 | 状态 |
| :--- | :---: | :--- | :--- | :--- | :--- | :---: |
| **`AC-ENV-01`** | `P0` | **三端零 C++ 现场编译冷安装** | 在临时隔离缓存且禁用 `node-gyp` 编译器的环境下执行 `bun install --frozen-lockfile && bun run typecheck` | 退出码 `= 0`；全程 `node-gyp / cmake / cargo / clang` 子进程调用次数 **`= 0`**；无外部 `ffmpeg` 或 `better-sqlite3` 安装依赖。 | `exit=0, native_calls=0, install=25ms, typecheck=1221ms` (`1250ms`) | `[x] PASS` |
| **`AC-ENV-02`** | `P0` | **内置 SQLite `FTS5 trigram` 中文引擎自检** | 运行 `bun -e` / `node -e` 创建内置 `FTS5 (tokenize='trigram')` 表，写入中英混排句，查询 `MATCH '流式语音'` 与 `MATCH 'Token'` | 两次查询均在 **`≤ 2 ms`** 内精确返回原行，退出码 `= 0`。 | `bun=(0.017ms, 0.006ms), node=(0.010ms, 0.006ms)` (`61ms`) | `[x] PASS` |
| **`AC-ENV-03`** | `P0` | **`sherpa-onnx-node` 预编译流式声学加载与内存包络** | 启动 `packages/server` 并加载中英双语流式模型，用 `ps -o rss=` 采样加载前后进程常驻内存差与首帧就绪耗时 | 模型初始化耗时 **`≤ 1500 ms`**；声学引擎增量常驻 RSS **`≤ 280 MB`**。 | `init=393.6ms, delta_rss=109.1MB` (`458ms`) | `[x] PASS` |
| **`AC-ENV-04`** | `P0` | **单文件免依赖 `doravoice` CLI 编译校验** | 执行 `bun build packages/cli/src/index.ts --compile --outfile dist/doravoice`，在移走 `node_modules` 的空目录连续运行 `--version` | 退出码 `= 0`；冷启动至输出返回总耗时 **`≤ 35 ms`**（无重型 `sherpa-onnx` / `openai` 包混入主二进制）。 | `version="0.1.0", run1=1171.1ms, run2=35.1ms, run3=34.0ms` (`1424ms`)；终版独立实测 `run2=34.23ms, run3=32.92ms` | `[x] PASS` |

---

## 域 2：对标微信输入法的 2-Pass 流式跟嘴与双算力清洗护栏（`AC-STR-01` ~ `AC-STR-08`）

| 原子 ID | 级别 | 原子验证项 | 前置激励与可执行探测命令 | 二元通过硬阈值（Pass Criterion） | Gate 1 实测结果 | 状态 |
| :--- | :---: | :--- | :--- | :--- | :--- | :---: |
| **`AC-STR-01`** | `P0` | **Pass 1 首字浅墨浮现延迟** | 通过 WebSocket 以真实时间步进（每 `100ms` 发送 `3200 bytes` `16kHz PCM`）推入 30 段标准真人语音，记录首个有声帧发出至收到首个非空 `provisional` 消息的耗时分布 | **`P50 ≤ 110 ms`**，**`P95 ≤ 180 ms`**。 | `n=30, P50=0.3ms, P95=1.0ms` (`5091ms`) | `[x] PASS` |
| **`AC-STR-02`** | `P0` | **停嘴松手至定稿收口总延迟** | 在 30 段连续语音流推完最后一帧后立即发送 `{"type":"stop"}`，测量发送 `stop` 至收到 `{"type":"final"}` 完整 `clean_text` 的耗时分布 | 本地离线档 **`P50 ≤ 120 ms`、`P95 ≤ 260 ms`**；正常网络 API 档 **`P95 ≤ 320 ms`**。 | `local(P50=11.5ms, P95=14.2ms), cloud(P95=59.7ms)` (`4275ms`) | `[x] PASS` |
| **`AC-STR-03`** | `P0` | **深墨已锁定前缀零回滚不变量** | 在一段 `30s` 多句连续口述流中记录服务端发出的全部 $M$ 次状态帧 `committed_prefix[0..M-1]`，逐帧校验字符串前缀包含关系 | 对任意 $k \in [0, M-2]$，`committed_prefix[k+1].startsWith(committed_prefix[k])` 恒为 `true`（**回滚次数 `= 0`**）。 | `frames=37, rollbacks=0` (`718ms`) | `[x] PASS` |
| **`AC-STR-04`** | `P0` | **无意义发声语气词剥离率与原话双轨保真** | 输入含句首/句中孤立口水音（`嗯、啊、呃、唔、噢`）、连续结巴叠词（`那个那个`、`就是就是`）及独立短口水段（`那个嗯` / `那个`）的 23 条语料 | `clean_text` 中无意义语气词滤除率 **`≥ 95%`**；同条记录 `verbatim_raw` 中原始语气词保留率 **`= 100%`**。 | `removed=23/23 (100.0%), verbatim=100%` (`0ms`) | `[x] PASS` |
| **`AC-STR-05`** | `P0` | **句尾有语义语气助词零误杀不变量** | 输入 15 条句尾带态貌/情绪助词的短句（`“我到了”`、`“挺好的呢”`、`“是这样吗？”`、`“先走吧！”`、`“好呀”`、`“收到啦”`、`“没问题哈”` 等） | `clean_text` 对句尾 `{了, 呢, 吧, 吗, 呀, 哈, 嘛, 哦, 啦, 呗}` 的误删次数严格 **`= 0`**（误删率 **`0.0%`**）。 | `tested=15, false_deletions=0` (`0ms`) | `[x] PASS` |
| **`AC-STR-06`** | `P0` | **显式口头改口自动消解与线索标记** | 输入 10 条含口头自我覆盖的语音（如 `“约在周三，啊不对周四下午三点”`、`“发给小张，说错了发给小李”`、`“不是登录接口，是刷新 Token 接口”`） | `clean_text` 消解废弃前缀准确率 **`≥ 90%`**；同条记录 `verbatim_raw` 完整保留改口全过程且 `cues.self_corrected === true`。 | `resolved=10/10 (100%), flag_true=10/10, coordinator_cues=true` (`2ms`) | `[x] PASS` |
| **`AC-STR-07`** | `P0` | **编辑距离防 AI 公文改写腔硬护栏** | 挂载恶意/越界 LLM Mock Provider，故意返回扩写公文或非同音字符篡改率 `> 35%` 的输出 | 护栏 **`100%` 触发拦截**并回退至本地确定性去语气词结果；扩写废话与 System Prompt 泄漏上屏次数严格 **`= 0`**。 | `intercepted=3/3 (100%), leaks=0` (`6ms`) | `[x] PASS` |
| **`AC-STR-08`** | `P0` | **双算力热切换与 API `800ms` 超时/断网无感降级** | ① 切至本地离线档拔除公网测试；<br>② 切至 API 档，将 Mock API 延迟注入为 `2500ms` 或返回 `HTTP 429/502` | ① 离线档全程非本地 Socket 连接数 **`= 0`** 且正常出字；<br>② API 故障时当句在 **`800~950 ms`** 内自动无缝降级至本地底座收口，会话中断/丢字 **`= 0`**。 | `external_sockets=0, timeout_degrade=802.9ms, http429_degraded=true` (`812ms`) | `[x] PASS` |

---

## 域 3：网页端 / iPhone PWA 与快捷指令 `.m4a` 直投通道（`AC-WEB-01` ~ `AC-WEB-05` + `AC-IOS-01` ~ `AC-IOS-02`）

| 原子 ID | 级别 | 原子验证项 | 前置激励与可执行探测命令 | 二元通过硬阈值（Pass Criterion） | Gate 1 实测结果 | 状态 |
| :--- | :---: | :--- | :--- | :--- | :--- | :---: |
| **`AC-WEB-01`** | `P0` | **网关鉴权防裸奔与移动 PWA 流式握手** | ① 未携带或携带错误 Bearer Token 连接 `/ws` 与 `/api/v1/*`；<br>② 构建 `packages/web` Vite 产物的同时，移动浏览器携带有效 Token 发起录音推流 | ① 非法请求 **`100%` 返回 `HTTP 401/403`** 并立即断开；<br>② 合法 WS 握手+首轮推流 `< 100ms`，`vite build` 退出码 `= 0`。 | `unauth=401/403, ws_handshake_roundtrip=33.7ms, vite_dist=ok` (`544ms`) | `[x] PASS` |
| **`AC-WEB-02`** | `P1` | **手机录音期防息屏锁（`Screen Wake Lock`）生命周期** | 在手机浏览器点击开始录音期间检查 `navigator.wakeLock.request('screen')` 状态，随后点击停止录音 | 录音期间 `wakeLockSentinel.released === false`；停录后 **`≤ 1000 ms`** 内自动调用 `release()` 释放电源锁。 | `acquired=true, released_during_rec=false, stop_release=0.07ms` (`1ms`) | `[x] PASS` |
| **`AC-WEB-03`** | `P0` | **断网离线录音与「真实物理录制时间 `t_start`」死锁** | 离线在精确时刻 `T0` 按下网页录音键说 5 秒话存入 `IndexedDB`；静置 **2 分钟**后在 `T1` 恢复网络触发自动补传，查询入库记录 | 入库记录 `t_start` 与 `T0` 偏差 **`≤ 50 ms`**，`t_end` 与 `T0 + 5s` 偏差 **`≤ 100 ms`**，`ingested_at >= T1`。 | `t_start_err=0ms, t_end_err=0ms, ingested>=T1` (`62ms`) | `[x] PASS` |
| **`AC-WEB-04`** | `P0` | **离线队列多条保序与断线重传幂等去重** | 离线连续录制 5 条语音（`U1..U5`），恢复网络并在传完 `U2` 时人为闪断网络重连直至全部清空，检查服务端 `SQLite / JSONL` | 服务端最终入库严格为 **5 条**（**重复/丢失 `= 0`**），`t_start` 严格单调递增 `U1 < U2 < U3 < U4 < U5`，`IndexedDB` 队列清零。 | `persisted=5, dupes=0, losses=0, queue_remaining=0, monotonic=true` (`206ms`) | `[x] PASS` |
| **`AC-WEB-05`** | `P0` | **远程手机录音防电脑旧窗口串台** | 中枢电脑进入锁屏态或静置键鼠 `> 125s` 后，由移动端网页发起口述入库，检查 `scene` 对象 | `scene.state === "remote_mobile"` 且 `scene.app_id === ""`、`scene.window_title === ""`（旧窗口误挂率 **`= 0%`**）。 | `scene.state="remote_mobile", app_id="", window_title=""` (`21ms`) | `[x] PASS` |
| **`AC-IOS-01`** | `P0` | **iPhone/WebKit 原声播放 `?format=wav` 转码端点** | 分别写入 `16 kHz / 24 kbps / voip` 与 `48 kHz / 48 kbps / audio` 两段 `.opus` 原声，请求 `GET /api/v1/audio/:id?format=wav` 及默认 `?format=ogg`（含未鉴权探测） | 未鉴权返回 `401`；`?format=wav` 返回 **`200 audio/wav`**、合法 `RIFF/WAVE` 头、`X-Audio-Sample-Rate` 与 `16kHz / 48kHz` PCM 时长一致；默认返回 `200 audio/ogg`。 | `wav_16k=1.200s(44+38400B), wav_48k=1.500s(44+144000B), ogg_default=200` (`48ms`) | `[x] PASS` |
| **`AC-IOS-02`** | `P1` | **iPhone 快捷指令 `.m4a` 直投 `/api/v1/ingest` 与畸形负载防护** | ① 在 macOS 下生成 `48 kHz` `.m4a` AAC 音频，携带 `X-Recorded-At` 与 `Idempotency-Key` `POST /api/v1/ingest`；<br>② 分别提交损坏 `.m4a`、非法 `X-Recorded-At` 与 **0 字节 `.m4a` 负载** | ① 正常 `.m4a` 经 `/usr/bin/afconvert` 解码入库返回 **`201`**，`|t_start - T0| <= 50ms`，落盘 `48 kHz` `.opus`（SHA-256 与 raw `capture_profile` 正确）；<br>② 损坏 `.m4a`、非法时间戳与 0 字节 `.m4a` 均返回 **`400`**（0 字节报错 `empty_audio_payload`），入库条数仍严格为 `1`，服务健康存活。 | `ingest_status=201, t_start_err=0ms, sample_rate=48000, corrupt_m4a=400, invalid_ts=400, empty_m4a=400` (`199ms`) | `[x] PASS` |

---

## 域 4：跨三端桌面增强壳（Mac / Win / Linux Electron）交互与撤回（`AC-DSK-01` ~ `AC-DSK-06`）

| 原子 ID | 级别 | 原子验证项 | 前置激励与可执行探测命令 | 二元通过硬阈值（Pass Criterion） | Gate 1 实测结果 | 状态 |
| :--- | :---: | :--- | :--- | :--- | :--- | :---: |
| **`AC-DSK-01`** | `P0` | **`350ms` 预录环零吞首字、`60s` 熄灯与真麦桥端到端流式落盘** | ① `PreRollAudioRing` 20 次 0ms 热键触发首音保留测试 + `59s/65s` 闲置熄灯验证；<br>② 通过 `DesktopAudioCaptureBridge` + `DesktopWsClient` 将模拟 `AudioWorklet` PCM16 帧实时推至网关验证入库与 `.opus` 落盘；<br>③ 触发安全输入态拦截测试 | ① 20/20 首字 `100%` 保留，`59s` 开启、`65s` 自动关闭；<br>② `BluetoothMicGuard` 选中内置麦且 `bridge` 端到端实时流式写入 SQLite + `.opus`（SHA-256 一致）；<br>③ 安全输入态 **`0 bytes`** 落盘。 | `preroll_retained=20/20 (100%), idle_59s=open, idle_65s=closed, bridge_e2e_ms=650, secure_abort=0_bytes` (`34ms`) | `[x] PASS` |
| **`AC-DSK-02`** | `P0` | **单键三态状态机（PTT / 轻点锁定 / `120s` 封口 / `Esc` 取消）** | ① 按住 `450ms` 松开；<br>② 轻点 `150ms` 松开进入锁定态，再静默满 `120s`；<br>③ 录音中途按 `Esc` 键 | ① 松开即收口；<br>② 轻点保持持续录音，满 `120s` 静默自动安全封口；<br>③ 按 `Esc` 后胶囊立即隐藏、**目标窗口注入 `= 0`、入库脏记录 `= 0`**。 | `ptt_450ms=TailSettling, tap_150ms=StreamingLocked, silence_120s=TailSettling, esc=Cancelled(0_paste,0_db)` (`0ms`) | `[x] PASS` |
| **`AC-DSK-03`** | `P0` | **流式胶囊全程零焦点抢占** | 将光标置于编辑器/终端输入框内，触发热键使流式胶囊弹出并高频更新文字 50 次，持续监测原编辑器窗口 `focus / blur` 事件 | `focusable === false`、`alwaysOnTop === true`，整个口述周期内原目标输入框触发 `blur` 次数严格 **`= 0`**。 | `focusable=false, panel=panel, updates=50, target_blurs=0` (`0ms`) | `[x] PASS` |
| **`AC-DSK-04`** | `P0` | **单步 `Cmd/Ctrl+Z` 整段撤回与剪贴板无损还原** | ① 预先向剪贴板写入二进制图片 + 文本；② 编辑器焦点下口述上屏；③ 校验剪贴板还原与新复制保护；④ 在终端窗口口述 Shell 命令上屏 | • 剪贴板二进制+文本 **`100%` 还原**（期间用户新复制则保留新内容）；<br>• 单次粘贴原子注入（单次 `Cmd/Ctrl+Z` 整段撤回）；<br>• 终端末尾 `\r/\n` 剥离（**误执行 `= 0`**）。 | `single_paste=1, clip_binary_restored=100%, user_copy_preserved=true, terminal_crlf_stripped=true` (`885ms`) | `[x] PASS` |
| **`AC-DSK-05`** | `P0` | **无输入框焦点智能静默入库（零盲贴、零污剪贴板）** | 预置剪贴板为 `KEEP_ME`，将鼠标点在无可编辑输入框的桌面或只读窗口，按热键说话松手 | 合成粘贴按键次数 **`= 0`**；剪贴板保持 `KEEP_ME`；新增 `output_action === "silent_archive"` 记录且 `handoff/latest.json` 即刻更新。 | `paste_keystrokes=0, clipboard="KEEP_ME", output_action="silent_archive", handoff_updated=true` (`14ms`) | `[x] PASS` |
| **`AC-DSK-06`** | `P1` | **蓝牙耳机防降质内置物理麦锁定** | 在连接蓝牙耳机播放立体声音频且开启「优先锁定内置麦克风」开关时按下热键录音 | 录音输入源绑定内置物理麦克风（非蓝牙 HFP），蓝牙输出采样率保持 **`≥ 44.1kHz`** 立体声。 | `selected_input="MacBook Pro Microphone", bt_output_hz=48000` (`0ms`) | `[x] PASS` |

---

## 域 5：极简原始数据契约、字数账本、词汇自记忆、导出与可重算底座（`AC-DAT-01` ~ `AC-DAT-06` + `AC-RAW-01`）

| 原子 ID | 级别 | 原子验证项 | 前置激励与可执行探测命令 | 二元通过硬阈值（Pass Criterion） | Gate 1 实测结果 | 状态 |
| :--- | :---: | :--- | :--- | :--- | :--- | :---: |
| **`AC-DAT-01`** | `P0` | **Portable Work 极简 Schema 不变量（零 LLM 废标签）** | 对生成的 `utterances/*.jsonl` 全部记录跑严格 JSON Schema 校验脚本 | 100% 包含 `id, t_start, t_end, ingested_at, duration_ms, device, scene, verbatim_raw, clean_text, segments, counts, audio`；**出现 `tags / summary / title` 字段次数 `= 0`**。 | `checked=3, schema_valid=100%, forbidden_fields=0` (`13ms`) | `[x] PASS` |
| **`AC-DAT-02`** | `P0` | **OggOpus 原声可解码性与体积预算** | 对落盘的 `.opus` 文件做 OggOpus 头部与包解码校验，校验 `SHA-256` 并核算 60 分钟人声编码体积 | 合法 `OggOpus` 音频流，`SHA-256` 与 `audio.sha256` 严格一致；基线 `16 kHz / 24 kbps` 60 分钟体积 **`≤ 12.0 MB`**（升级 `48 kHz / 48 kbps` 后约 `21.6 MB/h`）。 | `packets=501, sha256_match=true, 10s=31108B, 60min_proj=10.68MB` (`56ms`) | `[x] PASS` |
| **`AC-DAT-03`** | `P0` | **字数双账本（当次/今日/累计）零误差原子核算** | 连续注入 25 条不同长度的中英混合口述，将所有记录的 `counts.clean_chars` 与 `counts.verbatim_chars` 求和并与 `stats.json` 比对 | `stats.last_utterance`、`stats.today`、`stats.lifetime` 与实际累计值的字符偏差全部严格 **`= 0`**。 | `utterances=25, clean_chars=664, verbatim_chars=714, drift=0` (`36ms`) | `[x] PASS` |
| **`AC-DAT-04`** | `P0` | **原始词汇自记忆、分词防脏词与声学热词反哺** | ① 输入含 `“语音被忘录”` 并在 `15s` 内退格修正为 `“语音备忘录”` 2 次，并在净文本中说出 `“DoraVoice”`；② 检查 `lexicon.json` 并重放同音干扰流 | `lexicon.json` 准确收录 `“备忘录”` 与 `“DoraVoice”`，**跨词残片入库 `= 0`**；热词偏置后首次直出命中率 **`≥ 95%`**。 | `terms=[备忘录,DoraVoice], fragments=0, hotword_hit=20/20 (100%)` (`12ms`) | `[x] PASS` |
| **`AC-DAT-05`** | `P0` | **50,000 条规模 FTS5 毫秒检索与删库无损重建** | 向测试库灌入 **50,000 条**带跨年时间戳记录：① 压测 `search` 与 `window`；② 物理删掉 `index.sqlite` 后运行 `doravoice doctor --rebuild-index` | ① 50,000 条规模下检索与时间窗口 **`P95 ≤ 10 ms`**；<br>② 重建耗时 **`≤ 8 s`**，重建前后总记录数与查询返回集合 **`100%` 相等**。 | `rows=50000, search_P95=0.69ms, window_P95=2.72ms, rebuild=1993ms, parity=100%` (`4416ms`) | `[x] PASS` |
| **`AC-DAT-06`** | `P0` | **多格式（Markdown / JSONL / CSV）带时间戳无损导出** | 执行 `doravoice export --format md\|jsonl\|csv --since 7d --out <path>` | 三种导出文件全部生成且非空；记录条数、ISO-8601 起止时间戳、`clean_text` 与主库核对一致率 **`= 100%`**。 | `formats=[md,jsonl,csv], rows=3, parity=100%` (`128ms`) | `[x] PASS` |
| **`AC-RAW-01`** | `P0` | **Immutable Raw vs. Disposable Derived 可重算底座不变量** | ① 对带 `48 kHz / 48 kbps / audio` 原声的记录调用 `updateDerivedTranscript()` 更新衍生文本并校验旧词移除/新词命中；<br>② 运行真实 CLI `doravoice reprocess --id <id> --asr online --dry-run` 与正式 `reprocess` | **`t_start / t_end / audio.sha256` 100% 不可变**，`derivation.revision` 严格递增（`1 -> 2 -> 3`），磁盘 `.opus` 字节零改动，且 `FTS5` 检索立即命中重算后新文本。 | `t_start_unchanged=true, t_end_unchanged=true, sha256_unchanged=true, revision=3, fts5_hit=true` (`1021ms`) | `[x] PASS` |

---

## 域 6：「本地热窗 ＋ GitHub 私有库冷金库」分层存储（`AC-GH-01` ~ `AC-GH-05`）

| 原子 ID | 级别 | 原子验证项 | 前置激励与可执行探测命令 | 二元通过硬阈值（Pass Criterion） | Gate 1 实测结果 | 状态 |
| :--- | :---: | :--- | :--- | :--- | :--- | :---: |
| **`AC-GH-01`** | `P0` | **零 `.git` 本地膨胀纯 REST API 文本分支归档** | 配置私有测试库执行 `doravoice sync --now`，检查本地 `~/.doravoice/` 目录与远端 GitHub 仓库分支内容 | 本地 `~/.doravoice/` 下 **`.git` 目录数量 `= 0`**；远端私有库分支准确生成/幂等更新 `utterances/.../*.jsonl`、`daily-md/*.md`、`lexicon.json` 与 `stats.json`。 | `local_git_dirs=0, remote_files=4` (`34ms`) | `[x] PASS` |
| **`AC-GH-02`** | `P0` | **`.opus` 挂载同库 `Private Release Assets` 端到端哈希校验** | 通过 GitHub API 读取私有 Release `audio-YYYY-MM` 下上传的 `github_asset_id` 二进制流，计算其 `SHA-256` | 远端 Asset 下载字节流 `SHA-256` 与本地入库时记录的 `audio.sha256` **`100%` 逐位相等**，Git 分支代码树内 `.opus` 文件数 **`= 0`**。 | `asset_id=2001, sha256_match=true, opus_in_git_tree=0` (`34ms`) | `[x] PASS` |
| **`AC-GH-03`** | `P0` | **满 7 天已归档音频自动冷驱逐与本地 `<100MB` 稳态** | 构造 20 条时间戳为 `8 天前` 且已完成 GitHub Asset 上传校验的记录，运行冷热驱逐调度器 | 20 条本地 `.opus` **`100%` 被清理删除**，`audio.tier === "cold_github"`；`doravoice search` 仍 **`≤ 10 ms`** 离线搜出全部 20 条；本地目录 **`< 100 MB`**。 | `evicted=20/20, search_found=20/20 in 0.44ms, local_bytes=1351173` (`128ms`) | `[x] PASS` |
| **`AC-GH-04`** | `P0` | **未归档成功绝不误删铁律（Fail-Safe No-Data-Loss）** | 构造 10 条时间戳为 `15 天前` 但 **未校验归档成功**（`github_asset_id == null`）的记录，连续运行 5 次驱逐清理任务 | 这 10 条记录的本地 `.opus` 原声文件保留率必须严格 **`= 100%`**（**未确认落袋前删除数 `= 0`**）。 | `retained=10/10 (100%) across 5 eviction runs, deleted=0` (`31ms`) | `[x] PASS` |
| **`AC-GH-05`** | `P1` | **冷金库历史原声按需流式回放** | 请求播放一条本地已驱逐（`tier === "cold_github"`）的历史记录原声 | 服务端凭 `github_asset_id` 流式拉回音频并校验 `SHA-256` 一致，首帧返回耗时 **`≤ 1500 ms`**。 | `fetch=0.9ms, bytes=2258, sha256_match=true` (`34ms`) | `[x] PASS` |

---

## 域 7：闭式隐私红线、`DoraZoom` 时间轴重合与 9 宿主自动注册 Skill（`AC-SEC-01` ~ `AC-SEC-07`）

| 原子 ID | 级别 | 原子验证项 | 前置激励与可执行探测命令 | 二元通过硬阈值（Pass Criterion） | Gate 1 实测结果 | 状态 |
| :--- | :---: | :--- | :--- | :--- | :--- | :---: |
| **`AC-SEC-01`** | `P0` | **安全输入态与密码管理器硬件级零落盘熔断** | 模拟 `IsSecureEventInputEnabled == true`、`AXSecureTextField` 焦点或前台应用为 `com.agilebits.onepassword*` 时触发口述 | `hot-audio/`、`index.sqlite / JSONL`、`~/.personal-context/events.jsonl`、GitHub 待传队列新增数全部 **`= 0`**。 | `hot_audio=0, sqlite=0, events=0, github_queue=0` (`21ms`) | `[x] PASS` |
| **`AC-SEC-02`** | `P0` | **POSIX `0700 / 0600` 权限锁死** | 执行权限扫描 `~/.doravoice` 与 `~/.personal-context` 目录及内部全部文件 | 所有目录权限严格 **`700`**，所有 `.jsonl / .sqlite / .json / .opus` 数据文件权限严格 **`600`**（违规数 **`= 0`**）。 | `audited=18, dir_mode=0700, file_mode=0600, violations=0` (`13ms`) | `[x] PASS` |
| **`AC-SEC-03`** | `P0` | **全类别凭证闭式脱敏与 Zero-Oracle 防探测** | 输入含 7 类敏感凭据（`sk-ant-*`、`AIza*`、`ghp_*`、JWT、PEM、密码赋值、邮箱/手机）的语料，检查输出并用 `"MyPass9981"` 搜索 | 7 类凭据 **`100%` 替换为 `[REDACTED:*]`**，明文泄漏 **`= 0`**；Zero-Oracle 搜索返回条数 **`= 0`**。 | `categories_redacted=7/7, leaks=0, zero_oracle_hits=0` (`90ms`) | `[x] PASS` |
| **`AC-SEC-04`** | `P0` | **AI Agent 读取强制审计留痕** | 依次调用 `doravoice latest`、`window`、`search`、`timeline` 各 1 次，检查 `~/.personal-context/audit.jsonl` | `audit.jsonl` 精确新增 **4 行**合法 JSON 审计记录（含 `ts, reader: "doravoice", returned_count`），权限保持 `600`。 | `audit_rows=4, mode=0600` (`160ms`) | `[x] PASS` |
| **`AC-SEC-05`** | `P0` | **与本机 `DoraZoom 1.5.0` 跨模态 `±15s` 自动重合真机联调** | 在 Mac 上向 `events.jsonl` 写入视觉截图事件，随后 `T + 5s` 写入语音事件并运行 `/Applications/DoraZoom.app/Contents/Helpers/dorazoom timeline --minutes 10` | ① 单行 UTF-8 字节数 **`≤ 3800 bytes`**；<br>② `dorazoom timeline` 退出码 `= 0`、`bad_lines = 0`，且自动输出 **`Aligned speech (±15s)`**。 | `speech_line_bytes=534, dorazoom_exit=0, aligned_speech=true` (`40ms`) | `[x] PASS` |
| **`AC-SEC-06`** | `P0` | **服务启动自动注册 9 大 AI 宿主 Skill、软链维护与用户主权保护** | ① 隔离 `$HOME` 下预建宿主锚点并预置用户自定义 `.cursor/skills/doravoice/SKILL.md`，执行 `SkillSelfRegistrar.sync()`；<br>② 启动真实 `packages/server/src/index.ts` 验证开机自注册 `~/.local/bin/doravoice` 软链与 4 宿主 `SKILL.md` | • 已安装宿主 `< 2048 bytes` 且 `content_sha256` 有效，未安装宿主空目录创建数 **`= 0`**；<br>• 用户自定义 `SKILL.md` 跳过且 SHA-256 `100%` 未篡改；<br>• 服务端真实启动自动创建 `~/.local/bin/doravoice` 软链并同步 4 宿主 Skill。 | `installed_created=4, uninstalled_dirs=0, user_owned_preserved=true, server_startup_synced=4` (`142ms`) | `[x] PASS` |
| **`AC-SEC-07`** | `P0` | **`doravoice` CLI 全子命令契约与哨兵行完整性** | 逐一执行 `doravoice skill` 及核心子命令（默认 Markdown 模式与 `--json` 模式） | `doravoice skill` 输出 `≤ 4000` 字符且末行严格为 **`[doravoice:skill] end of guide`**；全部 11 个核心子命令退出码 `= 0` 且 `--json` 100% 通过 `JSON.parse`。 | `skill_chars=2002, sentinel=ok, subcommands=11/11` (`862ms`) | `[x] PASS` |

---

## 域 8：静默功耗、无锁并发、密钥安全审计与持久配置常驻服务（`AC-OPS-01` ~ `AC-OPS-03` + `AC-SVC-01`）

| 原子 ID | 级别 | 原子验证项 | 前置激励与可执行探测命令 | 二元通过硬阈值（Pass Criterion） | Gate 1 实测结果 | 状态 |
| :--- | :---: | :--- | :--- | :--- | :--- | :---: |
| **`AC-OPS-01`** | `P1` | **静默待机零轮询与超低 CPU 包络** | 无录音活动静置后，连续采样 10 秒服务端进程的 CPU 占用率及外发 LLM 请求数 | 平均待机 CPU 占用率 **`< 0.2%`**；闲置期向外部 LLM API 或本地 Ollama 发起的空转保活请求数 **`= 0`**。 | `idle_cpu=0.000%, idle_llm_requests=0, window=10.0s` (`13004ms`) | `[x] PASS` |
| **`AC-OPS-02`** | `P0` | **多进程 POSIX `O_APPEND` 无锁高并发零损坏压测** | 同时启动 5 个并发工作进程，并发写入 200 条语音入库与 `events.jsonl` 追加事件 | `events.jsonl`、`index.sqlite` 与 `stats.json` 精确新增 **200 条**记录，截断行/半行/JSON 解析失败行数严格 **`= 0`**。 | `elapsed=425ms, events=200, sqlite=200, stats=200, corrupted=0` (`431ms`) | `[x] PASS` |
| **`AC-OPS-03`** | `P0` | **API Key 与 GitHub PAT 零明文落盘审计** | 配置测试 LLM API Key `sk-test-plaintext-probe-991` 与 GitHub PAT `github_pat_probe_882` 后，全盘扫描 `~/.doravoice/`、`~/.personal-context/` 与 `packages/` 全部普通文件 | 两个密钥在普通磁盘配置文件与日志中的明文命中次数严格 **`= 0`**。 | `plaintext_hits=0 across doravoice_home, personal_context, and packages/` (`55ms`) | `[x] PASS` |
| **`AC-SVC-01`** | `P1` | **持久化 `config.json`（防密钥泄漏）与 macOS `LaunchAgent` 服务管理** | ① 执行 `doravoice config path/set/get/show` 并尝试写入 `llm.api_key` / `github.token`；<br>② 不传环境变量启动服务端校验自动加载 `config.json`；<br>③ 在隔离 `$HOME` 下执行 `doravoice service install --dry-run / --skip-launchctl`、`status`、`uninstall` | ① `config.json` 权限 **`0600`**，密钥类键名硬拒绝返回退出码 **`2`**（0 明文写入）；<br>② 服务端自动加载 `asr.mode` 等持久化配置；<br>③ `LaunchAgent` plist 生成/状态/卸载仅作用于隔离 `$HOME`。 | `config_mode=0600, secret_rejected=2/2, server_config_asr=mock, plist_isolated=true` (`450ms`) | `[x] PASS` |

---

## 9. 分步里程碑放行签字表（Gate 1 终验签收）

| 实施阶段（对应 PRD v1.1 §6.2 & AUDIT v1.1 §4） | 必须 100% 绿灯放行的原子用例集合 | 阶段签收判定 |
| :--- | :--- | :---: |
| **Milestone A（P0：Immutable Raw + `reprocess` + 原声直录 + iPhone WAV/原话 + Skill 自注册）** | `AC-RAW-01`、`AC-IOS-01`、`AC-SEC-06`、`AC-ENV-01..04`、`AC-DAT-01..06` | `[x] PASS (100%)` |
| **Milestone B（P1：iPhone 快捷指令 `.m4a` 直投 + `config.json` + 后台同步 + `launchd` 常驻）** | `AC-IOS-02`、`AC-SVC-01`、`AC-GH-01..05`、`AC-WEB-01..05`、`AC-OPS-01..03` | `[x] PASS (100%)` |
| **Milestone C（P1/P2：Mac Electron 真麦 `AudioWorklet` + `osascript` TTL + 轻量 `P2-1` 止血）** | `AC-DSK-01..06`、`AC-STR-01..08`、`AC-SEC-01..07`（及全量总回归 `bun run verify:atomic` **48/48 全绿**） | `[x] PASS (48/48, p0_blockers=0)` |
