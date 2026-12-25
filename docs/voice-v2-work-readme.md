# 口喷 · Voice Inbox（最小流式版）

手机说一句话，1–3 秒后字出现在手机屏幕上。录音和文字存在本机，不出 Mac。

## 打开方式

- 手机（需连 Tailscale）：https://happymacbook-pro.tail7ee21b.ts.net:8899
- Mac 本机（绕开 Shadowrocket 假 IP 解析问题）：http://127.0.0.1:8899
- 点「开始录音」，说完点「停止」。录的时候别锁屏。

## 状态：已切 HTTPS（2026-12-10）

Tailscale HTTPS 证书已装好（cert.pem / key.pem，Let's Encrypt，有效期至 2027-03-10）。
iPhone Safari 打开上面那个 https 地址就能用麦克风。

## 文件存在哪

每次录音存在 `~/VoiceInbox/日期/时间/`，三个文件：

- `audio.opus` 原始录音
- `raw.txt` 转写原文（带时间戳）
- `meta.json` 时长、字数、模型

## 提速（2026-12-10）

- 模型已是最快的选择：实测同一段 13 秒录音，large-v3-turbo 转写 5.01 秒，small 反而 6.89 秒还输出繁体，所以不换模型。
- 慢的真正原因是模型闲置后被换出内存：闲置 40 分钟后首句转写 16.48 秒，热的时候只要 1.54 秒。服务现在每 3 分钟空闲时轻触一次模型（keep-warm），录音中会跳过，不打扰正在转写的句子。
- launchd 加了 `ProcessType: Interactive`，让服务在 CPU 抢占时优先拿到算力。

## 服务管理

- 开机自启：`~/Library/LaunchAgents/com.thompson.voice-inbox.plist`（launchd，崩溃自动重启）
- 日志：`/Users/happy/voice-inbox/server.log`
- 手动重启：`launchctl unload ~/Library/LaunchAgents/com.thompson.voice-inbox.plist && launchctl load ~/Library/LaunchAgents/com.thompson.voice-inbox.plist`
- 模型：`models/whisper-large-v3-turbo`（mlx-whisper，本地跑，1.6GB）
- 环境：`/Users/happy/voice-inbox/.venv`（uv 建的 Python 3.12）

## 还没做的

AI 整理、原文/AI 稿对照、看板、学习→产品→自媒体接力——核心闭环跑通之后再加。
