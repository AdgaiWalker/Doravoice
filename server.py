#!/usr/bin/env python3
"""Voice Inbox v2 — streaming capture + local AI tidy + menu-bar hub.

v2 = v1 recorder (aiohttp + mlx-whisper large-v3-turbo + Silero VAD) plus:
  - local tidy via Ollama qwen2.5:7b (audio/text never leaves the Mac),
  - optional Gemini tidy/transcribe via gemini-3-flash-preview (Thompson
    approved the trial 2026-12-11 22:52; model switch in settings/menu bar,
    default stays local; Gemini mode sends that session's audio/text to
    Google Cloud and stores the result back under ~/VoiceInbox/),
  - raw/processed side-by-side board with sentence diff + fabrication alerts,
  - daily corpus ~/VoiceInbox/corpus/YYYY-MM-DD.md,
  - vocab.txt / prompt.txt hot-reload, polish toggle, record-only mode,
  - re-tidy (keeps processed.prev.md), high-precision re-transcribe,
  - draft state (undrafted/polished) on every processed稿.
All data lives under ~/VoiceInbox/. One process, same API the menu bar uses.
"""
import asyncio
import html
import json
import os
import re
import subprocess
import sys
import time
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
from pathlib import Path

import numpy as np

HOME = Path.home()
BASE_DIR = HOME / "VoiceInbox"
CORPUS_DIR = BASE_DIR / "corpus"
FFMPEG = None  # resolved at startup via imageio-ffmpeg
MODEL = os.environ.get("VI_MODEL", "mlx-community/whisper-large-v3-turbo")
HOST = os.environ.get("VI_HOST", "100.80.15.5")
PORT = int(os.environ.get("VI_PORT", "8899"))
SR = 16000
OLLAMA_URL = os.environ.get("VI_OLLAMA", "http://127.0.0.1:11434")
OLLAMA_MODEL = os.environ.get("VI_LLM", "qwen2.5:7b")
OLLAMA_TIMEOUT = int(os.environ.get("VI_LLM_TIMEOUT", "240"))
# Gemini (Google AI Studio / Gemini Developer API, REST generateContent).
# Model id + endpoint verified against ai.google.dev 2026-12-11:
# POST {GEMINI_BASE_URL}/v1beta/models/gemini-3-flash-preview:generateContent
# with x-goog-api-key header. Pricing (official, standard paid tier):
# input $0.50/1M tokens text, $1.00/1M audio; output $3.00/1M (incl.
# thinking tokens); free tier is free of charge but content may be used to
# improve Google's products, paid tier is not. See voice-ai-tidy-gemini-report.md.
GEMINI_MODEL = os.environ.get("VI_GEMINI_MODEL", "gemini-3-flash-preview")
GEMINI_BASE_URL = os.environ.get(
    "VI_GEMINI_BASE_URL", "https://generativelanguage.googleapis.com")
GEMINI_TIMEOUT = int(os.environ.get("VI_GEMINI_TIMEOUT", "120"))
# Key sources (in order): $GEMINI_API_KEY, then ~/VoiceInbox/.gemini_key
# (one line, chmod 600), then ~/.config/gemini_api_key. The key is NEVER
# logged, never returned by any API, and never written into code or git.
GEMINI_KEY_FILE = BASE_DIR / ".gemini_key"
GEMINI_KEY_FILE_ALT = HOME / ".config" / "gemini_api_key"
# macOS system proxy (Shadowrocket, 127.0.0.1:1082) makes urllib route even
# localhost through the proxy, which drops the connection. All our HTTP
# calls are localhost-only, so always bypass the proxy.
_NO_PROXY = urllib.request.build_opener(urllib.request.ProxyHandler({}))

SETTINGS_PATH = BASE_DIR / "settings.json"
VOCAB_PATH = BASE_DIR / "vocab.txt"
PROMPT_PATH = BASE_DIR / "prompt.txt"
DEFAULT_SETTINGS = {
    "polish": True,            # True: v1 四步整理；False: 只去口头禅+纠错字
    "record_only": False,      # True: 只录音存原文，停录不出 AI 稿
    "strip_trailing_punct": True,  # 去句末 ，。保留 ? !
    "sound": True,             # 交互提示音开关（菜单栏端播放）
    "hotkey": "Mouse4",        # 全局热键，默认 Mouse4
    "model": "local",          # local: 本地 Qwen2.5-7B；gemini: Gemini 3 Flash Preview（云端）
}
FILLERS = ["呃", "嗯", "啊", "哦", "呢", "那个", "就是", "然后", "这个",
           "那个啥", "对吧", "是吧", "嗯嗯", "呃呃", "啊那个", "你知道",
           "怎么说呢", "怎么说", "反正", "其实", "就是说"]

DEFAULT_PROMPT = """你是语音口喷的整理助手。只整理，不编造。
输入是语音转写的原文，可能含口头禅、重复句和识别错字。
任务：
1. 去掉口头禅（呃、嗯、那个、就是、然后等）和重复句；
2. 纠正明显的同音/识别错字，记录在 corrections 里，格式为“原文句→纠正后”
   的字符串（不要用嵌套对象）；
3. 按内容分点，提炼摘要（不超过 3 行）与待办（有则列，无则为空数组）；
   分点须覆盖原文的全部实质内容，不要只挑一部分：数字、人名、时间、约会、
   截止时间都要进要点或待办；
4. removed 里只写被去掉的短语/短句（每条不超过 20 字），不要把整段原文贴进去；
   忽略原文末尾无意义的重复音（如连续的“对了”）；
5. 红线：要点与待办的每一条都必须能在原文中找到依据；数字、人名、时间照原文抄，绝不改写、不猜测、不发挥。
只输出 JSON，不要输出任何其他文字：
{"title":"不超过20字","summary":"...","points":["..."],"todos":["..."],"corrections":["原文句→纠正后"],"removed":["被去掉的短语"]}
"""

DEFAULT_VOCAB = """# 专属词库（每行一个词；整理时会优先按这些词纠正同音错字）
# 例：Muse
# 例：Tailscale
"""

# ---------------------------------------------------------------- settings
def load_settings():
    try:
        s = json.loads(SETTINGS_PATH.read_text(encoding="utf-8"))
        out = dict(DEFAULT_SETTINGS)
        out.update({k: v for k, v in s.items() if k in DEFAULT_SETTINGS})
        return out
    except Exception:
        return dict(DEFAULT_SETTINGS)


def save_settings(patch):
    s = load_settings()
    for k, v in patch.items():
        if k in DEFAULT_SETTINGS:
            s[k] = v
    SETTINGS_PATH.parent.mkdir(parents=True, exist_ok=True)
    SETTINGS_PATH.write_text(json.dumps(s, ensure_ascii=False, indent=2),
                             encoding="utf-8")
    return s


def ensure_vocab_prompt():
    CORPUS_DIR.mkdir(parents=True, exist_ok=True)
    if not PROMPT_PATH.exists():
        PROMPT_PATH.write_text(DEFAULT_PROMPT, encoding="utf-8")
    if not VOCAB_PATH.exists():
        VOCAB_PATH.write_text(DEFAULT_VOCAB, encoding="utf-8")


def load_vocab():
    try:
        words = []
        for line in VOCAB_PATH.read_text(encoding="utf-8").splitlines():
            line = line.strip()
            if line and not line.startswith("#"):
                words.append(line)
        return words
    except Exception:
        return []


def load_prompt():
    try:
        return PROMPT_PATH.read_text(encoding="utf-8")
    except Exception:
        return DEFAULT_PROMPT


# ---------------------------------------------------------------- Gemini (cloud)
# CLOUD BOUNDARY: everything in this section sends data to Google when called.
# It is only reached when settings["model"] == "gemini" AND a key is
# configured. Local mode never calls anything here. Audio/text stay on the
# Mac in every other path. The key itself is never logged.
def gemini_key():
    """Return the Gemini API key, or '' if none is configured."""
    k = (os.environ.get("GEMINI_API_KEY") or "").strip()
    if k:
        return k
    for p in (GEMINI_KEY_FILE, GEMINI_KEY_FILE_ALT):
        try:
            if p.exists():
                lines = p.read_text(encoding="utf-8").strip().splitlines()
                k = lines[0].strip() if lines else ""
        except Exception:
            k = ""
        if k:
            return k
    return ""


def gemini_configured():
    """True if a Gemini key is available. Returns a bool only — never the key."""
    return bool(gemini_key())


def gemini_status():
    return {"model": load_settings().get("model", "local"),
            "gemini_model": GEMINI_MODEL,
            "gemini_configured": gemini_configured(),
            "local_llm": OLLAMA_MODEL,
            "cloud_note": ("Gemini 模式下，当次音频/文本会发给 Google 云端处理，"
                           "结果存回 Mac 本地；本地模式不出 Mac。")}


def _gemini_opener(url):
    # Localhost (mock test server) must bypass the macOS system proxy — the
    # same localhost-through-proxy pitfall as the Ollama calls. Real Google
    # traffic uses the default opener so the system proxy (Shadowrocket)
    # applies; probed 2026-12-11, both routes reach generativelanguage.
    if "127.0.0.1" in url or "localhost" in url:
        return urllib.request.build_opener(urllib.request.ProxyHandler({}))
    return urllib.request.build_opener()


