#!/usr/bin/env python3
"""End-to-end latency test: stream a webm/opus clip over WebSocket in real
time (as a phone would) and measure sentence-end -> text-back latency."""
import asyncio
import json
import subprocess
import sys
import time

import aiohttp

WS_URL = "ws://100.80.15.5:8899/ws"
AUDIO = "/tmp/vi-test-10s.aiff"
AUDIO_LEN = 13.02


def encode_webm(src, dst):
    from imageio_ffmpeg import get_ffmpeg_exe
    subprocess.run(
        [get_ffmpeg_exe(), "-y", "-v", "error", "-i", src,
         "-c:a", "libopus", "-b:a", "32k", dst],
        check=True)
    print("encoded", dst)


async def main():
    webm = "/tmp/vi-test-10s.webm"
    encode_webm(AUDIO, webm)
    data = open(webm, "rb").read()
    print(f"webm {len(data)} bytes for {AUDIO_LEN}s audio")

    n_chunks = int(AUDIO_LEN / 0.25)
    chunk = len(data) // n_chunks + 1
    parts = [data[i * chunk:(i + 1) * chunk] for i in range(n_chunks)]

    async with aiohttp.ClientSession() as sess:
        async with sess.ws_connect(WS_URL) as ws:
            await ws.send_json({"type": "start", "mime": "audio/webm;codecs=opus"})
            print("start sent, streaming...")
            t_start = time.time()
            received = []

            async def reader():
                async for msg in ws:
                    if msg.type == aiohttp.WSMsgType.TEXT:
                        m = json.loads(msg.data)
                        received.append((time.time() - t_start, m))
                        if m.get("type") == "segment":
                            print(f"  +{time.time() - t_start:5.2f}s segment @{m['t']}s: {m['text']}")
                        elif m.get("type") == "done":
                            print("  done:", m)
                            return
                    elif msg.type in (aiohttp.WSMsgType.CLOSE, aiohttp.WSMsgType.ERROR):
                        return

            rt = asyncio.create_task(reader())
            for i, p in enumerate(parts):
                await ws.send_bytes(p)
                # pace: chunk i covers audio time [i*0.25, (i+1)*0.25)
                target = (i + 1) * 0.25
                dt = t_start + target - time.time()
                if dt > 0:
                    await asyncio.sleep(dt)
            t_last_chunk = time.time() - t_start
            print(f"last chunk sent at +{t_last_chunk:.2f}s (speech end)")
            await asyncio.sleep(1.0)  # let trailing silence flush through VAD
            await ws.send_json({"type": "stop"})
            try:
                await asyncio.wait_for(rt, timeout=30)
            except asyncio.TimeoutError:
                print("TIMEOUT waiting for done")
            print(f"segments received: {sum(1 for _, m in received if m.get('type') == 'segment')}")
            segs = [(t, m) for t, m in received if m.get("type") == "segment"]
            if segs:
                last_t, _ = segs[-1]
                print(f"LAST-SEGMENT latency after speech end: {last_t - t_last_chunk:.2f}s")


if __name__ == "__main__":
    asyncio.run(main())
