# DoraVoice v3.0 交互统计账本 (Interaction Ledger)

> **三大必授权动因与 L0–L4 梯度**：**`L0`** 系统静默承受（零弹窗 / `0 Token` 本地确定性优先） · **`L1`** 手势隐式单次授权（点击即只读探测，禁二次弹窗） · **`L2`** 预填作用域风险签批（认领金钱/Token、凭据入钥匙串、跨界写入风险即放行） · **`L3`** 高危不可逆显式确认（缺确认凭证服务端 Fail-Closed 拦截） · **`L4`** 绝对物理底线（禁明文凭据入盘或入 Prompt、禁锁死必开能力、禁跟随符号链接覆盖用户文件，即使同意也物理阻断）。
> **单文档铁律**：本文档为 DoraVoice 唯一交互账本，全量跨界动作盘点与 Mermaid 状态流向图直接内嵌于此，严禁另建 `流程图.md` 或第二份散装 UX 文档。本文档与全部 UI 界面严禁使用 Emoji。

---

## 1. 现行五元意图控制与按需显现契约

| 场景与意图 | 触发微行为（零打字点火） | AI/系统静默注入与自治预执行 | 人的操控手柄（手改硬锁 / 急停切手动） | 三界驻车点 & 事件标识 |
| :--- | :--- | :--- | :--- | :--- |
| 首次启动 3 步向导 | 首次打开 `.app` 静默唤起向导；点击「去开启」或选择本地/云端引擎 | 隐式探测麦克风与辅助功能权限（`1000ms` 轮询变绿无需重启）；自动检测本机已安装 AI Harness 与本地模型 | 可随时「跳过并稍后设置」；模型下载期间点「取消」`<= 200ms` 中止并保留断点 | 下载约 600 MB 模型（带宽/磁盘）与填写百炼 Key（金钱/凭据）就地签批 · `ui.onboarding_step` |
| 全局热键口述与动态胶囊反馈 | 长按触发键（默认右 Option，可选 `Fn` / 右 `Command` / 双击 `Command`）`>= 350ms` 松手即贴；短按 `< 350ms` 锁定连续说；按 `Esc` 取消 | `<= 30ms` 零阻塞开麦并弹紧凑胶囊（`~180 x 44`），前台与光标探测异步并发；云端推流后平滑展宽（`<= 440 x 56`）并随浅/深色外观自适应，本地推流 `60ms` 节流 5 柱声波；超过 `55s` 自动无感续接；锁定态连续静音 `15s` 自动收口（`12s` 起温和提示）；粘贴成功即收胶囊，原声编码入库与 15 秒手改口音自学习（只存待确认建议）在后台异步完成 | `< 250ms` 无声误触静默淡出零报错音；按 `Esc` 或点击托盘停止立即中断释放麦克风（`<= 200ms`），丢弃缓冲不落盘 | 密码框（Secure Input）自动静默转剪贴板保底；零明文入日志 · `ui.dictation_cycle` |
| 左键菜单栏下拉 | 左键单击右上角单色 5 柱波形模板图标 | 静默刷新 `今日时长·字数 ｜ 累计时长·字数` 账本与当前辅助功能授权状态；仅未授权时凸显一键授权项 | 一键切换本地/云端引擎、开关提示音、重贴上一条、打开主面板或退出 | 授权行点击仅直达系统设置页，不绕过系统 TCC · `ui.tray_menu` |
| 主窗口极简 3 标签（`记录 / AI 连接 / 偏好`） | 点击顶部标签切换、输入关键词搜索、点击单条展开原声或原话 | 静息态仅呈现极简记录时间流（零教程、零 Token 框）；桌面端由 IPC 静默注入内部会话凭证；搜索框启用 WebKit `500ms` IME 回车守卫 | 搜索、百炼 API Key、常用词纠错输入框手改即标 `data-user-dirty`，后台轮询严禁覆写 | 偏好页导出/日志/诊断按需折叠；修改百炼 Key 与删改词条即时校验反馈 · `ui.main_nav` |
| 粘贴受阻无损兜底 | 无辅助功能权限或处于密码框时完成一句口述 | 检测到 `!AXIsProcessTrusted()` 或 `is_secure_input_active()` 时静默保留定稿至系统剪贴板，胶囊显示 `2.2s` 提示 | 用户直接 `Command+V` 手动粘贴，或点托盘一键打开辅助功能设置页授权 | 保护剪贴板不吞字、不将密码框上下文写入 `events.jsonl` · `ui.paste_fallback` |
| AI 连接验证与提示词复制 | 打开 `AI 连接` 页、点击「重新同步」或「复制验证语句」 | 启动时已静默完成 9 大 Harness 幂等注册；生成的验证提示词由 `0 Token` 本地模板编译并强制附带禁索要明文凭据负向护栏 | 冲突或用户自建 `SKILL.md` 绝不强写；复制后由用户在外部 AI 会话自行决定是否发送 | 跨 Harness 文件写入受受管标记与无符号链接校验保护 · `ui.skill_sync` |

