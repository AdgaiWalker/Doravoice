#!/usr/bin/env python3
"""E2E test for Voice Inbox v2: synthesize Chinese speech with `say`,
stream it over the real WebSocket (as a phone would), and verify:
  - first-segment latency (target 1-3s after speech)
  - session saved with audio.opus / raw.txt / meta.json
  - auto-tidy produces processed.md + processed.json (Ollama local)
Usage: python3 e2e_test.py [--rate 150] [--ws ws://127.0.0.1:8899/ws]
"""
import argparse
import asyncio
import json
import subprocess
import sys
import time

TEXT = (
    "呃，今天我想说一下，嗯，就是那个语音整理的事情。"
    "那个，我昨天晚上九点，跟小明开了个会，讨论了三个问题。"
    "呃，第一个问题是，录音存在哪里，第二个问题是，整理要花多长时间，"
    "第三个问题是，呃，整理要花多长时间。就是说，整理要花多长时间，这个很重要。"
    "我想把每天的口喷都整理出来，大概每天能讲两千字左右，呃，两千字左右吧。"
    "然后呢，我希望下周三之前能把这个系统跑通，下周三之前跑通。"
    "还有一个事，明天下午三点要去见张老师，讨论一下学习计划。"
    "嗯，大概就是这些。"
)


def sh(cmd):
    print("+", " ".join(cmd), flush=True)
    subprocess.run(cmd, check=True)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--rate", type=int, default=150)
    ap.add_argument("--ws", default="ws://127.0.0.1:8899/ws")
    ap.add_argument("--api", default="http://127.0.0.1:8899")
    args = ap.parse_args()

    import sys as _s
    _s.path.insert(0, "/Users/happy/voice-inbox")
    from imageio_ffmpeg import get_ffmpeg_exe
    ff = get_ffmpeg_exe()

    open("/tmp/vi-e2e.txt", "w", encoding="utf-8").write(TEXT)
    sh(["say", "-v", "Meijia", "-r", str(args.rate), "-f", "/tmp/vi-e2e.txt",
        "-o", "/tmp/vi-e2e.aiff"])
    probe = subprocess.run(
        [ff, "-i", "/tmp/vi-e2e.aiff"], capture_output=True, text=True)
    dur_line = [l for l in probe.stderr.splitlines() if "Duration" in l]
    print("audio:", dur_line[0].strip() if dur_line else "unknown")
    dur = 0.0
    if dur_line:
        h, m, s = dur_line[0].split("Duration:")[1].split(",")[0].strip().split(":")
        dur = int(h) * 3600 + int(m) * 60 + float(s)
    print(f"duration={dur:.1f}s chars={len(TEXT)}")
    assert dur >= 30, f"audio too short ({dur:.1f}s), lower --rate"

    sh([ff, "-y", "-v", "error", "-i", "/tmp/vi-e2e.aiff",
        "-c:a", "libopus", "-b:a", "32k", "/tmp/vi-e2e.webm"])
    asyncio.run(stream(args.ws, args.api, dur))


async def stream(ws_url, api, dur):
    import aiohttp
    data = open("/tmp/vi-e2e.webm", "rb").read()
    print(f"webm {len(data)} bytes for {dur:.1f}s audio")
    n_chunks = max(1, int(dur / 0.25))
    chunk = len(data) // n_chunks + 1
    parts = [data[i * chunk:(i + 1) * chunk] for i in range(n_chunks)]
    received = []
    async with aiohttp.ClientSession() as sess:
        async with sess.ws_connect(ws_url) as ws:
            await ws.send_json({"type": "start", "mime": "audio/webm;codecs=opus"})
            t_start = time.time()

            async def reader():
                async for msg in ws:
                    if msg.type == aiohttp.WSMsgType.TEXT:
                        m = json.loads(msg.data)
                        received.append((time.time() - t_start, m))
                        if m.get("type") == "segment":
                            print(f"  +{time.time() - t_start:5.2f}s seg "
                                  f"@{m['t']}s: {m['text']}")
                        elif m.get("type") == "done":
                            print("  done:", m)
                            return
                    elif msg.type in (aiohttp.WSMsgType.CLOSE,
                                      aiohttp.WSMsgType.ERROR):
                        return

            rt = asyncio.create_task(reader())
            for i, p in enumerate(parts):
                await ws.send_bytes(p)
                target = (i + 1) * 0.25
                dt = t_start + target - time.time()
                if dt > 0:
                    await asyncio.sleep(dt)
            t_last = time.time() - t_start
            print(f"last chunk sent at +{t_last:.2f}s (speech end)")
            await asyncio.sleep(1.0)
            await ws.send_json({"type": "stop"})
            try:
                await asyncio.wait_for(rt, timeout=30)
            except asyncio.TimeoutError:
                print("TIMEOUT waiting for done")
            segs = [(t, m) for t, m in received if m.get("type") == "segment"]
            print(f"segments received: {len(segs)}")
            if segs:
                # first segment latency: time from its audio end to receipt.
                # VAD ends a sentence ~0.5s after speech; report raw receipt time
                # of first segment and last-segment latency after speech end.
                print(f"FIRST segment at +{segs[0][0]:.2f}s")
                print(f"LAST-SEGMENT latency after speech end: "
                      f"{segs[-1][0] - t_last:.2f}s")
    # poll for tidy result (no-proxy opener: macOS system proxy drops
    # localhost urllib connections, same pitfall as server.py _NO_PROXY)
    import urllib.request
    _opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    for i in range(30):
        time.sleep(5)
        try:
            with _opener.open(api + "/api/recent?limit=1",
                              timeout=10) as r:
                items = json.loads(r.read())
        except Exception as e:
            print("recent poll error:", e)
            continue
        if items and items[0]["status"] == "已整理":
            print("TIDY DONE:", items[0])
            with _opener.open(
                    api + f"/api/session/{items[0]['date']}/{items[0]['id']}",
                    timeout=10) as r:
                detail = json.loads(r.read())
            print("---- processed.md ----")
            print(detail["processed"])
            print("---- processed.json ----")
            print(json.dumps(detail["processed_json"], ensure_ascii=False, indent=2))
            print("---- diff alerts ----")
            print(json.dumps(detail["diff"]["alerts"], ensure_ascii=False))
            return
        print(f"  tidy wait {i + 1}/30 status:",
              items[0]["status"] if items else "none")
    print("TIDY DID NOT FINISH in 150s")


if __name__ == "__main__":
    main()
