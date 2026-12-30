# DoraVoice v3.0 原子级验收标准与测试矩阵

- **适用版本**：`v3.0 / Release 1.0`（共 6 大分组、45 条原子验收条款，含微信语音输入法 8 大体感对标门禁）
- **判定原则**：每一条条款均为非黑即白的 **Pass / Fail**；任何核心门禁（A/B/C 组全部及 D/E/F 组红线项）未通过时一律禁止对外发版。
- **配套基准**：[01-PRD](./01-PRD-DoraVoice-v3.0-产品级需求规格书.md) · [02-INTERACTION_LEDGER](./02-INTERACTION_LEDGER.md) · [03-技术方案](./03-技术方案-v3.0-产品级架构与工程实现.md)

---

## A 组：首启 60 秒极速上手与零配置冷启动（`AC-ONB-01` ~ `AC-ONB-06`）

| 编号 | 验收项 | 量化通过标准 | 验证方法 / 证据 | 阶段 |
| :--- | :--- | :--- | :--- | :---: |
| `AC-ONB-01` | 新环境自动弹出 3 步向导 | 使用全新隔离目录启动且 `ui.onboarding_completed` 为空时，自动展示第 1 步「开启语音权限」，支持跳过但不阻塞菜单栏常驻 | 隔离目录启动桌面端并人工录屏确认 | Phase 2 |
| `AC-ONB-02` | 双权限实时自动变绿（免重启） | 在系统设置勾选麦克风与辅助功能后，`<= 1.5s` 内向导自动切换为「已就绪」绿色状态，期间零手动重启 | macOS 真机撤销权限后重新勾选实测计秒 | Phase 2 |
| `AC-ONB-03` | 本地模型双镜像断点续传与取消 | 模拟首源不可用时自动切换备源；中途断网/点「取消」在 `<= 200ms` 内停止并保留 `.part` 断点；续传完成后全部文件 SHA-256 校验通过且目录内零 symlink | 下载器集成单测 + 真机取消与续传实测 | Phase 2 |
| `AC-ONB-04` | 百炼 Key 仅入钥匙串零明文落盘 | 向导或偏好页保存百炼 API Key 后，连通测试返回真实延迟；检索 `~/.doravoice/config.json` 与全部日志文件，Key 命中数 `= 0` | 真机测试 + `config.json`/日志正则扫描 | Phase 2 |
| `AC-ONB-05` | 首次价值耗时 `TTFW <= 60s` | 在权限已就绪或快速授权、引擎就绪后，从第 1 步点到第 3 步完成首句试说落入输入框并展示已接入 AI 助手清单，总交互耗时 `<= 60s` | 新手走查计秒录屏（不含大文件网络等待） | Phase 2 |
| `AC-ONB-06` | 老用户升级无痛跳过向导 | 升级前 `index.sqlite` 已有 `>= 1` 条记录但 `config.json` 无 `ui.onboarding_completed` 时，重启不弹出向导且完整保留全部历史条数、时长与字数 | 使用含历史数据的旧配置文件启动核验 | Phase 2 |

---

## B 组：微信级口述主循环、双态反馈与全应用粘贴矩阵（`AC-DIC-01` ~ `AC-DIC-13`）

