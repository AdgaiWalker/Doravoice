# DoraVoice

**零成本平替千元 AI 录音豆与桌面语音输入法 · 个人原始声音底片采集底座**

[![Platform](https://img.shields.io/badge/Platform-macOS%2014%2B%20%7C%20Windows%2011%20(Planned)-black)](#本地开发与构建)
[![Stack](https://img.shields.io/badge/Stack-Rust%20%2B%20Tauri%20v2%20%2B%20React-F74C00)](./doravoice-rs/)
[![Archive](https://img.shields.io/badge/Archive-48%20kHz%20Ogg%20Opus%20Raw-0A7F5A)](#为什么做-doravoice四大设计公理)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](./LICENSE)

> **用低成本设备（电脑、手机及未来的随身硬件）把人最真实的「原始声音、视线与操作底片」按统一物理时间轴完整冻存在本地；当下既能顺手输入、让 Agent 跨感官识别意图替你干活，未来更能随着大模型一代代进化，无限次重新解读出更深的情绪、思维与行动能力，并训练出真正属于你自己的模型。**

---

## 为什么做 DoraVoice（四大设计公理）

### 1. 双场景盘活自有设备（对标微信语音输入法 + 零成本平替千元“录音豆”）

- **桌面端**：按住右 `Option`（或轻点锁定连续说）即可边说边实时流式跟嘴上屏，不绑架系统打字输入法，松手自动贴进光标。
- **随身端**：无需花费上千元购买封闭生态的 AI 录音豆与云订阅。现在直接用手机网页或快捷指令收音，未来可迁移/安装到其他低成本随身录音设备，回连你自己的电脑算力完成转写与归档。

### 2. 原始底片（Raw Film）与处理过的数据彻底分家

转写文字、去口癖结果与 AI 总结都是一次**不可逆的有损压缩**，封死的是当期模型的能力上限。一旦丢弃原始波形，停顿、犹豫、重音、呼吸与情绪细节就永远消失了。

DoraVoice 默认开启原声直录（绕开削平轻声和情感细节的激进降噪），将 `48 kHz / 48 kbps` Ogg Opus 原始波形连同精确物理 UTC 起止时间以**只读方式**永久冻存在本地。随着大模型一代代进化，同一份老底片可以被无限次重算与跨代重解读；文字、标点与摘要全部只是可随时推倒重算的临时衍生视图。

### 3. 个人语音资产四步闭环

1. **利用好设备**：盘活手头现有的手机、电脑算力（及未来低成本随身设备）。
2. **把数据存起来**：将未经加工的原始声音底片连同转写稳稳攒在本地（同时记录今日与累计时长、字数）。
3. **训练自己的模型**：靠长期积累的带真实口吻、语气与情感的一手配对语料，训练真正懂自己口音、甚至复刻自己声音与情感的专属模型。
4. **反哺工作与学习**：由外部 Agent 按需读取本地沉淀，去生成报告、复盘思考或执行任务。

### 4. 多感官传感器网络与三层职责铁边界

DoraVoice 是个人多感官行为采集底座中的「听觉传感器」，与视觉圈注传感器 [DoraZoom](https://github.com/AdgaiWalker/Dorazoom) 及未来更多人类行为采集器彼此独立、互不耦合，仅通过本机统一物理时间轴（`~/.personal-context/events.jsonl`，权限 `0600`，单行 `<= 3800B` 无锁 `O_APPEND` 追加）按精确起止时间自然拼合。

当你一边说话一边截图圈画时，上层 Agent 只需拉取那十几秒的时间窗口，就能同时还原现场并识别你的真实意图。

**DoraVoice 本体只做三件事**：
1. 冻存原始声音底片与物理时间轴；
2. 完成低延迟双轨语音转写；
3. 向外部 AI Agent 开放标准只读通路。

跨感官意图识别、总结成报告、待办提炼、任务执行与专属模型训练**严格归属上层外部 Agent**，绝不塞进采集端本体。

---

## 核心体验与工程特性

- **双轨实时语音识别引擎**：支持阿里云百炼云端实时流式协议（`qwen-audio-3.1-asr-flash-message` / `qwen-audio-3.1-asr-flash-streaming` 及 `qwen3-asr-flash-realtime` 等，兼容官方专属工作区 MaaS 地址）与 Apple Silicon 本地零 Python `Qwen3-ASR-0.6B-4bit` 离线无感兜底；密钥严格存于系统钥匙串，永不落盘明文配置文件。
- **微信级低延迟桌面交互**：极简黑白 5 柱菜单栏波形图标、可拖拽非焦点悬浮胶囊、全屏应用空间穿透、剪贴板全类型无痕还原、离焦防丢字气泡与 `Option + Shift + V` 一键重贴、锁定态静音自动收口、4 档应用风格与 4 档标点习惯、15 秒手改词库自学习。
- **纯 Rust 不可变本地存储**：使用纯 Rust `opus1` 进行 `48 kHz` Ogg Opus 编码存档与 SHA-256 校验，配合内置 SQLite FTS5 trigram（短词自动回退精确子串检索）与敏感凭据闭式脱敏。
- **零配置接入 9 大 AI Agent Harness**：首次启动自动向 Claude Code、Codex、Cursor、Antigravity、Gemini CLI、OpenCode、Windsurf、DeepSeek Harness 与 Shared Agents 幂等注册只读 `doravoice` Skill，并建立 `~/.local/bin/doravoice` 软链；每次外部读取均留痕于 `~/.personal-context/audit.jsonl`。

---

## 接入本机 AI Agent（无头只读 CLI）

```sh
doravoice skill                       # 打印当前版本实时用法与本地存储健康状态
doravoice stats                       # 查看今日与累计录音时长、条数与净字数
doravoice latest --json               # 读取最新语音记录（默认已脱敏）
doravoice timeline --with-visual      # 按统一物理时间轴对齐查看语音与 DoraZoom 截图
doravoice audio-dataset --json        # 导出 48 kHz 原声底片与配对文本训练清单
```

---

## 仓库目录结构

| 路径 | 说明 |
| :--- | :--- |
| [`doravoice-rs/`](./doravoice-rs/) | **现行主力工程（Rust + Tauri v2 + React 19）** |
| `doravoice-rs/crates/core` | 不可变存储、48 kHz Opus 归档、VAD、个人词库与风格引擎、统一时间轴事件、Agent CLI 与 Skill 自注册 |
| `doravoice-rs/crates/os` | macOS 原生音频采集、热键监听、辅助功能粘贴回执与钥匙串适配（预留 Windows 对等契约） |
| `doravoice-rs/apps/desktop` | Tauri v2 桌面壳、内嵌 Axum 网关、双轨 ASR 路由与独立推理子进程监管 |
| `doravoice-rs/apps/web-ui` | 桌面/移动端（DIY 录音豆 PWA）统一极简前端 |
| [`doravoice-rs/docs/`](./doravoice-rs/docs/README.md) | v3.0 / v3.1 产品需求规格书（PRD）、交互控制台账、技术方案与原子级验收矩阵 |
| [`research/`](./research/) | [26 篇前沿语音与人机交互论文、开源标杆与微信语音输入法干净室研究汇总](./research/研究结论汇总.md) 及基准数据 CSV |
| [`doravoice/`](./doravoice/) | 早期 TypeScript 同构原型基线（v1.1–v2.0 历史对照） |
| 根目录规划档案 | [`AI语音输入需求与竞品调研报告.md`](./AI语音输入需求与竞品调研报告.md)、[`PLAN-DoraVoice-产品规划路线图-v2.0.md`](./PLAN-DoraVoice-产品规划路线图-v2.0.md)、[`技术方案.md`](./技术方案.md) 及早期验收与审理文档 |

---

## 本地开发与构建

### 前置依赖

- macOS 14+（Apple Silicon 推荐；Windows 11 共享核心持续对齐中）
- Rust stable 工具链（`cargo` / `rustc`）
- Bun（用于构建 `apps/web-ui` 前端）

### 常用命令

```sh
# 1. 前端类型检查与构建
cd doravoice-rs/apps/web-ui
bun install
bun run typecheck && bun run build

# 2. 全量 Rust 单元测试与集成测试
cd ../..
cargo test --workspace
cargo test -p dv-core --lib --features sqlite

# 3. 打包签名并部署至本机 /Applications/DoraVoice.app（可按需设置 DORAVOICE_SIGN_ID）
./scripts/redeploy-mac.sh
```

> 说明：本机离线 `Qwen3-ASR-0.6B-4bit` 权重与预编译 `speech-swift` 二进制体量超过 100 MB，不随 Git 仓库分发；云端模式填入阿里云百炼 API Key（仅加密保存于系统钥匙串）即可直接使用。

---

## 关联项目

- [DoraZoom](https://github.com/AdgaiWalker/Dorazoom) — macOS 屏幕缩放、圈画标注、本地隐私脱敏与截图 OCR 工具（与 DoraVoice 共用 `~/.personal-context/events.jsonl` 统一物理时间轴）

## 开源协议

本项目基于 [MIT License](./LICENSE) 开源。
