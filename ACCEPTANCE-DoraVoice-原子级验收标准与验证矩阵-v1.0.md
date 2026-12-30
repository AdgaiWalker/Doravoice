# DoraVoice 最终原子级验收报告与可执行验证矩阵（Atomic Acceptance Spec v1.0）

| 文档元数据 | 规格说明 |
| :--- | :--- |
| **对应主规格书** | [PRD-DoraVoice-产品级需求与架构规格书-v1.0.md](file:///Users/happy/Desktop/ai%20语音/PRD-DoraVoice-产品级需求与架构规格书-v1.0.md) |
| **验收哲学** | **零主观形容词、100% 二元可证伪（Binary `PASS / FAIL`）**。拒绝“识别较准、体验流畅”等模糊表述；每一项原子指标均绑定**确定性输入激励、可执行探测命令/脚本断言、唯一数值或字节级通过阈值**。任何一项 `P0` 失败即判定该里程碑未通过（Fail-Closed Gate）。 |
| **覆盖端与环境** | Web / **红米 K80（Android Chrome PWA）** ＋ **macOS**（含本机 `DoraZoom 1.5.0` 真机联调） ＋ **Linux** ＋ **Windows** ＋ **GitHub 私有冷金库** |
| **原子用例总数** | **8 大正交验证域 · 共 44 项不可再分的原子级验收用例（`AC-ENV` / `AC-STR` / `AC-WEB` / `AC-DSK` / `AC-DAT` / `AC-GH` / `AC-SEC` / `AC-OPS`）** |

---

## 0. 验收总控执行约定（Automated Gate Runner Contract）

工程仓库根目录必须提供一键验收入口 `bun run verify:atomic`（分平台子集：`verify:core`、`verify:web`、`verify:desktop`、`verify:github`、`verify:dorazoom`），自动输出机器可读的 `acceptance-report.json`：

```json
{
  "suite": "doravoice-atomic-acceptance/v1",
  "platform": "darwin-arm64",
  "total": 44,
  "passed": 44,
  "failed": 0,
  "p0_blockers": 0,
  "cases": [
    { "id": "AC-ENV-01", "status": "PASS", "measured": "0 native compile calls, exit=0", "threshold": "exit==0 && gyp_calls==0" }
  ]
}
```

> **判定铁律**：所有 `P0` 级用例通过率必须达到 **`100%`（0 失败、0 跳过）** 方可宣告 Demo 闭环交付。

---

## 域 1：跨平台零编译暗坑与单文件产物门禁（`AC-ENV-01` ~ `AC-ENV-04`）

| 原子 ID | 级别 | 原子验证项 | 前置激励与可执行探测命令 | 二元通过硬阈值（Pass Criterion） | 状态 |
| :--- | :---: | :--- | :--- | :--- | :---: |
| **`AC-ENV-01`** | `P0` | **三端零 C++ 现场编译冷安装** | 在临时隔离缓存且禁用 `node-gyp` 编译器的环境下执行 `bun install --frozen-lockfile && bun run typecheck` | 退出码 `= 0`；全程 `node-gyp / cmake / cargo / clang` 子进程调用次数 **`= 0`**；无外部 `ffmpeg` 安装依赖。 | `[ ]` |
| **`AC-ENV-02`** | `P0` | **内置 SQLite `FTS5 trigram` 中文引擎自检** | 运行 `bun -e` / `node -e` 创建内置 `FTS5 (tokenize='trigram')` 表，写入中英混排句 `“今天在红米K80重构流式语音Token模块”`，查询 `MATCH '流式语音'` 与 `MATCH 'Token'` | 两次查询均在 **`≤ 2 ms`** 内精确返回原行，退出码 `= 0`。 | `[ ]` |
| **`AC-ENV-03`** | `P0` | **`sherpa-onnx-node` 预编译流式声学加载与内存包络** | 启动 `packages/server` 并加载中英双语流式模型，用 `ps -o rss=` 采样加载前后进程常驻内存差与首帧就绪耗时 | 模型初始化耗时 **`≤ 1500 ms`**；声学引擎增量常驻 RSS **`≤ 280 MB`**。 | `[ ]` |
| **`AC-ENV-04`** | `P0` | **单文件免依赖 `doravoice` CLI 编译校验** | 执行 `bun build packages/cli/src/index.ts --compile --outfile /tmp/doravoice`，在移走 `node_modules` 的空目录运行 `/tmp/doravoice --version` | 退出码 `= 0`；冷启动至输出返回总耗时 **`≤ 35 ms`**。 | `[ ]` |

---

## 域 2：对标微信输入法的 2-Pass 流式跟嘴与双算力清洗护栏（`AC-STR-01` ~ `AC-STR-08`）

| 原子 ID | 级别 | 原子验证项 | 前置激励与可执行探测命令 | 二元通过硬阈值（Pass Criterion） | 状态 |
| :--- | :---: | :--- | :--- | :--- | :---: |
| **`AC-STR-01`** | `P0` | **Pass 1 首字浅墨浮现延迟** | 通过 WebSocket 以真实时间步进（每 `100ms` 发送 `3200 bytes` `16kHz PCM`）推入 30 段标准真人语音，记录首个有声帧发出至客户端收到首个非空 `provisional` 消息的耗时分布 | **`P50 ≤ 110 ms`**，**`P95 ≤ 180 ms`**。 | `[ ]` |
| **`AC-STR-02`** | `P0` | **停嘴松手至定稿收口总延迟** | 在 30 段 `5s~25s` 连续语音流推完最后一帧后立即发送 `{"type":"stop"}`，测量发送 `stop` 至收到 `{"type":"final"}` 完整 `clean_text` 的耗时分布 | 本地离线档 **`P50 ≤ 120 ms`、`P95 ≤ 260 ms`**；正常网络 API 档 **`P95 ≤ 320 ms`**。 | `[ ]` |
| **`AC-STR-03`** | `P0` | **深墨已锁定前缀零回滚不变量** | 在一段 `30s` 多句连续口述流中记录服务端发出的全部 $M$ 次状态帧 `committed_prefix[0..M-1]`，逐帧校验字符串前缀包含关系 | 对任意 $k \in [0, M-2]$，`committed_prefix[k+1].startsWith(committed_prefix[k])` 恒为 `true`（**已锁定深墨前缀回滚闪改次数 `= 0`**）。 | `[ ]` |
| **`AC-STR-04`** | `P0` | **无意义发声语气词剥离率与原话双轨保真** | 输入 20 条包含句首/句中孤立口水音（`嗯、啊、呃、唔、噢`）及连续结巴叠词（`那个那个`、`就是就是`）的实录语音 | `clean_text` 中上述无意义语气词滤除率 **`≥ 95%`**；同条记录 `verbatim_raw` 中原始语气词保留率 **`= 100%`**。 | `[ ]` |
| **`AC-STR-05`** | `P0` | **句尾有语义语气助词零误杀不变量** | 输入 15 条句尾带态貌/情绪助词的短句（`“我到了”`、`“挺好的呢”`、`“是这样吗？”`、`“先走吧！”`、`“好呀”`、`“收到啦”`、`“没问题哈”`） | `clean_text` 对句尾 `{了, 呢, 吧, 吗, 呀, 哈, 嘛, 哦, 啦, 呗}` 的误删次数严格 **`= 0`**（误删率 **`0.0%`**）。 | `[ ]` |
| **`AC-STR-06`** | `P0` | **显式口头改口自动消解与线索标记** | 输入 10 条含口头自我覆盖的语音（如 `“约在周三，啊不对周四下午三点”`、`“发给小张，说错了发给小李”`、`“不是登录接口，是刷新 Token 接口”`） | `clean_text` 消解废弃前缀准确率 **`≥ 90%`**；同条记录 `verbatim_raw` 完整保留改口全过程且 `cues.self_corrected === true`。 | `[ ]` |
| **`AC-STR-07`** | `P0` | **编辑距离防 AI 公文改写腔硬护栏** | 挂载恶意/越界 LLM Mock Provider，故意返回扩写公文（如 `“总而言之，我们需要如下三点…”`）或非同音字符篡改率 `> 35%` 的输出 | 护栏 **`100%` 触发拦截**并回退至本地确定性去语气词结果；扩写废话与 System Prompt 泄漏上屏次数严格 **`= 0`**。 | `[ ]` |
| **`AC-STR-08`** | `P0` | **双算力热切换与 API `800ms` 超时/断网无感降级** | ① 切至本地 `Ollama` 离线档拔除公网测试；<br>② 切至 API 档，在推流中途将 Mock API 延迟注入为 `2500ms` 或返回 `HTTP 429/502` | ① 离线档全程非本地 Socket 连接数 **`= 0`** 且正常出字；<br>② API 故障时当句在 **`800~950 ms`** 内自动无缝降级至本地底座收口，会话中断次数 **`= 0`**、丢字数 **`= 0`**。 | `[ ]` |

---

## 域 3：网页端 / 红米 K80 PWA 与离线真实时间戳补传（`AC-WEB-01` ~ `AC-WEB-05`）

| 原子 ID | 级别 | 原子验证项 | 前置激励与可执行探测命令 | 二元通过硬阈值（Pass Criterion） | 状态 |
| :--- | :---: | :--- | :--- | :--- | :---: |
| **`AC-WEB-01`** | `P0` | **网关鉴权防裸奔与红米 K80 流式握手** | ① 未携带或携带错误 Bearer Token 连接 `/ws` 与 `/api/v1/*`；<br>② 红米 K80（Chrome Android）经局域网 / Tailscale HTTPS 扫码携带有效 Token 发起录音推流 | ① 非法请求 **`100%` 返回 `HTTP 401/403`** 并立即断开；<br>② 合法请求 `< 100ms` 建立流式连接，手机屏幕同步逐字显示浅墨/深墨文本并支持一键复制。 | `[ ]` |
| **`AC-WEB-02`** | `P1` | **手机录音期防息屏锁（`Screen Wake Lock`）生命周期** | 在红米 K80 Chrome 中点击开始录音持续 `90s`（超过手机默认 30s/60s 自动息屏阈值），随后点击停止录音 | 录音期间 `wakeLockSentinel.released === false` 且手机屏幕保持常亮不断流；停录后 **`≤ 1000 ms`** 内自动调用 `release()` 释放电源锁。 | `[ ]` |
| **`AC-WEB-03`** | `P0` | **断网离线录音与「真实物理录制时间 `t_start`」死锁** | 关闭红米 K80 网络（飞行模式），在精确时刻 `T0 = 12:00:00.000Z` 按下网页录音键说 5 秒话存入 `IndexedDB`；静置 **2 分钟**后在 `T1 = 12:02:05.000Z` 恢复网络触发自动补传，查询入库记录 | 入库记录的 `t_start` 与 `T0` 偏差 **`≤ 50 ms`**，`t_end` 与 `T0 + 5s` 偏差 **`≤ 100 ms`**，`ingested_at >= T1`（**严禁把补传时刻 `T1` 记为 `t_start`**）。 | `[ ]` |
| **`AC-WEB-04`** | `P0` | **离线队列多条保序与断线重传幂等去重** | 离线连续录制 5 条语音（`U1..U5`），恢复网络并在传完 `U2` 时人为闪断网络重连直至全部清空，检查服务端 `SQLite / JSONL` | 服务端最终入库严格为 **5 条**（**重复入库条数 `= 0`、丢失条数 `= 0`**），且 `t_start` 严格按 `U1 < U2 < U3 < U4 < U5` 单调递增，`IndexedDB` 待传队列清零。 | `[ ]` |
| **`AC-WEB-05`** | `P0` | **远程手机录音防电脑旧窗口串台** | 让中枢电脑进入锁屏态（或静置键鼠 `> 125s`），由红米 K80 网页端发起一次口述入库，检查生成记录的 `scene` 对象 | `scene.state === "remote_mobile"` 且 `scene.app_id === ""`、`scene.window_title === ""`（陈旧桌面窗口误挂载率 **`= 0%`**）。 | `[ ]` |

---

## 域 4：跨三端桌面增强壳（Mac / Win / Linux Electron）交互与撤回（`AC-DSK-01` ~ `AC-DSK-06`）

| 原子 ID | 级别 | 原子验证项 | 前置激励与可执行探测命令 | 二元通过硬阈值（Pass Criterion） | 状态 |
| :--- | :---: | :--- | :--- | :--- | :---: |
| **`AC-DSK-01`** | `P0` | **`350ms` 内存预录环零吞首字与 `60s` 闲置熄灯** | 热态窗口内按下全局热键的 `0ms` 同步播放句首短促词 `“一二三”` 连续测试 20 次；随后静置 `65s` 检查音频输入流状态 | 20 次测试首字 `“一/1”` 完整保留率 **`= 100%`**；静置 `65s` 后麦克风硬件流完全关闭（macOS 菜单栏橙色麦克风指示灯熄灭）。 | `[ ]` |
| **`AC-DSK-02`** | `P0` | **单键三态状态机（PTT / 轻点锁定 / `120s` 封口 / `Esc` 取消）** | ① 按住 `450ms` 松开；<br>② 轻点 `150ms` 松开进入锁定态，再静默满 `120s`；<br>③ 录音中途按 `Esc` 键 | ① 松开即收口；<br>② 轻点保持持续录音，满 `120s` 静默自动安全封口入库；<br>③ 按 `Esc` 后胶囊立即隐藏、**目标窗口注入字符数 `= 0`、知识库新增脏记录数 `= 0`**。 | `[ ]` |
| **`AC-DSK-03`** | `P0` | **流式胶囊全程零焦点抢占** | 将光标置于编辑器/终端输入框内，触发热键使流式胶囊弹出并高频更新文字 50 次，持续监测原编辑器窗口 `focus / blur` 事件 | 整个口述周期内原目标输入框触发 `blur`（失焦）次数严格 **`= 0`**。 | `[ ]` |
| **`AC-DSK-04`** | `P0` | **单步 `Cmd/Ctrl+Z` 整段撤回与剪贴板无损还原** | ① 预先向系统剪贴板写入测试二进制图片 + 文本 `CLIP_ORIG`；<br>② 在编辑器焦点下口述上屏；<br>③ 等待 `450ms` 读取剪贴板，并在编辑器内按**一次** `Cmd/Ctrl+Z`；<br>④ 在终端窗口口述一条 Shell 命令上屏 | • `450ms` 后系统剪贴板内容与 `CLIP_ORIG`（含图片类型）**字节级 `100%` 一致**（若期间用户新按了 `Cmd+C` 则保留新复制内容）；<br>• 按**单次 `Cmd/Ctrl+Z`** 即将刚才注入的整段文本一次性撤回干净；<br>• 终端注入文本末尾无 `\r` 或 `\n`（**误自动回车执行次数 `= 0`**）。 | `[ ]` |
| **`AC-DSK-05`** | `P0` | **无输入框焦点智能静默入库（零盲贴、零污剪贴板）** | 预置剪贴板为 `KEEP_ME`，将鼠标点在桌面空白处或只读图片查看器（无可编辑输入框焦点），按热键说一句话后松手 | 合成粘贴按键发送次数 **`= 0`**；系统剪贴板仍为 `KEEP_ME`（未改动）；知识库新增 1 条 `output_action === "silent_archive"` 记录且 `handoff/latest.json` 即刻更新。 | `[ ]` |
| **`AC-DSK-06`** | `P1` | **蓝牙耳机防降质内置物理麦锁定** | 在连接蓝牙耳机播放立体声音频且开启「优先锁定内置麦克风」开关时按下热键录音 | 录音输入源绑定内置物理麦克风（非蓝牙 HFP 输入源），蓝牙输出采样率保持 `≥ 44.1kHz` 立体声不切换窄带通话模式。 | `[ ]` |

---

## 域 5：极简原始数据契约、字数账本、词汇自记忆与导出（`AC-DAT-01` ~ `AC-DAT-06`）

| 原子 ID | 级别 | 原子验证项 | 前置激励与可执行探测命令 | 二元通过硬阈值（Pass Criterion） | 状态 |
| :--- | :---: | :--- | :--- | :--- | :---: |
| **`AC-DAT-01`** | `P0` | **Portable Work 极简 Schema 不变量（零 LLM 废标签）** | 对生成的 `utterances/*.jsonl` 全部记录跑严格 JSON Schema 校验脚本 | 100% 包含 `id, t_start, t_end, ingested_at, duration_ms, device, scene, verbatim_raw, clean_text, segments, counts, audio`；**任何记录出现后台预生成 `tags / summary / title` 字段的次数严格 `= 0`**。 | `[ ]` |
| **`AC-DAT-02`** | `P0` | **`24kbps Opus` 原声可解码性与体积预算** | 对落盘的 `.opus` 文件做 WebCodecs / OggOpus 头部与帧解码校验，并测量 60 分钟连续人声编码总大小 | 100% 为合法 `16kHz mono Opus` 音频流，计算 `SHA-256` 与记录字段 `audio.sha256` 严格一致；60 分钟语音总体积 **`≤ 12.0 MB`**。 | `[ ]` |
| **`AC-DAT-03`** | `P0` | **字数双账本（当次/今日/累计）零误差原子核算** | 连续注入 25 条不同长度的中英混合口述，将所有记录的 `counts.clean_chars` 与 `counts.verbatim_chars` 求和并与 `stats.json` 比对 | `stats.last_utterance`、`stats.today`、`stats.lifetime` 与实际累计值的字符偏差全部严格 **`= 0`**。 | `[ ]` |
| **`AC-DAT-04`** | `P0` | **原始词汇自记忆、分词防脏词与声学热词反哺** | ① 输入含 `“语音被忘录”` 并在 `15s` 内退格修正为 `“语音备忘录”` 2 次，同时在 3 条净文本中自然说出专有词 `“DoraVoice”`；<br>② 检查 `lexicon.json` 并重放含同音干扰的语音流 | • `lexicon.json` 准确收录 `“备忘录”` 与 `“DoraVoice”`，**跨词边界非词残片（如 `“音备”`）入库数量 `= 0`**；<br>• 词汇注入 Pass 1 热词偏置后，后续同音语音流首次直出命中率 **`≥ 95%`**。 | `[ ]` |
| **`AC-DAT-05`** | `P0` | **50,000 条规模 FTS5 毫秒检索与删库无损重建** | 向测试库批量灌入 **50,000 条**（约 150 万字）带跨年时间戳的中英记录：① 压测 `doravoice search` 与 `doravoice window`；② 物理删掉 `index.sqlite` 后运行 `doravoice doctor --rebuild-index` | ① 50,000 条规模下全文检索与时间窗口拉取耗时 **`P95 ≤ 10 ms`**；<br>② 重建耗时 **`≤ 8 s`**，重建前后总记录数与任意查询返回集合 **`100%` 完全相等**。 | `[ ]` |
| **`AC-DAT-06`** | `P0` | **多格式（Markdown / JSONL / CSV）带时间戳无损导出** | 执行 `doravoice export --format md|jsonl|csv --since 7d --out /tmp/exp.*` | 三种导出文件全部生成且非空；记录条数、ISO-8601 起止时间戳、`clean_text` 与主库核对一致率 **`= 100%`**。 | `[ ]` |

---

## 域 6：「本地 7 天热窗 ＋ GitHub 私有库冷金库」分层存储（`AC-GH-01` ~ `AC-GH-05`）

| 原子 ID | 级别 | 原子验证项 | 前置激励与可执行探测命令 | 二元通过硬阈值（Pass Criterion） | 状态 |
| :--- | :---: | :--- | :--- | :--- | :---: |
| **`AC-GH-01`** | `P0` | **零 `.git` 本地膨胀纯 REST API 文本分支归档** | 配置私有测试库执行 `doravoice sync --now`，检查本地 `~/.doravoice/` 目录与远端 GitHub 仓库分支内容 | 本地 `~/.doravoice/` 下 **`.git` 目录数量 `= 0`**；远端私有库分支准确生成/幂等更新 `utterances/YYYY/MM/YYYY-MM-DD.jsonl`、`daily-md/YYYY-MM-DD.md`、`lexicon.json` 与 `stats.json`。 | `[ ]` |
| **`AC-GH-02`** | `P0` | **`.opus` 挂载同库 `Private Release Assets` 端到端哈希校验** | 通过 GitHub API 读取私有 Release `audio-YYYY-MM` 下刚上传的 `github_asset_id` 二进制流，计算其 `SHA-256` | 远端 Asset 下载字节流 `SHA-256` 与本地入库时记录的 `audio.sha256` **`100%` 逐位相等**，且 Git 分支代码树内二进制 `.opus` 文件数 **`= 0`**（零代码库体积占用）。 | `[ ]` |
| **`AC-GH-03`** | `P0` | **满 7 天已归档音频自动冷驱逐与本地 `<100MB` 稳态** | 构造 20 条时间戳为 `8 天前` 且已完成 GitHub Asset 上传校验的记录，运行冷热驱逐调度器 | 20 条记录的本地 `.opus` 文件 **`100%` 被清理删除**，`audio.tier` 更新为 `"cold_github"`；而 `doravoice search` 仍能在 **`≤ 10 ms`** 内离线搜出这 20 条的全部文字与时间戳；本地数据目录总大小稳定 **`< 100 MB`**。 | `[ ]` |
| **`AC-GH-04`** | `P0` | **未归档成功绝不误删铁律（Fail-Safe No-Data-Loss）** | 构造 10 条时间戳为 `15 天前` 但 **未配置 GitHub / 上传失败 / `SHA-256` 未校验通过**（`github_asset_id == null`）的记录，连续运行 5 次驱逐清理任务 | 这 10 条记录的本地 `.opus` 原声文件保留率必须严格 **`= 100%`**（**未确认远端冷金库落袋前，本地字节删除数 `= 0`**）。 | `[ ]` |
| **`AC-GH-05`** | `P1` | **冷金库历史原声按需流式回放** | 在 Web 界面或 API 请求播放一条本地已驱逐（`tier === "cold_github"`）的历史记录原声 | 服务端凭 `github_asset_id` 流式拉回音频并正常解码播放，首帧音频返回耗时 **`≤ 1500 ms`**（正常宽带环境）。 | `[ ]` |

---

## 域 7：闭式隐私红线、`DoraZoom` 时间轴重合与 9 宿主自动注册 Skill（`AC-SEC-01` ~ `AC-SEC-07`）

| 原子 ID | 级别 | 原子验证项 | 前置激励与可执行探测命令 | 二元通过硬阈值（Pass Criterion） | 状态 |
| :--- | :---: | :--- | :--- | :--- | :---: |
| **`AC-SEC-01`** | `P0` | **安全输入态与密码管理器硬件级零落盘熔断** | 模拟 `IsSecureEventInputEnabled == true`、`AXSecureTextField` 焦点或前台应用为 `com.agilebits.onepassword*` 时触发口述 | `hot-audio/` 新增文件数 **`= 0`**、`index.sqlite / JSONL` 新增行数 **`= 0`**、`~/.personal-context/events.jsonl` 新增行数 **`= 0`**、GitHub 待传队列新增数 **`= 0`**。 | `[ ]` |
| **`AC-SEC-02`** | `P0` | **POSIX `0700 / 0600` 权限锁死** | 执行 `stat -f "%Lp"`（Linux 下 `stat -c "%a"`）扫描 `~/.doravoice` 与 `~/.personal-context` 目录及内部全部文件 | 所有目录权限严格为 **`700`**，所有 `.jsonl / .sqlite / .json / .opus` 数据文件权限严格为 **`600`**（违规文件数 **`= 0`**）。 | `[ ]` |
| **`AC-SEC-03`** | `P0` | **全类别凭证闭式脱敏与 Zero-Oracle 防探测** | 输入含 `sk-ant-api03-...`、`AIzaSy...`、`ghp_...`、JWT、PEM 私钥头、`password=MyPass9981`、邮箱与手机号的测试语料，检查 `events.jsonl` 及 `doravoice latest / search` 输出，并执行 `doravoice search "MyPass9981"` | 对外输出中 7 类敏感凭据 **`100%` 被替换为 `[REDACTED:<category>]`**，明文泄漏数 **`= 0`**；用原始机密词 `"MyPass9981"` 搜索返回结果条数严格 **`= 0`**。 | `[ ]` |
| **`AC-SEC-04`** | `P0` | **AI Agent 读取强制审计留痕** | 依次调用 `doravoice latest`、`doravoice window`、`doravoice search`、`doravoice timeline` 各 1 次，检查 `~/.personal-context/audit.jsonl` | `audit.jsonl` 精确新增 **4 行**合法 JSON 审计记录（含 `ts, reader: "doravoice", tool, returned_count`），文件权限保持 `600`。 | `[ ]` |
| **`AC-SEC-05`** | `P0` | **与本机 `DoraZoom 1.5.0` 跨模态 `±15s` 自动重合真机联调** | 在 Mac 上向 `~/.personal-context/events.jsonl` 写入一条 `T` 时刻视觉截图事件，随后 `T + 5s` 通过 `DoraVoice` 录一句话入库：① 校验单行字节数；② 直接运行本机已安装的 `/Applications/DoraZoom.app/Contents/Helpers/dorazoom timeline --minutes 10` | ① 写入单行 UTF-8 字节数严格 **`≤ 3800 bytes`**；<br>② `dorazoom timeline` 退出码 `= 0`、`bad_lines = 0`，且在截图事件下自动输出 **`- **Aligned speech (±15s)**: <clean_text>`**。 | `[ ]` |
| **`AC-SEC-06`** | `P0` | **首次启动自动注册 9 大 AI 宿主 Skill 与用户主权保护** | 在隔离 `$HOME` 下预建 `.claude`、`.codex`、`.cursor`、`.gemini/config`、`.agents` 等锚点目录（并在 `.cursor/skills/doravoice/SKILL.md` 预置一份无 `managed_by` 标记的用户自定义文件），启动首次自注册 | • 已存在锚点的宿主自动生成 `< 2048 bytes` 且 `content_sha256` 校验匹配的 `SKILL.md`，未安装宿主的空目录创建数 **`= 0`**；<br>• 用户预置的自定义 `.cursor/skills/doravoice/SKILL.md` 状态为 `skipped_user_owned`，原文件 SHA-256 **`100%` 未被篡改**。 | `[ ]` |
| **`AC-SEC-07`** | `P0` | **`doravoice` CLI 全子命令契约与哨兵行完整性** | 逐一执行 `doravoice skill` 及 `latest / window / search / timeline / stats / lexicon / export / sync / skills status / doctor`（分别测默认 Markdown 模式与 `--json` 模式） | `doravoice skill` 输出 `≤ 4000` 字符且末行严格为 **`[doravoice:skill] end of guide`**；全部 11 个子命令退出码 `= 0` 且 `--json` 输出 100% 通过 `JSON.parse`。 | `[ ]` |

---

## 域 8：静默功耗、无锁并发与密钥安全审计（`AC-OPS-01` ~ `AC-OPS-03`）

| 原子 ID | 级别 | 原子验证项 | 前置激励与可执行探测命令 | 二元通过硬阈值（Pass Criterion） | 状态 |
| :--- | :---: | :--- | :--- | :--- | :---: |
| **`AC-OPS-01`** | `P1` | **静默待机零轮询与超低 CPU 包络** | 无录音活动静置 `90s` 后，连续采样 30 秒服务端与桌面壳进程的 CPU 占用率及外发网络请求数 | 平均待机 CPU 占用率 **`< 0.2%`**；闲置期向外部 LLM API 或本地 Ollama 发起的空转保活请求数 **`= 0`**。 | `[ ]` |
| **`AC-OPS-02`** | `P0` | **多进程 POSIX `O_APPEND` 无锁高并发零损坏压测** | 同时启动 5 个并发工作进程，在 3 秒内并发写入 200 条语音入库与 `events.jsonl` 追加事件 | `events.jsonl` 与 `index.sqlite` 精确新增 **200 条**记录，截断行/半行/JSON 解析失败行数严格 **`= 0`**。 | `[ ]` |
| **`AC-OPS-03`** | `P0` | **API Key 与 GitHub PAT 零明文落盘审计** | 配置测试 LLM API Key `sk-test-plaintext-probe-991` 与 GitHub PAT `github_pat_probe_882` 后，用 `grep -rn` 全盘扫描 `~/.doravoice/` 与项目工作目录全部普通文件 | 两个密钥在普通磁盘配置文件与日志中的明文命中次数严格 **`= 0`**（仅加密存储于系统凭据库或运行时环境变量）。 | `[ ]` |

---

## 9. 分步里程碑放行签字表（Milestone Gate Sign-Off）

| 实施阶段（对应 PRD 6.2 节） | 必须 100% 绿灯放行的原子用例集合 | 阶段签收判定 |
| :--- | :--- | :---: |
| **Step 1：TS 核心引擎 + Web / 红米 K80 流式闭环** | `AC-ENV-01..03`、`AC-STR-01..08`、`AC-WEB-01..05`、`AC-DAT-01..06`、`AC-OPS-01,03` | `[ ] PENDING` |
| **Step 2：GitHub 私有库冷热分层同步器** | `AC-GH-01..05` | `[ ] PENDING` |
| **Step 3：单文件 `doravoice` CLI + 9 宿主 Skill + `DoraZoom` 互通** | `AC-ENV-04`、`AC-SEC-01..07`、`AC-OPS-02` | `[ ] PENDING` |
| **Step 4：跨 Mac / Linux / Win 薄 Electron 桌面热键与胶囊壳** | `AC-DSK-01..06`（及全量 44 项总回归 `bun run verify:atomic` 44/44 全绿） | `[ ] PENDING` |