def gemini_generate_content(parts, system_text=None, temperature=0.2,
                            max_tokens=4096):
    """One generateContent call. CLOUD: `parts` (audio/text) are sent to
    Google (generativelanguage.googleapis.com). Only call from the Gemini
    path, with a key configured. Returns the model's text reply."""
    key = gemini_key()
    if not key:
        raise RuntimeError(
            "Gemini API key 未配置：把 key 单独写一行存进 ~/VoiceInbox/.gemini_key"
            "（chmod 600），或设环境变量 GEMINI_API_KEY，然后再切到 Gemini。")
    url = f"{GEMINI_BASE_URL}/v1beta/models/{GEMINI_MODEL}:generateContent"
    body_dict = {"contents": [{"role": "user", "parts": parts}],
                 "generationConfig": {"temperature": temperature,
                                      "maxOutputTokens": max_tokens}}
    if system_text:
        body_dict["systemInstruction"] = {"parts": [{"text": system_text}]}
    body = json.dumps(body_dict).encode("utf-8")
    req = urllib.request.Request(
        url, data=body, method="POST",
        headers={"Content-Type": "application/json", "x-goog-api-key": key})
    t0 = time.time()
    try:
        with _gemini_opener(url).open(req, timeout=GEMINI_TIMEOUT) as r:
            resp = json.loads(r.read().decode("utf-8"))
    except urllib.error.HTTPError as e:
        detail = e.read().decode("utf-8", "ignore")[:300]
        log(f"gemini generateContent HTTP {e.code} (cloud):", detail)
        raise RuntimeError(f"Gemini 调用失败 HTTP {e.code}：{detail[:160]}")
    secs = time.time() - t0
    log(f"gemini generateContent ok (cloud, {GEMINI_MODEL}, {secs:.1f}s)")
    try:
        return resp["candidates"][0]["content"]["parts"][0]["text"]
    except Exception:
        raise RuntimeError("Gemini 返回无文本："
                           + json.dumps(resp, ensure_ascii=False)[:300])


def _extract_json_object(text):
    """Pull the first {...} object out of a model reply (fences tolerated)."""
    start, end = text.find("{"), text.rfind("}")
    if start < 0 or end < 0:
        raise ValueError("model output has no JSON object: " + text[:200])
    return json.loads(text[start:end + 1])


def _normalize_tidy_data(data, raw, vocab=()):
    """Shared tidy-JSON post-processing for the Ollama and Gemini paths:
    field defaults, flat corrections list, junk-correction filtering.
    `vocab` (the user's word list) arbitrates the reversed-correction swap:
    if the fixed side is a vocab word and the orig side is not, the
    correction is already the right way round — do not swap it."""
    for k in ("title", "summary"):
        data.setdefault(k, "")
    for k in ("points", "todos", "corrections", "removed"):
        v = data.get(k) or []
        data[k] = [x for x in v if isinstance(x, (str, dict))]
    data["points"] = [str(x) for x in data["points"]]
    data["todos"] = [str(x) for x in data["todos"]]
    data["removed"] = [str(x) for x in data["removed"]]
    # corrections: flat strings "原文句→纠正后" (nested objects made small
    # models emit broken escapes); parse them into {orig, fixed} dicts.
    corrs = []
    for c in data["corrections"]:
        if isinstance(c, dict) and c.get("orig") and c.get("fixed"):
            corrs.append({"orig": str(c["orig"]), "fixed": str(c["fixed"])})
        elif isinstance(c, str):
            for sep in ("→", "->", "=>", "："):
                if sep in c:
                    a, b = c.split(sep, 1)
                    if a.strip() and b.strip():
                        corrs.append({"orig": a.strip(), "fixed": b.strip()})
                    break
    data["corrections"] = validate_corrections(corrs, raw, vocab)
    return data


def gemini_tidy(raw, settings):
    """Tidy via Gemini cloud. CLOUD: the transcript text is sent to Google.
    Same prompt + vocab + JSON contract as the local Ollama tidy."""
    system = load_prompt()
    vocab = load_vocab()
    if vocab:
        system += ("\n专属词库（这些词必须按此写法使用；原文若出现它们的同音错字，"
                   "按词库纠正并记入 corrections）：\n" + "\n".join(
                       "- " + w for w in vocab))
    raw = sanitize_for_llm(raw)
    last_err = None
    for attempt, temp in enumerate((0.2, 0.1)):
        try:
            text = gemini_generate_content(
                [{"text": "原文如下（语音转写，可能含口头禅、重复与识别错字）：\n" + raw}],
                system_text=system, temperature=temp)
            return _normalize_tidy_data(_extract_json_object(text), raw, vocab)
        except Exception as e:
            last_err = e
            log(f"gemini tidy attempt {attempt + 1} failed:", e)
    raise last_err


def gemini_transcribe_sync(session_dir):
    """Full-audio transcribe via Gemini cloud (non-streaming generateContent).
    CLOUD: the session audio file is sent to Google. Replaces raw.txt with
    Gemini's transcript; the local-whisper provisional raw is kept as
    raw.local.txt. Returns the new raw text.

    NOTE: live streaming segments during recording still come from local
    whisper (display only) in both modes — generateContent is whole-file,
    non-streaming, and the Live API is not supported for this preview model,
    so there is no Gemini live path. The stored raw.txt is authoritative.
    Long recordings: the wav sent inline must stay under ~18MB (~9 min at
    16kHz mono); longer sessions raise a clear error instead of failing
    silently."""
    session_dir = Path(session_dir)
    meta = json.loads((session_dir / "meta.json").read_text(encoding="utf-8"))
    audio = session_dir / meta.get("audio", "audio.opus")
    wav = session_dir / "_gemini_transcribe.wav"
    subprocess.run([FFMPEG, "-y", "-v", "error", "-i", str(audio),
                    "-ar", "16000", "-ac", "1", str(wav)],
                   check=True, timeout=120)
    try:
        size = wav.stat().st_size
        if size > 18 * 1024 * 1024:
            raise RuntimeError(
                f"录音转 wav 后 {size / 1024 / 1024:.1f}MB，超 Gemini 单次 inline 上限"
                "（约 18MB）：请把这段录音拆短再用 Gemini，或切回本地模式重转。")
        import base64
        data_b64 = base64.b64encode(wav.read_bytes()).decode("ascii")
        text = gemini_generate_content(
            [{"text": ("请把这段中文语音逐字转写成文字，保留口头禅和重复句，"
                       "不要整理、不要改写、不要加任何解释。"
                       "只输出 JSON：{\"segments\":[{\"start\":0.0,\"text\":\"...\"}]}，"
                       "start 是每句开始的秒数。")},
             {"inlineData": {"mimeType": "audio/wav", "data": data_b64}}],
            temperature=0.0, max_tokens=8192)
    finally:
        wav.unlink(missing_ok=True)
    try:
        data = _extract_json_object(text)
        segs = data.get("segments") or []
    except Exception:
        segs = []
    lines = []
    for seg in segs:
        try:
            t = float(seg.get("start", 0.0) or 0.0)
        except Exception:
            t = 0.0
        txt = (seg.get("text") or "").strip()
        if txt:
            lines.append(f"[{t:7.1f}s] {txt}")
    if not lines:
        # Model ignored the JSON shape: treat the whole reply as transcript.
        plain = re.sub(r"```json|```", "", text).strip()
        if plain and "{" not in plain:
            lines = [f"[{0.0:7.1f}s] {plain}"]
    if not lines:
        raise RuntimeError("Gemini 转写返回为空")
    raw_p = session_dir / "raw.txt"
    if raw_p.exists():
        (session_dir / "raw.local.txt").write_bytes(raw_p.read_bytes())
    raw_p.write_text("\n".join(lines) + "\n", encoding="utf-8")
    chars = sum(len(re.sub(r"^\[\s*[\d.]+s\]\s*", "", l)) for l in lines)
    meta["chars"] = chars
    meta["segments"] = len(lines)
    meta["transcribe_engine"] = f"gemini/{GEMINI_MODEL}"
    meta["transcribed_at"] = datetime.now().isoformat()
    (session_dir / "meta.json").write_text(
        json.dumps(meta, ensure_ascii=False, indent=2), encoding="utf-8")
    log(f"gemini transcribe done (cloud): {session_dir.parent.name}/"
        f"{session_dir.name} {len(lines)} segs {chars} chars")
    return read_raw_clean(session_dir)


def log(*a):
    print(f"[{datetime.now().strftime('%H:%M:%S')}]", *a, flush=True)


CSS = """
* { box-sizing: border-box; }
body { margin: 0; font-family: -apple-system, "PingFang SC", sans-serif;
       background: #111; color: #eee; padding: 20px; }
a { color: #7aa5ff; }
h1 { font-size: 20px; margin: 0 0 4px; }
h2 { font-size: 16px; margin: 20px 0 8px; }
h3 { font-size: 15px; margin: 14px 0 6px; }
.sub { color: #999; font-size: 13px; margin-bottom: 16px; }
.chip { display: inline-block; padding: 1px 8px; border-radius: 10px; font-size: 12px; }
.ok { background: #2f9e44; } .run { background: #b7791f; } .bad { background: #c92a2a; }
.mut { background: #444; } .draft { background: #7048e8; }
table { border-collapse: collapse; width: 100%; }
td, th { border-bottom: 1px solid #333; padding: 8px 6px; text-align: left; font-size: 14px; }
.cols { display: flex; gap: 20px; }
.col { flex: 1; min-width: 0; }
.col h2 { margin-top: 0; }
.sent { padding: 6px 8px; margin: 0 0 6px; border-radius: 6px; background: #1c1c1c;
        line-height: 1.7; font-size: 15px; }
.sent.del { color: #777; text-decoration: line-through; background: #181818; }
.sent.corr { background: #3a2f00; border-left: 3px solid #f2c94c; }
.sent.ai { border-left: 3px solid #7aa5ff; }
.sent.alert { background: #4a1111; border-left: 3px solid #ff5555; }
.tag { font-size: 11px; color: #999; margin-left: 6px; }
.tag.ai { color: #7aa5ff; } .tag.alert { color: #ff8080; }
button { padding: 10px 16px; font-size: 15px; border: 0; border-radius: 10px;
         background: #2b6cb0; color: #fff; margin: 4px 6px 4px 0; }
button.warn { background: #8a5a00; }
textarea { width: 100%; min-height: 220px; background: #1c1c1c; color: #eee;
           border: 1px solid #444; border-radius: 8px; padding: 10px; font-size: 14px; }
label { font-size: 14px; }
"""