---

## 2. Harness 内外动作与 L0–L4 授权边界全量盘点

> 以下穷举 `apps/desktop/src/gateway.rs`、`apps/desktop/src/ipc.rs`、`crates/core/src/agent_cli.rs` 与 OS 原生层全部现有及 `[v3.0 新增]` 动作接口，确保零遗漏。

| 授权等级 | 触及动因 | 用户交互动作 / 系统承受职责 | 绑定后端路由、能力与前端出口（100% 穷举） | 授权凭证与拒权/异常回退机制 |
| :--- | :--- | :--- | :--- | :--- |
| `L0` 系统静默承受 | 无新增风险（`0 Token`） | 健康探测、内部 IPC 凭证配对、运行态与统计读取、记录查询、音频回放、导出预览 | `GET /healthz`、`GET /health`、`GET /api/v1/stats`、`GET /api/v1/latest`、`GET /api/v1/search`、`GET /api/v1/window`、`GET /api/v1/lexicon`、`GET /api/v1/audio/{id}`、`GET /api/v1/memory`、`GET /api/v1/skills/status`；`[v3.0 新增]` `GET /api/v1/onboarding/status`、`GET /api/v1/models/local/status`、`POST /api/v1/ux/episode` | 内部动态 Bearer Token + CORS 白名单；`ux-episodes.jsonl` 强制 `0600` 与字段脱敏 |
| `L0` 系统静默承受 | 无新增风险（`0 Token`） | Tauri 原生静默读取、声音开关、胶囊状态与历史重贴准备、权限轮询 | IPC `get_gateway_info`、`get_runtime_status`、`toggle_sound_feedback`、`cancel_dictation`；`[v3.0 新增]` `get_permission_status`、`open_data_folder` | 仅限本地主进程 IPC；异常时返回安全默认值且不阻塞主线程 |
| `L0` 系统静默承受 | 无新增风险（`0 Token`） | 粘贴后后台异步 `48 kHz` Opus 编码入库、剪贴板全类型（图片/富文本/纯文本/二进制）无痕快照还原、上屏后 15 秒手改错别字静默记为待确认建议、防碎标点规整 | `dictation.rs` 异步归档队列、`macos_paste.rs` 全类型快照还原、`styles.rs`、`memory.rs`（仅存待确认，不改写活跃规则） | 零弹窗打扰、退出前排空队列防丢条、零外部 Token 消耗 |
| `L0` 系统静默承受 | 无新增风险（`0 Token`） | 外部 Agent Harness 只读数据查询与训练语料清单生成（含读审计） | CLI `skill`、`stats`、`latest`、`window`、`search`、`timeline`、`audio-dataset`、`export`、`status`、`paths`、`version`、`help` | 每次调用自动脱敏并追加 `0600` `~/.personal-context/audit.jsonl`；仅只读不改源数据 |
| `L1` 手势隐式授权 | 单次只读跨界 / 本地硬件采集 | 用户主动按右 Option 或点录音按钮发起单次采集、点「去开启」跳系统设置、点检查更新 | IPC `start_dictation`、`stop_dictation`、`re_paste_latest`；`[v3.0 新增]` `request_permission`、`open_permission_settings`、`check_for_updates`；`WS /ws`、`POST /api/v1/ingest`、`POST /api/v1/audio/{id}/upgrade`、`POST /api/v1/reprocess/{id}`；OS `CGEventTapOptions::Default` 透传监听 + `NSPasteboard` `Cmd+V` 粘贴 | 单次手势即授权；缺权限或密码框时保留剪贴板并提示 `2.2s`；按 `Esc` `<= 200ms` 无损取消 |
| `L2` 预填作用域签批 | 金钱/Token · 凭据安全 · 跨界写入 | 保存阿里云百炼 API Key 并测通、切换云端引擎、下载约 600 MB 本地模型、同步 9 大 Harness Skill、保存风格/标点模式/常用词纠错/快捷键预设/静音自动收口时长/悬浮球位置、导出文件、完成向导 | `POST /api/v1/settings/asr`、`POST /api/v1/settings/asr/test`、`POST /api/v1/settings/styles`（含 `punctuation_mode`）、`POST /api/v1/settings/ui`（含 `overlay_pos` / `reset_overlay_pos`）、`PUT /api/v1/memory`、`POST /api/v1/memory/rules`、`POST /api/v1/memory/rules/delete`、`POST /api/v1/memory/suggestions`、`POST /api/v1/memory/suggestions/{id}/approve`、`POST /api/v1/memory/suggestions/{id}/dismiss`、`POST /api/v1/skills/sync`、`GET /api/v1/export`；IPC `reset_overlay_position`；`[v3.0 新增]` `POST /api/v1/onboarding/complete`、`POST /api/v1/models/local/download`、`POST /api/v1/models/local/cancel`；CLI `skills sync`、`skills status`；OS Keychain `write_secret` | Key 仅写系统钥匙串（`config.json` 拒绝任何敏感键）；模型下载校验 SHA-256 并支持 `<= 200ms` 取消；Skill 同步仅更新受管标记文件；取消零副作用 |
| `L3` 高危不可逆确认 | 跨界移除 / 破坏性操作 | 从所有 AI Harness 卸载受管 `SKILL.md` 及软链、重置本地配置或覆盖历史记录（当前不提供一键清空原声库） | CLI `skills uninstall`；如未来开放任何重置/删除路由必须携带显式确认凭证 | 缺显式确认参数 Fail-Closed 拦截；绝不删除用户自建 `SKILL.md` 与 `~/.doravoice/hot-audio/` 原声 |
| `L4` 不可越界物理底线 | 防泄密、防自锁、防符号链接攻击 | 即使操作或提示词声称同意，底层仍物理拦截敏感信息落盘/出境与越界路径写入 | `ConfigError::SecretKeyRejected`、`redact_sensitive_text`（含 117 字符含点百炼 Key 脱敏）、`is_blacklisted_app`、Secure Input 静默拦截、`SkillSelfRegistrar` 符号链接拒绝与 YAML `< 2048` 字节校验、`assert_not_live_home` 隔离守卫 | 硬拒绝并剥离明文凭据；拒绝跟随 symlink 写入；拒绝绑定旧版冲突端口 `47820` |