| 编号 | 验收项 | 量化通过标准 | 验证方法 / 证据 | 阶段 |
| :--- | :--- | :--- | :--- | :---: |
| `AC-DIC-01` | 单键长按与短按锁定精准切换 | 按住右 Option `>= 350ms` 松开立即结束转写；轻点 `< 350ms` 锁定持续录音，再次轻点结束；状态机切换准确率 `100%` | 单元测试 + macOS 真机各连续测 10 次 | Phase 1 |
| `AC-DIC-02` | 组合键防误触与 `Esc` 急停 | 按住右 Option 敲击 `C`、`V` 等组合键时 `0` 次误触发录音；录音中按 `Esc` 在 `<= 200ms` 内收起胶囊，数据库与原声目录新增条数 `= 0` | `RightOptionStateMachine` 单测 + 真机实测 | Phase 1 |
| `AC-DIC-03` | 云端悬浮胶囊实时滚字与零重影 | 云端模式说话期间，悬浮胶囊 `<= 800ms` 内开始滚动展示尾部 `<= 26` 字；肉眼与截图确认透明边框干净、无双层阴影重影、不抢焦点 | 真机录屏截帧审查（`shadow: false`） | Phase 1 |
| `AC-DIC-04` | 本地悬浮胶囊 5 柱 RMS 实时波形 | 本地 `qwen3_local` 模式说话期间，悬浮胶囊 5 柱波形按 `60ms` 节流随真实声压高低起伏，静音回落基线，主线程无卡顿掉帧 | 真机切换本地模式说话与停顿实测录屏 | Phase 1 |
| `AC-DIC-05` | 6 类宿主应用即时粘贴矩阵 | 在微信、Antigravity（Electron）、Chrome、Cursor / VS Code、Apple Notes、iTerm2 / Terminal 各实测连续 5 句（共 30 句），直贴成功率 `>= 96.7%`（且 Terminal 自动去末尾换行） | 真机 6 应用矩阵逐项打勾记录 | Phase 2 |
| `AC-DIC-06` | 密码框与无权限剪贴板零吞字兜底 | 聚焦密码框（Secure Input）或撤销辅助功能权限时完成口述，目标框零误粘贴、定稿 `100%` 保留在系统剪贴板、胶囊短显 `2.2s`「已复制到剪贴板，按 Command+V 粘贴」 | 真机密码框 + 关权限场景实测 | Phase 1 |
| `AC-DIC-07` | 剪贴板全类型无痕还原 | 粘贴前预置纯文本、PNG 图片或富文本 RTF 后完成一次口述直贴并等待 `320ms` 确认，再次手动 `Cmd+V` 完整还原原有内容与格式；若期间用户主动复制新内容则不误覆盖 | 真机多类型剪贴板（纯文本 + 图片 + RTF）实测 | Phase 1 |
| `AC-DIC-08` | 断网 / 云端异常自动回退本地 | 云端模式下断网、Key 错误或模拟超时，单句口述自动无感回退本地 `Qwen3-ASR-0.6B-4bit` 完成落盘与上屏，零静默失败 | `dashscope_test` + 真机断网口述实测 | Phase 2 |
| `AC-DIC-09` | 零阻塞点火 `<= 30ms` 与粘贴即收胶囊 | 按下触发键到麦克风开录与紧凑胶囊显现 `<= 30ms`（开口第一字不吞）；松手粘贴确认后 `<= 400ms` 立即收起胶囊，`48 kHz` `.opus` 编码与 SQLite 入库异步完成且退出重启零丢条 | 计时埋点日志 + 真机抢拍开口与重启对账 | Phase 1 |
| `AC-DIC-10` | 云端流式首字 `TTFT <= 450ms` | 正常网络下复用 TLS 连接发起云端实时口述，从检测到有效开口到胶囊呈现首个流式字 `TTFT <= 450ms`（中位数） | 连续 10 句云端实测时间戳统计 | Phase 2 |
| `AC-DIC-11` | 动态悬浮胶囊与屏底居中兜底 | 起说紧凑态 `~180 x 44`（5 柱声波），有字后平滑展宽 `<= 440 x 56`；随 macOS 浅/深色系统外观自适应；拿不到光标坐标时稳驻活跃屏底部居中（距底 `96px`），零飘移左上角 | 浅/深色双态与无光标应用真机截图核验 | Phase 1 |
| `AC-DIC-12` | 静音 `15s` 自动收口、误触静默与长说不断流 | 锁定态连续静音 `12s` 显示温和倒计时、`15s` 自动收口上屏；`< 250ms` 无声误触静默淡出零报错音零空记录；单次连续口述 `> 60s`（跨越 `55s` 阈值）不断流且全文无缝拼接 | 静音等待 + 极短点按 + 65s 连续朗读真机实测 | Phase 1–2 |
| `AC-DIC-13` | 口音容错、防碎标点与 15 秒手改自学习 | 经口语规整后零异常碎标点（不出现「我。想，说，的，是什么。」类残缺断句），中英数字混排自然，私聊去句末句号保留 `？！`，10 语气词 `0%` 误删；上屏后 15 秒内手改错字静默生成待确认建议（不擅自改写活跃词表） | `styles` / `memory` 回归测试 + 真机口述与手改验证 | Phase 1 |

