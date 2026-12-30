import type {
  DoraVoiceUtterance,
  StatsLedger,
  UtteranceDevice,
  UtteranceOutputAction,
  UtteranceScene,
  UtteranceSegment,
  WsClientFrame,
  WsServerFrame,
} from '../types/doravoice.ts';

export interface WsStreamCallbacks {
  onOpen?: () => void;
  onAuthOk?: (frame: { server_version: string; asr_ready: boolean }) => void;
  onSessionStarted?: (utteranceId: string) => void;
  onProvisional?: (frame: {
    utterance_id: string;
    seq: number;
    provisional_text: string;
    committed_prefix: string;
    emitted_at_ms: number;
  }) => void;
  onCommitted?: (frame: {
    utterance_id: string;
    seq: number;
    committed_prefix: string;
    segment: UtteranceSegment;
    removed_fillers: string[];
    degraded_to_local: boolean;
    emitted_at_ms: number;
  }) => void;
  onFinal?: (frame: {
    utterance: DoraVoiceUtterance;
    stats: StatsLedger;
    degraded_to_local: boolean;
    emitted_at_ms: number;
  }) => void;
  onCancelled?: (utteranceId: string) => void;
  onStatsUpdate?: (stats: StatsLedger) => void;
  onError?: (err: { code: string; message: string; fatal: boolean; utterance_id?: string }) => void;
  onClose?: (event: { code: number; reason: string }) => void;
}

export interface DoraVoiceWsClientOptions {
  wsUrl?: string;
  token: string;
  authMode?: 'protocol' | 'query';
  callbacks?: WsStreamCallbacks;
}