HTML = r"""<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<meta name="apple-mobile-web-app-capable" content="yes">
<title>口喷</title>
<style>
  * { box-sizing: border-box; }
  body { margin: 0; font-family: -apple-system, "PingFang SC", sans-serif;
         background: #111; color: #eee; padding: 20px; }
  h1 { font-size: 20px; margin: 0 0 4px; }
  .sub { color: #999; font-size: 13px; margin-bottom: 20px; }
  #btn { width: 100%; padding: 26px 0; font-size: 24px; border: 0; border-radius: 16px;
         background: #e5484d; color: #fff; }
  #btn.rec { background: #2f9e44; }
  #stats { display: flex; gap: 24px; margin: 16px 0; font-size: 15px; color: #bbb; }
  #stats b { color: #fff; font-size: 20px; }
  #log { white-space: pre-wrap; line-height: 1.7; font-size: 18px; }
  #log .seg { margin: 0 0 10px; }
  #log .t { color: #888; font-size: 12px; }
  #err { color: #ff8080; margin-top: 12px; white-space: pre-wrap; }
  .hint { color: #777; font-size: 13px; margin-top: 20px; line-height: 1.6; }
  #topbar { display: flex; justify-content: space-between; font-size: 13px; color: #999; margin-bottom: 8px; }
  #topbar a { color: #7aa5ff; }
</style>
</head>
<body>
<div id="topbar"><span id="counts">今日 … 条 · … 字 · 累计 … 字</span><a href="/board">看板 / 对照</a></div>
<h1>口喷</h1>
<div class="sub">手机录 &middot; Mac 转写 &middot; 说完马上出字</div>
<button id="btn">开始录音</button>
<div id="stats"><span>时长 <b id="dur">0:00</b></span><span>字数 <b id="chars">0</b></span><span>状态 <b id="st">就绪</b></span></div>
<div id="log"></div>
<div id="err"></div>
<div class="hint">录的时候别锁屏。停录后录音和文字存在 Mac 的 ~/VoiceInbox/ 当天文件夹里，AI 稿在看板里对照查看。</div>
<script>
const btn = document.getElementById('btn');
const logEl = document.getElementById('log');
const errEl = document.getElementById('err');
const durEl = document.getElementById('dur');
const charsEl = document.getElementById('chars');
const stEl = document.getElementById('st');
const countsEl = document.getElementById('counts');
let ws, rec, stream, timer, startTs, totalChars = 0;

function mime() {
  for (const m of ['audio/webm;codecs=opus', 'audio/webm', 'audio/mp4', '']) {
    if (!m || MediaRecorder.isTypeSupported(m)) return m;
  }
  return '';
}
function fmt(s) { return Math.floor(s/60) + ':' + String(Math.floor(s%60)).padStart(2,'0'); }
async function refreshStats() {
  try {
    const r = await fetch('/api/stats'); const s = await r.json();
    countsEl.textContent = '今日 ' + s.today.count + ' 条 · ' + s.today.chars + ' 字 · 累计 ' + s.total.chars + ' 字';
  } catch (e) {}
}
refreshStats();

btn.onclick = async () => {
  if (rec && rec.state === 'recording') { stopAll(); return; }
  errEl.textContent = '';
  logEl.innerHTML = '';
  totalChars = 0; charsEl.textContent = '0';
  try {
    stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true } });
  } catch (e) {
    errEl.textContent = '拿不到麦克风：' + e.name + '。\n这个页面需要 HTTPS 才能用麦克风，当前是 http。请用 Tailscale HTTPS 地址打开，或在 Mac 本机用 http://127.0.0.1:8899 打开（本机地址例外，可以用麦克风）。';
    return;
  }
  const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
  ws = new WebSocket(proto + '//' + location.host + '/ws');
  ws.binaryType = 'arraybuffer';
  ws.onopen = () => {
    ws.send(JSON.stringify({ type: 'start', mime: mime() }));
    rec = new MediaRecorder(stream, mime() ? { mimeType: mime(), audioBitsPerSecond: 32000 } : undefined);
    rec.ondataavailable = (e) => { if (e.data.size && ws.readyState === 1) e.data.arrayBuffer().then(b => ws.send(b)); };
    rec.onstop = () => { stream.getTracks().forEach(t => t.stop()); };
    rec.start(250);
    startTs = Date.now();
    timer = setInterval(() => { durEl.textContent = fmt((Date.now() - startTs) / 1000); }, 500);
    btn.textContent = '停止'; btn.classList.add('rec'); stEl.textContent = '录音中';
  };
  ws.onmessage = (e) => {
    const m = JSON.parse(e.data);
    if (m.type === 'segment') {
      totalChars += m.text.length; charsEl.textContent = totalChars;
      const d = document.createElement('div');
      d.className = 'seg';
      d.innerHTML = '<span class="t">' + fmt(m.t) + '</span> ' + m.text.replace(/</g, '&lt;');
      logEl.appendChild(d);
      window.scrollTo(0, document.body.scrollHeight);
    } else if (m.type === 'done') {
      stEl.textContent = '已保存 ' + m.chars + ' 字' + (m.tidy === 'queued' ? ' · AI 整理中' : m.tidy === 'skipped-record-only' ? ' · 只录模式，未整理' : '');
      refreshStats();
      setTimeout(refreshStats, 8000);
    } else if (m.type === 'error') {
      errEl.textContent = '出错：' + m.message;
    }
  };
  ws.onclose = () => { if (rec && rec.state === 'recording') stopAll(); };
};
function stopAll() {
  clearInterval(timer);
  if (rec && rec.state === 'recording') rec.stop();
  if (ws && ws.readyState === 1) ws.send(JSON.stringify({ type: 'stop' }));
  btn.textContent = '开始录音'; btn.classList.remove('rec'); stEl.textContent = '保存中…';
}
</script>
</body>
</html>
"""

# ---------------------------------------------------------------- tidy core
_tidy_executor = ThreadPoolExecutor(max_workers=1)
TIDY_RUNNING = set()  # "YYYY-MM-DD/HHMMSS" currently being tidied
_stats_cache = {"ts": 0, "data": None}


def split_sentences(text):
    parts = re.split(r"(?<=[。！？；!?…])\s*|\n+", text)
    return [p.strip() for p in parts if p.strip()]


def strip_fillers(sentence):
    s = sentence
    for f in FILLERS:
        s = s.replace(f, "")
    s = re.sub(r"\s+", "", s)
    s = re.sub(r"([，。！？、；])\1+", r"\1", s)
    # strip leading/trailing punctuation, full-width AND ascii (whisper
    # emits ascii commas/periods too)
    return s.strip("，。、；,.!?:; ")


def strip_trailing_punct(text):
    # 去句末 ，。保留 ? !（也保留 。？ 。！这类问号感叹号结尾）
    return re.sub(r"[，。]+$", "", text)


def read_raw_clean(session_dir):
    p = session_dir / "raw.txt"
    if not p.exists():
        return ""
    lines = []
    for line in p.read_text(encoding="utf-8").splitlines():
        m = re.match(r"^\[\s*[\d.]+s\]\s*(.*)$", line)
        lines.append(m.group(1) if m else line)
    return "\n".join(lines).strip()


def rule_tidy(raw, settings, full):
    """No-model tidy: strip fillers + dedupe. `full` also builds summary
    from the cleaned sentences (only used when the LLM call fails)."""
    sents = split_sentences(raw)
    kept, removed = [], []
    seen = set()
    for s in sents:
        c = strip_fillers(s)
        if not c:
            removed.append(s)
            continue
        if c in seen:
            removed.append(s)
            continue
        seen.add(c)
        kept.append(c)
    if settings.get("strip_trailing_punct"):
        kept = [strip_trailing_punct(k) for k in kept]
    title = (kept[0][:20] if kept else "（空录音）")
    return {
        "title": title,
        "summary": "。".join(kept[:2]) if (full and kept) else "",
        "points": kept if full else kept,
        "todos": [],
        "corrections": [],
        "removed": removed,
    }


def sanitize_for_llm(text):
    """Make transcript safe for the LLM's JSON output: stray ASCII quotes
    and backslashes (whisper hallucinations like 对",对了) make small models
    emit broken escapes and stop mid-JSON. Only the model input is changed;
    raw.txt on disk stays verbatim."""
    return (text.replace('"', "”").replace("“", "”").replace("\\", "、")
                .replace("\x00", ""))


def ollama_tidy(raw, settings):
    system = load_prompt()
    vocab = load_vocab()
    if vocab:
        system += ("\n专属词库（这些词必须按此写法使用；原文若出现它们的同音错字，"
                   "按词库纠正并记入 corrections）：\n" + "\n".join(
                       "- " + w for w in vocab))
    raw = sanitize_for_llm(raw)
    last_err = None
    for attempt, temp in enumerate((0.2, 0.1)):
        try:
            return _ollama_tidy_once(raw, system, temp,
                                     repair=(attempt == 1), vocab=vocab)
        except Exception as e:
            last_err = e
            log(f"ollama tidy attempt {attempt + 1} failed:", e)
    raise last_err


