# iPhone 锁屏录音逃生通道：Apple 快捷指令直投配置指南

当 iPhone 处于锁屏状态或需要盲操速记时，浏览器 PWA（Safari / Chrome）会被 iOS 系统快速挂起麦克风。通过 **Apple 快捷指令（Shortcuts）+ Action Button / 锁屏小组件 + Tailscale 私有 HTTPS**，可以在锁屏状态下直接录制 `.m4a` 音频并携带原始录制时间戳直投 Mac 本地的 `DoraVoice` 网关（`POST /api/v1/ingest`），实现零摩擦采集与时间轴无损对齐。

---

## 1. 前置准备

1. **确认 Mac 端 DoraVoice 服务与 Tailscale Serve 在线**：
   - 在 Mac 终端检查本地服务与 Tailscale 映射（默认 `:8443` 反代到 `127.0.0.1:47820`）：
     ```bash
     curl -s http://127.0.0.1:47820/healthz
     tailscale serve status
     ```
   - 记录你的 Tailscale HTTPS 域名（形如 `https://<tailnet-host>.ts.net:8443`），对应的入库端点为：
     ```text
     https://<tailnet>:8443/api/v1/ingest
     ```
   - 确保 iPhone 与 Mac 登录同一个 Tailscale 账号并已开启 Tailscale VPN。

2. **获取 Bearer Token（Gateway Token）**：
   - 在 Mac 终端从系统 Keychain 读取 DoraVoice 网关鉴权 Token（切勿将 Token 提交到 Git 或公开笔记）：
     ```bash
     security find-generic-password -s doravoice -a gateway_token -w
     ```
   - 也可在已配对的 Mac Web 控制台设置页查看或复制当前 Token。

---

## 2. 创建 Apple 快捷指令（精确动作编排）

打开 iPhone「快捷指令」App，点击右上角 **`+`** 新建快捷指令，命名为 **`DoraVoice 速记`**，按顺序添加以下 3 个核心动作：

### 动作 1：`当前日期`（锁定真实开始时间 `t_start`）
1. 搜索并添加动作 **`日期`**（或 **`当前日期`**）。
2. （可选但推荐）添加 **`格式化日期`**：
   - 日期格式选 **`ISO 8601`**（包含时区偏移与时间，如 `2026-12-28T12:30:00+08:00`；若使用自定义格式可填 `yyyy-MM-dd'T'HH:mm:ss.SSSXXX`）。
   - 这一步必须在「录制音频」**之前**执行，服务端会把该值归一化为 UTC ISO-8601 作为 `t_start`，确保即使在电梯/弱网延迟上传时，依然能与同一时刻的 Mac 截图（`DoraZoom`）精确对齐。

### 动作 2：`录制音频`（锁屏原声采集）
1. 搜索并添加动作 **`录制音频`**。
2. 展开选项：
   - **音频质量**：`正常` 或 `极高`（iOS 默认输出 `.m4a` AAC 格式，Mac 服务端会自动按原采样率分档转码为高保真 `.opus` 归档，并保留 16 kHz PCM 送入 ASR）。
   - **开始录制**：`立即`。
   - **完成录制**：`轻点时`（按下停止按钮或锁屏交互即可结束并自动进入下一步上传）。

### 动作 3：`获取 URL 内容`（`POST` 直投 `/api/v1/ingest`）
1. 搜索并添加动作 **`获取 URL 内容`**。
2. **URL** 填写：
   ```text
   https://<tailnet>:8443/api/v1/ingest
   ```
3. 展开更多选项，配置如下：
   - **方法（Method）**：`POST`
   - **标头（Headers）**：
     | Header 名称 | 值 | 说明 |
     | :--- | :--- | :--- |
     | `Authorization` | `Bearer <你的 Gateway Token>` | 必须严格以 `Bearer ` 开头 |
     | `X-Recorded-At` | `<动作 1 格式化后的日期>` | 原始录制开始时间戳 |
     | `X-Device-Kind` | `external_ingest` | 标记为外部快捷指令直投设备 |
     | `X-Device-Model` | `iPhone Shortcut` | 设备型号标识 |
     | `Idempotency-Key` | `shortcut-<动作 1 日期>-<随机文本>` | 幂等键，防止弱网重试导致重复入库 |
     | `X-Audio-Format` | `m4a` | 可选；省略时服务端亦可通过文件扩展名或 `ftyp` 魔数自动识别 |

   > 提示：可以在动作 2 后加一个 **`文本`** 或 **`生成随机字符`** 拼接出唯一的 `Idempotency-Key`（例如直接用格式化后的精确到毫秒的时间戳 + 快捷指令名称）。

   - **请求体（Request Body）**：选择 **`表单（Form）`**（即 `multipart/form-data`）：
     - 添加字段：键名为 **`audio`**，类型选 **`文件（File）`**，值选择动作 2 产出的 **`已录制的音频`**。
     - （可选）再添加文本字段 `scene`，值填 `{"state":"remote_mobile"}`。

   *(备选方案：若选择 `请求体 = 文件（File）` 直接发送二进制流，请在 Header 额外增加 `Content-Type: audio/mp4` 或保留 `X-Audio-Format: m4a`。)*

