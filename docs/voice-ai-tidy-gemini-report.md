# 口喷 AI 整理 v2：Gemini 接入汇报

记录：2026-12-11 23:05。Thompson 22:52 点头试接 Gemini 3 Flash Preview，
要求“数据也保留到本地”。接线、开关、本地落盘、错误提示已全部做好，
mock 自测 18/18 通过，线上服务已部署并验证本地链完好。
**真机实测（调真 Google）还没做——没有 key，做不了。**
只差 Thompson 自己建一个 Gemini API key，见末尾“还差的一步”。

## 结论

- 菜单栏 + 看板都能切模型：默认本地 Qwen2.5-7B（Ollama，不出 Mac）；
  切到 Gemini 3 Flash Preview 后，转写与整理都走 Gemini，音频/文本发给
  Google 处理，结果存回 Mac `~/VoiceInbox/`（audio.opus / raw.txt /
  processed.md / meta.json / corpus 当日语料，一个不少）。
- 无 key 时切不过去：服务端返回 400 + 明确提示，菜单栏弹通知告诉他
  key 存哪；不会静默回落本地，也不会出一份假装是 Gemini 的稿。
- 本地 Qwen 主链路没动：部署后真机重整理 193050，引擎仍是
  ollama/qwen2.5:7b，18.6s，0 告警；今日 8 条 / 1022 字、累计 15 条 /
  1322 字、语料 8 条，改前改后一致。
- 代码与 VM 副本 md5 一致，三服务都在跑。

## 接了什么（模型名与接口，均已核官方文档）

- 模型：`gemini-3-flash-preview`（Google Gemini Developer API，Public preview；
  对标图里小晚用的就是这个名字）。
- 接口：`POST https://generativelanguage.googleapis.com/v1beta/models/gemini-3-flash-preview:generateContent`，
  key 放 `x-goog-api-key` header。来源：ai.google.dev 官方
  Generate Content 参考（`POST /v1beta/models/{model}:generateContent`）
  与定价页（2026-12-11 14:53 UTC 读到）。
- 转写：整段音频转 16kHz wav 后以 `inlineData {mimeType: audio/wav, data: base64}`
  一次发过去，要 JSON `{"segments":[{"start":0.0,"text":"..."}]}`。
  超约 18MB（约 9 分钟录音）的 wav 会明确报错，不静默失败。
- 整理：同一模型、同一套提示词（prompt.txt + vocab.txt 热加载）与 JSON
  合同（标题/摘要/分点/待办/纠正/去掉），与本地 Ollama 共用解析与
  无编造校验（`validate_corrections`、bigram grounding、alerts）。
- 没用 SDK（不引新依赖）、没用 Interactions API（官方新推的接口，
  generateContent 仍是文档里的稳定 REST 方法；若 Google 日后下掉，
  再切 Interactions API，模型名不变）。

## 开关位置

| 位置 | 样子 |
|---|---|
| 菜单栏 | 新增两项“模型：本地 Qwen2.5-7B”“模型：Gemini 3 Flash Preview（未配 key / 云端）”，当前项打勾；顶行后缀标当前模型（`·本地` / `·Gemini`），23:01 日志已见 `🎙 今日8条·1022字·累计1322字 ·本地` |
| 看板 /board | 新增“模型”区：当前模型、两个切换按钮、Gemini key 状态与云端说明 |
| API | `GET /api/model-status`（model / gemini_model / gemini_configured / cloud_note）；`POST /api/settings {"model":"local"\|"gemini"}`；`/health` 也回 model_setting 与 gemini_configured |

## 本地保留如何验证

- 每会话仍落 `~/VoiceInbox/日期/时间/`：audio.opus（原始录音不动）、
  raw.txt（Gemini 模式下是 Gemini 重转的正式原文；whisper 的实时稿
  另存为 raw.local.txt，不删）、processed.md / processed.json、
  meta.json（多记 `transcribe_engine`、`tidy_engine`、`tidy_model`）。
- 语料仍追加进 `corpus/YYYY-MM-DD.md`，重整理去重（部署后重整理
  193050，语料仍是 8 条，页脚 8 条 · 1022 字 · 累计 1322 字）。
- 代码里云端边界有注释标明（`CLOUD`）；日志只记“gemini generateContent
  ok (cloud, 模型名, 耗时)”，不记 key、不记请求体。
- 查过：部署文件里无 `AIza` 字样、无测试 dummy key；本次全程无任何
  云端调用（server.log 里 gemini 出现 0 次——没 key，本来就调不了）。

## 一个必须说清的取舍：录音进行时的实时字仍是本地 whisper

generateContent 是整段发、一次回的非流式接口，这个 preview 模型也不
支持 Live API（Google Cloud 模型页明写 Gemini Live API：Not supported），
所以没有“Gemini 实时逐句出字”这条路。做法是：

- 录音时手机/菜单栏上实时出的字，仍是本地 whisper（仅预览，不当正式稿）；
- 停录后，Gemini 模式会拿整段 audio.opus 去 Gemini 重转一遍，出正式
  raw.txt，再用 Gemini 整理；
- 看板与菜单栏都写明了这一点，不藏着。

如果 Thompson 以后想让实时字也走云端，要换支持 Live API 的模型或
Google Cloud Speech-to-Text，那是另一个活，不在这次里。

## 自查（mock 18/18 + 线上 8 项）