def _ollama_tidy_once(raw, system, temp, repair=False, vocab=()):
    if repair:
        system += ("\n注意：上一次输出的 JSON 不合法（字符串未闭合或含未转义的引号）。"
                   "这次只输出合法 JSON；字符串里的引号必须写成 \\；"
                   "不要把原文里奇怪的尾巴音（重复的“对了”）写进任何字段。")
    body = json.dumps({
        "model": OLLAMA_MODEL,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": "原文如下（语音转写，可能含口头禅、重复与识别错字）：\n" + raw},
        ],
        "stream": False,
        "format": "json",
        "options": {"temperature": temp, "num_predict": 2000},
    }).encode("utf-8")
    req = urllib.request.Request(OLLAMA_URL + "/api/chat", data=body,
                                 headers={"Content-Type": "application/json"})
    with _NO_PROXY.open(req, timeout=OLLAMA_TIMEOUT) as r:
        resp = json.loads(r.read().decode("utf-8"))
    content = resp["message"]["content"]
    return _normalize_tidy_data(_extract_json_object(content), raw, vocab)


def _norm_text(s):
    return re.sub(r"[^\w\u4e00-\u9fff]", "", s).lower()


def validate_corrections(corrs, raw, vocab=()):
    """Drop junk corrections the small model invents; fix reversed ones.

    Observed failure modes (2026-12-11 verify, session 183741/192134):
    - reversed: "口喷"→"口碗" (orig not in raw, fixed is) -> swap.
    - invented word: "Babylon seals让步"→"Tailscale让步" (Latin word in
      fixed that is in neither raw nor orig) -> drop.
    - no-op / annotation, not a correction: "2000字左右"→"2000字左右吧",
      "脑子比手快"→"脑子比手快（打字太慢）" (fixed only adds to orig) -> drop.
    - "未发现错字" entries where nothing was actually corrected -> drop.
    - unverifiable: neither side traceable to the raw transcript -> drop.
    A dropped entry only removes it from the corrections list; the draft
    body itself is untouched.

    Vocab guard on the swap (added 2026-12-11, Gemini mock): in Gemini mode
    the reference text is Gemini's re-transcript, which may already have
    fixed the whisper error — so a correct "口碗"→"口喷" also looks
    "reversed" (orig absent, fixed present). If the fixed side is a vocab
    word and the orig side is not, the correction is already the right way
    round and must NOT be swapped.
    """
    raw_n = _norm_text(raw)
    raw_latin = set(re.findall(r"[A-Za-z]{3,}", raw.lower()))
    vocab_n = {_norm_text(w) for w in vocab}
    kept = []
    for c in corrs:
        orig, fixed = (c.get("orig") or "").strip(), (c.get("fixed") or "").strip()
        if not orig or not fixed:
            continue
        o, f = _norm_text(orig), _norm_text(fixed)
        if not o or not f or o == f:
            continue
        if "未发现错字" in fixed or "无错字" in fixed or "无错" in fixed \
                or "未纠正" in fixed or "不需纠正" in fixed:
            continue
        # reversed: orig not in raw but fixed is -> swap them back, UNLESS
        # the fixed side is a vocab word (then it is already correct).
        if o not in raw_n and f in raw_n:
            if f in vocab_n and o not in vocab_n:
                pass
            else:
                orig, fixed, o, f = fixed, orig, f, o
        # unverifiable: neither side traceable to the raw transcript
        if o not in raw_n and f not in raw_n:
            continue
        # not a correction at all: fixed merely embeds orig plus extra
        # context/annotation (e.g. "2000字左右"→"大概每天能讲2000字左右",
        # "脑子比手快"→"脑子比手快（打字太慢）") — the wrong part is unchanged
        if o in f or f in o:
            continue
        # invented Latin word in fixed (in neither raw nor orig)
        orig_latin = set(re.findall(r"[A-Za-z]{3,}", orig.lower()))
        fixed_latin = re.findall(r"[A-Za-z]{3,}", fixed.lower())
        if any(w not in raw_latin and w not in orig_latin for w in fixed_latin):
            continue
        kept.append({"orig": orig, "fixed": fixed})
    return kept


def grounded(item, raw):
    """True if the item can be traced back to the raw transcript.
    Uses bigram coverage so legitimate reorderings (e.g. 系统跑通 -> 跑通系统)
    still count, but numbers must match exactly."""
    a = re.sub(r"[^\w\u4e00-\u9fff]", "", item)
    b = re.sub(r"[^\w\u4e00-\u9fff]", "", raw)
    if not a:
        return True
    if a in b:
        return True
    nums = re.findall(r"\d+(?:\.\d+)?", item)
    for n in nums:
        if n not in raw:
            return False
    if len(a) < 2:
        return a in b
    bigrams = {a[i:i + 2] for i in range(len(a) - 1)}
    hit = sum(1 for g in bigrams if g in b)
    return hit >= max(1, round(len(bigrams) * 0.4))


def render_processed(data, engine, secs, polish):
    now = datetime.now().strftime("%Y-%m-%d %H:%M:%S")
    lines = [f"# {data['title']}",
             f"> AI 草稿 · 未打磨 · 模型 {engine} · 整理耗时 {secs:.1f}s · {now}"]
    if polish:
        if data.get("summary"):
            lines += ["", "## 摘要", data["summary"]]
        lines += ["", "## 要点"]
        for p in data["points"]:
            lines.append(f"- {p}")
        lines += ["", "## 待办"]
        if data["todos"]:
            for t in data["todos"]:
                lines.append(f"- [ ] {t}")
        else:
            lines.append("无")
    else:
        lines += ["", "## 正文（仅去口头禅，未重组）"]
        for p in data["points"]:
            lines.append(f"- {p}")
    lines += ["", "## 整理说明",
              f"- 去掉口头禅/重复：{len(data['removed'])} 句",
              f"- 纠正识别错字：{len(data['corrections'])} 处"]
    for c in data["corrections"]:
        lines.append(f"  - “{c['orig']}”→“{c['fixed']}”")
    if data.get("alerts"):
        lines.append("- ⚠️ 以下内容在原文中未找到依据，请核对：")
        for a in data["alerts"]:
            lines.append(f"  - [{a['kind']}] {a['text']}")
    if engine.startswith("rule-fallback"):
        lines.append("- 注：模型调用失败，本稿为规则兜底出稿（只去口头禅/重复，未做语义整理）。")
    return "\n".join(lines) + "\n"


def tidy_session_sync(session_dir, force_polish=None):
    """Blocking tidy for one session dir. Returns processed.json dict."""
    session_dir = Path(session_dir)
    settings = load_settings()
    polish = settings["polish"] if force_polish is None else force_polish
    raw = read_raw_clean(session_dir)
    model = settings.get("model", "local")
    t0 = time.time()
    engine, data = None, None
    if polish:
        if model == "gemini":
            # CLOUD: no key -> hard error (no silent fallback to local, no
            # rule draft pretending to be a Gemini稿). Transcribe first so
            # the stored raw.txt is Gemini's; tidy then runs on that text.
            if not gemini_configured():
                raise RuntimeError(
                    "Gemini API key 未配置：把 key 单独写一行存进 "
                    "~/VoiceInbox/.gemini_key（chmod 600），或设环境变量 "
                    "GEMINI_API_KEY，然后再切到 Gemini。")
            try:
                raw = gemini_transcribe_sync(session_dir)
            except Exception as e:
                log("gemini transcribe failed, keeping local-whisper raw:", e)
            try:
                data = gemini_tidy(raw, settings)
                engine = f"gemini/{GEMINI_MODEL}"
            except Exception as e:
                log("gemini tidy failed, rule fallback:", e)
                data = rule_tidy(raw, settings, full=True)
                engine = "rule-fallback(gemini):" + str(e)[:80]
        else:
            try:
                data = ollama_tidy(raw, settings)
                engine = f"ollama/{OLLAMA_MODEL}"
            except Exception as e:
                log("ollama tidy failed, rule fallback:", e)
                data = rule_tidy(raw, settings, full=True)
                engine = "rule-fallback:" + str(e)[:80]
    else:
        data = rule_tidy(raw, settings, full=False)
        engine = "rule（润色关）"
    if settings.get("strip_trailing_punct") and polish:
        data["points"] = [strip_trailing_punct(p) for p in data["points"]]
        data["todos"] = [strip_trailing_punct(t) for t in data["todos"]]
        if data.get("summary"):
            data["summary"] = strip_trailing_punct(data["summary"])
    alerts = []
    for kind in ("points", "todos"):
        for item in data.get(kind, []):
            if not grounded(item, raw):
                alerts.append({"kind": kind, "text": item})
    data["alerts"] = alerts
    secs = time.time() - t0
    # backup previous稿
    p_md, p_js = session_dir / "processed.md", session_dir / "processed.json"
    if p_md.exists():
        (session_dir / "processed.prev.md").write_bytes(p_md.read_bytes())
    if p_js.exists():
        (session_dir / "processed.prev.json").write_bytes(p_js.read_bytes())
    md = render_processed(data, engine, secs, polish)
    p_md.write_text(md, encoding="utf-8")
    pj = {
        "title": data["title"], "summary": data.get("summary", ""),
        "points": data["points"], "todos": data["todos"],
        "corrections": data["corrections"], "removed": data["removed"],
        "alerts": alerts, "engine": engine, "tidy_seconds": round(secs, 1),
        "status": "done", "state": "undrafted", "polish": polish,
        "created_at": datetime.now().isoformat(),
        "updated_at": datetime.now().isoformat(),
    }
    p_js.write_text(json.dumps(pj, ensure_ascii=False, indent=2), encoding="utf-8")
    try:
        meta_p = session_dir / "meta.json"
        meta = json.loads(meta_p.read_text(encoding="utf-8"))
        meta["processed"] = True
        meta["processed_at"] = pj["updated_at"]
        meta["state"] = "undrafted"
        meta["tidy_engine"] = engine
        meta["tidy_model"] = model
        meta_p.write_text(json.dumps(meta, ensure_ascii=False, indent=2),
                          encoding="utf-8")
    except Exception as e:
        log("meta update failed:", e)
    _stats_cache["ts"] = 0  # invalidate counts
    return pj


