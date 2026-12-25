#!/usr/bin/env python3
"""Latency test 2: stream the clip, then 2s of live silence (mic still on),
and measure when the segment text arrives WITHOUT stopping first."""
import asyncio
import json
import subprocess
import sys
import time

import aiohttp

WS_URL = "ws://100.80.15.5:8899/ws"


def encode(src, dst, extra=None):
    from imageio_ffmpeg import get_ffmpeg_exe
    cmd = [get_ffmpeg_exe(), "-y", "-v", "error", "-i", src,
           "-c:a", "libopus", "-b:a", "32k", dst]
    subprocess.run(cmd, check=True)


async def main():
    webm = "/tmp/vi-test-10s.webm"
    silence = "/tmp/vi-silence.webm"
    # 2s of silence, same codec
    from imageio_ffmpeg import get_ffmpeg_exe
    subprocess.run([get_ffmpeg_exe(), "-y", "-v", "error",
                    "-f", "lavfi", "-i", "anullsrc=r=16000:cl=mono", "-t", "2",
                    "-c:a", "libopus", "-b:a", "32k", silence], check=True)
    data = open(webm, "rb").read()
    sdata = open(silence, "rb").read()
    print(f"clip {len(data)}B, silence {len(sdata)}B")

    async with aiohttp.ClientSession() as sess:
        async with sess.ws_connect(WS_URL) as ws:
            await ws.send_json({"type": "start", "mime": "audio/webm;codecs=opus"})
            t0 = time.time()
            events = []

            async def reader():
                async for msg in ws:
                    if msg.type == aiohttp.WSMsgType.TEXT:
                        m = json.loads(msg.data)
                        if m.get("type") == "segment":
                            events.append((time.time() - t0, m["text"]))
                            print(f"  +{time.time() - t0:5.2f}s segment: {m['text']}")

            rt = asyncio.create_task(reader())
            n = int(13.02 / 0.25)
            chunk = len(data) // n + 1
            for i in range(n):
                await ws.send_bytes(data[i * chunk:(i + 1) * chunk])
                target = (i + 1) * 0.25
                dt = t0 + target - time.time()
                if dt > 0:
                    await asyncio.sleep(dt)
            t_speech_end = time.time() - t0
            print(f"speech end at +{t_speech_end:.2f}s; now streaming 2s silence...")
            sn = 8
            schunk = len(sdata) // sn + 1
            for i in range(sn):
                await ws.send_bytes(sdata[i * schunk:(i + 1) * schunk])
                target = t_speech_end + (i + 1) * 0.25
                dt = t0 + target - time.time()
                if dt > 0:
                    await asyncio.sleep(dt)
            # wait for segment(s) without stopping
            for _ in range(40):
                if events:
                    break
                await asyncio.sleep(0.25)
            if events:
                print(f"SENTENCE-END -> TEXT latency: {events[0][0] - t_speech_end:.2f}s")
            else:
                print("NO SEGMENT arrived before stop (bad)")
            await ws.send_json({"type": "stop"})
            await asyncio.sleep(2)
            rt.cancel()


if __name__ == "__main__":
    asyncio.run(main())
