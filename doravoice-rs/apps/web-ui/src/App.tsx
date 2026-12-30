import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type {
  DoraVoiceUtterance,
  ExactRule,
  MemoryDocumentResponse,
  PendingSuggestion,
  PunctuationMode,
  StatsLedger,
  StyleMode,
  StyleSettingsResponse,
  UiSettingsResponse,
  UtteranceDevice,
} from './types/doravoice.ts';
import { WebAudioCapture, type RawArchiveCapture } from './audio/recorder.ts';
import { WakeLockManager } from './audio/wakeLock.ts';
import { OfflineUtteranceQueue } from './offline/offlineQueue.ts';
import { DoraVoiceWsClient } from './ws/streamClient.ts';
import {
  getGatewayInfo,
  getRuntimeStatus,
  isOverlayView,
  isTauriRuntime,
  openDataFolder,
  registerServiceWorkerIfPwa,
  rePasteLatest,
  resetOverlayPosition,
  resolveApiUrl,
  resolveBrowserWsUrl,
  startNativeDictation,
  stopNativeDictation,
  cancelNativeDictation,
  subscribeOverlayState,
  subscribeUtteranceSettled,
  toggleSoundFeedback,
} from './bridge/runtimeBridge.ts';
import { OverlayPill } from './components/OverlayPill.tsx';
import { MainShell, type MainTab } from './components/MainShell.tsx';
import { RecordsView } from './components/RecordsView.tsx';
import { AiConnectView, type SkillTargetSummary } from './components/AiConnectView.tsx';
import { PreferencesView } from './components/PreferencesView.tsx';
import { friendlyError } from './utils/jargonGuard.ts';
import { reportUxEpisode } from './utils/uxTelemetry.ts';

const TOKEN_STORAGE_KEY = 'doravoice_gateway_token';
const RAW_CAPTURE_KEY = 'doravoice_raw_capture';
const ECHO_CANCEL_KEY = 'doravoice_echo_cancel';

function prefersWavPlayback(): boolean {
  if (typeof navigator === 'undefined' || typeof document === 'undefined') return false;
  if (/iPhone|iPad|iPod/i.test(navigator.userAgent)) return true;
  const audio = document.createElement('audio');
  return audio.canPlayType('audio/ogg; codecs="opus"') === '';
}

function detectWebDevice(inTauri: boolean): UtteranceDevice {
  const ua = typeof navigator !== 'undefined' ? navigator.userAgent : '';
  if (inTauri) {
    const isWin = /Windows/i.test(ua);
    return {
      kind: isWin ? 'desktop_win' : 'desktop_mac',
      model: isWin ? 'DoraVoice Desktop (Win)' : 'DoraVoice Desktop (Mac)',
    };
  }
  const isIPhone = /iPhone/i.test(ua);
  const isIPad = /iPad/i.test(ua);
  const isMobile = /Android|iPhone|iPad|Mobile/i.test(ua);
  if (isIPhone) {
    return { kind: 'mobile_web', model: /CriOS/i.test(ua) ? 'iPhone Chrome' : 'iPhone Safari' };
  }
  if (isIPad) {
    return { kind: 'mobile_web', model: 'iPad Safari' };
  }
  return {
    kind: isMobile ? 'mobile_web' : 'desktop_web',
    model: isMobile ? 'Mobile Browser' : 'Desktop Browser',
  };
}

export function App() {
  if (isOverlayView()) {
    return <OverlayPill />;
  }
  return <MainApp />;
}

