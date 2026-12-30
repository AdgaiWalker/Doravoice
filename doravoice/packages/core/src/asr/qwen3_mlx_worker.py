#!/usr/bin/env python3
"""Persistent JSON-lines MLX sidecar daemon for Qwen3-ASR-0.6B via mlx-audio on Apple Silicon."""

import json
import os
import sys
import time
import traceback

PROTO_OUT = sys.stdout
sys.stdout = sys.stderr


def emit(obj: dict) -> None:
    PROTO_OUT.write(json.dumps(obj, ensure_ascii=False) + "\n")
    PROTO_OUT.flush()


def resolve_model_id() -> str:
    local_default = os.path.expanduser("~/.doravoice/models/qwen3-asr-0.6b-6bit")
    env_model = os.environ.get("DORAVOICE_QWEN3_MLX_MODEL", "").strip()
    if env_model and os.path.isdir(env_model):
        return env_model
    if os.path.isdir(local_default) and os.path.exists(
        os.path.join(local_default, "model.safetensors")
    ):
        return local_default
    return env_model or "mlx-community/Qwen3-ASR-0.6B-6bit"


def main() -> int:
    model_id = resolve_model_id()
    t0 = time.time()
    try:
        import numpy as np
        from mlx_audio.stt.utils import load_model

        model = load_model(model_id)
        try:
            # Warm up Metal shaders so the first real utterance is sub-second
            model.generate(np.zeros(8000, dtype=np.float32))
        except Exception as exc:
            sys.stderr.write(f"qwen3_mlx_worker warm_up notice: {exc}\n")
        load_ms = round((time.time() - t0) * 1000)
        emit({"ready": True, "model": model_id, "load_ms": load_ms})
    except Exception as exc:
        emit({"ready": False, "model": model_id, "error": str(exc)})
        traceback.print_exc(file=sys.stderr)
        return 1

    for raw_line in sys.stdin:
        line = raw_line.strip()
        if not line:
            continue
        req_id = ""
        try:
            req = json.loads(line)
            req_id = str(req.get("id", ""))
            cmd = req.get("cmd")
            if cmd == "ping":
                emit({"id": req_id, "ok": True, "pong": True, "model": model_id})
                continue
            if cmd == "shutdown":
                emit({"id": req_id, "ok": True, "bye": True})
                break

            wav_path = str(req.get("wav_path", "")).strip()
            context = req.get("context")
            if not wav_path or not os.path.exists(wav_path):
                emit({"id": req_id, "ok": False, "error": "wav_not_found"})
                continue

            ts = time.time()
            kwargs = {}
            if isinstance(context, str) and context.strip():
                hw_list = [t.strip() for t in context.split("、") if t.strip()][:30]
                if hw_list:
                    kwargs["hotwords"] = hw_list
            language = req.get("language")
            if isinstance(language, str) and language.strip():
                kwargs["language"] = language.strip()

            result = model.generate(wav_path, **kwargs)
            latency_ms = round((time.time() - ts) * 1000)
            text = str(getattr(result, "text", result) or "").strip()
            detected_lang = getattr(result, "language", None)
            if isinstance(detected_lang, list):
                detected_lang = detected_lang[0] if detected_lang else None
            emit(
                {
                    "id": req_id,
                    "ok": True,
                    "text": text,
                    "language": detected_lang,
                    "latency_ms": latency_ms,
                }
            )
        except Exception as exc:
            sys.stderr.write(f"qwen3_mlx_worker error req={req_id}: {exc}\n")
            emit({"id": req_id, "ok": False, "error": str(exc)})

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