def _removed_match(sentence, removed_entry):
    """Does a `removed` entry from the LLM match this raw sentence?
    Length-guarded: a giant removed entry (the model sometimes dumps the
    whole transcript there) must not match every short sentence."""
    a = strip_fillers(sentence)
    b = strip_fillers(removed_entry)
    if not a or not b:
        return False
    if a == b:
        return True
    if b in a and len(b) >= len(a) * 0.5:
        return True
    if a in b and len(a) >= len(b) * 0.5:
        return True
    return False


def build_diff(session_dir):
    """Sentence-level diff between raw and processed. Computed on demand."""
    raw = read_raw_clean(session_dir)
    pj_p = session_dir / "processed.json"
    pj = json.loads(pj_p.read_text(encoding="utf-8")) if pj_p.exists() else None
    raw_sents = []
    if raw:
        seen = set()
        corr_origs = [c["orig"] for c in (pj or {}).get("corrections", [])]
        removed_list = (pj or {}).get("removed", [])
        for s in split_sentences(raw):
            c = strip_fillers(s)
            if not c:
                raw_sents.append({"text": s, "status": "removed", "note": "口头禅"})
            elif c in seen:
                raw_sents.append({"text": s, "status": "removed", "note": "重复"})
            elif any(o in s or s in o for o in corr_origs if len(o) >= 2):
                fixed = next((cc["fixed"] for cc in pj["corrections"]
                              if cc["orig"] in s or s in cc["orig"]), "")
                raw_sents.append({"text": s, "status": "corrected",
                                  "note": f"纠正为“{fixed}”"})
            elif any(_removed_match(s, r) for r in removed_list if len(r) >= 2):
                raw_sents.append({"text": s, "status": "removed", "note": "已去掉"})
            else:
                raw_sents.append({"text": s, "status": "kept", "note": ""})
            seen.add(c)
    ai_lines = []
    if pj:
        ai_lines.append({"text": pj.get("title", ""), "kind": "title",
                         "status": "ai", "note": "AI 加"})
        if pj.get("summary"):
            for s in split_sentences(pj["summary"]):
                ai_lines.append({"text": s, "kind": "summary",
                                 "status": "ai", "note": "AI 加"})
        for kind in ("points", "todos"):
            for item in pj.get(kind, []):
                alert = any(a["text"] == item for a in pj.get("alerts", []))
                ai_lines.append({"text": item, "kind": kind,
                                 "status": "alert" if alert else "kept",
                                 "note": "原文无依据" if alert else ""})
        for c in pj.get("corrections", []):
            ai_lines.append({"text": f"{c['orig']} → {c['fixed']}",
                             "kind": "correction",
                             "status": "corrected", "note": "已纠正"})
    return {"raw": raw_sents, "ai": ai_lines, "alerts": (pj or {}).get("alerts", [])}


# ---------------------------------------------------------------- stats/corpus
def scan_sessions():
    out = []
    if not BASE_DIR.exists():
        return out
    for d in sorted(BASE_DIR.glob("????-??-??"), reverse=True):
        for s in sorted(d.iterdir(), reverse=True):
            if not s.is_dir():
                continue
            meta_p = s / "meta.json"
            if not meta_p.exists():
                continue
            try:
                meta = json.loads(meta_p.read_text(encoding="utf-8"))
            except Exception:
                continue
            pj = None
            pj_p = s / "processed.json"
            if pj_p.exists():
                try:
                    pj = json.loads(pj_p.read_text(encoding="utf-8"))
                except Exception:
                    pj = None
            key = f"{d.name}/{s.name}"
            if key in TIDY_RUNNING:
                status, state = "整理中", (pj or {}).get("state", "undrafted")
            elif pj:
                status = "已整理" if pj.get("status") == "done" else "整理失败"
                state = pj.get("state", "undrafted")
            elif load_settings().get("record_only"):
                status, state = "只录（未整理）", "undrafted"
            else:
                status, state = "未整理", "undrafted"
            out.append({"date": d.name, "id": s.name, "meta": meta, "pj": pj,
                        "status": status, "state": state,
                        "title": (pj or {}).get("title") or "（未整理）",
                        "chars": meta.get("chars", 0),
                        "duration_s": meta.get("duration_s", 0),
                        "started_at": meta.get("started_at", "")})
    return out


def compute_stats():
    now = time.time()
    if _stats_cache["data"] and now - _stats_cache["ts"] < 10:
        return _stats_cache["data"]
    today = datetime.now().strftime("%Y-%m-%d")
    t_count = t_chars = a_count = a_chars = 0
    for s in scan_sessions():
        a_count += 1
        a_chars += s["chars"]
        if s["date"] == today:
            t_count += 1
            t_chars += s["chars"]
    data = {"today": {"count": t_count, "chars": t_chars},
            "total": {"count": a_count, "chars": a_chars}}
    _stats_cache.update({"ts": now, "data": data})
    return data


def append_corpus(session_dir, pj=None):
    """Append one session to ~/VoiceInbox/corpus/YYYY-MM-DD.md + totals."""
    session_dir = Path(session_dir)
    try:
        meta = json.loads((session_dir / "meta.json").read_text(encoding="utf-8"))
    except Exception:
        return
    date = session_dir.parent.name
    sid = session_dir.name
    raw = read_raw_clean(session_dir)
    # totals for THIS file's date (not today's), plus the grand total
    day_count = day_chars = tot_chars = 0
    for s in scan_sessions():
        tot_chars += s["chars"]
        if s["date"] == date:
            day_count += 1
            day_chars += s["chars"]
    stats = {"today": {"count": day_count, "chars": day_chars},
             "total": {"chars": tot_chars}}
    path = CORPUS_DIR / f"{date}.md"
    entry = [
        f"## {sid[:2]}:{sid[2:4]}:{sid[4:6]} · {(pj or {}).get('title') or '（未整理）'}",
        f"- 会话：{date}/{sid} · 时长 {meta.get('duration_s', 0)}s · "
        f"原文 {meta.get('chars', 0)} 字 · 状态 "
        f"{'已整理（未打磨）' if pj else '未整理'}",
        f"- 原文：{raw}",
    ]
    if pj:
        if pj.get("points"):
            entry.append("- AI 稿要点：" + "；".join(pj["points"]))
        entry.append("- 待办：" + ("；".join(pj["todos"]) if pj.get("todos") else "无"))
    entry.append("")
    text = path.read_text(encoding="utf-8") if path.exists() else f"# 语料 {date}\n\n"
    # drop old totals footer and any previous entry for THIS session
    # (re-tidy must update the entry, not duplicate it)
    text = re.sub(r"\n\*\*今日合计：.*?\*\*\n?$", "\n", text)
    marker = f"会话：{date}/{sid}"
    if marker in text:
        blocks = re.split(r"(?m)^(## .*$)", text)
        # blocks: [pre, header1, body1, header2, body2, ...]
        kept = [blocks[0]]
        for i in range(1, len(blocks) - 1, 2):
            header, body = blocks[i], blocks[i + 1]
            if marker not in body:
                kept.extend([header, body])
        text = "".join(kept)
    text = text.rstrip("\n") + "\n\n" + "\n".join(entry)
    text += (f"\n**今日合计：{stats['today']['count']} 条 · "
             f"{stats['today']['chars']} 字 · 累计 {stats['total']['chars']} 字**\n")
    CORPUS_DIR.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")
    log("corpus appended:", path)


async def tidy_task(session_dir):
    key = f"{session_dir.parent.name}/{session_dir.name}"
    TIDY_RUNNING.add(key)
    loop = asyncio.get_running_loop()
    try:
        pj = await loop.run_in_executor(_tidy_executor, tidy_session_sync,
                                        session_dir)
        log("tidy done:", key, pj.get("engine"), f"{pj.get('tidy_seconds')}s",
            "alerts:", len(pj.get("alerts", [])))
        append_corpus(session_dir, pj)
    except Exception as e:
        log("tidy failed:", key, e)
        try:
            (session_dir / "processed.json").write_text(json.dumps(
                {"status": "failed", "error": str(e)[:200],
                 "state": "undrafted",
                 "updated_at": datetime.now().isoformat()},
                ensure_ascii=False, indent=2), encoding="utf-8")
        except Exception:
            pass
        append_corpus(session_dir, None)
    finally:
        TIDY_RUNNING.discard(key)


def schedule_tidy(session_dir):
    if load_settings().get("record_only"):
        append_corpus(session_dir, None)
        return "skipped-record-only"
    try:
        loop = asyncio.get_running_loop()
    except RuntimeError:
        return "queued"
    loop.create_task(tidy_task(session_dir))
    return "queued"