Mock 自测 `/Users/happy/voice-inbox/test_gemini.py`（本地 mock 服务冒充
Google，不用真 key；VM 副本在 `workspace/user/voice-v2-work/test_gemini.py`），
2026-12-11 23:00 跑过，18/18 通过：

1. 无 key 时 `gemini_configured()` 为 False，整理直接报“未配置”，
   不写 processed.md；
2. 有测试 key 时 Gemini 转写替换 raw.txt，whisper 原文留作 raw.local.txt，
   meta 写 `transcribe_engine: gemini/gemini-3-flash-preview`；
3. 整理 JSON 第一次故意返回非 JSON，客户端重试一次后成功；
4. 纠正校验生效：假纠正丢弃、真纠正保留；
5. 完整 `tidy_session_sync`：processed.md/json 落盘、引擎
   `gemini/gemini-3-flash-preview`、alerts 为空、processed.md 头含引擎名；
6. mock 收到 key header、body 里无 key、落盘文件里无测试 key。

线上真机验证（23:01–23:03，三服务重启后）：

- `/health`：model_setting local、gemini_configured false；
- `POST /api/settings {"model":"gemini"}`：400 + “key 未配置”提示；
- `POST {"model":"bogus"}`：400；
- `POST {"model":"local"}`：成功，settings.json 写进 `"model": "local"`；
- 本地重整理 2026-12-11/193050：引擎 ollama/qwen2.5:7b、18.6s、0 告警；
- 看板含模型切换区与 key 状态；菜单栏顶行后缀 `·本地` 已生效；
- Mac 到 `generativelanguage.googleapis.com` 已探通（系统代理与直连两条
  路都返回 400 “API key not valid”，说明端点与网络没问题，只差有效 key）。

## Mock 发现并修掉的一个真问题（本地链也受益）

纠正校验的“反向自动换向”在 Gemini 模式下会把对的纠正换错：
Gemini 重转后的原文里已没有 “口碗”，于是正确的“口碗→口喷”也被判成
反向，换成错误的“口喷→口碗”。修法：换向前先查词库——纠正后的词若在
词库里（“口喷”在 vocab.txt 里）、原文词不在，就不换向。Mock 改后
18/18 通过；本地 Ollama 路径共用同一校验，也已验证不受影响
（193050 重整理 0 告警）。

## 费用与隐私（按官方价，不编）

- 来源：Google Gemini Developer API 定价页（ai.google.dev/gemini-api/docs/pricing），
  2026-12-11 读到；价格会变，以该页为准。
- `gemini-3-flash-preview`，标准付费档（每 1M tokens，美元）：
  输入 $0.50（文字/图片/视频），**音频输入 $1.00**；
  输出 $3.00（含思考 tokens）；缓存 $0.05（音频 $0.10）。
  Batch/Flex 档是输入 $0.25（音频 $0.50）、输出 $1.50。
  免费档：输入输出免费，但有额度限制，且内容会被 Google 用来改进产品；
  付费档内容不被用来改进产品。
- 账单多少取决于录音时长（音频 tokens）+ 文本量，无法事先给精确数；
  实际花销去 Google AI Studio / Cloud 账单里看。本次没产生任何费用
  （没 key，一次也没调过）。
- 隐私变化（Thompson 点头试接的前提）：本地模式音频/文本不出 Mac；
  **Gemini 模式下，每次整理的当次音频与文本都会发给 Google 云端处理**，
  处理完结果存回 Mac 本地，原始录音与语料始终留在 Mac，不删。
  免费档与付费档在“内容是否被用来改进产品”上有区别（见上），用哪个
  档取决于他的 key 与账单设置。

## 还差的一步真测（需 Thompson 自己做）

1. 去 Google AI Studio（aistudio.google.com）建一个 Gemini API key。
2. 把 key 单独写一行，存进 Mac 上 `~/VoiceInbox/.gemini_key`（chmod 600；
   配法已写进 `~/VoiceInbox/.gemini_key.README`，不要贴到聊天里）。
3. 菜单栏点“模型：Gemini 3 Flash Preview”切换（或看板里点），再新录
   一段 ≥30 秒的口喷，停录后看：raw.txt 是否为 Gemini 转写、
   processed.md 引擎是否为 `gemini/gemini-3-flash-preview`、耗时多少。
4. 真测时把那次的耗时与费用（AI Studio 用量页）告诉 Muse，再决定
   Gemini 留不留作常用，还是只当对照。

## 交付物

- Mac：`/Users/happy/voice-inbox/server.py`、`menubar.py`（均已部署重启）、
  `test_gemini.py`（mock 自测）；`~/VoiceInbox/.gemini_key.README`（配 key 说明）。
- VM 副本：`workspace/user/voice-v2-work/server.py`、`menubar.py`、
  `test_gemini.py`（与 Mac md5 一致：server `1c282ab3d062e0b5fff8512bc3709595`，
  menubar `090c75dfd360a47288d10f47b33fe782`，test `a3a3c92c91973e7ff22cbfad8d8d9e43`）。
- 已知遗留（不阻塞）：菜单栏截图仍拿不到（显示器休眠，SSH 截不到，
  与 v2 同款限制）；超约 9 分钟的单段录音在 Gemini 模式下会明确报错，
  需拆短或切回本地；Mouse4 与麦克风授权仍等 Thompson 在 Mac 前点
  （v2 遗留的两件事，未变）。
