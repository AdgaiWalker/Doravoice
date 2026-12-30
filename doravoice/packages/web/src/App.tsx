import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import type {
  DoraVoiceUtterance,
  StatsLedger,
  UtteranceDevice,
} from '@doravoice/core/types';
import { WebAudioCapture, type RawArchiveCapture } from './audio/recorder.ts';
import { WakeLockManager } from './audio/wakeLock.ts';
import { OfflineUtteranceQueue } from './offline/offlineQueue.ts';
import { DoraVoiceWsClient } from './ws/streamClient.ts';

const TOKEN_STORAGE_KEY = 'doravoice_gateway_token';
const REFINE_MODE_KEY = 'doravoice_refine_mode';
const RAW_CAPTURE_KEY = 'doravoice_raw_capture';
const ECHO_CANCEL_KEY = 'doravoice_echo_cancel';

function prefersWavPlayback(): boolean {
  if (typeof navigator === 'undefined' || typeof document === 'undefined') return false;
  if (/iPhone|iPad|iPod/i.test(navigator.userAgent)) return true;
  const audio = document.createElement('audio');
  return audio.canPlayType('audio/ogg; codecs="opus"') === '';
}

function detectWebDevice(): UtteranceDevice {
  const ua = typeof navigator !== 'undefined' ? navigator.userAgent : '';
  const isIPhone = /iPhone/i.test(ua);
  const isIPad = /iPad/i.test(ua);
  const isMobile = /Android|iPhone|iPad|Mobile/i.test(ua);
  const k80Match = /24117RK2CC|Redmi|K80/i.test(ua);
  if (isIPhone) {
    return {
      kind: 'mobile_web',
      model: /CriOS/i.test(ua) ? 'iPhone Chrome' : 'iPhone Safari',
    };
  }
  if (isIPad) {
    return {
      kind: 'mobile_web',
      model: 'iPad Safari',
    };
  }
  return {
    kind: isMobile ? 'mobile_web' : 'desktop_web',
    model: k80Match ? 'Redmi K80 Chrome' : isMobile ? 'Mobile Browser' : 'Desktop Browser',
  };
}

function formatDurationMs(ms: number): string {
  const totalSec = Math.max(0, Math.round(ms / 1000));
  const min = Math.floor(totalSec / 60);
  const sec = totalSec % 60;
  return min > 0 ? `${min}m${sec.toString().padStart(2, '0')}s` : `${sec}s`;
}

function formatClock(iso: string): string {
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toLocaleTimeString('zh-CN', { hour12: false });
}