---

## 3. UX/UI 跨界授权与系统承受状态流向图

```mermaid
flowchart TD
    subgraph S1["1. 用户自然微行为层"]
        U_ONB["首次打开应用 / 点击授权"]
        U_KEY["长按或短按右 Option 说话"]
        U_PREF["填写百炼 Key / 下载模型 / 点同步"]
        U_ABORT["按 Esc / 点取消 / 拒绝授权"]
    end
    subgraph S2["2. Harness 内系统静默承受层 (L0 · 0 Token · L4 底线)"]
        S_DET["静默 IPC 配对 / 脏值硬锁 / 风格路由"]
        S_FLOOR["L4 物理底线: 脱敏 / 钥匙串隔离 / 禁 symlink / 密码框拦截"]
    end
    subgraph S3["3. 三界风险授权闸门 (L1 / L2 / L3)"]
        G_L1["L1 单次手势授权: 麦克风采集与即时粘贴"]
        G_L2["L2 作用域签批: Key 入钥匙串 / 600MB 下载 / Skill 同步"]
        G_L3["L3 高危显式确认: 卸载受管 Skill (缺凭证 Fail-Closed)"]
    end
    subgraph S4["4. Harness 外受控执行与无损回退"]
        EXEC_OK["受控执行: 48kHz 原声落盘 / 双态胶囊 / 粘贴上屏 / 0600 审计"]
        FALLBACK["<= 200ms 释放控件 -> 保留剪贴板与 2.2s 提示 / 保留下载断点"]
    end
    U_ONB --> S_DET
    U_KEY --> S_DET
    U_PREF --> S_DET
    S_DET --> S_FLOOR
    S_FLOOR -->|"L0 只读与状态同步"| EXEC_OK
    S_FLOOR -->|"触发录音或跳转设置"| G_L1
    S_FLOOR -->|"触及金钱/凭据/跨界写入"| G_L2
    S_FLOOR -->|"触及卸载/不可逆变更"| G_L3
    G_L1 -->|"授权且非密码框"| EXEC_OK
    G_L1 -->|"无权限或密码框"| FALLBACK
    G_L2 -->|"校验通过并放行"| EXEC_OK
    G_L2 -->|"取消或网络失败"| FALLBACK
    G_L3 -->|"显式确认"| EXEC_OK
    G_L3 -->|"未确认"| FALLBACK
    U_ABORT --> FALLBACK
```

