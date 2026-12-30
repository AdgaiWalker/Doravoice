# ADR-001: Stage 0 可证伪探针实测结论与零 Python 引擎拍板

- **日期**：`2026-12-29`
- **状态**：`ACCEPTED`（4/4 探针全部完成，拿到真机一手硬数据）
- **测试设备**：Apple M1 Pro（`arm64`，16 GB 统一内存，`macOS 27.4`，`rustc 1.100.1`，`cmake 4.5.2`，Swift `6.3.3`）
- **保护边界**：全程未修改或停止线上 DoraVoice（`127.0.0.1:47820`）、`~/.doravoice/index.sqlite`、`~/.doravoice/hot-audio/` 及旧版 `voice-inbox`。

---

## 1. 探针总览（GO / NO-GO）

| 探针 | 目标 | 关键实测结果 | 结论 |
| :--- | :--- | :--- | :---: |
| **Spike A** | 零 Python 原生 `Qwen3-ASR` 横评 | **`soniqo/speech-swift` v0.0.30（`0.6B-4bit`, `712.8 MB`, 0 Python）** 跑通全部 3 段真机录音：`7.5s` 短句仅 **`190 ms`（快 Python `4.1×`）**，`72.5s` 总耗时 **`2.12 s`（RTF `0.0293`）**；`second-state/qwen3_asr_rs` v0.2.0 不兼容量化权重 | **GO（选定 `speech-swift` 为 Mac 零 Python 主力）** |
| **Spike B** | `AXUIElement` 超时 + 延迟渲染回执粘贴 | 发现关键真相：**只有当前前台聚焦窗口才完整暴露 `AXTextArea`**（微信在前台时实测可读 `24.45 ms`，切走后 Antigravity 变为 `-25212`）；`0.25s` 超时下全部应用在 **`24–53 ms`** 返回；隔离粘贴板 `declareTypes:owner:` 在异步 `80 ms` 后精准触发回调（`81.38 ms` receipt vs `81.57 ms` read），字符串与自定义二进制 `100%` 无损还原 | **GO（全量采用回执粘贴 + 仅针对前台聚焦窗做 15s 差分）** |
| **Spike C** | 无锁 `rtrb` CoreAudio + 虚拟麦过滤 + 动态 VAD | 精准标记 3 个虚拟麦（`Camo` / `Oray` / `Transcriptions`）为 `Virtual` 并锁定 `MacBook Pro麦克风`（`48 kHz`）；1.5s 实时抓音 **`72,192 / 72,192` 帧 `0` 溢出**；5 条真机 `.opus` 动态 VAD **`5/5` 全中**（救回 `-38.4 dBFS` 正常低声，拦截 `-53.7 dBFS` 空录） | **GO（正式采用 `cpal + rtrb` + `TransportType` + 动态 VAD）** |
| **Spike D** | 上下文门控 `memory.md` + 4 档风格 + `AbstainGate` + Win 交叉检查 | `dv-core` **4/4 测试 `0.00s` 通过**（对抗负例 `千万别买/端个小碗` **`0%` 误替**，15 句境界句 **`0%` 误改 / `0` 语气词丢失**）；**`dv-core` 与 `dv-os` 均零错误通过 `x86_64-pc-windows-msvc` 编译检查** | **GO（Day-1 跨平台契约成立）** |

---

## 2. Spike A 详细对照表（同一批 3 段真机录音 `72.5 s`）

| 指标 | Python `mlx-audio`（当前 `6bit` + **`499 MB` Python**） | **`soniqo/speech-swift` v0.0.30（`4bit`, `0` Python）** | `second-state/qwen3_asr_rs` v0.2.0 |
| :--- | :---: | :---: | :---: |
| **能否直接运行** | ✅ | ✅ | ❌（仅认未量化 `thinker.audio_tower.*` 权重名） |
| **冷加载 + 预热** | `4,957 ms` | **`4,320 ms`**（`3.81s` load + `0.51s` warmup） | — |
| **`utt_2ab6e25f2707` (`7.5s`)** | `773 ms` | **`190 ms`**（`RTF=0.025`，`40×` 实时） | — |
| **`utt_7f1b0293a4d2` (`23.1s`)** | `687 ms` | **`590 ms`**（`RTF=0.025`） | — |
| **`utt_2ef92f3804e4` (`41.9s`)** | **`929 ms`** | `1,350 ms`（`RTF=0.032`） | — |
| **3 段总推理耗时** | `2,389 ms` | **`2,120 ms`**（`RTF=0.0293`） | — |
| **内存脚印（MaxRSS / Peak）** | `620.2 MB` MaxRSS | `773–804 MB` MaxRSS / `1,093 MB` 单次（批处理峰值 `2,318 MB`，受 MLX 缓存影响） | — |
| **英文专有名词（`Jared Summer`）** | `Jared Summer`（6bit） | `Gerrit Summer`（4bit） | — |
| **`--context` 热词偏置实测** | 输出 `千问` | 仍输出 `千问`（`PronCFT` 先验压制实证） | — |

### 决策（ADR-001）
1. **macOS 零 Python 主力后端**：正式选定 **`soniqo/speech-swift`（MLX Swift）** 作为 Stage 3 的零 Python 原生 `--worker` 底座，直接淘汰 `499 MB` 的 Python `venv-mlx`；同时在 Stage 3 补充实测 **`0.6B-8bit`（`1,010 MB`）** 对比 `4bit` 的英文专有名词精度。
2. **显存护栏必做**：由于 `speech-swift` 批处理峰值达 `2,318 MB`，正式接入时必须设置 MLX free-buffer cache 上限并开启闲置卸载，守护 16 GB Mac 内存健康。
3. **热词纠错必走双保险**：实测即使传了 `--context "Qwen, 本地模型, DoraVoice"`，0.6B 模型仍把 `Qwen` 写成了 `千问`，证实 **`dv-core` 上下文门控 `memory.md`（`require_ctx` + `abstain_if`）不可或缺**。
4. **Windows 跨平台后端**：保留 `EngineSupervisor` 同一二进制帧协议，Phase 4 Windows 端直接挂载 `sherpa-onnx` Rust（`qwen3-asr-0.6B-int8`）。
5. **CLI 体积与冷启实证**：`apps/cli` Release 单二进制仅 **`467 KB`**，冷启动中位 **`6.23 ms`**（远优于旧 Bun 版的 `27.2 ms`），整个 `target/` 目录仅 **`359 MB`**。

---

## 3. 工程纪律补充（由本次探针实证）
- `NSPasteboard` 延迟渲染 `provideDataForType:` 必须在 AppKit **主线程 RunLoop** 服务（避免后台线程同步回调风险）。
- `speech-swift` 缓存目录**不接受符号链接**（会报 `ENOTDIR`），本地预置或迁移模型时必须用真实目录或硬链接。
- `speech-swift` 使用 `-m "0.6B"` 默认会尝试拉取 `aufklarer/` 仓库，正式集成必须显式传入本地就绪的完整模型 ID/目录配置，禁止静默联网下载。