# ---------------------------------------------------------------- recorder (v1, unchanged)
class Session:
    def __init__(self):
        now = datetime.now()
        self.dir = BASE_DIR / now.strftime("%Y-%m-%d") / now.strftime("%H%M%S")
        self.dir.mkdir(parents=True, exist_ok=True)
        self.raw_path = self.dir / "audio.webm"
        self.raw_f = open(self.raw_path, "wb")
        self.txt_path = self.dir / "raw.txt"
        self.started = time.time()
        self.chars = 0
        self.segments = 0
        self.ffmpeg = None
        self.pcm_buf = bytearray()
        self.speech_buf = bytearray()
        self.speech_active = False
        self.seg_start_t = 0.0
        self.vad = None
        self.queue: asyncio.Queue = asyncio.Queue()
        self.done = False

    def finalize(self):
        self.raw_f.close()
        opus = self.dir / "audio.opus"
        try:
            subprocess.run(
                [FFMPEG, "-y", "-v", "error", "-i", str(self.raw_path),
                 "-c", "copy", str(opus)],
                check=True, timeout=60,
            )
            self.raw_path.unlink(missing_ok=True)
            audio_name = "audio.opus"
        except Exception as e:
            log("remux to opus failed, keeping webm:", e)
            audio_name = "audio.webm"
        meta = {
            "started_at": datetime.fromtimestamp(self.started).isoformat(),
            "ended_at": datetime.now().isoformat(),
            "duration_s": round(time.time() - self.started, 1),
            "chars": self.chars,
            "segments": self.segments,
            "model": MODEL,
            "audio": audio_name,
        }
        (self.dir / "meta.json").write_text(
            json.dumps(meta, ensure_ascii=False, indent=2), encoding="utf-8")
        return meta


# ---- VAD + transcription ----
_vad_model = None
# 2 workers: one blocks on the ffmpeg pipe read, one runs transcription.
_executor = ThreadPoolExecutor(max_workers=2)
# Sessions currently recording: keep-warm skips its tick while > 0 so a live
# transcription never waits behind a warmup call.
ACTIVE_SESSIONS = 0


def warmup_model():
    """Load the model once at startup so the first segment isn't slow."""
    import mlx_whisper
    mlx_whisper.transcribe(
        np.zeros(SR, dtype=np.float32),
        path_or_hf_repo=MODEL, language="zh", verbose=False)
    log("model warmed up:", MODEL)


def get_vad():
    global _vad_model
    if _vad_model is None:
        from silero_vad import load_silero_vad
        _vad_model = load_silero_vad()
        log("silero-vad model loaded")
    return _vad_model


def transcribe_sync(pcm_f32: np.ndarray) -> str:
    import mlx_whisper
    r = mlx_whisper.transcribe(
        pcm_f32, path_or_hf_repo=MODEL, language="zh", verbose=False)
    return r["text"].strip()


async def pcm_reader(session: Session, ws):
    """Read decoded PCM from ffmpeg, run VAD, queue finished sentences."""
    from silero_vad import VADIterator
    vad = get_vad()
    it = VADIterator(
        vad, threshold=0.5, sampling_rate=SR,
        min_silence_duration_ms=500, speech_pad_ms=30)
    loop = asyncio.get_running_loop()
    chunk_samples = 512  # 32 ms @16k
    chunk_bytes = chunk_samples * 2
    try:
        while True:
            data = await loop.run_in_executor(
                _executor, session.ffmpeg.stdout.read, chunk_bytes)
            if not data:
                break
            session.pcm_buf += data
            while len(session.pcm_buf) >= chunk_bytes:
                frame = bytes(session.pcm_buf[:chunk_bytes])
                del session.pcm_buf[:chunk_bytes]
                audio = np.frombuffer(frame, dtype=np.int16).astype(np.float32) / 32768.0
                res = it(audio, return_seconds=True)
                if res is not None:
                    if "start" in res:
                        session.speech_active = True
                        session.speech_buf = bytearray()
                        session.seg_start_t = time.time() - session.started
                    if "end" in res and session.speech_active:
                        session.speech_active = False
                        await session.queue.put(bytes(session.speech_buf))
                        session.speech_buf = bytearray()
                if session.speech_active:
                    session.speech_buf += frame
    except Exception as e:
        log("pcm_reader error:", e)
    finally:
        if session.speech_active and session.speech_buf:
            await session.queue.put(bytes(session.speech_buf))
            session.speech_buf = bytearray()
        await session.queue.put(None)  # end marker


async def transcribe_worker(session: Session, ws):
    loop = asyncio.get_running_loop()
    while True:
        item = await session.queue.get()
        if item is None:
            break
        t0 = time.time()
        pcm = np.frombuffer(item, dtype=np.int16).astype(np.float32) / 32768.0
        if len(pcm) < SR // 2:  # skip <0.5s blips
            continue
        try:
            text = await loop.run_in_executor(_executor, transcribe_sync, pcm)
        except Exception as e:
            log("transcribe error:", e)
            continue
        dt = time.time() - t0
        if not text:
            continue
        session.chars += len(text)
        session.segments += 1
        elapsed = time.time() - session.started
        with open(session.txt_path, "a", encoding="utf-8") as f:
            f.write(f"[{elapsed:7.1f}s] {text}\n")
        log(f"seg #{session.segments} ({len(pcm)/SR:.1f}s audio, {dt:.2f}s) {text}")
        try:
            await ws.send_json({"type": "segment", "text": text, "t": round(elapsed, 1)})
        except Exception:
            pass


# ---------------------------------------------------------------- re-transcribe
def retranscribe_sync(session_dir):
    """High-precision full re-transcribe with large-v3-turbo (non-streaming).
    Backs up raw.txt, rewrites it, then re-runs tidy. Returns new raw text."""
    session_dir = Path(session_dir)
    meta = json.loads((session_dir / "meta.json").read_text(encoding="utf-8"))
    audio = session_dir / meta.get("audio", "audio.opus")
    wav = session_dir / "_retranscribe.wav"
    subprocess.run([FFMPEG, "-y", "-v", "error", "-i", str(audio),
                    "-ar", "16000", "-ac", "1", str(wav)],
                   check=True, timeout=120)
    import mlx_whisper
    r = mlx_whisper.transcribe(str(wav), path_or_hf_repo=MODEL,
                               language="zh", verbose=False)
    wav.unlink(missing_ok=True)
    raw_p = session_dir / "raw.txt"
    if raw_p.exists():
        (session_dir / "raw.prev.txt").write_bytes(raw_p.read_bytes())
    lines = []
    for seg in r.get("segments", []) or []:
        t = seg.get("start", 0.0)
        txt = (seg.get("text") or "").strip()
        if txt:
            lines.append(f"[{t:7.1f}s] {txt}")
    if not lines and r.get("text", "").strip():
        lines = [f"[{0.0:7.1f}s] {r['text'].strip()}"]
    raw_p.write_text("\n".join(lines) + "\n", encoding="utf-8")
    chars = sum(len(re.sub(r"^\[\s*[\d.]+s\]\s*", "", l)) for l in lines)
    meta["chars"] = chars
    meta["segments"] = len(lines)
    meta["retranscribed_at"] = datetime.now().isoformat()
    (session_dir / "meta.json").write_text(
        json.dumps(meta, ensure_ascii=False, indent=2), encoding="utf-8")
    pj = tidy_session_sync(session_dir)
    _stats_cache["ts"] = 0
    return {"raw": read_raw_clean(session_dir), "pj": pj}


def pbcopy(text):
    subprocess.run(["pbcopy"], input=text.encode("utf-8"), check=True,
                   timeout=10)


# ---------------------------------------------------------------- board pages
def board_html():
    stats = compute_stats()
    settings = load_settings()
    gem = gemini_status()
    model = settings.get("model", "local")
    if model == "gemini":
        model_line = ("⚠️ 当前模型 Gemini 3 Flash Preview（云端）：音频/文本会发给 "
                      "Google 云端处理，结果存回 Mac 本地")
    else:
        model_line = "当前模型 本地 Qwen2.5-7B（Ollama）：数据只在 Mac 本机，不出 Mac"
    rows = []
    for s in scan_sessions()[:100]:
        cls = {"已整理": "ok", "整理中": "run", "整理失败": "bad",
               "未整理": "mut", "只录（未整理）": "mut"}[s["status"]]
        state_chip = ('<span class="chip draft">已打磨</span>' if s["state"] == "polished"
                      else '<span class="chip mut">未打磨</span>')
        rows.append(
            f'<tr><td><a href="/session?d={s["date"]}&id={s["id"]}">{s["date"]} {s["id"]}</a></td>'
            f'<td>{html.escape(s["title"])}</td>'
            f'<td>{s["chars"]} 字 · {s["duration_s"]}s</td>'
            f'<td><span class="chip {cls}">{s["status"]}</span> {state_chip}</td></tr>')
    def chk(key, label):
        on = "checked" if settings.get(key) else ""
        return (f'<label><input type="checkbox" data-set="{key}" {on}> {label}</label><br>')
    return ("<!DOCTYPE html><html lang='zh-CN'><head><meta charset='utf-8'>"
            "<meta name='viewport' content='width=device-width, initial-scale=1'>"
            "<title>口喷看板</title><style>" + CSS + "</style></head><body>"
            "<h1>口喷看板</h1>"
            f"<div class='sub'>今日 {stats['today']['count']} 条 · {stats['today']['chars']} 字 · "
            f"累计 {stats['total']['count']} 条 {stats['total']['chars']} 字 · "
            f"{model_line} · <a href='/'>去录音页</a></div>"
            "<h2>模型</h2>"
            f"<div class='sub'>当前：{'本地 Qwen2.5-7B（Ollama，不出 Mac）' if model == 'local' else 'Gemini 3 Flash Preview（云端）'}</div>"
            "<button onclick='setModel(\"local\")'>本地 Qwen2.5-7B</button>"
            "<button onclick='setModel(\"gemini\")'>Gemini 3 Flash Preview</button>"
            f"<div class='sub'>Gemini key：{'已配置' if gem['gemini_configured'] else '未配置——把 key 单独写一行存进 ~/VoiceInbox/.gemini_key（chmod 600），不要贴到聊天里'}。"
            " 切到 Gemini 后，每次整理都会把当次音频/文本发给 Google，处理完结果存回 Mac 本地；"
            "录音进行时的实时字仍是本地 whisper（仅预览），停录后由 Gemini 重转整段音频出正式原文。</div>"
            "<div id='modelMsg' class='sub'></div>"
            "<h2>开关</h2>"
            + chk("polish", "智能润色（开：四步整理；关：只去口头禅+纠错字）")
            + chk("record_only", "只录不整理（停录只存原文，手动点整理）")
            + chk("strip_trailing_punct", "去句末 ，。保留 ? !")
            + chk("sound", "交互提示音")
            + f"<div class='sub'>热键：{html.escape(settings.get('hotkey', 'Mouse4'))}（菜单栏里改）· "
              f"模型：{'本地 Qwen2.5-7B（Ollama）' if model == 'local' else 'Gemini 3 Flash Preview（云端）'}</div>"
            "<h2>会话</h2><table><tr><th>时间</th><th>标题</th><th>规模</th><th>状态</th></tr>"
            + "".join(rows) + "</table>"
            "<script>document.querySelectorAll('input[data-set]').forEach(el=>{"
            "el.onchange=async()=>{await fetch('/api/settings',{method:'POST',"
            "headers:{'Content-Type':'application/json'},"
            "body:JSON.stringify({[el.dataset.set]:el.checked})});};});"
            "async function setModel(m){ const r=await fetch('/api/settings',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({model:m})}); const j=await r.json(); document.getElementById('modelMsg').textContent=r.ok?'已切换，刷新后生效。':('切换失败：'+(j.error||r.status)); if(r.ok) location.reload(); }</script>"
            "</body></html>")