---

## 4. 否决墓碑表（Anti-Pattern Tombstones · 防回退硬禁令）

> 新会话动刀前必读：以下方案经实战内测证伪并已正式砍除。除非第 5 节对应假设被真实数据越界推翻，严禁以任何形式加回代码。`ux_e2e.py audit <url> --ledger docs/02-INTERACTION_LEDGER.md` 将直接在无头浏览器中执行前 6 条机器断言；后 3 条由原生单测与构建门禁固化。

| 墓碑编号 | 已否决反模式（禁止回退） | 认知损耗根因 / 实战故障证据 | 机器断言 (`rule:selector`) |
| :--- | :--- | :--- | :--- |
| `TB-01` | 背景衬底 + 居中圆角白卡片套小卡与胶囊堆叠模板壳 | 外框套娃造成后台管理系统压迫感，分散对记录与核心动作的注意力 | `borderless_shell:.dv-stage-shell,.dv-main-surface` |
| `TB-02` | 首屏静息态裸露高级诊断区、桌面端 Gateway Token 输入框与自定义 WS URL | 普通用户看不懂端口/Token/WSS 地址，严重拖高首屏认知负荷 | `rest_hidden:#dv-advanced-diagnostics,#dv-gateway-token-panel,#dv-custom-ws-url` |
| `TB-03` | 缺权限或未配置引擎时将主行动按钮置灰 `disabled` 死锁 | 置灰阻断行为触发链路，用户点不动且不知道下一步该做什么 | `primary_enabled:#dv-primary-action,#dv-onboarding-primary` |
| `TB-04` | 绑定自定义按需校验与错误提示的百炼 Key / 词条表单漏写 `novalidate` | 浏览器原生气泡截胡提交事件，导致中文友好提示无法原位显现 | `form_novalidate:#dv-bailian-form,#dv-lexicon-form` |
| `TB-05` | 给外部 AI 助手的一键复制验证提示词缺少禁明文凭据负向护栏或混入密钥 | 外部 AI 无负向边界时会诱导用户在对话窗口发送 API Key 或密码明文 | `prompt_guard:#dv-ai-aha-prompt` |
| `TB-06` | 后台轮询或状态同步强行覆写用户正在手改的百炼 Key / 词条 / 搜索输入框 | 人刚输入的内容被轮询刷回旧值，剥夺操控感并造成反复重输 | `dirty_input_pinned:#dv-bailian-key-input,#dv-lexicon-wrong-input,#dv-search-input` |
| `TB-07` | 菜单栏常驻文字计数（今日 X 条 · X 字）或任意 Emoji 图标 | 两代旧版菜单栏又长又丑，挤占 Mac 刘海屏空间且视觉喧哗 | 原生托盘静态门禁（`tray.rs` 单测强制无文字与零 Emoji） |
| `TB-08` | `CGEventTapOptions::ListenOnly` + `KeyDown` 与 Ad-hoc 临时签名 | 触发额外 Input Monitoring 授权及重启循环；重编后 `cdhash` 变化令 TCC 权限反复失效 | 原生构建门禁（`macos_hotkey.rs` 固定 `Default` 透传 + `codesign` 断言无 `cdhash`） |
| `TB-09` | 已废弃 `NSPasteboard::declareTypes_owner` 延迟回调粘贴 | 在 Electron / Antigravity / Chromium 中超时吞字并误清空用户剪贴板 | 原生粘贴门禁（`macos_paste.rs` 强制同步写板 + `320ms` 等待 + 全类型还原 + 剪贴板保底） |
| `TB-10` | 在开麦前同步阻塞执行 AX/网络探测，或在收胶囊前同步阻塞执行 Opus 编码/数据库写入 | 拖慢点火导致吞掉开口第一字，拖慢松手收起破坏微信级利落体感 | 原生时延门禁（`dictation.rs` 强制 `<= 30ms` 先开麦弹胶囊、粘贴后先收胶囊再后台异步归档） |
| `TB-11` | 无声误触播放刺耳报错音，或在无光标坐标/黑底框下把悬浮窗丢进左上角或 Dock 背后 | 误触打扰心流；黑框与 Dock 遮挡严重破坏微信级悬浮球体验 | 原生悬浮球门禁（`< 250ms` 无声误触静默退场、`52pt` 透明可拖拽绿球、`visibleFrame` 避让 Dock 且 `level >= 25`、AX 校验失败展开 `off_focus_text` 兜底气泡） |