4. （可选反馈）在最后添加 **`显示通知`** 或 **`获取词典值`**（读取返回 JSON 中的 `utterance.clean_text`），在锁屏界面即可看到识别结果。

---

## 3. 绑定 Action Button 与锁屏入口

### 方案 A：iPhone 操作按钮（Action Button，推荐）
1. 打开 iPhone **「设置」→「操作按钮」**。
2. 左右滑动切换至 **「快捷指令」**。
3. 点击下方选择器，选中刚刚创建的 **`DoraVoice 速记`**。
4. 之后无论屏幕是否点亮或锁定，长按侧边操作按钮即可立即开始录音，点按停止后后台自动静默入库。

### 方案 B：锁屏界面 / 控制中心快捷方式（全机型通用）
1. **锁屏底部快捷键（iOS 18+）**：长按锁屏界面 → 点「自定」→「锁定屏幕」→ 替换左下角或右下角按钮为「快捷指令」→ 选择 **`DoraVoice 速记`**。
2. **锁屏小组件**：在锁屏小组件区域添加「快捷指令」小组件并绑定 **`DoraVoice 速记`**。
3. **控制中心**：在控制中心添加该快捷指令控件，方便亮屏下拉即录。

---

## 4. 服务端行为与落盘说明

1. **零第三方依赖原生解码**：Mac 服务端接收到 `.m4a` / `.mp4` 后，自动调用系统原生 `/usr/bin/afconvert` 先按原始采样率解码并检测真实采样率：
   - 原采样率 `>= 32 kHz` → 按 `48 kHz / 48 kbps / audio` 模式编码为全频带 `.opus` 归档；
   - `>= 20 kHz` → `24 kHz / 32 kbps / audio`；
   - `< 20 kHz` → `16 kHz / 24 kbps / voip`（绝不盲目上采样）。
   - 同时派生 `16 kHz` 单声道 PCM16 送入本地 ASR 与清洗引擎，并在 `audio.capture_profile` 如实记录归档参数。
2. **时间戳校验**：`X-Recorded-At` 与 `X-Recorded-End` 会经过服务端校验并归一化为 UTC ISO-8601；若传入非法时间格式将返回 `400 {"ok":false,"error":"invalid_timestamp"}`。
3. **格式与错误码**：非 macOS 平台请求 `.m4a`/`.mp4` 解码返回 `415`；损坏或空音频负载返回 `400`。

---

## 5. 命令行验证与时间轴对齐测试

1. **使用 Mac 本地测试样本验证入库链路**（不污染生产快捷指令）：
   ```bash
   # 生成 1 秒测试 .m4a 文件（需先有一个测试 WAV，或直接用真实语音备忘录 .m4a）
   TOKEN=$(security find-generic-password -s doravoice -a gateway_token -w)
   NOW_ISO=$(date -u +"%Y-%m-%dT%H:%M:%SZ")

   curl -sS -X POST "https://<tailnet>:8443/api/v1/ingest" \
     -H "Authorization: Bearer ${TOKEN}" \
     -H "X-Recorded-At: ${NOW_ISO}" \
     -H "X-Device-Kind: external_ingest" \
     -H "X-Device-Model: iPhone Shortcut" \
     -H "Idempotency-Key: test-${NOW_ISO}" \
     -F "audio=@/path/to/sample.m4a"
   ```
   预期返回 HTTP `201`，包含 `"ok": true`、`"deduplicated": false` 及完整 `utterance` 对象（含 `t_start`、`audio.capture_profile`）。

2. **在 CLI 检查入库结果与跨模态时间轴**：
   ```bash
   # 查看最新一条录音（含 verbatim_raw 与 clean_text）
   doravoice latest --count 1 --verbatim

   # 联查语音与 DoraZoom 截图共享时间轴（~/.personal-context/events.jsonl）
   doravoice timeline --since 1h --with-visual
   ```

3. **iPhone 浏览器回放验证**：
   打开 Web UI 历史记录卡片或直接请求 `GET /api/v1/audio/<utterance_id>?format=wav`（携带 Bearer Token），确认可在 iOS Safari / Chrome 中流畅播放归档原声。