def session_html(date, sid):
    d = Path(BASE_DIR) / date / sid
    if not d.exists():
        return "<h1>会话不存在</h1><a href='/board'>回看板</a>"
    meta = json.loads((d / "meta.json").read_text(encoding="utf-8"))
    pj_p = d / "processed.json"
    pj = json.loads(pj_p.read_text(encoding="utf-8")) if pj_p.exists() else None
    diff = build_diff(d)
    raw_html = ""
    for s in diff["raw"]:
        note = f"<span class='tag'>{html.escape(s['note'])}</span>" if s["note"] else ""
        raw_html += (f"<div class='sent {s['status']}'>{html.escape(s['text'])}{note}</div>")
    ai_html = ""
    for s in diff["ai"]:
        tag = ""
        if s["status"] == "ai":
            tag = "<span class='tag ai'>AI 加</span>"
        elif s["status"] == "alert":
            tag = "<span class='tag alert'>原文无依据</span>"
        elif s.get("note"):
            tag = f"<span class='tag'>{html.escape(s['note'])}</span>"
        kind = {"title": "标题", "summary": "摘要", "points": "要点",
                "todos": "待办", "correction": "纠正"}.get(s["kind"], "")
        ai_html += (f"<div class='sent {s['status']}'>{html.escape(s['text'])}"
                    f"<span class='tag'>{kind}</span>{tag}</div>")
    if not pj:
        ai_html = "<p class='sub'>还没有 AI 稿。" + ("只录模式：点“手动整理”出稿。" if load_settings().get("record_only") else "整理中或整理失败，请点“重新整理”。") + "</p>"
    state = (pj or {}).get("state", "undrafted")
    state_chip = ('<span class="chip draft">已打磨</span>' if state == "polished"
                  else '<span class="chip mut">未打磨 · AI 草稿</span>')
    md_text = (d / "processed.md").read_text(encoding="utf-8") if (d / "processed.md").exists() else ""
    js = """
<script>
const D='__DATE__', S='__SID__';
async function post(p, body){ const r=await fetch(p,{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(body||{})}); return r.json(); }
async function retidy(){ document.getElementById('msg').textContent='整理中…'; const r=await post('/api/session/'+D+'/'+S+'/retidy'); document.getElementById('msg').textContent=r.ok?'已重新整理':'失败：'+(r.error||''); if(r.ok) location.reload(); }
async function retranscribe(){ document.getElementById('msg').textContent='高精度重转中（整段重跑）…'; const r=await post('/api/session/'+D+'/'+S+'/retranscribe'); document.getElementById('msg').textContent=r.ok?'已重转并复制原文':'失败：'+(r.error||''); if(r.ok) location.reload(); }
async function markPolished(){ const t=document.getElementById('edit').value; const r=await post('/api/session/'+D+'/'+S+'/polish',{state:'polished',text:t}); document.getElementById('msg').textContent=r.ok?'已标为已打磨':'失败'; if(r.ok) location.reload(); }
async function saveEdit(){ const t=document.getElementById('edit').value; const r=await post('/api/session/'+D+'/'+S+'/polish',{state:document.getElementById('curState').value,text:t}); document.getElementById('msg').textContent=r.ok?'已保存':'失败'; if(r.ok) location.reload(); }
async function copyRaw(){ const r=await post('/api/session/'+D+'/'+S+'/copy-raw'); document.getElementById('msg').textContent=r.ok?'原文已复制':'失败'; }
</script>
""".replace("__DATE__", date).replace("__SID__", sid)
    return ("<!DOCTYPE html><html lang='zh-CN'><head><meta charset='utf-8'>"
            "<meta name='viewport' content='width=device-width, initial-scale=1'>"
            "<title>会话 " + date + " " + sid + "</title><style>" + CSS + "</style></head><body>"
            f"<h1>{html.escape((pj or {}).get('title') or '（未整理）')} {state_chip}</h1>"
            f"<div class='sub'>{date} {sid} · 时长 {meta.get('duration_s', 0)}s · "
            f"{meta.get('chars', 0)} 字 · {(pj or {}).get('engine', '未整理')} · "
            f"整理耗时 {(pj or {}).get('tidy_seconds', '—')}s · <a href='/board'>回看板</a></div>"
            "<div><button onclick='retidy()'>重新整理</button>"
            "<button class='warn' onclick='retranscribe()'>高精度重转上一条并复制</button>"
            "<button onclick='copyRaw()'>复制原文</button>"
            "<button onclick='markPolished()'>标为已打磨</button></div>"
            "<div id='msg' class='sub'></div>"
            "<div class='cols'><div class='col'><h2>原文</h2>" + raw_html + "</div>"
            "<div class='col'><h2>AI 稿（草稿）</h2>" + ai_html + "</div></div>"
            "<h2>打磨 AI 稿</h2><input type='hidden' id='curState' value='" + state + "'>"
            f"<textarea id='edit'>{html.escape(md_text)}</textarea><br>"
            "<button onclick='saveEdit()'>保存修改</button>"
            "<div class='sub'>说明：删掉的句置灰+删除线；被纠正的句标黄；AI 加的结构标“AI 加”；"
            "AI 稿有、原文无且非结构添加的句标红告警。AI 稿默认是未打磨草稿，改完点“标为已打磨”。</div>"
            + js + "</body></html>")