---

## 5. 体验假设与数据翻案阈值（Hypotheses & Thresholds）

> 迭代依据：`ux_e2e.py log ~/.doravoice/logs/ux-episodes.jsonl --ledger docs/02-INTERACTION_LEDGER.md` 自动读取第五列与真实回合日志对账。样本未达下限或指标未越界时判定 `HOLD`（保持极简勿动）；越界时判定 `FALSIFIED`（启动定向迭代）。

| 假设编号 | 当前极简决策与假设 | 观测指标 | 保持现状条件 | 允许翻案阈值 |
| :--- | :--- | :--- | :--- | :--- |
| `HYP-01` | 主窗口默认首页仅展示极简记录流并收起导出与高级诊断（假设多数用户打开只为看/搜记录） | 首屏 3 秒直穿率 `fast_pierce_rate` | `< 0.40` 或样本 `< 5` | `fast_pierce_rate >= 0.40 (min_episodes=5)` |
| `HYP-02` | 右 Option 默认直接粘贴到光标处（假设多数宿主应用可直贴，仅极少数受限需剪贴板保底） | 默认直贴降级率 `scheme_fallback_rate` | `< 0.50` 或尝试 `< 4` | `scheme_fallback_rate >= 0.50 (min_attempts=4)` |
| `HYP-03` | 3 步首启向导就地引导双权限与引擎配置（假设可显著降低冷启动流失） | 向导触发后纯交互放弃率 `ui_abandon_rate` | `< 0.40` 或触发 `< 4` | `ui_abandon_rate >= 0.40 (min_triggers=4)` |
| `HYP-04` | 桌面端主面板隐藏网页大绿录音按钮，仅留右 Option 与托盘入口（假设用户靠全局快捷键触发） | 重复手动切换次数 `repeat_manual_count` | `< 3` 或样本 `< 5` | `repeat_manual_count >= 3 (min_episodes=5)` |
| `HYP-05` | `AI 连接` 页提供一键复制 Aha Prompt 引导用户验证 Skill 连接 | 复制 AI 验证语句后放弃率 `ai_abandon_rate` | `< 0.50` 或复制 `< 4` | `ai_abandon_rate >= 0.50 (min_ai_copied=4)` |
| `HYP-06` | 移除所有无响应装饰性假按钮并执行 3 秒盲看精简 | 无响应死点击次数 `dead_click_count` | `< 3` 或样本 `< 5` | `dead_click_count >= 3 (min_episodes=5)` |
