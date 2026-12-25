#!/usr/bin/env python3
"""Gemini 接入 mock 自测（Mac 上跑，不用真 key、不调真 Google）。

用本地 mock HTTP 服务冒充 generativelanguage.googleapis.com，验证：
 1. 无 key 时 tidy 直接报“未配置”，不静默回落本地、不出规则稿；
 2. 有 key（测试用 dummy）时 Gemini 转写 + 整理全流程：raw.txt 被 Gemini
    稿替换、whisper 原文留作 raw.local.txt、processed.md/json 落盘、
    meta 写 transcribe_engine / tidy_engine；
 3. 整理 JSON 坏一次能重试一次（mock 第一次故意返回非 JSON）；
 4. 纠正校验生效（假纠正被丢、真纠正保留）、无编造告警；
 5. 请求里不含 key 的明文泄露：key 只在 header，不进 body、不进落盘文件。

只读 ~/VoiceInbox 里一个现成会话的 audio.opus（复制到 /tmp），不改任何
真实会话、语料与设置。退出码 0 = 全部通过。
"""
import base64
import json
import os
import shutil
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

sys.path.insert(0, "/Users/happy/voice-inbox")

DUMMY_KEY = "TEST_DUMMY_KEY"
CALLS = {"n": 0, "tidy_calls": 0, "transcribe_calls": 0,
         "saw_key_header": False, "key_in_body": False}
TIDY_JSON = {
    "title": "口喷整理测试",
    "summary": "测试整理：口喷要花多长时间，明天下午三点见张老师。",
    "points": ["口喷整理要花多长时间", "明天下午三点见张老师讨论学习计划"],
    "todos": ["明天下午三点见张老师讨论学习计划"],
    "corrections": ["口碗→口喷", "2000字左右→2000字左右吧"],
    "removed": ["呃"],
}
TRANSCRIPT_JSON = {"segments": [
    {"start": 0.0, "text": "呃口喷整理要花多长时间"},
    {"start": 2.5, "text": "明天下午三点见张老师讨论学习计划"},
]}