function MainApp() {
  const inTauri = useMemo(() => isTauriRuntime(), []);
  const deviceInfo = useMemo(() => detectWebDevice(inTauri), [inTauri]);

  const [activeTab, setActiveTab] = useState<MainTab>('records');
  const [gatewayBaseUrl, setGatewayBaseUrl] = useState<string>('');
  const [gatewayWsUrl, setGatewayWsUrl] = useState<string>(() => resolveBrowserWsUrl());
  const [gatewayReady, setGatewayReady] = useState<boolean>(() => !inTauri);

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

  const [rawAudioCapture, setRawAudioCapture] = useState<boolean>(() => {
    if (typeof window === 'undefined') return true;
    return localStorage.getItem(RAW_CAPTURE_KEY) !== 'false';
  });
  const [echoCancellation, setEchoCancellation] = useState<boolean>(() => {
    if (typeof window === 'undefined') return false;
    return localStorage.getItem(ECHO_CANCEL_KEY) === 'true';
  });

  const [online, setOnline] = useState<boolean>(() =>
    typeof navigator !== 'undefined' ? navigator.onLine : true,
  );
  const [recordingState, setRecordingState] = useState<'idle' | 'recording' | 'settling'>('idle');
  const [committedPrefix, setCommittedPrefix] = useState('');
  const [provisionalText, setProvisionalText] = useState('');
  const [stats, setStats] = useState<StatsLedger | null>(null);
  const [pendingCount, setPendingCount] = useState(0);
  const [syncingOffline, setSyncingOffline] = useState(false);
  const [notice, setNotice] = useState('');
  const [copiedId, setCopiedId] = useState<string | null>(null);

  const [searchQuery, setSearchQuery] = useState('');
  const [utterances, setUtterances] = useState<DoraVoiceUtterance[]>([]);
  const [loadingHistory, setLoadingHistory] = useState(false);
  const [audioUrls, setAudioUrls] = useState<Record<string, string>>({});
  const [loadingAudioId, setLoadingAudioId] = useState<string | null>(null);

  const [asrMode, setAsrMode] = useState('qwen3_local');
  const [effectiveAsrMode, setEffectiveAsrMode] = useState('qwen3_local');
  const [qwen3LocalReady, setQwen3LocalReady] = useState(false);
  const [dashscopeConfigured, setDashscopeConfigured] = useState(false);
  const [dashscopeModel, setDashscopeModel] = useState('qwen3-asr-flash-realtime');
  const [dashscopeWsUrl, setDashscopeWsUrl] = useState('');
  const [dashscopeLastError, setDashscopeLastError] = useState('');
  const [dashscopeCircuitOpen, setDashscopeCircuitOpen] = useState(false);
  const [switchingAsr, setSwitchingAsr] = useState(false);

  const [soundFeedback, setSoundFeedback] = useState(true);
  const [autoStopSilenceSecs, setAutoStopSilenceSecs] = useState(15);
  const [hasOverlayPos, setHasOverlayPos] = useState(false);

  const [styleSettings, setStyleSettings] = useState<StyleSettingsResponse>({
    default_mode: 'agent_code',
    punctuation_mode: 'smart',
    app_overrides: {},
    simplified_chinese: true,
    quiet_whisper_mode: false,
  });
  const [exactRules, setExactRules] = useState<ExactRule[]>([]);
  const [pendingSuggestions, setPendingSuggestions] = useState<PendingSuggestion[]>([]);

  const [skillTargets, setSkillTargets] = useState<SkillTargetSummary[]>([]);
  const [skillReady, setSkillReady] = useState(false);
  const [syncingSkills, setSyncingSkills] = useState(false);

  const offlineQueueRef = useRef<OfflineUtteranceQueue | null>(null);
  const wakeLockRef = useRef<WakeLockManager | null>(null);
  const captureRef = useRef<WebAudioCapture | null>(null);
  const wsClientRef = useRef<DoraVoiceWsClient | null>(null);
  const activeStreamingRef = useRef(false);
  const pendingRawArchivesRef = useRef<Map<string, RawArchiveCapture>>(new Map());
  const activeWebUtteranceIdRef = useRef<string | null>(null);
  const settlingWebUtteranceIdRef = useRef<string | null>(null);
  const webStartGenRef = useRef(0);
  const settleTimerRef = useRef<number | null>(null);
  const tokenRef = useRef(token);
  const onlineRef = useRef(online);
  const apiUrlRef = useRef<(path: string) => string>((path) => resolveApiUrl(path, gatewayBaseUrl));
  const audioUrlsRef = useRef<Record<string, string>>({});
  const memoryWriteSeqRef = useRef(0);

  if (!offlineQueueRef.current) {
    offlineQueueRef.current = new OfflineUtteranceQueue();
  }
  if (!wakeLockRef.current) {
    wakeLockRef.current = new WakeLockManager({});
  }

  const authHeaders = useCallback((): Record<string, string> => {
    return token ? { Authorization: `Bearer ${token}` } : {};
  }, [token]);

  const apiUrl = useCallback(
    (path: string) => resolveApiUrl(path, gatewayBaseUrl),
    [gatewayBaseUrl],
  );

  useEffect(() => {
    tokenRef.current = token;
  }, [token]);

  useEffect(() => {
    onlineRef.current = online;
  }, [online]);

  useEffect(() => {
    apiUrlRef.current = apiUrl;
  }, [apiUrl]);

  const refreshPendingCount = useCallback(async () => {
    const q = offlineQueueRef.current;
    if (!q) return;
    try {
      setPendingCount(await q.count());
    } catch {
      // ignore
    }
  }, []);

  useEffect(() => {
    void refreshPendingCount();
    registerServiceWorkerIfPwa();
    if (!inTauri) {
      setGatewayReady(true);
      return;
    }
    let cancelled = false;
    void getGatewayInfo()
      .then((info) => {
        if (cancelled) return;
        setGatewayBaseUrl(info.baseUrl);
        setGatewayWsUrl(info.wsUrl);
        if (info.token) setToken(info.token);
        setGatewayReady(true);
      })
      .catch(() => {
        if (!cancelled) {
          setGatewayReady(true);
          setNotice('本机服务准备中，请稍候');
        }
      });
    return () => {
      cancelled = true;
    };
  }, [inTauri, refreshPendingCount]);

  const fetchStats = useCallback(async () => {
    if (!gatewayReady || !token || !online) return;
    try {
      const res = await fetch(apiUrl('/api/v1/stats'), { headers: authHeaders() });
      if (res.ok) {
        const data = (await res.json()) as StatsLedger | { stats?: StatsLedger };
        setStats('stats' in data && data.stats ? data.stats : (data as StatsLedger));
      }
    } catch {
      // ignore offline
    }
  }, [gatewayReady, token, online, apiUrl, authHeaders]);

  const fetchHistory = useCallback(
    async (queryStr?: string) => {
      if (!gatewayReady || !token || !online) return;
      setLoadingHistory(true);
      try {
        const q = (queryStr ?? searchQuery).trim();
        const url = q
          ? apiUrl(`/api/v1/search?q=${encodeURIComponent(q)}&limit=30`)
          : apiUrl('/api/v1/latest?count=30');
        const res = await fetch(url, { headers: authHeaders() });
        if (res.status === 401 || res.status === 403) {
          setNotice(friendlyError(null, res.status));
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
    [gatewayReady, token, online, searchQuery, apiUrl, authHeaders],
  );

  const fetchAsrSettings = useCallback(async () => {
    if (!gatewayReady || !token || !online) return;
    try {
      const res = await fetch(apiUrl('/api/v1/settings/asr'), { headers: authHeaders() });
      if (res.ok) {
        const data = (await res.json()) as {
          active_mode?: string;
          effective_mode?: string;
          qwen3_local_ready?: boolean;
          dashscope_configured?: boolean;
          dashscope_model?: string;
          dashscope_ws_url?: string;
          dashscope_last_error?: string | null;
          dashscope_circuit_open?: boolean;
        };
        if (data.active_mode || data.effective_mode) {
          setAsrMode(data.active_mode ?? data.effective_mode ?? 'qwen3_local');
          setEffectiveAsrMode(data.effective_mode ?? data.active_mode ?? 'qwen3_local');
        }
        setQwen3LocalReady(Boolean(data.qwen3_local_ready));
        setDashscopeConfigured(Boolean(data.dashscope_configured));
        if (data.dashscope_model) setDashscopeModel(data.dashscope_model);
        if (typeof data.dashscope_ws_url === 'string') setDashscopeWsUrl(data.dashscope_ws_url);
        setDashscopeLastError(typeof data.dashscope_last_error === 'string' ? data.dashscope_last_error : '');
        setDashscopeCircuitOpen(Boolean(data.dashscope_circuit_open));
      }
    } catch {
      // ignore
    }
  }, [gatewayReady, token, online, apiUrl, authHeaders]);

  const fetchUiSettings = useCallback(async () => {
    if (!gatewayReady || !token || !online) return;
    try {
      const res = await fetch(apiUrl('/api/v1/settings/ui'), { headers: authHeaders() });
      if (res.ok) {
        const data = (await res.json()) as UiSettingsResponse;
        setSoundFeedback(Boolean(data.sound_feedback));
        if (typeof data.auto_stop_silence_secs === 'number') {
          setAutoStopSilenceSecs(data.auto_stop_silence_secs);
        }
        setHasOverlayPos(Boolean(data.overlay_pos));
      }
    } catch {
      // ignore
    }
    if (inTauri) {
      try {
        const rt = await getRuntimeStatus();
        setSoundFeedback(rt.sound_feedback);
        setRecordingState(rt.recording_state);
      } catch {
        // ignore
      }
    }
  }, [gatewayReady, token, online, apiUrl, authHeaders, inTauri]);

  const fetchStyleSettings = useCallback(async () => {
    if (!gatewayReady || !token || !online) return;
    try {
      const res = await fetch(apiUrl('/api/v1/settings/styles'), { headers: authHeaders() });
      if (res.ok) {
        const data = (await res.json()) as Partial<StyleSettingsResponse>;
        setStyleSettings({
          default_mode: data.default_mode ?? 'agent_code',
          punctuation_mode: data.punctuation_mode ?? 'smart',
          app_overrides: data.app_overrides ?? {},
          simplified_chinese: data.simplified_chinese ?? true,
          quiet_whisper_mode: data.quiet_whisper_mode ?? false,
        });
      }
    } catch {
      // ignore
    }
  }, [gatewayReady, token, online, apiUrl, authHeaders]);

  const fetchMemory = useCallback(async () => {
    if (!gatewayReady || !token || !online) return;
    const seqAtStart = memoryWriteSeqRef.current;
    try {
      const res = await fetch(apiUrl('/api/v1/memory'), { headers: authHeaders() });
      if (res.ok) {
        // Drop stale fetch responses if a write occurred in flight (WeType parity).
        if (memoryWriteSeqRef.current !== seqAtStart) return;
        const data = (await res.json()) as MemoryDocumentResponse;
        setExactRules(data.store?.exact_rules ?? []);
        setPendingSuggestions(data.store?.pending_suggestions ?? []);
      }
    } catch {
      // ignore
    }
  }, [gatewayReady, token, online, apiUrl, authHeaders]);

  const fetchSkillStatus = useCallback(async () => {
    if (!gatewayReady || !token || !online) return;
    try {
      const res = await fetch(apiUrl('/api/v1/skills/status'), { headers: authHeaders() });
      if (res.ok) {
        const data = (await res.json()) as {
          report?: { targets?: SkillTargetSummary[] } | null;
        };
        setSkillTargets(data.report?.targets ?? []);
        setSkillReady(true);
      }
    } catch {
      // ignore
    }
  }, [gatewayReady, token, online, apiUrl, authHeaders]);

  const drainOfflineQueue = useCallback(async () => {
    const q = offlineQueueRef.current;
    if (!q || !gatewayReady || !token || !online) return;
    const count = await q.count();
    if (count === 0) {
      setPendingCount(0);
      return;
    }
    setSyncingOffline(true);
    try {
      const result = await q.drain({
        baseUrl: gatewayBaseUrl,
        token,
        onItemSuccess: () => void refreshPendingCount(),
      });
      await refreshPendingCount();
      if (result.uploaded > 0) {
        setNotice(`已上传 ${result.uploaded} 条离线语音`);
        void fetchStats();
        void fetchHistory();
      }
    } finally {
      setSyncingOffline(false);
    }
  }, [gatewayReady, gatewayBaseUrl, token, online, refreshPendingCount, fetchStats, fetchHistory]);

  useEffect(() => {
    const onOn = () => {
      setOnline(true);
      void drainOfflineQueue();
    };
    const onOff = () => {
      setOnline(false);
      setNotice('当前离线，录音将保存在本机');
    };
    window.addEventListener('online', onOn);
    window.addEventListener('offline', onOff);
    return () => {
      window.removeEventListener('online', onOn);
      window.removeEventListener('offline', onOff);
    };
  }, [drainOfflineQueue]);

  useEffect(() => {
    if (gatewayReady && token && online) {
      void fetchStats();
      void fetchHistory('');
      void fetchAsrSettings();
      void fetchUiSettings();
      void drainOfflineQueue();
    }
  }, [gatewayReady, token, online, fetchStats, fetchHistory, fetchAsrSettings, fetchUiSettings, drainOfflineQueue]);

  useEffect(() => {
    if (activeTab === 'ai') void fetchSkillStatus();
    if (activeTab === 'prefs') {
      void fetchAsrSettings();
      void fetchUiSettings();
      void fetchStyleSettings();
      void fetchMemory();
    }
  }, [activeTab, fetchSkillStatus, fetchAsrSettings, fetchUiSettings, fetchStyleSettings, fetchMemory]);

  // P2-2 fix: auto-refresh records & ledger when Right Option dictation finishes.
  useEffect(() => {
    if (!inTauri) return;
    let disposed = false;
    let unlisten = () => {};
    void subscribeUtteranceSettled(() => {
      if (disposed) return;
      void fetchStats();
      void fetchHistory();
      void fetchAsrSettings();
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    return () => {
      disposed = true;
      unlisten();
    };
  }, [inTauri, fetchStats, fetchHistory, fetchAsrSettings]);

  // Keep main window live-synced with Right Option recording & streaming text.
  useEffect(() => {
    if (!inTauri) return;
    let disposed = false;
    let unlisten = () => {};
    void subscribeOverlayState((next) => {
      if (disposed) return;
      if (
        next.recording_state === 'idle' ||
        next.recording_state === 'recording' ||
        next.recording_state === 'settling'
      ) {
        setRecordingState(next.recording_state);
        if (next.recording_state === 'recording') {
          setCommittedPrefix('');
          setProvisionalText(next.live_text ?? '');
        } else if (next.recording_state === 'idle') {
          setProvisionalText('');
        }
      }
    }).then((fn) => {
      if (disposed) fn();
      else unlisten = fn;
    });
    return () => {
      disposed = true;
      unlisten();
    };
  }, [inTauri]);

  // P1-5 fix: revoke all created audio Blob URLs on unmount to prevent memory leaks.
  useEffect(() => {
    const urlsRef = audioUrlsRef;
    return () => {
      Object.values(urlsRef.current).forEach((u) => URL.revokeObjectURL(u));
      urlsRef.current = {};
    };
  }, []);

  const ensureWsClient = useCallback((): DoraVoiceWsClient => {
    const clearSettleTimer = () => {
      if (settleTimerRef.current !== null) {
        window.clearTimeout(settleTimerRef.current);
        settleTimerRef.current = null;
      }
    };
    if (!wsClientRef.current) {
      wsClientRef.current = new DoraVoiceWsClient({
        wsUrl: gatewayWsUrl,
        token,
        authMode: 'protocol',
        callbacks: {
          onSessionStarted: (uid) => {
            if (activeWebUtteranceIdRef.current) {
              activeWebUtteranceIdRef.current = uid;
            }
          },
          onProvisional: (frame) => {
            if (
              activeWebUtteranceIdRef.current &&
              frame.utterance_id !== activeWebUtteranceIdRef.current
            ) {
              return;
            }
            setCommittedPrefix(frame.committed_prefix);
            setProvisionalText(frame.provisional_text);
          },
          onCommitted: (frame) => {
            if (
              activeWebUtteranceIdRef.current &&
              frame.utterance_id !== activeWebUtteranceIdRef.current
            ) {
              return;
            }
            setCommittedPrefix(frame.committed_prefix);
            setProvisionalText('');
          },
          onFinal: (frame) => {
            const fid = frame.utterance.id;
            const matchesCurrent =
              fid === settlingWebUtteranceIdRef.current || fid === activeWebUtteranceIdRef.current;
            setStats(frame.stats);
            setUtterances((prev) => [
              frame.utterance,
              ...prev.filter((u) => u.id !== fid),
            ]);
            if (matchesCurrent) {
              clearSettleTimer();
              if (settlingWebUtteranceIdRef.current === fid) {
                settlingWebUtteranceIdRef.current = null;
              }
              if (activeWebUtteranceIdRef.current === fid) {
                activeWebUtteranceIdRef.current = null;
              }
              setCommittedPrefix(frame.utterance.clean_text);
              setProvisionalText('');
              setRecordingState('idle');
            }
            const rawArch = pendingRawArchivesRef.current.get(fid);
            const curToken = tokenRef.current;
            const curOnline = onlineRef.current;
            if (rawArch && curToken && curOnline && rawArch.pcm16Bytes.byteLength >= 320) {
              const uploadUpgrade = async (attempt: number): Promise<void> => {
                const copy = new Uint8Array(rawArch.pcm16Bytes.byteLength);
                copy.set(rawArch.pcm16Bytes);
                try {
                  const res = await fetch(
                    apiUrlRef.current(`/api/v1/audio/${encodeURIComponent(fid)}/upgrade`),
                    {
                      method: 'POST',
                      headers: {
                        Authorization: `Bearer ${curToken}`,
                        'Content-Type': 'application/octet-stream',
                        'X-Sample-Rate': String(rawArch.sampleRate),
                        'X-Capture-Profile': JSON.stringify(rawArch.captureProfile),
                      },
                      body: copy.buffer,
                    },
                  );
                  if (res.ok || res.status === 409) {
                    pendingRawArchivesRef.current.delete(fid);
                    return;
                  }
                  if (attempt === 0 && res.status >= 500) {
                    window.setTimeout(() => void uploadUpgrade(1), 800);
                    return;
                  }
                  setNotice('高清原声上传未完成，当前已保留识别结果与原音频');
                } catch {
                  if (attempt === 0) {
                    window.setTimeout(() => void uploadUpgrade(1), 800);
                    return;
                  }
                  setNotice('高清原声上传未完成，请稍后重试');
                }
              };
              void uploadUpgrade(0);
            }
          },
          onStatsUpdate: (next) => setStats(next),
          onCancelled: (uid) => {
            if (
              uid &&
              uid !== activeWebUtteranceIdRef.current &&
              uid !== settlingWebUtteranceIdRef.current
            ) {
              return;
            }
            clearSettleTimer();
            activeWebUtteranceIdRef.current = null;
            settlingWebUtteranceIdRef.current = null;
            setProvisionalText('');
            setRecordingState('idle');
          },
          onError: (err) => {
            if (
              err.utterance_id &&
              err.utterance_id !== activeWebUtteranceIdRef.current &&
              err.utterance_id !== settlingWebUtteranceIdRef.current
            ) {
              return;
            }
            setNotice(friendlyError(err.message));
            if (err.fatal) {
              clearSettleTimer();
              activeWebUtteranceIdRef.current = null;
              settlingWebUtteranceIdRef.current = null;
              setRecordingState('idle');
            }
          },
        },
      });
    } else {
      wsClientRef.current.setWsUrl(gatewayWsUrl);
      wsClientRef.current.setToken(token);
    }
    return wsClientRef.current;
  }, [gatewayWsUrl, token]);

  const startWebRecording = useCallback(async () => {
    if (recordingState !== 'idle') return;
    if (!token) {
      setActiveTab('prefs');
      setNotice('请先在偏好页连接本机或填入手机配对码');
      return;
    }
    const myGen = ++webStartGenRef.current;
    if (settleTimerRef.current !== null) {
      window.clearTimeout(settleTimerRef.current);
      settleTimerRef.current = null;
    }
    settlingWebUtteranceIdRef.current = null;
    setNotice('');
    setCommittedPrefix('');
    setProvisionalText('');
    setRecordingState('recording');

    const client = ensureWsClient();
    const webUtteranceId = `utt_web${Date.now().toString(16)}${Math.random().toString(16).slice(2, 8)}`;
    activeWebUtteranceIdRef.current = webUtteranceId;
    const capture = new WebAudioCapture({
      wakeLock: wakeLockRef.current ?? undefined,
      rawAudioCapture,
      echoCancellation,
      onPcmChunk: (chunk) => {
        if (
          webStartGenRef.current === myGen &&
          activeStreamingRef.current &&
          client.isConnected()
        ) {
          client.sendAudioChunk(
            chunk.seq,
            chunk.pcm16Bytes,
            chunk.rmsDbfs,
            chunk.capturedAtMs,
            activeWebUtteranceIdRef.current ?? webUtteranceId,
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
    if (webStartGenRef.current !== myGen) {
      if (captureRef.current === capture) captureRef.current = null;
      void capture.cancel();
      return;
    }
    activeStreamingRef.current = streamingReady;

    try {
      const { t_start } = await capture.start();
      if (webStartGenRef.current !== myGen) {
        if (captureRef.current === capture) captureRef.current = null;
        void capture.cancel();
        return;
      }
      if (streamingReady && client.isConnected()) {
        client.start({
          utterance_id: webUtteranceId,
          t_start,
          device: deviceInfo,
          scene: { state: 'remote_mobile', app_id: '', app_name: '', window_title: '' },
          mode: 'web',
          refine_mode: 'local_only',
        });
      }
    } catch (err) {
      if (webStartGenRef.current === myGen) {
        activeWebUtteranceIdRef.current = null;
        if (captureRef.current === capture) captureRef.current = null;
        setRecordingState('idle');
        setNotice(friendlyError(err));
      }
      void capture.cancel();
    }
  }, [recordingState, token, online, ensureWsClient, rawAudioCapture, echoCancellation, deviceInfo]);

  const stopWebRecording = useCallback(async () => {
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
      const uid = activeWebUtteranceIdRef.current;
      activeWebUtteranceIdRef.current = null;
      settlingWebUtteranceIdRef.current = uid;
      if (uid && recorded.rawArchive) {
        pendingRawArchivesRef.current.set(uid, recorded.rawArchive);
      }
      client.stop(recorded.t_end, 'archived_web', uid ?? undefined);
      if (settleTimerRef.current !== null) {
        window.clearTimeout(settleTimerRef.current);
      }
      settleTimerRef.current = window.setTimeout(() => {
        settleTimerRef.current = null;
        if (settlingWebUtteranceIdRef.current === uid) {
          settlingWebUtteranceIdRef.current = null;
          setRecordingState((curr) => (curr === 'settling' ? 'idle' : curr));
        }
      }, 2500);
      return;
    }
    const q = offlineQueueRef.current;
    if (q) {
      await q.enqueue({
        t_start: recorded.t_start,
        t_end: recorded.t_end,
        audio_blob: recorded.blob,
        audio_format: recorded.audioFormat,
        sample_rate: recorded.sampleRate,
        device: deviceInfo,
        scene: { state: 'remote_mobile', app_id: '', app_name: '', window_title: '' },
      });
      await refreshPendingCount();
      setNotice('已暂存在本机，联网后将自动上传');
      if (navigator.onLine) void drainOfflineQueue();
    }
    setRecordingState('idle');
  }, [recordingState, deviceInfo, refreshPendingCount, drainOfflineQueue]);

  const handlePrimaryAction = useCallback(async () => {
    if (inTauri) {
      try {
        if (recordingState === 'recording') {
          setRecordingState('settling');
          await stopNativeDictation();
          setRecordingState('idle');
          void fetchStats();
          void fetchHistory();
        } else {
          setRecordingState('recording');
          await startNativeDictation();
        }
        reportUxEpisode(gatewayBaseUrl, token, {
          episode: 'dictation_trigger',
          outcome: 'direct_hit',
          surface: 'desktop',
        });
      } catch (err) {
        setRecordingState('idle');
        setNotice(friendlyError(err));
      }
      return;
    }
    if (recordingState === 'recording') {
      await stopWebRecording();
    } else {
      await startWebRecording();
    }
  }, [inTauri, recordingState, gatewayBaseUrl, token, fetchStats, fetchHistory, stopWebRecording, startWebRecording]);

  const handleCancelRecording = useCallback(async () => {
    if (inTauri) {
      await cancelNativeDictation().catch(() => false);
      setRecordingState('idle');
      return;
    }
    webStartGenRef.current += 1;
    if (settleTimerRef.current !== null) {
      window.clearTimeout(settleTimerRef.current);
      settleTimerRef.current = null;
    }
    const uid = activeWebUtteranceIdRef.current ?? settlingWebUtteranceIdRef.current;
    activeWebUtteranceIdRef.current = null;
    settlingWebUtteranceIdRef.current = null;
    const capture = captureRef.current;
    captureRef.current = null;
    if (capture) await capture.cancel();
    if (activeStreamingRef.current && wsClientRef.current?.isConnected()) {
      wsClientRef.current.cancel('user_cancel', uid ?? undefined);
    }
    setCommittedPrefix('');
    setProvisionalText('');
    setRecordingState('idle');
  }, [inTauri]);

  const copyText = useCallback(async (text: string, id: string) => {
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      setCopiedId(id);
      window.setTimeout(() => {
        setCopiedId((curr) => (curr === id ? null : curr));
      }, 1600);
    } catch {
      setNotice('请长按或选中文本后复制');
    }
  }, []);

  const playAudio = useCallback(
    async (utteranceId: string) => {
      if (audioUrls[utteranceId] || !token) return;
      setLoadingAudioId(utteranceId);
      try {
        const query = prefersWavPlayback() ? '?format=wav' : '';
        const res = await fetch(
          apiUrl(`/api/v1/audio/${encodeURIComponent(utteranceId)}${query}`),
          { headers: authHeaders() },
        );
        if (!res.ok) {
          setNotice('暂时无法播放这段原声');
          return;
        }
        const url = URL.createObjectURL(await res.blob());
        audioUrlsRef.current[utteranceId] = url;
        setAudioUrls((prev) => ({ ...prev, [utteranceId]: url }));
      } catch {
        setNotice('离线状态下无法播放云端原声');
      } finally {
        setLoadingAudioId(null);
      }
    },
    [audioUrls, token, apiUrl, authHeaders],
  );

  const triggerExport = useCallback(
    async (format: 'md' | 'jsonl' | 'csv') => {
      if (!token) return;
      try {
        const res = await fetch(
          apiUrl(`/api/v1/export?format=${format}&since=30d`),
          { headers: authHeaders() },
        );
        if (!res.ok) {
          setNotice('导出未完成，请稍后重试');
          return;
        }
        const url = URL.createObjectURL(await res.blob());
        const a = document.createElement('a');
        a.href = url;
        a.download = `doravoice-${new Date().toISOString().slice(0, 10)}.${format}`;
        document.body.appendChild(a);
        a.click();
        a.remove();
        URL.revokeObjectURL(url);
      } catch {
        setNotice('导出失败，请检查网络连接');
      }
    },
    [token, apiUrl, authHeaders],
  );

  const handleSwitchAsrMode = async (mode: 'qwen3_local' | 'dashscope_qwen31') => {
    if (!token || !online) return;
    if (mode === 'dashscope_qwen31' && !dashscopeConfigured) {
      setActiveTab('prefs');
      setNotice('请先填写阿里云百炼访问密钥');
      return;
    }
    setSwitchingAsr(true);
    try {
      const res = await fetch(apiUrl('/api/v1/settings/asr'), {
        method: 'POST',
        headers: { ...authHeaders(), 'Content-Type': 'application/json' },
        body: JSON.stringify({ mode }),
      });
      if (res.ok) {
        setAsrMode(mode);
        setNotice(mode === 'dashscope_qwen31' ? '已切换到阿里云百炼云端' : '已切换到免费本地离线');
      }
    } catch (err) {
      setNotice(friendlyError(err));
    } finally {
      setSwitchingAsr(false);
    }
  };

  const handleSaveBailian = async (payload: {
    apiKey?: string;
    model: string;
    wsUrl: string;
  }) => {
    try {
      const body: Record<string, unknown> = {
        dashscope_model: payload.model,
        dashscope_ws_url: payload.wsUrl,
      };
      if (payload.apiKey) body.dashscope_api_key = payload.apiKey;
      const res = await fetch(apiUrl('/api/v1/settings/asr'), {
        method: 'POST',
        headers: { ...authHeaders(), 'Content-Type': 'application/json' },
        body: JSON.stringify(body),
      });
      if (res.ok) {
        await fetchAsrSettings();
        return {
          ok: true,
          text: payload.apiKey ? '已安全保存到系统钥匙串' : '已更新识别档位',
        };
      }
      const errBody = (await res.json().catch(() => null)) as { error?: string } | null;
      return { ok: false, text: friendlyError(errBody?.error ?? null, res.status) };
    } catch (err) {
      return { ok: false, text: friendlyError(err) };
    }
  };

  const handleTestBailian = async (payload: {
    apiKey?: string;
    model: string;
    wsUrl: string;
  }) => {
    try {
      const body: Record<string, unknown> = {
        dashscope_model: payload.model,
        dashscope_ws_url: payload.wsUrl,
      };
      if (payload.apiKey) body.dashscope_api_key = payload.apiKey;
      const res = await fetch(apiUrl('/api/v1/settings/asr/test'), {
        method: 'POST',
        headers: { ...authHeaders(), 'Content-Type': 'application/json' },
        body: JSON.stringify(body),
      });
      const data = (await res.json()) as { ok?: boolean; latency_ms?: number; error?: string };
      await fetchAsrSettings();
      if (res.ok && data.ok) {
        return { ok: true, text: `连通正常（${data.latency_ms ?? 0} 毫秒）` };
      }
      return {
        ok: false,
        text: data.error
          ? friendlyError(data.error)
          : '连通失败，请确认密钥有效且网络畅通',
      };
    } catch (err) {
      return { ok: false, text: friendlyError(err) };
    }
  };

  const handleToggleSound = async () => {
    if (inTauri) {
      const res = await toggleSoundFeedback().catch(() => null);
      if (res) {
        setSoundFeedback(res.enabled);
        return;
      }
    }
    const next = !soundFeedback;
    setSoundFeedback(next);
    if (token && online) {
      await fetch(apiUrl('/api/v1/settings/ui'), {
        method: 'POST',
        headers: { ...authHeaders(), 'Content-Type': 'application/json' },
        body: JSON.stringify({ sound_feedback: next }),
      }).catch(() => undefined);
    }
  };

  const handleChangeAutoStopSilence = async (secs: number) => {
    setAutoStopSilenceSecs(secs);
    if (!token || !online) return;
    await fetch(apiUrl('/api/v1/settings/ui'), {
      method: 'POST',
      headers: { ...authHeaders(), 'Content-Type': 'application/json' },
      body: JSON.stringify({ auto_stop_silence_secs: secs }),
    }).catch(() => undefined);
  };

  const handleChangeDefaultStyle = async (mode: StyleMode) => {
    const next = { ...styleSettings, default_mode: mode };
    setStyleSettings(next);
    if (!token || !online) return;
    await fetch(apiUrl('/api/v1/settings/styles'), {
      method: 'POST',
      headers: { ...authHeaders(), 'Content-Type': 'application/json' },
      body: JSON.stringify(next),
    }).catch(() => undefined);
  };

  const handleChangePunctuationMode = async (mode: PunctuationMode) => {
    const next = { ...styleSettings, punctuation_mode: mode };
    setStyleSettings(next);
    if (!token || !online) return;
    await fetch(apiUrl('/api/v1/settings/styles'), {
      method: 'POST',
      headers: { ...authHeaders(), 'Content-Type': 'application/json' },
      body: JSON.stringify({ punctuation_mode: mode }),
    }).catch(() => undefined);
  };

  const handleResetOverlayPosition = async () => {
    if (inTauri) {
      try {
        await resetOverlayPosition();
        setHasOverlayPos(false);
        setNotice('已重置悬浮球位置');
      } catch (err) {
        setNotice(friendlyError(err, undefined, qwen3LocalReady));
      }
      return;
    }
    if (!token || !online) return;
    const res = await fetch(apiUrl('/api/v1/settings/ui'), {
      method: 'POST',
      headers: { ...authHeaders(), 'Content-Type': 'application/json' },
      body: JSON.stringify({ reset_overlay_pos: true }),
    }).catch(() => null);
    if (res?.ok) {
      setHasOverlayPos(false);
      setNotice('已重置悬浮球位置');
    } else {
      setNotice('重置悬浮球位置失败，请稍后重试');
    }
  };

  // P1-4 fix: atomic backend rule endpoints with write-in-flight sequence guard.
  const handleAddExactRule = async (from: string, to: string) => {
    memoryWriteSeqRef.current += 1;
    const res = await fetch(apiUrl('/api/v1/memory/rules'), {
      method: 'POST',
      headers: { ...authHeaders(), 'Content-Type': 'application/json' },
      body: JSON.stringify({ from, to }),
    });
    if (res.ok) {
      const data = (await res.json()) as MemoryDocumentResponse;
      setExactRules(data.store?.exact_rules ?? []);
      if (data.store?.pending_suggestions) {
        setPendingSuggestions(data.store.pending_suggestions);
      }
      setNotice('已保存常用词纠错');
    }
  };

  const handleRemoveExactRule = async (from: string) => {
    memoryWriteSeqRef.current += 1;
    const res = await fetch(apiUrl('/api/v1/memory/rules/delete'), {
      method: 'POST',
      headers: { ...authHeaders(), 'Content-Type': 'application/json' },
      body: JSON.stringify({ from }),
    });
    if (res.ok) {
      const data = (await res.json()) as MemoryDocumentResponse;
      setExactRules(data.store?.exact_rules ?? []);
      if (data.store?.pending_suggestions) {
        setPendingSuggestions(data.store.pending_suggestions);
      }
      setNotice('已删除纠错词条');
    }
  };

  const handleSuggestionAction = async (id: string, action: 'approve' | 'dismiss') => {
    const res = await fetch(
      apiUrl(`/api/v1/memory/suggestions/${encodeURIComponent(id)}/${action}`),
      { method: 'POST', headers: authHeaders() },
    );
    if (res.ok) {
      setNotice(action === 'approve' ? '已采纳纠错词条' : '已忽略建议');
      await fetchMemory();
    }
  };

  const handleSyncSkills = async () => {
    if (!token) return;
    setSyncingSkills(true);
    try {
      const res = await fetch(apiUrl('/api/v1/skills/sync'), {
        method: 'POST',
        headers: authHeaders(),
      });
      if (res.ok) {
        const data = (await res.json()) as {
          ok?: boolean;
          report?: { targets?: SkillTargetSummary[] };
        };
        setSkillTargets(data.report?.targets ?? []);
        setSkillReady(true);
        setNotice('已刷新本机 AI 助手连接');
        reportUxEpisode(gatewayBaseUrl, token, {
          episode: 'skill_sync',
          outcome: 'completed',
          surface: inTauri ? 'desktop' : 'web',
        });
      }
    } finally {
      setSyncingSkills(false);
    }
  };

  return (
    <MainShell
      activeTab={activeTab}
      onSelectTab={setActiveTab}
      recordingState={recordingState}
      onPrimaryAction={() => void handlePrimaryAction()}
      notice={notice}
      onDismissNotice={() => setNotice('')}
    >
      {activeTab === 'records' && (
        <RecordsView
          inTauri={inTauri}
          stats={stats}
          utterances={utterances}
          loadingHistory={loadingHistory}
          searchQuery={searchQuery}
          onSearchQueryChange={setSearchQuery}
          onSearchSubmit={(q) => void fetchHistory(q)}
          recordingState={recordingState}
          committedPrefix={committedPrefix}
          provisionalText={provisionalText}
          pendingCount={pendingCount}
          syncingOffline={syncingOffline}
          online={online}
          onDrainOffline={() => void drainOfflineQueue()}
          onPrimaryMicToggle={() => void handlePrimaryAction()}
          onCancelRecording={() => void handleCancelRecording()}
          onCopyText={(t, id) => void copyText(t, id)}
          copiedId={copiedId}
          audioUrls={audioUrls}
          loadingAudioId={loadingAudioId}
          onPlayAudio={(id) => void playAudio(id)}
          onExport={(fmt) => void triggerExport(fmt)}
        />
      )}

      {activeTab === 'ai' && (
        <AiConnectView
          inTauri={inTauri}
          skillReady={skillReady}
          skillTargets={skillTargets}
          syncingSkills={syncingSkills}
          onSyncSkills={() => void handleSyncSkills()}
          stats={stats}
          onOpenDataFolder={() => void openDataFolder().catch(() => setNotice('暂时无法打开文件夹'))}
          onCopyPrompt={(text) => {
            void copyText(text, 'aha-prompt');
            reportUxEpisode(gatewayBaseUrl, token, {
              episode: 'ai_aha_prompt',
              outcome: 'completed',
              triggers: ['ai_prompt_copied'],
              surface: inTauri ? 'desktop' : 'web',
            });
          }}
        />
      )}

      {activeTab === 'prefs' && (
        <PreferencesView
          inTauri={inTauri}
          online={online}
          token={token}
          gatewayBaseUrl={gatewayBaseUrl}
          asrMode={asrMode}
          effectiveAsrMode={effectiveAsrMode}
          qwen3LocalReady={qwen3LocalReady}
          dashscopeConfigured={dashscopeConfigured}
          dashscopeModel={dashscopeModel}
          dashscopeWsUrl={dashscopeWsUrl}
          dashscopeLastError={dashscopeLastError}
          dashscopeCircuitOpen={dashscopeCircuitOpen}
          switchingAsr={switchingAsr}
          onSwitchAsrMode={(m) => void handleSwitchAsrMode(m)}
          onSaveBailian={handleSaveBailian}
          onTestBailian={handleTestBailian}
          soundFeedback={soundFeedback}
          autoStopSilenceSecs={autoStopSilenceSecs}
          hasOverlayPos={hasOverlayPos}
          onToggleSound={() => void handleToggleSound()}
          onChangeAutoStopSilence={(s) => void handleChangeAutoStopSilence(s)}
          onResetOverlayPosition={() => void handleResetOverlayPosition()}
          onRePasteLatest={() =>
            void rePasteLatest()
              .then((r) => setNotice(r.ok ? '已重新粘贴上一条' : '暂无可粘贴的记录'))
              .catch(() => setNotice('暂未获取到可粘贴记录'))
          }
          rawAudioCapture={rawAudioCapture}
          echoCancellation={echoCancellation}
          onToggleRawAudio={(val) => {
            setRawAudioCapture(val);
            localStorage.setItem(RAW_CAPTURE_KEY, String(val));
          }}
          onToggleEchoCancel={(val) => {
            setEchoCancellation(val);
            localStorage.setItem(ECHO_CANCEL_KEY, String(val));
          }}
          styleSettings={styleSettings}
          onChangeDefaultStyle={(m) => void handleChangeDefaultStyle(m)}
          onChangePunctuationMode={(m) => void handleChangePunctuationMode(m)}
          exactRules={exactRules}
          pendingSuggestions={pendingSuggestions}
          onAddExactRule={handleAddExactRule}
          onRemoveExactRule={handleRemoveExactRule}
          onSuggestionAction={handleSuggestionAction}
          onSavePairCode={(next) => {
            setToken(next);
            if (!inTauri) {
              if (next) localStorage.setItem(TOKEN_STORAGE_KEY, next);
              else localStorage.removeItem(TOKEN_STORAGE_KEY);
            }
            setNotice('已更新配对码');
          }}
        />
      )}
    </MainShell>
  );
}

export default App;
