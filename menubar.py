#!/usr/bin/env python3
"""口喷 · 菜单栏总台 v2 (rumps).

Mac 菜单栏常驻：今日条数/字数、累计字数、录音开关（Mac 本机麦克风经
ffmpeg avfoundation -> 同一 /ws 服务，与手机录音同一条管线）、
Mouse4 热键（短按切换 / 长按对讲）、最近转写、高精度重转上一条并复制、
语料入口、润色/只录/去句末标点/提示音开关、词库与提示词编辑、看板入口。

模型可切（Thompson 2026-12-11 22:52 点头试接 Gemini）：默认本地
Qwen2.5-7B（Ollama，不出 Mac）；菜单栏可切到 Gemini 3 Flash Preview
（云端：音频/文本发给 Google 处理，结果存回 Mac 本地）。切到 Gemini
前必须先配好 key（~/VoiceInbox/.gemini_key，一行，chmod 600，或环境
变量 GEMINI_API_KEY）；无 key 时菜单栏明确提示，不静默切换、不代填 key。
菜单栏顶行后缀标当前模型：·本地 / ·Gemini。

数据与设置全部走本机 server.py 的 API (http://127.0.0.1:8899)。

热键说明：macOS 全局鼠标键需要“辅助功能”授权（一次性，Thompson 在
系统设置 -> 隐私与安全性 -> 辅助功能里勾上本程序的 Python 解释器）。
未授权时热键显示“未授权”，菜单栏点按录音仍可用。
"""
import asyncio
import json
import os
import subprocess
import sys
import threading
import time
import urllib.request
from pathlib import Path

import rumps

API = "http://127.0.0.1:8899"
FFMPEG = None
try:
    from imageio_ffmpeg import get_ffmpeg_exe
    FFMPEG = get_ffmpeg_exe()
except Exception:
    FFMPEG = "ffmpeg"

HOME = Path.home()
LOG = HOME / "voice-inbox" / "menubar.log"


def log(*a):
    try:
        with open(LOG, "a", encoding="utf-8") as f:
            f.write(f"[{time.strftime('%H:%M:%S')}] " + " ".join(str(x) for x in a) + "\n")
    except Exception:
        pass
    print(*a, flush=True)


def api(method, path, body=None):
    # Bypass the macOS system proxy (Shadowrocket 127.0.0.1:1082): it makes
    # urllib route even localhost through the proxy, which drops the call.
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    req = urllib.request.Request(
        API + path, method=method,
        data=json.dumps(body).encode() if body is not None else None,
        headers={"Content-Type": "application/json"})
    with opener.open(req, timeout=15) as r:
        return json.loads(r.read().decode("utf-8"))