---

## C 组：极简 UX、零黑话与 `minimal-ux-motion-guard` 门禁（`AC-UX-01` ~ `AC-UX-07`）

| 编号 | 验收项 | 量化通过标准 | 验证方法 / 证据 | 阶段 |
| :--- | :--- | :--- | :--- | :---: |
| `AC-UX-01` | 极简菜单栏与左键下拉菜单 | 菜单栏仅显示单色 5 柱波形模板图标（深浅色自适应、零文字、零 Emoji）；左键单击直接展开 6 组精简菜单，首行实时账本与数据库一致 | macOS 浅色与深色壁纸双态截图 + `tray.rs` 单测 | Phase 1 |
| `AC-UX-02` | 主窗口 3 标签与 18 项黑话清零 | 主窗口仅含 `记录 / AI 连接 / 偏好` 3 标签；静息态视图正则扫描 PRD 第 3.4 节 18 项黑话命中数 `= 0`；全部 UI 文案、托盘标题与代码渲染字符串 Emoji 命中数 `= 0` | 构建产物静态扫描 + 人工逐页走查 | Phase 1 |
| `AC-UX-03` | 双态 3 秒盲看测试 | 遮挡说明段落与 `placeholder` 后，随机邀请非技术用户或按评审清单在 3 秒内准确指出主操作入口、当前状态与 AI 连接状态；无外框卡片套娃感 | 截屏盲看评审记录 | Phase 1 |
| `AC-UX-04` | CSS 光学与动效资产完整性 | `ux_e2e.py check-assets` 校验 `ux-motion.css` 通过：`undefined_vars == []`、`orphaned_keyframes == []`；无常规贝塞尔 `> 240ms` 与 `380/18` 伪预设 | 运行 `minimal-ux-motion-guard` `check-assets` | Phase 1 |
| `AC-UX-05` | 浏览器 E2E 活账本墓碑门禁 | `ux_e2e.py audit <url> --ledger docs/02-INTERACTION_LEDGER.md` 全量通过：`TB-01`–`TB-06` 零违例、`singleStrokeViolations == 0`、`missingTabularNums == 0`、`CLS < 0.05`、320px 窄视口零溢出 | 无头 Chromium CDP 自动审计 JSON 报告 | Phase 1 |
| `AC-UX-06` | WebKit `500ms` IME 回车守卫与滚动图钉 | 中文输入法按回车确认候选词后 `< 500ms` 内不误触发搜索提交；用户上滑历史记录 `150ms` 冷却期内新消息插入不抢夺滚动条 | 前端组件测试 + macOS WebKit 中文拼音真机实测 | Phase 1 |
| `AC-UX-07` | 脱敏交互回合日志与对账链路 | `~/.doravoice/logs/ux-episodes.jsonl` 文件权限严格 `0600`、体积超 `5 MB` 自动轮转、零明文凭据；`ux_e2e.py log --ledger` 可正常输出 `HYP-01`–`HYP-06` 状态 | 接口集成测试 + 权限与脱敏扫描 + `log` 实跑 | Phase 1 |

---

## D 组：不可变 `48 kHz` `.opus` 存储、时长字数账本与隐私安全（`AC-STO-01` ~ `AC-STO-06`）

