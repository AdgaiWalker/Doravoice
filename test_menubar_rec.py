#!/usr/bin/env python3
"""Test the menu-bar MacRecorder path end to end (run in the GUI session):
start Mac-side recording, speak via `say` through the speakers, stop,
and report whether a session with segments appeared."""
import subprocess
import sys
import threading
import time

sys.path.insert(0, "/Users/happy/voice-inbox")
from menubar import MacRecorder  # noqa: E402


def main():
    done = threading.Event()
    rec = MacRecorder(on_done=done.set)
    print("starting recorder...", flush=True)
    rec.start()
    time.sleep(1.0)
    print("saying test sentence...", flush=True)
    subprocess.run(["say", "-v", "Meijia", "-r", "170",
                    "菜单栏录音测试，今天天气很好，适合出去走走。"], check=True)
    time.sleep(3.0)
    print("stopping recorder...", flush=True)
    rec.stop()
    print("ws_done:", rec.ws_done, flush=True)
    print("TEST_DONE", flush=True)


if __name__ == "__main__":
    main()