def play_sound():
    try:
        subprocess.Popen(["afplay", "/System/Library/Sounds/Pop.aiff"],
                         stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    except Exception:
        pass


class MacRecorder:
    """Mac-side recording: ffmpeg avfoundation mic -> opus/webm -> /ws."""

    def __init__(self, on_done):
        self.on_done = on_done
        self.thread = None
        self.stop_flag = threading.Event()
        self.ffmpeg = None
        self.ws_done = None

    def start(self):
        if self.thread and self.thread.is_alive():
            return False
        self.stop_flag.clear()
        self.thread = threading.Thread(target=self._run, daemon=True)
        self.thread.start()
        return True

    def stop(self):
        self.stop_flag.set()
        if self.ffmpeg:
            try:
                self.ffmpeg.terminate()
            except Exception:
                pass
        if self.thread:
            self.thread.join(timeout=20)

    def _run(self):
        loop = asyncio.new_event_loop()
        asyncio.set_event_loop(loop)
        try:
            loop.run_until_complete(self._stream())
        except Exception as e:
            log("recorder error:", e)
        finally:
            loop.close()
            self.on_done()

    async def _stream(self):
        import aiohttp
        # NOTE: ffmpeg's webm muxer buffers everything when writing to a
        # pipe (0 bytes out after 8s, verified 2026-12-11), but flushes
        # promptly to a file. So capture to a temp file and stream the
        # file's growing bytes to the server instead of piping stdout.
        tmp = f"/tmp/menubar_rec_{int(time.time())}.webm"
        self.ffmpeg = subprocess.Popen(
            [FFMPEG, "-f", "avfoundation", "-i", ":0",
             "-c:a", "libopus", "-b:a", "32k", "-f", "webm", tmp],
            stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        async with aiohttp.ClientSession() as sess:
            async with sess.ws_connect(API.replace("http", "ws") + "/ws") as ws:
                await ws.send_json({"type": "start",
                                    "mime": "audio/webm;codecs=opus"})
                loop = asyncio.get_running_loop()
                q = asyncio.Queue()

                def pump():
                    # Tail the growing file and feed new bytes to the WS.
                    # Ends only when ffmpeg has exited AND the file is
                    # fully drained, so no tail bytes are lost.
                    pos = 0
                    try:
                        while True:
                            try:
                                cur = os.path.getsize(tmp)
                            except OSError:
                                cur = pos
                            if cur > pos:
                                with open(tmp, "rb") as f:
                                    f.seek(pos)
                                    chunk = f.read(cur - pos)
                                pos = cur
                                if chunk:
                                    loop.call_soon_threadsafe(q.put_nowait, chunk)
                            if self.ffmpeg.poll() is not None:
                                break
                            time.sleep(0.1)
                    except Exception as e:
                        log("file pump error:", e)
                    finally:
                        loop.call_soon_threadsafe(q.put_nowait, None)

                t = threading.Thread(target=pump, daemon=True)
                t.start()
                # stream live until stop is requested
                while not self.stop_flag.is_set():
                    try:
                        chunk = await asyncio.wait_for(q.get(), timeout=0.2)
                    except asyncio.TimeoutError:
                        continue
                    if chunk is None:
                        break
                    await ws.send_bytes(chunk)
                try:
                    self.ffmpeg.terminate()
                except Exception:
                    pass
                try:
                    self.ffmpeg.wait(timeout=5)
                except Exception:
                    try:
                        self.ffmpeg.kill()
                    except Exception:
                        pass
                # drain whatever the pump queued after ffmpeg exited
                while True:
                    try:
                        chunk = await asyncio.wait_for(q.get(), timeout=5)
                    except asyncio.TimeoutError:
                        break
                    if chunk is None:
                        break
                    await ws.send_bytes(chunk)
                log("recorded file bytes:",
                    os.path.getsize(tmp) if os.path.exists(tmp) else -1)
                await asyncio.sleep(1.0)  # let trailing silence flush via VAD
                await ws.send_json({"type": "stop"})
                try:
                    async for msg in ws:
                        if msg.type == aiohttp.WSMsgType.TEXT:
                            m = json.loads(msg.data)
                            if m.get("type") == "done":
                                self.ws_done = m
                                log("record done:", m)
                                break
                        elif msg.type in (aiohttp.WSMsgType.CLOSE,
                                          aiohttp.WSMsgType.ERROR):
                            break
                except Exception as e:
                    log("done wait error:", e)
        try:
            err = self.ffmpeg.stderr.read() or b""
        except Exception:
            err = b""
        rc = self.ffmpeg.poll()
        log("ffmpeg exit:", rc, "stderr tail:",
            err.decode("utf-8", "ignore")[-300:] if err else "")
        try:
            os.unlink(tmp)
        except OSError:
            pass


class VoiceMenuBar(rumps.App):
    def __init__(self):
        super().__init__("口喷", title="🎙 …")
        self.recording = False
        self.ptt_active = False
        self._ptt_timer = None
        self._ptt_down_at = 0.0
        self.recorder = MacRecorder(on_done=self._on_recorder_done)
        self.hotkey_ok = False
        self._recent_keys = []

        self.rec_item = rumps.MenuItem("● 开始录音", callback=self.toggle_record)
        self.retrans_item = rumps.MenuItem("高精度重转上一条并复制",
                                           callback=self.retranscribe_last)
        self.today_item = rumps.MenuItem("打开今日语料",
                                         callback=self.open_today_corpus)
        self.all_item = rumps.MenuItem("打开全部语料文件夹",
                                       callback=self.open_corpus_dir)
        self.polish_item = rumps.MenuItem("智能润色", callback=self.toggle_setting)
        self.polish_item._key = "polish"
        self.record_only_item = rumps.MenuItem("只录不整理", callback=self.toggle_setting)
        self.record_only_item._key = "record_only"
        self.punct_item = rumps.MenuItem("去句末 ，。保留 ? !", callback=self.toggle_setting)
        self.punct_item._key = "strip_trailing_punct"
        self.sound_item = rumps.MenuItem("交互提示音", callback=self.toggle_setting)
        self.sound_item._key = "sound"
        self.hotkey_item = rumps.MenuItem("热键 Mouse4：检测中…", callback=self.open_accessibility)
        self.model_local_item = rumps.MenuItem("模型：本地 Qwen2.5-7B",
                                               callback=lambda _: self.set_model("local"))
        self.model_gemini_item = rumps.MenuItem("模型：Gemini 3 Flash Preview",
                                                callback=lambda _: self.set_model("gemini"))
        self.vocab_item = rumps.MenuItem("编辑专属词库 vocab.txt",
                                         callback=lambda _: self.edit_file("vocab.txt"))
        self.prompt_item = rumps.MenuItem("编辑系统提示词 prompt.txt",
                                          callback=lambda _: self.edit_file("prompt.txt"))
        self.board_item = rumps.MenuItem("打开看板", callback=self.open_board)
        self.quit_item = rumps.MenuItem("退出", callback=self.quit_app)
        self._recent_items = []
        self._recent_parent = rumps.MenuItem("最近转写")
        self.menu = [
            self.rec_item,
            None,
            self._recent_parent,
            self.retrans_item,
            self.today_item,
            self.all_item,
            None,
            self.polish_item,
            self.record_only_item,
            self.punct_item,
            self.sound_item,
            self.hotkey_item,
            None,
            self.model_local_item,
            self.model_gemini_item,
            None,
            self.vocab_item,
            self.prompt_item,
            self.board_item,
            None,
            self.quit_item,
        ]
        self._refresh_settings()
        self._refresh_model()
        self._setup_hotkey()
        self.timer = rumps.Timer(self.refresh, 5)
        self.timer.start()
        self.refresh(None)

    # ---- settings / stats ----
    def _refresh_settings(self):
        try:
            s = api("GET", "/api/settings")
            for item in (self.polish_item, self.record_only_item,
                         self.punct_item, self.sound_item):
                item.state = bool(s.get(item._key))
        except Exception as e:
            log("settings fetch failed:", e)

    def toggle_setting(self, sender):
        try:
            s = api("POST", "/api/settings", {sender._key: not sender.state})
            sender.state = bool(s.get(sender._key))
        except Exception as e:
            log("settings save failed:", e)
            rumps.notification("口喷", "设置保存失败", str(e)[:100])

    # ---- model switch (local Qwen <-> Gemini cloud) ----
    def _refresh_model(self):
        try:
            st = api("GET", "/api/model-status")
        except Exception as e:
            log("model status fetch failed:", e)
            return
        cur = st.get("model", "local")
        self._model = cur
        self.model_local_item.state = (cur == "local")
        self.model_gemini_item.state = (cur == "gemini")
        if st.get("gemini_configured"):
            self.model_gemini_item.title = "模型：Gemini 3 Flash Preview（云端）"
        else:
            self.model_gemini_item.title = "模型：Gemini 3 Flash Preview（未配 key）"

    def set_model(self, name):
        try:
            st = api("GET", "/api/model-status")
        except Exception as e:
            rumps.notification("口喷", "连不上服务", str(e)[:100])
            return
        if name == "gemini" and not st.get("gemini_configured"):
            rumps.notification(
                "口喷", "Gemini key 未配置",
                "把 key 单独写一行存进 ~/VoiceInbox/.gemini_key，"
                "再点一次切换。不要把 key 贴到聊天里。")
            log("model switch to gemini refused: no key configured")
            return
        try:
            api("POST", "/api/settings", {"model": name})
        except Exception as e:
            msg = str(e)[:100]
            try:
                import urllib.error
                if isinstance(e, urllib.error.HTTPError):
                    msg = json.loads(e.read().decode("utf-8")).get("error", msg)[:100]
            except Exception:
                pass
            rumps.notification("口喷", "切换失败", msg)
            log("model switch failed:", e)
            return
        self._refresh_model()
        self.refresh(None)
        if name == "gemini":
            rumps.notification("口喷", "模型已切到 Gemini 3 Flash Preview",
                               "云端处理：音频/文本会发给 Google，结果存回 Mac 本地。")
        else:
            rumps.notification("口喷", "模型已切回本地 Qwen2.5-7B", "不出 Mac。")
        log("model switched to:", name)

    def refresh(self, _):
        try:
            st = api("GET", "/api/stats")
            t, tot = st["today"], st["total"]
            suffix = " ·Gemini" if getattr(self, "_model", "local") == "gemini" else " ·本地"
            new_title = (f"🎙 今日{t['count']}条·{t['chars']}字·"
                         f"累计{tot['chars']}字{suffix}")
            if new_title != getattr(self, "_last_title", None):
                self._last_title = new_title
                log("title set:", new_title)
            self.title = new_title
        except Exception:
            self.title = "🎙 口喷（服务未连）"
        self._refresh_recent()
        self._refresh_model()

    def _refresh_recent(self):
        try:
            items = api("GET", "/api/recent?limit=10")
        except Exception:
            return
        keys = [(i["date"], i["id"]) for i in items]
        if keys == self._recent_keys:
            return
        self._recent_keys = keys
        submenu = []
        for it in items:
            label = f"{it['date'][5:]} {it['id'][:2]}:{it['id'][2:4]} · {it['title'][:14]}"
            sub = rumps.MenuItem(label)
            sub.add(rumps.MenuItem(
                "复制原文",
                callback=lambda _, d=it["date"], s=it["id"]: self.copy_raw(d, s)))
            sub.add(rumps.MenuItem(
                "重转整理",
                callback=lambda _, d=it["date"], s=it["id"]: self.retidy(d, s)))
            sub.add(rumps.MenuItem(
                "打开对照",
                callback=lambda _, d=it["date"], s=it["id"]: self.open_session(d, s)))
            submenu.append(sub)
        if not submenu:
            submenu = [rumps.MenuItem("（暂无会话）")]
        # NOTE: rumps MenuItem.clear() crashes when the submenu NSMenu was
        # never created, so remove children one by one instead (safe: the
        # submenu exists once the first child was added).
        for k in list(self._recent_parent.keys()):
            del self._recent_parent[k]
        for m in submenu:
            self._recent_parent.add(m)
        log("recent menu rebuilt:", len(submenu), "items")

    # ---- recording ----
    def _on_recorder_done(self):
        self.recording = False
        self.ptt_active = False
        self.rec_item.title = "● 开始录音"
        self.refresh(None)

    def toggle_record(self, _):
        if self.recording:
            self.stop_recording()
        else:
            self.start_recording()

    def start_recording(self):
        if self.recording:
            return
        if not self.recorder.start():
            return
        self.recording = True
        self.rec_item.title = "■ 停止录音"
        if self._sound_on():
            play_sound()
        log("recording started (menu)")

    def stop_recording(self):
        if not self.recording:
            return
        threading.Thread(target=self._stop_async, daemon=True).start()

    def _stop_async(self):
        self.recorder.stop()
        if self._sound_on():
            play_sound()
        log("recording stopped (menu)")

    def _sound_on(self):
        try:
            return bool(api("GET", "/api/settings").get("sound", True))
        except Exception:
            return True

    # ---- hotkey (Mouse4 via CGEventTap) ----
    def _setup_hotkey(self):
        try:
            from Quartz import (
                CGEventTapCreate, CGEventTapEnable, CFMachPortCreateRunLoopSource,
                CFRunLoopAddSource, CFRunLoopGetCurrent, CFRunLoopRun,
                kCGSessionEventTap, kCGHeadInsertEventTap, kCGEventTapOptionDefault,
                kCGEventOtherMouseDown, kCGEventOtherMouseUp,
                kCGMouseEventButtonNumber, CGEventGetIntegerValueField,
            )
            from CoreFoundation import kCFRunLoopCommonModes
        except Exception as e:
            log("Quartz import failed, hotkey disabled:", e)
            self.hotkey_item.title = "热键 Mouse4：不可用（缺 Quartz）"
            return
        mask = (1 << kCGEventOtherMouseDown) | (1 << kCGEventOtherMouseUp)

        def callback(proxy, etype, event, refcon):
            try:
                btn = CGEventGetIntegerValueField(event, kCGMouseEventButtonNumber)
            except Exception:
                return event
            if btn != 3:  # Mouse4 = button index 3
                return event
            if etype == kCGEventOtherMouseDown:
                self._ptt_down_at = time.time()
                if self._ptt_timer:
                    self._ptt_timer.cancel()
                self._ptt_timer = threading.Timer(0.45, self._ptt_begin)
                self._ptt_timer.start()
            elif etype == kCGEventOtherMouseUp:
                if self._ptt_timer:
                    self._ptt_timer.cancel()
                    self._ptt_timer = None
                if self.ptt_active:
                    self.stop_recording()
                    self.ptt_active = False
                else:
                    self.toggle_record(None)
            return event

        tap = CGEventTapCreate(kCGSessionEventTap, kCGHeadInsertEventTap,
                               kCGEventTapOptionDefault, mask, callback, None)
        if tap is None:
            log("CGEventTapCreate returned NULL: no Accessibility permission")
            self.hotkey_item.title = "热键 Mouse4：未授权（点我去授权）"
            return
        self.hotkey_ok = True
        self.hotkey_item.title = "热键 Mouse4：已启用（短按切换 / 长按对讲）"
        src = CFMachPortCreateRunLoopSource(None, tap, 0)
        CFRunLoopAddSource(CFRunLoopGetCurrent(), src, kCFRunLoopCommonModes)
        CGEventTapEnable(tap, True)
        threading.Thread(target=CFRunLoopRun, daemon=True).start()
        log("hotkey tap installed (Mouse4)")

    def _ptt_begin(self):
        self._ptt_timer = None
        if not self.recording:
            self.ptt_active = True
            self.start_recording()
            log("PTT begin (long-press Mouse4)")

    def open_accessibility(self, _):
        if self.hotkey_ok:
            rumps.notification("口喷", "热键已启用",
                               "Mouse4 短按切换录音，长按对讲。")
            return
        subprocess.Popen(["open",
                          "x-apple.systempreferences:com.apple.preference.security"
                          "?Privacy_Accessibility"])
        rumps.notification("口喷", "热键需要授权",
                           "在“隐私与安全性 → 辅助功能”里勾上本程序的 Python，"
                           "然后重启菜单栏。")

    # ---- actions ----
    def copy_raw(self, date, sid):
        try:
            api("POST", f"/api/session/{date}/{sid}/copy-raw")
            rumps.notification("口喷", "原文已复制", f"{date} {sid}")
        except Exception as e:
            rumps.notification("口喷", "复制失败", str(e)[:100])

    def retidy(self, date, sid):
        try:
            api("POST", f"/api/session/{date}/{sid}/retidy")
            rumps.notification("口喷", "已重新整理", f"{date} {sid}")
            self.refresh(None)
        except Exception as e:
            rumps.notification("口喷", "重整失败", str(e)[:100])

    def retranscribe_last(self, _):
        try:
            items = api("GET", "/api/recent?limit=1")
            if not items:
                rumps.notification("口喷", "没有会话", "还没有录音。")
                return
            it = items[0]
            api("POST", f"/api/session/{it['date']}/{it['id']}/retranscribe")
            rumps.notification("口喷", "已高精度重转并复制原文",
                               f"{it['date']} {it['id']}")
            self.refresh(None)
        except Exception as e:
            rumps.notification("口喷", "重转失败", str(e)[:100])

    def open_session(self, date, sid):
        subprocess.Popen(["open", f"{API}/session?d={date}&id={sid}"])

    def open_today_corpus(self, _):
        today = time.strftime("%Y-%m-%d")
        p = HOME / "VoiceInbox" / "corpus" / f"{today}.md"
        if not p.exists():
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_text(f"# 语料 {today}\n\n（今天还没有会话）\n", encoding="utf-8")
        subprocess.Popen(["open", "-a", "TextEdit", str(p)])

    def open_corpus_dir(self, _):
        d = HOME / "VoiceInbox" / "corpus"
        d.mkdir(parents=True, exist_ok=True)
        subprocess.Popen(["open", str(d)])

    def edit_file(self, name):
        p = HOME / "VoiceInbox" / name
        subprocess.Popen(["open", "-a", "TextEdit", str(p)])

    def open_board(self, _):
        subprocess.Popen(["open", f"{API}/board"])

    def quit_app(self, _):
        if self.recording:
            self.recorder.stop()
        rumps.quit()


if __name__ == "__main__":
    log("menubar starting")
    VoiceMenuBar().run()