| 编号 | 验收项 | 量化通过标准 | 验证方法 / 证据 | 阶段 |
| :--- | :--- | :--- | :--- | :---: |
| `AC-STO-01` | RFC 7845 `48 kHz` `.opus` 不可变归档 | 每次有效口述均落盘合法 `48 kHz` 单声道 Ogg Opus 文件，`sha256` 与 `bytes` 和数据库记录 100% 匹配，且可独立解码回放 | `audio_archive` 单元测试 + 真机抽样解码校验 | Phase 1 |
| `AC-STO-02` | 双轨文本不可变分离 | `verbatim_raw` 与 `clean_text` 独立存储；调整风格或词表重算时仅更新派生视图与修订号，不覆盖原始音频与原始字面 | `storage` 与 `reprocess` 单测校验 | Phase 1 |
| `AC-STO-03` | 时长与字数账本跨入口完全一致 | 连续口述 3 句并重启应用后，托盘下拉首行、主面板 `记录` 页顶部与无头 CLI `stats --json` 三处「今日/累计条数、时长、净字数」误差 `= 0` | 真机端到端三端对账 | Phase 1 |
| `AC-STO-04` | 全量敏感凭据自动脱敏 | 输入包含 117 字符含点阿里云百炼 Key、`sk-` 密钥、GitHub PAT、私钥头、密码字段等 6 类敏感样例，`events.jsonl`、`audit.jsonl` 与 Agent CLI 输出中原文命中数 `= 0` | `events` 脱敏单元测试全过 | Phase 1 |
| `AC-STO-05` | 隐私黑名单与跨模态事件隔离 | 前台处于隐私黑名单应用时，口述记录不追加至 `~/.personal-context/events.jsonl` | `events` 单元测试校验 | Phase 1 |
| `AC-STO-06` | 历史数据库无损兼容 | 使用包含已有真实语音的 `~/.doravoice/index.sqlite` 启动 v3.0，历史条数、全文检索与旧音频播放 100% 正常，零丢条零坏库 | 备份副本迁移启动对账 | Phase 2 |

---

## E 组：下载包首次启动 Agent Skill 自动注册与 Harness 端到端闭环（`AC-SKL-01` ~ `AC-SKL-07`）

| 编号 | 验收项 | 量化通过标准 | 验证方法 / 证据 | 阶段 |
| :--- | :--- | :--- | :--- | :---: |
| `AC-SKL-01` | 独立 `.app` 首次启动自动注册 9 大 Harness | 将包含空格路径的独立 `.app` 包在精简 `PATH=/usr/bin:/bin` 下启动，自动为 9 大目标宿主（`agents`, `claude`, `codex`, `cursor`, `antigravity`, `gemini-cli`, `opencode`, `windsurf`, `deepseek-harness`）写入合规 `SKILL.md` 及 `~/.local/bin/doravoice` 软链 | `skill_harness_e2e_test` 全绿 | Phase 2 |
| `AC-SKL-02` | YAML 前置元信息严格合规 | 生成的 `SKILL.md` frontmatter 字节数 `< 2048`，`metadata:` 下子字段严格 2 空格缩进，无语法错误，含受管标记行与空格转义调用路径 | 自动化 YAML 解析与回归测试 | Phase 2 |
| `AC-SKL-03` | 用户自建保护与防 symlink 越界 | 预置无受管标记的用户自建 `SKILL.md` 或符号链接目标时，启动同步必须跳过并保留原文件内容零修改；`~/.local/bin/doravoice` 已有非受管二进制时仅报冲突不覆盖 | `skill_registrar` 安全单测全过 | Phase 2 |
| `AC-SKL-04` | 7 大无头只读 CLI 返回合法 JSON | 外部直接调用主二进制执行 `stats`、`latest`、`window`、`search`、`timeline --with-visual`、`audio-dataset`、`export`，退出码均为 `0` 且输出合法 JSON / 目标格式 | 集成测试与独立 `.app` 实调 | Phase 2 |
| `AC-SKL-05` | DoraZoom `±15s` 跨模态对齐 | 构造时间戳相差 `10s` 与 `25s` 的语音与截图事件，调用 `timeline --with-visual --json` 时仅 `10s` 截图被纳入对齐关联列表 | 跨模态对齐单元测试 | Phase 2 |
| `AC-SKL-06` | `audio-dataset` 训练语料清单准确 | 导出清单中每条样本均含真实存在的 `48 kHz` `.opus` 路径、`sha256`、`duration_ms` 与 `verbatim_raw`，且可被外部脚本直接读取 | 自动化测试抽样核验 | Phase 2 |
| `AC-SKL-07` | 外部读取 `0600` 审计日志留痕 | 每次无头 CLI 读取数据后，`~/.personal-context/audit.jsonl` 新增对应脱敏审计条目且文件权限严格为 `0600` | 权限检查 + 条目解析断言 | Phase 2 |