class MockHandler(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        n = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(n)
        CALLS["n"] += 1
        if self.headers.get("x-goog-api-key"):
            CALLS["saw_key_header"] = True
        if DUMMY_KEY.encode() in body:
            CALLS["key_in_body"] = True
        try:
            req = json.loads(body.decode("utf-8"))
        except Exception:
            req = {}
        parts = (req.get("contents") or [{}])[0].get("parts") or []
        is_audio = any("inlineData" in p for p in parts)
        if is_audio:
            CALLS["transcribe_calls"] += 1
            text = json.dumps(TRANSCRIPT_JSON, ensure_ascii=False)
        else:
            CALLS["tidy_calls"] += 1
            if CALLS["tidy_calls"] == 1:
                # first tidy reply is broken JSON -> client must retry once
                text = "this is not json at all"
            else:
                text = "```json\n" + json.dumps(TIDY_JSON, ensure_ascii=False) + "\n```"
        payload = json.dumps(
            {"candidates": [{"content": {"parts": [{"text": text}]}}]},
            ensure_ascii=False).encode("utf-8")
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


RESULTS = []


def check(name, ok, detail=""):
    RESULTS.append((name, ok, detail))
    print(("PASS " if ok else "FAIL ") + name + (f" — {detail}" if detail else ""))


def main():
    mock = ThreadingHTTPServer(("127.0.0.1", 0), MockHandler)
    port = mock.server_address[1]
    threading.Thread(target=mock.serve_forever, daemon=True).start()
    os.environ["GEMINI_API_KEY"] = DUMMY_KEY
    os.environ["VI_GEMINI_BASE_URL"] = f"http://127.0.0.1:{port}"
    os.environ["VI_GEMINI_TIMEOUT"] = "30"

    import server as S
    from imageio_ffmpeg import get_ffmpeg_exe
    S.FFMPEG = get_ffmpeg_exe()

    # --- temp session: copy one real audio.opus, never touch the original ---
    src_audio = None
    for d in sorted(Path.home().glob("VoiceInbox/2026-12-11/*")):
        if (d / "audio.opus").exists():
            src_audio = d / "audio.opus"
            break
    if src_audio is None:
        print("FAIL no real session audio.opus found to copy")
        return 1
    tmp = Path("/tmp/gemini_test/2026-12-11/235959")
    if tmp.parent.parent.exists():
        shutil.rmtree("/tmp/gemini_test")
    tmp.mkdir(parents=True)
    shutil.copy(src_audio, tmp / "audio.opus")
    (tmp / "raw.txt").write_text(
        "[    0.0s] 呃口碗整理要花多长时间\n"
        "[    2.5s] 明天下午三点见张老师讨论学习计划\n", encoding="utf-8")
    (tmp / "meta.json").write_text(json.dumps(
        {"started_at": "2026-12-11T23:59:59", "ended_at": "2026-12-11T23:59:59",
         "duration_s": 5.0, "chars": 20, "segments": 2,
         "model": S.MODEL, "audio": "audio.opus"},
        ensure_ascii=False, indent=2), encoding="utf-8")

    base_settings = {"polish": True, "record_only": False,
                     "strip_trailing_punct": True, "sound": True,
                     "hotkey": "Mouse4", "model": "gemini"}
    real_load_settings = S.load_settings
    S.load_settings = lambda: dict(base_settings)

    # 1. no key -> hard error, no silent local fallback
    real_key = S.gemini_key
    S.gemini_key = lambda: ""
    check("no-key gemini_configured False", S.gemini_configured() is False)
    try:
        S.tidy_session_sync(tmp)
        check("no-key tidy raises", False, "did not raise")
    except RuntimeError as e:
        check("no-key tidy raises", "未配置" in str(e), str(e)[:60])
    check("no-key wrote no processed.md",
          not (tmp / "processed.md").exists())
    S.gemini_key = real_key
    check("dummy-key gemini_configured True", S.gemini_configured() is True)

    # 2. gemini transcribe: raw replaced, whisper raw kept as raw.local.txt
    raw = S.gemini_transcribe_sync(tmp)
    check("transcribe replaces raw.txt",
          "口喷整理要花多长时间" in raw and "明天下午三点" in raw, raw[:40])
    check("whisper raw kept as raw.local.txt",
          (tmp / "raw.local.txt").exists()
          and "口碗" in (tmp / "raw.local.txt").read_text(encoding="utf-8"))
    meta = json.loads((tmp / "meta.json").read_text(encoding="utf-8"))
    check("meta transcribe_engine gemini",
          meta.get("transcribe_engine", "").startswith("gemini/"),
          meta.get("transcribe_engine", ""))

    # 3. gemini tidy: bad JSON first -> retry once -> parsed
    data = S.gemini_tidy(raw, dict(base_settings))
    check("tidy retried once after bad JSON", CALLS["tidy_calls"] == 2,
          f"tidy_calls={CALLS['tidy_calls']}")
    check("tidy title/points", data["title"] == "口喷整理测试"
          and len(data["points"]) == 2, data["title"])
    corrs = [(c["orig"], c["fixed"]) for c in data["corrections"]]
    check("junk correction dropped, real kept",
          ("口碗", "口喷") in corrs
          and not any("2000字左右吧" in f for _, f in corrs), str(corrs))

    # 4. full tidy_session_sync on the temp session
    pj = S.tidy_session_sync(tmp)
    check("tidy engine gemini", pj.get("engine", "").startswith("gemini/"),
          pj.get("engine", ""))
    check("processed.md/json written",
          (tmp / "processed.md").exists() and (tmp / "processed.json").exists())
    check("alerts empty", pj.get("alerts") == [], str(pj.get("alerts")))
    meta = json.loads((tmp / "meta.json").read_text(encoding="utf-8"))
    check("meta tidy_engine/meta model",
          meta.get("tidy_engine", "").startswith("gemini/")
          and meta.get("tidy_model") == "gemini",
          f"{meta.get('tidy_engine')} / {meta.get('tidy_model')}")
    md = (tmp / "processed.md").read_text(encoding="utf-8")
    check("processed.md header names gemini engine",
          "gemini/gemini-3-flash-preview" in md)
    check("mock saw key header, key not in body",
          CALLS["saw_key_header"] and not CALLS["key_in_body"],
          f"header={CALLS['saw_key_header']} body={CALLS['key_in_body']}")
    blob = "".join(p.read_text(encoding="utf-8", errors="ignore")
                   for p in tmp.iterdir() if p.is_file())
    check("dummy key never written to session files",
          DUMMY_KEY not in blob)
    check("mock got transcribe+tidy calls",
          CALLS["transcribe_calls"] >= 1 and CALLS["tidy_calls"] >= 2,
          f"transcribe={CALLS['transcribe_calls']} tidy={CALLS['tidy_calls']}")

    S.load_settings = real_load_settings
    mock.shutdown()
    shutil.rmtree("/tmp/gemini_test", ignore_errors=True)
    bad = [r for r in RESULTS if not r[1]]
    print(f"\n{len(RESULTS) - len(bad)}/{len(RESULTS)} passed")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
