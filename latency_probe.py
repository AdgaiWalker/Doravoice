#!/usr/bin/env python3
"""Latency probe: speech with 1.2s pauses between sentences so VAD splits
them; measure receipt time of each segment vs the end of its audio.
Run on the Mac: ./.venv/bin/python latency_probe.py
"""
import asyncio
import json
import subprocess
import time

SENTENCES = [
    "今天天气很好，适合出去走走。",
    "我刚才想到了一个主意，关于怎么整理每天的口喷。",
    "明天上午十点要去见李老师，讨论下周的计划。",
]
WS_URL = "ws://127.0.0.1:8899/ws"
GAP = 1.2


def sh(cmd):
    print("+", " ".join(cmd), flush=True)
    subprocess.run(cmd, check=True)


def main():
    from imageio_ffmpeg import get_ffmpeg_exe
    ff = get_ffmpeg_exe()
    parts, durs = [], []
    for i, s in enumerate(SENTENCES):
        open(f"/tmp/lat{i}.txt", "w", encoding="utf-8").write(s)
        sh(["say", "-v", "Meijia", "-r", "170", "-f", f"/tmp/lat{i}.txt",
            "-o", f"/tmp/lat{i}.aiff"])
        probe = subprocess.run([ff, "-i", f"/tmp/lat{i}.aiff"],
                               capture_output=True, text=True)
        dl = [l for l in probe.stderr.splitlines() if "Duration" in l][0]
        h, m, sec = dl.split("Duration:")[1].split(",")[0].strip().split(":")
        d = int(h) * 3600 + int(m) * 60 + float(sec)
        durs.append(d)
        parts.append(f"/tmp/lat{i}.aiff")
    # silence file
    sh([ff, "-y", "-v", "error", "-f", "lavfi", "-i",
        "anullsrc=r=22050:cl=mono", "-t", str(GAP), "/tmp/lat_sil.aiff"])
    # concat: s0, sil, s1, sil, s2
    inputs = []
    for i, p in enumerate(parts):
        inputs += ["-i", p]
        if i < len(parts) - 1:
            inputs += ["-i", "/tmp/lat_sil.aiff"]
    n = len(inputs) // 2
    filt = "".join(f"[{j}:a]" for j in range(n)) + f"concat=n={n}:v=0:a=1[out]"
    sh([ff, "-y", "-v", "error"] + inputs + ["-filter_complex", filt,
                                             "-map", "[out]", "/tmp/lat_all.aiff"])
    probe = subprocess.run([ff, "-i", "/tmp/lat_all.aiff"],
                           capture_output=True, text=True)
    dl = [l for l in probe.stderr.splitlines() if "Duration" in l][0]
    h, m, sec = dl.split("Duration:")[1].split(",")[0].strip().split(":")
    total = int(h) * 3600 + int(m) * 60 + float(sec)
    # sentence end times in the stream
    ends = []
    t = 0.0
    for i, d in enumerate(durs):
        t += d
        ends.append(t)
        t += GAP
    print(f"total={total:.1f}s sentence_ends={['%.1f' % e for e in ends]}")
    sh([ff, "-y", "-v", "error", "-i", "/tmp/lat_all.aiff",
        "-c:a", "libopus", "-b:a", "32k", "/tmp/lat_all.webm"])
    asyncio.run(stream(total, ends))


async def stream(total, ends):
    import aiohttp
    data = open("/tmp/lat_all.webm", "rb").read()
    n_chunks = max(1, int(total / 0.25))
    chunk = len(data) // n_chunks + 1
    parts = [data[i * chunk:(i + 1) * chunk] for i in range(n_chunks)]
    received = []
    async with aiohttp.ClientSession() as sess:
        async with sess.ws_connect(WS_URL) as ws:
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
            await asyncio.sleep(1.0)
            await ws.send_json({"type": "stop"})
            try:
                await asyncio.wait_for(rt, timeout=30)
            except asyncio.TimeoutError:
                print("TIMEOUT waiting for done")
            segs = [(t, m) for t, m in received if m.get("type") == "segment"]
            print(f"segments: {len(segs)}")
            for i, (t, m) in enumerate(segs):
                end = ends[i] if i < len(ends) else t_last
                print(f"SEG{i + 1} latency after its speech end: {t - end:.2f}s "
                      f"(audio_end={end:.1f}s, received=+{t:.2f}s)")
