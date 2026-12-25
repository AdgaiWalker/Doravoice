"""Benchmark mlx-whisper transcription speed on a Chinese clip."""
import sys
import time

import mlx_whisper

path = sys.argv[1]
model = sys.argv[2] if len(sys.argv) > 2 else "mlx-community/whisper-large-v3-turbo"
audio_len = float(sys.argv[3]) if len(sys.argv) > 3 else 13.02

t0 = time.time()
result = mlx_whisper.transcribe(path, path_or_hf_repo=model, language="zh", verbose=False)
t1 = time.time()
print(f"MODEL {model}", flush=True)
print(f"AUDIO {audio_len}s  TRANSCRIBE {t1 - t0:.2f}s  RTF {(t1 - t0) / audio_len:.2f}", flush=True)
print("TEXT:", result["text"], flush=True)