---

## F 组：发布签名、Apple 公证、权限持久化与工程资源红线（`AC-REL-01` ~ `AC-REL-06`）

| 编号 | 验收项 | 量化通过标准 | 验证方法 / 证据 | 阶段 |
| :--- | :--- | :--- | :--- | :---: |
| `AC-REL-01` | Developer ID 正式签名与无 `cdhash` 绑定 | 完整 `.app`（含内置 `vendor/speech-swift/` 子二进制）通过严格签名校验，Designated Requirement 包含 `subject.OU = "26GG8J688T"` 且**不含 `cdhash`** | 签名校验输出存档 | Phase 3 |
| `AC-REL-02` | Apple 公证与 Gatekeeper 零拦截 | Release `.dmg` 完成 Apple Notarization 公证及 ticket 装订；在未信任本机构建环境的另一台 Mac 或清除隔离检测下直接拖入打开，零「无法验证开发者」阻断 | 公证回执与 Gatekeeper 评估通过 | Phase 3 |
| `AC-REL-03` | 覆盖升级后 TCC 权限 100% 持久 | 先安装 v3.0.0 并授予辅助功能与麦克风权限 -> 覆盖升级至 v3.0.1（内容变更）-> 启动后右 Option 与自动粘贴立即可用，无需二次勾选或重启 | 真机双版本覆盖升级实测 | Phase 3 |
| `AC-REL-04` | 应用内更新检查与验签平滑升级 | 偏好页「高级与诊断」点检查更新能正确解析远端 `latest.json`，拒绝未验签或篡改包；合法新版完成下载并一键重启生效 | 本地签名测试源演练 | Phase 3 |
| `AC-REL-05` | 禁用依赖与 Windows 交叉编译零警告 | `Cargo.lock` 零包含 `aws-lc-rs`、`openssl-sys`、`opus-sys`、`audiopus_sys`；`dv-core` 与 `dv-os` 通过 `x86_64-pc-windows-msvc` 目标编译检查且零警告 | CI / 静态检查输出 | Phase 1–3 |
| `AC-REL-06` | 内存与磁盘资源预算达标 | 云端模式常驻 RSS `<= 150 MB`；本地 `Qwen3-ASR-0.6B-4bit` 推理峰值 `<= 1.2 GB` 且闲置可卸载；`doravoice-rs/target/` `<= 3.0 GB` 且系统空闲磁盘 `>= 25 GiB` | 活动监视器 / 磁盘快照存档 | Phase 3 |

---

## 上线签核表（Release 1.0）

| 角色 | 签核关注点 | 状态 | 日期 / 备注 |
| :--- | :--- | :---: | :--- |
| 产品（PM） | 三职责边界未漂移、18 项黑话清零、TTFW `<= 60s`、盲看通过 | 待签核 | — |
| 设计（UX） | `02-INTERACTION_LEDGER.md` 墓碑零回退、`check-assets` 与 `audit` 全绿、零 Emoji | 待签核 | — |
| 工程（ENG） | 全量单测/E2E 全绿、`ZERO_BANNED`、Windows 交叉编译零警告、正式签名无 `cdhash` | 待签核 | — |
| 验收（QA） | A–F 六组 45 条原子标准实测证据齐全、微信体感 8 项基准、6 应用粘贴矩阵与覆盖升级权限持久化通过 | 待签核 | — |