# ---------------------------------------------------------------- HTTP server
async def main():
    global FFMPEG
    from imageio_ffmpeg import get_ffmpeg_exe
    FFMPEG = get_ffmpeg_exe()
    log("ffmpeg:", FFMPEG)
    ensure_vocab_prompt()

    import mlx_whisper  # noqa: F401  (warm import, model loads lazily)
    log("mlx-whisper import OK, model:", MODEL)
    loop = asyncio.get_running_loop()
    await loop.run_in_executor(_executor, warmup_model)

    import aiohttp
    from aiohttp import web

    async def index(request):
        return web.Response(text=HTML, content_type="text/html")

    async def board(request):
        return web.Response(text=board_html(), content_type="text/html")

    async def session_page(request):
        return web.Response(
            text=session_html(request.query.get("d", ""),
                              request.query.get("id", "")),
            content_type="text/html")

    async def health(request):
        return web.json_response({"ok": True, "model": MODEL,
                                  "llm": OLLAMA_MODEL,
                                  "model_setting": load_settings().get("model", "local"),
                                  "gemini_model": GEMINI_MODEL,
                                  "gemini_configured": gemini_configured()})

    def session_dir_or_404(date, sid):
        d = BASE_DIR / date / sid
        if not re.fullmatch(r"\d{4}-\d{2}-\d{2}", date or "") or \
           not re.fullmatch(r"\d{6}", sid or "") or not d.exists():
            return None
        return d

    async def api_stats(request):
        return web.json_response(compute_stats())

    async def api_settings_get(request):
        return web.json_response(load_settings())

    async def api_settings_post(request):
        try:
            patch = await request.json()
        except Exception:
            return web.json_response({"ok": False, "error": "bad json"}, status=400)
        if patch.get("model") not in (None, "local", "gemini"):
            return web.json_response({"ok": False, "error": "model 只能是 local 或 gemini"}, status=400)
        if patch.get("model") == "gemini" and not gemini_configured():
            # Refuse the switch while there is no key: a Gemini session with
            # no key would fail every tidy with no local fallback.
            return web.json_response(
                {"ok": False, "error": "Gemini API key 未配置：把 key 单独写一行存进 "
                 "~/VoiceInbox/.gemini_key（chmod 600），或设环境变量 GEMINI_API_KEY，"
                 "然后再切到 Gemini。"}, status=400)
        return web.json_response(save_settings(patch))

    async def api_model_status(request):
        return web.json_response(gemini_status())

    async def api_sessions(request):
        out = []
        for s in scan_sessions()[:int(request.query.get("limit", "50"))]:
            out.append({"date": s["date"], "id": s["id"], "title": s["title"],
                        "chars": s["chars"], "duration_s": s["duration_s"],
                        "status": s["status"], "state": s["state"],
                        "started_at": s["started_at"]})
        return web.json_response(out)

    async def api_session(request):
        d = session_dir_or_404(request.match_info["date"],
                               request.match_info["sid"])
        if d is None:
            return web.json_response({"ok": False, "error": "not found"}, status=404)
        meta = json.loads((d / "meta.json").read_text(encoding="utf-8"))
        pj = None
        if (d / "processed.json").exists():
            pj = json.loads((d / "processed.json").read_text(encoding="utf-8"))
        md = (d / "processed.md").read_text(encoding="utf-8") if (d / "processed.md").exists() else None
        return web.json_response({"ok": True, "date": d.parent.name, "id": d.name,
                                  "meta": meta, "raw": read_raw_clean(d),
                                  "processed": md, "processed_json": pj,
                                  "diff": build_diff(d)})

    async def api_retidy(request):
        d = session_dir_or_404(request.match_info["date"],
                               request.match_info["sid"])
        if d is None:
            return web.json_response({"ok": False, "error": "not found"}, status=404)
        key = f"{d.parent.name}/{d.name}"
        TIDY_RUNNING.add(key)
        try:
            pj = await loop.run_in_executor(_tidy_executor, tidy_session_sync, d)
            append_corpus(d, pj)
            return web.json_response({"ok": True, "pj": pj})
        except Exception as e:
            log("retidy failed:", key, e)
            return web.json_response({"ok": False, "error": str(e)[:200]})
        finally:
            TIDY_RUNNING.discard(key)

    async def api_retranscribe(request):
        d = session_dir_or_404(request.match_info["date"],
                               request.match_info["sid"])
        if d is None:
            return web.json_response({"ok": False, "error": "not found"}, status=404)
        try:
            res = await loop.run_in_executor(_tidy_executor, retranscribe_sync, d)
            append_corpus(d, res["pj"])
            try:
                pbcopy(res["raw"])
            except Exception as e:
                log("pbcopy failed:", e)
            return web.json_response({"ok": True, "chars": len(res["raw"])})
        except Exception as e:
            log("retranscribe failed:", d, e)
            return web.json_response({"ok": False, "error": str(e)[:200]})

    async def api_polish(request):
        d = session_dir_or_404(request.match_info["date"],
                               request.match_info["sid"])
        if d is None:
            return web.json_response({"ok": False, "error": "not found"}, status=404)
        try:
            body = await request.json()
        except Exception:
            body = {}
        pj_p = d / "processed.json"
        if not pj_p.exists():
            return web.json_response({"ok": False, "error": "no processed稿"})
        pj = json.loads(pj_p.read_text(encoding="utf-8"))
        if body.get("text") is not None:
            (d / "processed.md").write_text(body["text"], encoding="utf-8")
        if body.get("state") in ("polished", "undrafted"):
            pj["state"] = body["state"]
            pj["updated_at"] = datetime.now().isoformat()
            pj_p.write_text(json.dumps(pj, ensure_ascii=False, indent=2),
                            encoding="utf-8")
            # keep the header line in processed.md in sync with the state
            md_p = d / "processed.md"
            if md_p.exists():
                md = md_p.read_text(encoding="utf-8")
                label = "已打磨" if body["state"] == "polished" else "未打磨"
                md = re.sub(r"(> AI 草稿 · )[^·\n]*", r"\g<1>" + label + " ", md, count=1)
                md_p.write_text(md, encoding="utf-8")
            try:
                meta = json.loads((d / "meta.json").read_text(encoding="utf-8"))
                meta["state"] = body["state"]
                (d / "meta.json").write_text(
                    json.dumps(meta, ensure_ascii=False, indent=2), encoding="utf-8")
            except Exception:
                pass
        return web.json_response({"ok": True, "state": pj["state"]})

    async def api_copy_raw(request):
        d = session_dir_or_404(request.match_info["date"],
                               request.match_info["sid"])
        if d is None:
            return web.json_response({"ok": False, "error": "not found"}, status=404)
        try:
            pbcopy(read_raw_clean(d))
            return web.json_response({"ok": True})
        except Exception as e:
            return web.json_response({"ok": False, "error": str(e)[:200]})

    async def api_recent(request):
        out = []
        for s in scan_sessions()[:int(request.query.get("limit", "10"))]:
            out.append({"date": s["date"], "id": s["id"], "title": s["title"],
                        "chars": s["chars"], "status": s["status"],
                        "state": s["state"]})
        return web.json_response(out)

    async def ws_handler(request):
        ws = web.WebSocketResponse()
        await ws.prepare(request)
        session = None
        reader_task = None
        worker_task = None
        try:
            async for msg in ws:
                if msg.type == aiohttp.WSMsgType.BINARY:
                    if session is None:
                        continue
                    session.raw_f.write(msg.data)
                    try:
                        session.ffmpeg.stdin.write(msg.data)
                        session.ffmpeg.stdin.flush()
                    except BrokenPipeError:
                        pass
                elif msg.type == aiohttp.WSMsgType.TEXT:
                    try:
                        m = json.loads(msg.data)
                    except Exception:
                        continue
                    if m.get("type") == "start" and session is None:
                        global ACTIVE_SESSIONS
                        ACTIVE_SESSIONS += 1
                        session = Session()
                        log("session start:", session.dir)
                        session.ffmpeg = subprocess.Popen(
                            [FFMPEG, "-v", "error", "-i", "pipe:0",
                             "-f", "s16le", "-ac", "1", "-ar", str(SR), "pipe:1"],
                            stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            stderr=subprocess.DEVNULL)
                        reader_task = asyncio.create_task(pcm_reader(session, ws))
                        worker_task = asyncio.create_task(transcribe_worker(session, ws))
                        await ws.send_json({"type": "started"})
                    elif m.get("type") == "stop" and session is not None:
                        try:
                            session.ffmpeg.stdin.close()
                        except Exception:
                            pass
                        if reader_task:
                            await reader_task
                        if worker_task:
                            await worker_task
                        meta = session.finalize()
                        tidy_state = schedule_tidy(session.dir)
                        log("session done:", session.dir, meta, "tidy:", tidy_state)
                        await ws.send_json({"type": "done", "tidy": tidy_state, **meta})
                        ACTIVE_SESSIONS -= 1
                        session = None
                        break
                elif msg.type in (aiohttp.WSMsgType.CLOSE, aiohttp.WSMsgType.ERROR):
                    break
        finally:
            if session is not None:
                try:
                    if session.ffmpeg and session.ffmpeg.stdin:
                        session.ffmpeg.stdin.close()
                except Exception:
                    pass
                if reader_task:
                    await reader_task
                if worker_task:
                    await worker_task
                meta = session.finalize()
                schedule_tidy(session.dir)
                log("session closed early, saved:", session.dir, meta)
                ACTIVE_SESSIONS -= 1
            if session is not None and session.ffmpeg:
                try:
                    session.ffmpeg.wait(timeout=5)
                except Exception:
                    session.ffmpeg.kill()
        return ws

    app = web.Application()
    app.router.add_get("/", index)
    app.router.add_get("/board", board)
    app.router.add_get("/session", session_page)
    app.router.add_get("/health", health)
    app.router.add_get("/api/stats", api_stats)
    app.router.add_get("/api/settings", api_settings_get)
    app.router.add_post("/api/settings", api_settings_post)
    app.router.add_get("/api/model-status", api_model_status)
    app.router.add_get("/api/sessions", api_sessions)
    app.router.add_get("/api/session/{date}/{sid}", api_session)
    app.router.add_post("/api/session/{date}/{sid}/retidy", api_retidy)
    app.router.add_post("/api/session/{date}/{sid}/retranscribe", api_retranscribe)
    app.router.add_post("/api/session/{date}/{sid}/polish", api_polish)
    app.router.add_post("/api/session/{date}/{sid}/copy-raw", api_copy_raw)
    app.router.add_get("/api/recent", api_recent)
    app.router.add_get("/ws", ws_handler)

    # Optional TLS: if cert files exist next to this script, serve HTTPS.
    ssl_ctx = None
    cert = Path(__file__).with_name("cert.pem")
    key = Path(__file__).with_name("key.pem")
    if cert.exists() and key.exists():
        import ssl
        ssl_ctx = ssl.create_default_context(ssl.Purpose.CLIENT_AUTH)
        ssl_ctx.load_cert_chain(cert, key)
        log("TLS enabled with", cert)

    runner = web.AppRunner(app)
    await runner.setup()
    site = web.TCPSite(runner, HOST, PORT, ssl_context=ssl_ctx)
    await site.start()
    scheme = "https" if ssl_ctx else "http"
    log(f"listening on {scheme}://{HOST}:{PORT}  (model {MODEL}, llm {OLLAMA_MODEL})")

    async def keep_warm():
        # First segment after a long idle gap took 6-22s (model paged out to
        # swap); warm segments take ~1s. Touch the model every 3 min while
        # nobody is recording so it stays resident.
        while True:
            await asyncio.sleep(180)
            if ACTIVE_SESSIONS:
                continue
            try:
                await loop.run_in_executor(_executor, warmup_model)
                log("keep-warm tick")
            except Exception as e:
                log("keep-warm error:", e)

    asyncio.create_task(keep_warm())
    # Plain-HTTP listener on loopback only: the Mac browser's DNS (Shadowrocket
    # fake-IP) breaks the .ts.net name, and the Tailscale cert does not cover
    # the raw IP. http://127.0.0.1 is a browser secure context, so mic works.
    local_site = web.TCPSite(runner, "127.0.0.1", PORT)
    await local_site.start()
    log(f"listening on http://127.0.0.1:{PORT}  (loopback, no TLS)")
    await asyncio.Event().wait()


if __name__ == "__main__":
    try:
        asyncio.run(main())
    except KeyboardInterrupt:
        pass