export function App() {
  const dialogId = useId();
  const searchInputId = useId();
  const tokenInputId = useId();

  const [token, setToken] = useState<string>(() => {
    if (typeof window === 'undefined') return '';
    const params = new URLSearchParams(window.location.search);
    const qrToken = params.get('token')?.trim();
    if (qrToken) {
      localStorage.setItem(TOKEN_STORAGE_KEY, qrToken);
      params.delete('token');
      const nextSearch = params.toString();
      const nextUrl = `${window.location.pathname}${nextSearch ? `?${nextSearch}` : ''}${window.location.hash}`;
      window.history.replaceState({}, '', nextUrl);
      return qrToken;
    }
    return localStorage.getItem(TOKEN_STORAGE_KEY) ?? '';
  });
  const [tokenDraft, setTokenDraft] = useState<string>(token);

  const [refineMode, setRefineMode] = useState<'local_only' | 'cloud_with_local_fallback'>(() => {
    if (typeof window === 'undefined') return 'local_only';
    const saved = localStorage.getItem(REFINE_MODE_KEY);
    return saved === 'cloud_with_local_fallback' ? 'cloud_with_local_fallback' : 'local_only';
  });
  const [rawAudioCapture, setRawAudioCapture] = useState<boolean>(() => {
    if (typeof window === 'undefined') return true;
    const saved = localStorage.getItem(RAW_CAPTURE_KEY);
    return saved !== 'false';
  });
  const [echoCancellation, setEchoCancellation] = useState<boolean>(() => {
    if (typeof window === 'undefined') return false;
    return localStorage.getItem(ECHO_CANCEL_KEY) === 'true';
  });

  const [online, setOnline] = useState<boolean>(() =>
    typeof navigator !== 'undefined' ? navigator.onLine : true,
  );
  const [wsConnected, setWsConnected] = useState(false);
  const [recordingState, setRecordingState] = useState<'idle' | 'recording' | 'settling'>('idle');
  const [wakeLockActive, setWakeLockActive] = useState(false);
  const [rmsDbfs, setRmsDbfs] = useState<number>(-60);

  const [committedPrefix, setCommittedPrefix] = useState<string>('');
  const [provisionalText, setProvisionalText] = useState<string>('');
  const [lastFinal, setLastFinal] = useState<DoraVoiceUtterance | null>(null);
  const [stats, setStats] = useState<StatsLedger | null>(null);
  const [degradedLocal, setDegradedLocal] = useState(false);

  const [pendingCount, setPendingCount] = useState<number>(0);
  const [syncingOffline, setSyncingOffline] = useState<boolean>(false);
  const [statusNotice, setStatusNotice] = useState<string>('');
  const [copiedId, setCopiedId] = useState<string | null>(null);

  const [searchQuery, setSearchQuery] = useState<string>('');
  const [utterances, setUtterances] = useState<DoraVoiceUtterance[]>([]);
  const [loadingHistory, setLoadingHistory] = useState<boolean>(false);
  const [audioUrls, setAudioUrls] = useState<Record<string, string>>({});
  const [loadingAudioId, setLoadingAudioId] = useState<string | null>(null);
  const [asrMode, setAsrMode] = useState<string>('qwen3_local');
  const [dashscopeConfigured, setDashscopeConfigured] = useState<boolean>(false);
  const [switchingAsr, setSwitchingAsr] = useState<boolean>(false);

  const settingsDialogRef = useRef<HTMLDialogElement | null>(null);
  const offlineQueueRef = useRef<OfflineUtteranceQueue | null>(null);
  const wakeLockRef = useRef<WakeLockManager | null>(null);
  const captureRef = useRef<WebAudioCapture | null>(null);
  const wsClientRef = useRef<DoraVoiceWsClient | null>(null);
  const activeStreamingRef = useRef<boolean>(false);
  const pendingRawArchiveRef = useRef<RawArchiveCapture | null>(null);
  const lastCompositionEndRef = useRef<number | null>(null);

  const deviceInfo = useMemo(() => detectWebDevice(), []);

  if (!offlineQueueRef.current) {
    offlineQueueRef.current = new OfflineUtteranceQueue();
  }
  if (!wakeLockRef.current) {
    wakeLockRef.current = new WakeLockManager({
      onStateChange: (active) => setWakeLockActive(active),
    });
  }

  const refreshPendingCount = useCallback(async () => {
    const q = offlineQueueRef.current;
    if (!q) return;
    try {
      const n = await q.count();
      setPendingCount(n);
    } catch {
      // ignore
    }
  }, []);

  const authHeaders = useCallback((): Record<string, string> => {
    return token ? { Authorization: `Bearer ${token}` } : {};
  }, [token]);

  const fetchStats = useCallback(async () => {
    if (!token || !online) return;
    try {
      const res = await fetch('/api/v1/stats', { headers: authHeaders() });
      if (res.ok) {
        const data = (await res.json()) as
          | StatsLedger
          | { ok?: boolean; stats?: StatsLedger };
        const unwrapped =
          'stats' in data && data.stats ? data.stats : (data as StatsLedger);
        setStats(unwrapped);
      }
    } catch {
      // ignore offline
    }
  }, [token, online, authHeaders]);

  const fetchHistory = useCallback(
    async (queryStr?: string) => {
      if (!token || !online) return;
      setLoadingHistory(true);
      try {
        const q = (queryStr ?? searchQuery).trim();
        const url = q
          ? `/api/v1/search?q=${encodeURIComponent(q)}&limit=30`
          : `/api/v1/latest?count=20`;
        const res = await fetch(url, { headers: authHeaders() });
        if (res.status === 401 || res.status === 403) {
          setStatusNotice('鉴权失败：请检查 Bearer Token');
          return;
        }
        if (res.ok) {
          const data = (await res.json()) as
            | DoraVoiceUtterance[]
            | { items?: DoraVoiceUtterance[]; utterances?: DoraVoiceUtterance[] };
          const list = Array.isArray(data)
            ? data
            : (data.items ?? data.utterances ?? []);
          setUtterances(list);
        }
      } catch {
        // ignore offline
      } finally {
        setLoadingHistory(false);
      }
    },
    [token, online, searchQuery, authHeaders],
  );

  const drainOfflineQueue = useCallback(async () => {
    const q = offlineQueueRef.current;
    if (!q || !token || !online) return;
    const count = await q.count();
    if (count === 0) {
      setPendingCount(0);
      return;
    }
    setSyncingOffline(true);
    try {
      const result = await q.drain({
        token,
        onItemSuccess: () => {
          void refreshPendingCount();
        },
      });
      await refreshPendingCount();
      if (result.uploaded > 0) {
        setStatusNotice(`已补传 ${result.uploaded} 条离线语音（保留原录制时间戳）`);
        void fetchStats();
        void fetchHistory();
      }
    } finally {
      setSyncingOffline(false);
    }
  }, [token, online, refreshPendingCount, fetchStats, fetchHistory]);

  // Initialize queue & Service Worker
  useEffect(() => {
    void refreshPendingCount();
    if (typeof navigator !== 'undefined' && 'serviceWorker' in navigator) {
      navigator.serviceWorker.register('/sw.js').catch(() => undefined);
    }
  }, [refreshPendingCount]);

  // Online / offline & visibility wake-lock re-acquire
  useEffect(() => {
    const handleOnline = () => {
      setOnline(true);
      void drainOfflineQueue();
    };
    const handleOffline = () => {
      setOnline(false);
      setWsConnected(false);
    };
    const handleVisibility = () => {
      if (document.visibilityState === 'visible') {
        void wakeLockRef.current?.reacquireIfActive();
      }
    };
    window.addEventListener('online', handleOnline);
    window.addEventListener('offline', handleOffline);
    document.addEventListener('visibilitychange', handleVisibility);
    return () => {
      window.removeEventListener('online', handleOnline);
      window.removeEventListener('offline', handleOffline);
      document.removeEventListener('visibilitychange', handleVisibility);
    };
  }, [drainOfflineQueue]);

  const fetchAsrSettings = useCallback(async () => {
    if (!token || !online) return;
    try {
      const res = await fetch('/api/v1/settings/asr', { headers: authHeaders() });
      if (res.ok) {
        const data = (await res.json()) as {
          active_mode?: string;
          dashscope_configured?: boolean;
        };
        if (data.active_mode) setAsrMode(data.active_mode);
        setDashscopeConfigured(Boolean(data.dashscope_configured));
      }
    } catch {
      // ignore offline
    }
  }, [token, online, authHeaders]);

  const switchAsrMode = useCallback(
    async (mode: 'qwen3_local' | 'dashscope_qwen31') => {
      if (!token || !online) return;
      if (mode === 'dashscope_qwen31' && !dashscopeConfigured) {
        setStatusNotice('请先在 Mac 顶部菜单栏点「配置阿里百炼 API Key…」填写密钥');
        return;
      }
      setSwitchingAsr(true);
      try {
        const res = await fetch('/api/v1/settings/asr', {
          method: 'POST',
          headers: { ...authHeaders(), 'Content-Type': 'application/json' },
          body: JSON.stringify({ mode }),
        });
        if (res.ok) {
          const data = (await res.json()) as {
            active_mode?: string;
            dashscope_configured?: boolean;
          };
          if (data.active_mode) setAsrMode(data.active_mode);
          setDashscopeConfigured(Boolean(data.dashscope_configured));
          setStatusNotice(
            mode === 'dashscope_qwen31'
              ? '已切换到云端阿里 Qwen-Audio-3.1-ASR'
              : '已切换到本地免费 Qwen3-ASR-0.6B',
          );
        }
      } catch {
        setStatusNotice('切换识别引擎失败，请稍后重试');
      } finally {
        setSwitchingAsr(false);
      }
    },
    [token, online, dashscopeConfigured, authHeaders],
  );

  // Fetch initial stats/history and trigger offline drain when token or online state changes
  useEffect(() => {
    if (token && online) {
      void fetchStats();
      void fetchHistory('');
      void fetchAsrSettings();
      void drainOfflineQueue();
    }
  }, [token, online, fetchStats, fetchHistory, fetchAsrSettings, drainOfflineQueue]);

  const ensureWsClient = useCallback((): DoraVoiceWsClient => {
    if (!wsClientRef.current) {
      wsClientRef.current = new DoraVoiceWsClient({
        token,
        authMode: 'protocol',
        callbacks: {
          onAuthOk: () => {
            setWsConnected(true);
          },
          onOpen: () => {
            setWsConnected(true);
          },
          onProvisional: (frame) => {
            setCommittedPrefix(frame.committed_prefix);
            setProvisionalText(frame.provisional_text);
          },
          onCommitted: (frame) => {
            setCommittedPrefix(frame.committed_prefix);
            setProvisionalText('');
            setDegradedLocal(frame.degraded_to_local);
          },
          onFinal: (frame) => {
            setCommittedPrefix(frame.utterance.clean_text);
            setProvisionalText('');
            setLastFinal(frame.utterance);
            setStats(frame.stats);
            setDegradedLocal(frame.degraded_to_local);
            setRecordingState('idle');
            setUtterances((prev) => [
              frame.utterance,
              ...prev.filter((u) => u.id !== frame.utterance.id),
            ]);
            // Silently upgrade hot archive to 48kHz / audio / 48kbps Opus VBR when available
            const rawArch = pendingRawArchiveRef.current;
            pendingRawArchiveRef.current = null;
            if (rawArch && token && online && rawArch.pcm16Bytes.byteLength >= 320) {
              const rawCopy = new Uint8Array(rawArch.pcm16Bytes.byteLength);
              rawCopy.set(rawArch.pcm16Bytes);
              void fetch(`/api/v1/audio/${encodeURIComponent(frame.utterance.id)}/upgrade`, {
                method: 'POST',
                headers: {
                  Authorization: `Bearer ${token}`,
                  'Content-Type': 'application/octet-stream',
                  'X-Sample-Rate': String(rawArch.sampleRate),
                  'X-Capture-Profile': JSON.stringify(rawArch.captureProfile),
                },
                body: rawCopy.buffer,
              })
                .then(async (res) => {
                  if (!res.ok) return;
                  const data = (await res.json()) as { ok: boolean; utterance?: DoraVoiceUtterance };
                  if (data.ok && data.utterance) {
                    const upgraded = data.utterance;
                    setUtterances((prev) =>
                      prev.map((u) => (u.id === upgraded.id ? upgraded : u)),
                    );
                    setLastFinal((curr) => (curr?.id === upgraded.id ? upgraded : curr));
                  }
                })
                .catch(() => undefined);
            }
          },
          onStatsUpdate: (nextStats) => {
            setStats(nextStats);
          },
          onCancelled: () => {
            setProvisionalText('');
            setRecordingState('idle');
          },
          onError: (err) => {
            setStatusNotice(err.message);
            if (err.fatal) {
              setRecordingState('idle');
            }
          },
          onClose: () => {
            setWsConnected(false);
          },
        },
      });
    } else {
      wsClientRef.current.setToken(token);
    }
    return wsClientRef.current;
  }, [token]);

  const startRecording = useCallback(async () => {
    if (recordingState !== 'idle') return;
    if (!token) {
      setTokenDraft('');
      settingsDialogRef.current?.showModal();
      setStatusNotice('请先配对或输入 Gateway Bearer Token');
      return;
    }

    setStatusNotice('');
    setCommittedPrefix('');
    setProvisionalText('');
    setLastFinal(null);
    setDegradedLocal(false);
    setRecordingState('recording');

    const client = ensureWsClient();

    // Create and synchronously prime AudioContext inside the tap gesture before any await
    // so iOS Safari does not leave AudioContext suspended after WS connect.
    pendingRawArchiveRef.current = null;
    const capture = new WebAudioCapture({
      wakeLock: wakeLockRef.current ?? undefined,
      rawAudioCapture,
      echoCancellation,
      onLevel: (db) => setRmsDbfs(db),
      onPcmChunk: (chunk) => {
        if (activeStreamingRef.current && client.isConnected()) {
          client.sendAudioChunk(
            chunk.seq,
            chunk.pcm16Bytes,
            chunk.rmsDbfs,
            chunk.capturedAtMs,
          );
        }
      },
    });
    captureRef.current = capture;
    capture.primeAudioContext();

    let streamingReady = false;
    if (online) {
      try {
        await client.connect();
        streamingReady = true;
      } catch {
        streamingReady = false;
      }
    }
    activeStreamingRef.current = streamingReady;

    try {
      const { t_start } = await capture.start();
      if (streamingReady && client.isConnected()) {
        client.start({
          t_start,
          device: deviceInfo,
          scene: {
            state: 'remote_mobile',
            app_id: '',
            app_name: '',
            window_title: '',
          },
          mode: 'web',
          refine_mode: refineMode,
        });
      } else {
        setStatusNotice('离线录制模式：已锁定物理时间 t_start，停录后存入 IndexedDB');
      }
    } catch (err) {
      captureRef.current = null;
      void capture.cancel();
      setRecordingState('idle');
      setStatusNotice(
        err instanceof Error ? `麦克风启动失败: ${err.message}` : '麦克风启动失败',
      );
    }
  }, [recordingState, token, online, ensureWsClient, deviceInfo, refineMode]);

  const stopRecording = useCallback(async () => {
    if (recordingState !== 'recording') return;
    setRecordingState('settling');

    const capture = captureRef.current;
    captureRef.current = null;
    if (!capture) {
      setRecordingState('idle');
      return;
    }

    const recorded = await capture.stop();
    const client = wsClientRef.current;

    if (activeStreamingRef.current && client && client.isConnected()) {
      pendingRawArchiveRef.current = recorded.rawArchive ?? null;
      client.stop(recorded.t_end, 'archived_web');
      // Fallback timeout if server final takes too long
      window.setTimeout(() => {
        setRecordingState((curr) => (curr === 'settling' ? 'idle' : curr));
      }, 2500);
      return;
    }

    // Offline or WS dropped mid-recording -> queue locally with exact t_start & t_end
    const queue = offlineQueueRef.current;
    if (queue) {
      await queue.enqueue({
        t_start: recorded.t_start,
        t_end: recorded.t_end,
        audio_blob: recorded.blob,
        audio_format: recorded.audioFormat,
        device: deviceInfo,
        scene: {
          state: 'remote_mobile',
          app_id: '',
          app_name: '',
          window_title: '',
        },
      });
      await refreshPendingCount();
      setStatusNotice('已存入本地 IndexedDB 离线队列，联网后将按原时间顺序自动补传');
      if (navigator.onLine) {
        void drainOfflineQueue();
      }
    }
    setRecordingState('idle');
  }, [recordingState, deviceInfo, refreshPendingCount, drainOfflineQueue]);

  const cancelRecording = useCallback(async () => {
    if (recordingState !== 'recording') return;
    const capture = captureRef.current;
    captureRef.current = null;
    if (capture) {
      await capture.cancel();
    }
    if (activeStreamingRef.current && wsClientRef.current?.isConnected()) {
      wsClientRef.current.cancel('user_cancel');
    }
    setCommittedPrefix('');
    setProvisionalText('');
    setRecordingState('idle');
    setStatusNotice('已取消本次口述（未落盘）');
  }, [recordingState]);

  const copyText = useCallback(async (text: string, id: string) => {
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      setCopiedId(id);
      window.setTimeout(() => {
        setCopiedId((curr) => (curr === id ? null : curr));
      }, 1600);
    } catch {
      setStatusNotice('剪贴板写入受限，请长按文本复制');
    }
  }, []);

  const playAudio = useCallback(
    async (utteranceId: string) => {
      if (audioUrls[utteranceId]) return;
      if (!token) return;
      setLoadingAudioId(utteranceId);
      try {
        const query = prefersWavPlayback() ? '?format=wav' : '';
        const res = await fetch(`/api/v1/audio/${encodeURIComponent(utteranceId)}${query}`, {
          headers: authHeaders(),
        });
        if (!res.ok) {
          setStatusNotice(`音频加载失败 (${res.status})`);
          return;
        }
        const blob = await res.blob();
        const url = URL.createObjectURL(blob);
        setAudioUrls((prev) => ({ ...prev, [utteranceId]: url }));
      } catch {
        setStatusNotice('离线状态下无法拉取冷金库音频');
      } finally {
        setLoadingAudioId(null);
      }
    },
    [audioUrls, token, authHeaders],
  );

  const triggerExport = useCallback(
    async (format: 'md' | 'jsonl' | 'csv') => {
      if (!token) return;
      try {
        const res = await fetch(
          `/api/v1/export?format=${format}&since=30d`,
          { headers: authHeaders() },
        );
        if (!res.ok) {
          setStatusNotice(`导出失败 (${res.status})`);
          return;
        }
        const blob = await res.blob();
        const url = URL.createObjectURL(blob);
        const a = document.createElement('a');
        a.href = url;
        a.download = `doravoice-export-${new Date().toISOString().slice(0, 10)}.${format}`;
        document.body.appendChild(a);
        a.click();
        a.remove();
        URL.revokeObjectURL(url);
      } catch {
        setStatusNotice('导出请求失败，请检查网络连接');
      }
    },
    [token, authHeaders],
  );

  const saveSettings = (e: React.FormEvent) => {
    e.preventDefault();
    const cleaned = tokenDraft.trim();
    setToken(cleaned);
    if (cleaned) {
      localStorage.setItem(TOKEN_STORAGE_KEY, cleaned);
    } else {
      localStorage.removeItem(TOKEN_STORAGE_KEY);
    }
    localStorage.setItem(REFINE_MODE_KEY, refineMode);
    localStorage.setItem(RAW_CAPTURE_KEY, String(rawAudioCapture));
    localStorage.setItem(ECHO_CANCEL_KEY, String(echoCancellation));
    settingsDialogRef.current?.close('save');
  };

  const currentLiveText = `${committedPrefix}${provisionalText}`.trim();
  const currentChars = lastFinal?.counts.clean_chars ?? currentLiveText.length;
  const todayChars = stats?.today.clean_chars ?? 0;
  const lifetimeChars = stats?.lifetime.clean_chars ?? 0;

  return (
    <div className="mx-auto flex min-h-[100dvh] max-w-xl flex-col bg-slate-950 px-4 pb-8 pt-4 text-slate-100">
      {/* Top Status & Pairing Bar */}
      <header className="mb-4 flex items-center justify-between gap-3">
        <div className="flex items-center gap-2.5">
          <span
            className={`inline-block h-2.5 w-2.5 rounded-full ${
              wsConnected
                ? 'bg-emerald-400 shadow-[0_0_8px_#34d399]'
                : online
                  ? 'bg-amber-400'
                  : 'bg-rose-500'
            }`}
            aria-hidden="true"
          />
          <div>
            <h1 className="text-base font-semibold tracking-tight text-white">
              DoraVoice
            </h1>
            <p className="text-xs text-slate-400">
              {online
                ? wsConnected
                  ? '流式网关已连接'
                  : '在线 · 按需建连'
                : '离线模式 · IndexedDB 保序'}
              {wakeLockActive ? ' · 防息屏锁已激活' : ''}
            </p>
          </div>
        </div>

        <div className="flex items-center gap-2">
          {pendingCount > 0 && (
            <button
              type="button"
              onClick={() => void drainOfflineQueue()}
              disabled={!online || syncingOffline}
              className="rounded-full border border-amber-500/40 bg-amber-500/15 px-3 py-1 text-xs font-medium text-amber-300 disabled:opacity-50"
            >
              {syncingOffline ? '补传中…' : `待补传 ${pendingCount}`}
            </button>
          )}
          <button
            type="button"
            onClick={() => {
              setTokenDraft(token);
              settingsDialogRef.current?.showModal();
            }}
            className="rounded-xl border border-slate-700 bg-slate-900 px-3 py-1.5 text-xs font-medium text-slate-200 hover:bg-slate-800"
          >
            {token ? '网关/配对' : '配置 Token'}
          </button>
        </div>
      </header>

      {/* Dual-Track ASR Engine Toggle */}
      {token && (
        <section
          aria-label="识别引擎切换"
          className="mb-3 flex items-center justify-between gap-2 rounded-2xl border border-slate-800 bg-slate-900/70 p-2"
        >
          <span className="pl-2 text-xs text-slate-400">识别引擎</span>
          <div className="flex items-center gap-1.5">
            <button
              type="button"
              disabled={switchingAsr || !online}
              onClick={() => void switchAsrMode('qwen3_local')}
              className={`rounded-xl px-3 py-1.5 text-xs font-medium transition disabled:opacity-50 ${
                asrMode === 'qwen3_local'
                  ? 'bg-emerald-500 text-slate-950'
                  : 'bg-slate-800 text-slate-300 hover:bg-slate-700'
              }`}
            >
              本地 Qwen3
            </button>
            <button
              type="button"
              disabled={switchingAsr || !online}
              onClick={() => void switchAsrMode('dashscope_qwen31')}
              className={`rounded-xl px-3 py-1.5 text-xs font-medium transition disabled:opacity-50 ${
                asrMode === 'dashscope_qwen31'
                  ? 'bg-emerald-500 text-slate-950'
                  : 'bg-slate-800 text-slate-300 hover:bg-slate-700'
              }`}
            >
              云端阿里 3.1{dashscopeConfigured ? '' : '（未配Key）'}
            </button>
          </div>
        </section>
      )}

      {/* Live Word Counter Ledger */}
      <section
        aria-label="字数账本"
        className="mb-3 grid grid-cols-3 gap-2 rounded-2xl border border-slate-800 bg-slate-900/70 p-3 text-center"
      >
        <div>
          <div className="text-[11px] text-slate-400">本次字数</div>
          <div className="mt-0.5 text-lg font-semibold tabular-nums text-white">
            {currentChars}
          </div>
        </div>
        <div className="border-x border-slate-800">
          <div className="text-[11px] text-slate-400">今日字数</div>
          <div className="mt-0.5 text-lg font-semibold tabular-nums text-emerald-400">
            {todayChars}
          </div>
        </div>
        <div>
          <div className="text-[11px] text-slate-400">累计总字数</div>
          <div className="mt-0.5 text-lg font-semibold tabular-nums text-slate-200">
            {lifetimeChars}
          </div>
        </div>
      </section>

      {/* 2-Pass Streaming Surface: Dark Ink committed_prefix + Light Ink provisional_text */}
      <section
        aria-live="polite"
        className="mb-4 rounded-2xl border border-slate-200/80 bg-white p-4 shadow-sm"
      >
        <div className="mb-2 flex items-center justify-between gap-2">
          <span className="text-xs font-medium text-slate-500">
            {recordingState === 'recording'
              ? '正在聆听（深墨已锁定 · 浅墨跟嘴中）'
              : recordingState === 'settling'
                ? '正在收口定稿…'
                : '实时语音定稿区'}
            {degradedLocal ? ' · 本地兜底' : ''}
          </span>
          <button
            type="button"
            disabled={!currentLiveText}
            onClick={() => void copyText(currentLiveText, 'live')}
            className="rounded-lg bg-slate-900 px-3 py-1 text-xs font-medium text-white transition disabled:opacity-30"
          >
            {copiedId === 'live' ? '已复制 ✓' : '一键复制'}
          </button>
        </div>

        <div className="min-h-[108px] whitespace-pre-wrap break-words text-lg leading-relaxed">
          {currentLiveText ? (
            <>
              <span style={{ color: '#111827' }} className="font-medium">
                {committedPrefix}
              </span>
              <span style={{ color: '#9CA3AF' }}>{provisionalText}</span>
            </>
          ) : (
            <span className="text-sm text-slate-400">
              点击下方麦克风开始说话；断网时也可录音，本地将死锁真实录制时间并于联网后自动补传。
            </span>
          )}
        </div>
      </section>

      {statusNotice && (
        <div
          role="status"
          className="mb-3 rounded-xl border border-slate-800 bg-slate-900 px-3 py-2 text-xs text-slate-300"
        >
          {statusNotice}
        </div>
      )}

      {/* Primary Mic Control (Mobile Touch Friendly) */}
      <section className="mb-6 flex items-center justify-center gap-4">
        {recordingState === 'recording' && (
          <button
            type="button"
            onClick={() => void cancelRecording()}
            className="rounded-2xl border border-slate-700 bg-slate-900 px-4 py-3 text-sm font-medium text-slate-300 active:scale-95"
          >
            取消
          </button>
        )}

        <button
          type="button"
          onClick={() =>
            void (recordingState === 'recording' ? stopRecording() : startRecording())
          }
          disabled={recordingState === 'settling'}
          style={{ touchAction: 'manipulation' }}
          className={`flex h-20 w-full max-w-xs items-center justify-center gap-3 rounded-3xl px-6 text-base font-semibold shadow-lg transition active:scale-[0.98] disabled:opacity-60 ${
            recordingState === 'recording'
              ? 'bg-rose-600 text-white shadow-rose-900/40'
              : 'bg-emerald-500 text-slate-950 shadow-emerald-900/30'
          }`}
        >
          <span
            className={`inline-block h-3 w-3 rounded-full ${
              recordingState === 'recording'
                ? 'animate-pulse bg-white'
                : 'bg-slate-950/80'
            }`}
            aria-hidden="true"
          />
          <span>
            {recordingState === 'recording'
              ? `点击结束收口 (${Math.round(rmsDbfs)} dBFS)`
              : recordingState === 'settling'
                ? '收口处理中…'
                : '点击开始录音'}
          </span>
        </button>
      </section>

      {/* Search & Export Toolbar */}
      <section className="mb-3 flex flex-col gap-2">
        <form
          onSubmit={(e) => {
            e.preventDefault();
            void fetchHistory(searchQuery);
          }}
          className="flex gap-2"
        >
          <label htmlFor={searchInputId} className="sr-only">
            搜索历史语音
          </label>
          <input
            id={searchInputId}
            type="search"
            value={searchQuery}
            onChange={(e) => setSearchQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                if (
                  lastCompositionEndRef.current !== null &&
                  Math.abs(e.timeStamp - lastCompositionEndRef.current) < 50
                ) {
                  return;
                }
              }
            }}
            onCompositionEnd={(e) => {
              lastCompositionEndRef.current = e.timeStamp;
            }}
            placeholder="搜索历史语音关键词（FTS5 毫秒检索）"
            className="flex-1 rounded-xl border border-slate-800 bg-slate-900 px-3 py-2 text-sm text-white placeholder:text-slate-500 focus:border-emerald-500 focus:outline-none"
          />
          <button
            type="submit"
            className="rounded-xl bg-slate-800 px-4 py-2 text-sm font-medium text-slate-100 hover:bg-slate-700"
          >
            搜索
          </button>
        </form>

        <div className="flex items-center justify-between text-xs text-slate-400">
          <span>导出近 30 天记录</span>
          <div className="flex gap-2">
            <button
              type="button"
              onClick={() => void triggerExport('md')}
              className="rounded-lg border border-slate-800 bg-slate-900 px-2.5 py-1 text-slate-300 hover:bg-slate-800"
            >
              Markdown
            </button>
            <button
              type="button"
              onClick={() => void triggerExport('jsonl')}
              className="rounded-lg border border-slate-800 bg-slate-900 px-2.5 py-1 text-slate-300 hover:bg-slate-800"
            >
              JSONL
            </button>
            <button
              type="button"
              onClick={() => void triggerExport('csv')}
              className="rounded-lg border border-slate-800 bg-slate-900 px-2.5 py-1 text-slate-300 hover:bg-slate-800"
            >
              CSV
            </button>
          </div>
        </div>
      </section>

      {/* Utterance History & Cold Audio Playback */}
      <section aria-label="语音历史记录" className="flex-1 space-y-2.5">
        {loadingHistory && (
          <p className="py-4 text-center text-xs text-slate-500">加载历史记录中…</p>
        )}
        {!loadingHistory && utterances.length === 0 && (
          <p className="rounded-2xl border border-dashed border-slate-800 py-8 text-center text-xs text-slate-500">
            {token ? '暂无匹配的语音记录' : '配置网关 Token 后可同步查看与检索历史语音'}
          </p>
        )}

        {utterances.map((u) => (
          <article
            key={u.id}
            className="rounded-2xl border border-slate-800/90 bg-slate-900/70 p-3.5"
          >
            <div className="mb-1.5 flex items-center justify-between gap-2 text-[11px] text-slate-400">
              <span>
                {formatClock(u.t_start)} · {formatDurationMs(u.duration_ms)} ·{' '}
                {u.device.model}
                {u.audio.tier === 'cold_github' ? ' · 冷金库' : ''}
              </span>
              <div className="flex items-center gap-2">
                {u.audio.tier !== 'none' && !audioUrls[u.id] && (
                  <button
                    type="button"
                    disabled={loadingAudioId === u.id}
                    onClick={() => void playAudio(u.id)}
                    className="rounded-md border border-slate-700 px-2 py-0.5 text-[11px] text-slate-300 hover:bg-slate-800"
                  >
                    {loadingAudioId === u.id ? '拉取中…' : '播放原声'}
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => void copyText(u.clean_text, u.id)}
                  className="rounded-md bg-slate-800 px-2 py-0.5 text-[11px] text-slate-200 hover:bg-slate-700"
                >
                  {copiedId === u.id ? '已复制 ✓' : '复制'}
                </button>
              </div>
            </div>

            <p className="whitespace-pre-wrap break-words text-sm leading-relaxed text-slate-100">
              {u.clean_text}
            </p>

            {(u.verbatim_raw || u.derivation || u.audio.capture_profile) && (
              <details className="mt-2 rounded-lg border border-slate-800/80 bg-slate-950/60 px-2.5 py-1.5 text-[11px] text-slate-400">
                <summary className="cursor-pointer select-none text-slate-400 hover:text-slate-200">
                  原话与采集信息
                  {u.derivation?.revision && u.derivation.revision > 1
                    ? ` · 已重算 rev${u.derivation.revision}`
                    : ''}
                </summary>
                <div className="mt-1.5 space-y-1 break-words">
                  {u.verbatim_raw && (
                    <p className="text-slate-300">
                      <span className="text-slate-500">原话：</span>
                      {u.verbatim_raw}
                    </p>
                  )}
                  <p className="text-slate-500">
                    时间：{u.t_start}
                    {u.derivation?.asr_model ? ` · 模型：${u.derivation.asr_model}` : ''}
                    {u.audio.capture_profile
                      ? ` · 归档：${Math.round(u.audio.capture_profile.sample_rate / 1000)}kHz/${Math.round(u.audio.capture_profile.bitrate / 1000)}kbps${!u.audio.capture_profile.noise_suppression && !u.audio.capture_profile.auto_gain_control ? ' 原声直录' : ' 已抗噪'}`
                      : ''}
                  </p>
                </div>
              </details>
            )}

            {audioUrls[u.id] && (
              <audio
                controls
                autoPlay
                src={audioUrls[u.id]}
                className="mt-2 h-8 w-full"
              />
            )}
          </article>
        ))}
      </section>

      {/* Native <dialog> Settings & Bearer Token Pairing */}
      <dialog
        ref={settingsDialogRef}
        id={dialogId}
        aria-labelledby={`${dialogId}-title`}
        className="m-auto w-[min(92vw,420px)] rounded-2xl border border-slate-800 bg-slate-900 p-5 text-slate-100 shadow-2xl"
      >
        <h1 id={`${dialogId}-title`} className="text-base font-semibold text-white">
          网关配对与清洗设置
        </h1>
        <form onSubmit={saveSettings} className="mt-4 space-y-4">
          <div>
            <label
              htmlFor={tokenInputId}
              className="mb-1.5 block text-xs font-medium text-slate-300"
            >
              Gateway Bearer Token
            </label>
            <input
              id={tokenInputId}
              type="password"
              autoFocus
              value={tokenDraft}
              onChange={(e) => setTokenDraft(e.target.value)}
              placeholder="粘贴配对 Token"
              className="w-full rounded-xl border border-slate-700 bg-slate-950 px-3 py-2 text-sm text-white placeholder:text-slate-600 focus:border-emerald-500 focus:outline-none"
            />
          </div>

          <fieldset className="space-y-1.5">
            <legend className="text-xs font-medium text-slate-300">
              Pass 2 清洗算力模式
            </legend>
            <label className="flex items-center gap-2 text-xs text-slate-300">
              <input
                type="radio"
                name="refine_mode"
                checked={refineMode === 'cloud_with_local_fallback'}
                onChange={() => setRefineMode('cloud_with_local_fallback')}
              />
              <span>云端优先（800ms 超时自动无缝降级本地）</span>
            </label>
            <label className="flex items-center gap-2 text-xs text-slate-300">
              <input
                type="radio"
                name="refine_mode"
                checked={refineMode === 'local_only'}
                onChange={() => setRefineMode('local_only')}
              />
              <span>纯本地离线（推荐，零外部网络请求）</span>
            </label>
          </fieldset>

          <fieldset className="space-y-1.5 border-t border-slate-800 pt-3">
            <legend className="text-xs font-medium text-slate-300">
              麦克风采集（原声归档优先）
            </legend>
            <label className="flex items-center gap-2 text-xs text-slate-300">
              <input
                type="checkbox"
                checked={rawAudioCapture}
                onChange={(e) => setRawAudioCapture(e.target.checked)}
              />
              <span>原声直录（推荐，关闭降噪 / AGC 保留完整声波与语气）</span>
            </label>
            <label className="flex items-center gap-2 text-xs text-slate-300">
              <input
                type="checkbox"
                checked={echoCancellation}
                onChange={(e) => setEchoCancellation(e.target.checked)}
              />
              <span>外放防回声（仅边播放音乐 / 开会边说话时开启）</span>
            </label>
          </fieldset>

          <div className="flex justify-end gap-2 pt-2">
            <button
              type="button"
              onClick={() => settingsDialogRef.current?.close('cancel')}
              className="rounded-xl border border-slate-700 px-4 py-2 text-xs font-medium text-slate-300"
            >
              取消
            </button>
            <button
              type="submit"
              className="rounded-xl bg-emerald-500 px-4 py-2 text-xs font-semibold text-slate-950"
            >
              保存并连接
            </button>
          </div>
        </form>
      </dialog>
    </div>
  );
}
export default App;