function bytesToBase64(bytes: Uint8Array): string {
  if (typeof Buffer !== 'undefined') {
    return Buffer.from(bytes).toString('base64');
  }
  let binary = '';
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

export function resolveDefaultWsUrl(): string {
  if (typeof window === 'undefined') {
    return 'ws://127.0.0.1:47821/ws';
  }
  const proto = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
  return `${proto}//${window.location.host}/ws`;
}

export class DoraVoiceWsClient {
  private wsUrl: string;
  private token: string;
  private readonly authMode: 'protocol' | 'query';
  private callbacks: WsStreamCallbacks;
  private ws: WebSocket | null = null;

  constructor(options: DoraVoiceWsClientOptions) {
    this.wsUrl = options.wsUrl ?? resolveDefaultWsUrl();
    this.token = options.token;
    this.authMode = options.authMode ?? 'protocol';
    this.callbacks = options.callbacks ?? {};
  }

  setWsUrl(wsUrl: string): void {
    if (wsUrl && wsUrl !== this.wsUrl) {
      this.wsUrl = wsUrl;
    }
  }

  setToken(token: string): void {
    this.token = token;
  }

  setCallbacks(callbacks: WsStreamCallbacks): void {
    this.callbacks = callbacks;
  }

  isConnected(): boolean {
    return this.ws !== null && this.ws.readyState === WebSocket.OPEN;
  }

  connect(): Promise<void> {
    if (this.ws && this.ws.readyState === WebSocket.OPEN) {
      return Promise.resolve();
    }
    if (this.ws) {
      try {
        this.ws.close();
      } catch {
        // ignore
      }
      this.ws = null;
    }

    return new Promise<void>((resolve, reject) => {
      let settled = false;
      const trimmedToken = this.token.trim();
      if (!trimmedToken) {
        reject(new Error('Gateway Bearer Token is required'));
        return;
      }

      const targetUrl =
        this.authMode === 'query'
          ? `${this.wsUrl}${this.wsUrl.includes('?') ? '&' : '?'}token=${encodeURIComponent(trimmedToken)}`
          : this.wsUrl;

      const socket =
        this.authMode === 'protocol'
          ? new WebSocket(targetUrl, [`doravoice.bearer.${trimmedToken}`])
          : new WebSocket(targetUrl);

      this.ws = socket;

      socket.onopen = () => {
        if (!settled) {
          settled = true;
          this.callbacks.onOpen?.();
          resolve();
        }
      };

      socket.onmessage = (event) => {
        if (typeof event.data !== 'string') return;
        let frame: WsServerFrame;
        try {
          frame = JSON.parse(event.data) as WsServerFrame;
        } catch {
          return;
        }
        this.dispatchServerFrame(frame);
      };

      socket.onerror = () => {
        if (!settled) {
          settled = true;
          reject(new Error('WebSocket connection failed'));
        }
        this.callbacks.onError?.({
          code: 'WS_ERROR',
          message: 'WebSocket transport error',
          fatal: false,
        });
      };

      socket.onclose = (ev) => {
        if (this.ws === socket) {
          this.ws = null;
        }
        if (!settled) {
          settled = true;
          reject(new Error(`WebSocket closed (${ev.code})`));
        }
        this.callbacks.onClose?.({ code: ev.code, reason: ev.reason });
      };
    });
  }

  private dispatchServerFrame(frame: WsServerFrame): void {
    switch (frame.type) {
      case 'auth_ok':
        this.callbacks.onAuthOk?.(frame);
        break;
      case 'session_started':
        this.callbacks.onSessionStarted?.(frame.utterance_id);
        break;
      case 'provisional':
        this.callbacks.onProvisional?.(frame);
        break;
      case 'committed':
        this.callbacks.onCommitted?.(frame);
        break;
      case 'final':
        this.callbacks.onFinal?.(frame);
        break;
      case 'cancelled':
        this.callbacks.onCancelled?.(frame.utterance_id);
        break;
      case 'stats_update':
        this.callbacks.onStatsUpdate?.(frame.stats);
        break;
      case 'error':
        this.callbacks.onError?.({
          code: frame.code,
          message: frame.message,
          fatal: frame.fatal,
          utterance_id: frame.utterance_id,
        });
        break;
      case 'pong':
        break;
    }
  }

  sendFrame(frame: WsClientFrame): boolean {
    if (!this.ws || this.ws.readyState !== WebSocket.OPEN) {
      return false;
    }
    this.ws.send(JSON.stringify(frame));
    return true;
  }

  start(opts: {
    utterance_id?: string;
    t_start: string;
    device: UtteranceDevice;
    scene?: Partial<UtteranceScene>;
    mode?: 'ptt' | 'locked' | 'web';
    refine_mode?: 'local_only' | 'cloud_with_local_fallback';
  }): boolean {
    return this.sendFrame({
      type: 'start',
      utterance_id: opts.utterance_id,
      t_start: opts.t_start,
      sample_rate: 16000,
      channels: 1,
      device: opts.device,
      scene: opts.scene,
      mode: opts.mode ?? 'web',
      refine_mode: opts.refine_mode ?? 'cloud_with_local_fallback',
    });
  }

  sendAudioChunk(
    seq: number,
    pcm16Bytes: Uint8Array,
    rmsDbfs?: number,
    capturedAtMs?: number,
    utteranceId?: string,
  ): boolean {
    return this.sendFrame({
      type: 'audio_chunk',
      utterance_id: utteranceId,
      seq,
      pcm_base64: bytesToBase64(pcm16Bytes),
      rms_dbfs: rmsDbfs,
      captured_at_ms: capturedAtMs,
    });
  }

  stop(
    tEnd: string,
    outputAction: UtteranceOutputAction = 'archived_web',
    utteranceId?: string,
  ): boolean {
    return this.sendFrame({
      type: 'stop',
      utterance_id: utteranceId,
      t_end: tEnd,
      output_action: outputAction,
    });
  }

  cancel(reason?: string, utteranceId?: string): boolean {
    return this.sendFrame({
      type: 'cancel',
      utterance_id: utteranceId,
      reason,
    });
  }

  ping(): boolean {
    return this.sendFrame({
      type: 'ping',
      ts_ms: Date.now(),
    });
  }

  close(): void {
    if (this.ws) {
      try {
        this.ws.close(1000, 'client_close');
      } catch {
        // ignore
      }
      this.ws = null;
    }
  }
}
