import WebSocket from 'ws';
import type {
  DoraVoiceUtterance,
  StatsLedger,
  UtteranceDevice,
  UtteranceOutputAction,
  UtteranceScene,
  UtteranceSegment,
  WsClientFrame,
  WsServerFrame,
} from '@doravoice/core/types';

export interface DesktopWsCallbacks {
  onAuthOk?: (frame: { server_version: string; asr_ready: boolean }) => void;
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
  onError?: (err: { code: string; message: string; fatal: boolean }) => void;
  onClose?: () => void;
}

export interface DesktopWsClientOptions {
  wsUrl?: string;
  token: string;
  callbacks?: DesktopWsCallbacks;
}

export class DesktopWsClient {
  private readonly wsUrl: string;
  private token: string;
  private callbacks: DesktopWsCallbacks;
  private ws: WebSocket | null = null;

  constructor(options: DesktopWsClientOptions) {
    this.wsUrl = options.wsUrl ?? 'ws://127.0.0.1:47820/ws';
    this.token = options.token;
    this.callbacks = options.callbacks ?? {};
  }

  setToken(token: string): void {
    this.token = token;
  }

  setCallbacks(callbacks: DesktopWsCallbacks): void {
    this.callbacks = callbacks;
  }

  isConnected(): boolean {
    return this.ws !== null && this.ws.readyState === WebSocket.OPEN;
  }

  connect(): Promise<void> {
    if (this.ws && this.ws.readyState === WebSocket.OPEN) {
      return Promise.resolve();
    }
    this.close();

    return new Promise<void>((resolve, reject) => {
      let settled = false;
      const socket = new WebSocket(this.wsUrl, {
        headers: {
          Authorization: `Bearer ${this.token}`,
        },
      });
      this.ws = socket;

      socket.on('open', () => {
        if (!settled) {
          settled = true;
          resolve();
        }
      });

      socket.on('message', (data) => {
        const raw = typeof data === 'string' ? data : data.toString('utf8');
        let frame: WsServerFrame;
        try {
          frame = JSON.parse(raw) as WsServerFrame;
        } catch {
          return;
        }
        switch (frame.type) {
          case 'auth_ok':
            this.callbacks.onAuthOk?.(frame);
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
          case 'error':
            this.callbacks.onError?.(frame);
            break;
        }
      });

      socket.on('error', (err) => {
        if (!settled) {
          settled = true;
          reject(err);
        }
        this.callbacks.onError?.({
          code: 'WS_TRANSPORT_ERROR',
          message: err.message,
          fatal: false,
        });
      });

      socket.on('close', () => {
        if (this.ws === socket) {
          this.ws = null;
        }
        if (!settled) {
          settled = true;
          reject(new Error('Desktop WebSocket closed before handshake completed'));
        }
        this.callbacks.onClose?.();
      });
    });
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
      mode: opts.mode ?? 'ptt',
      refine_mode: opts.refine_mode ?? 'cloud_with_local_fallback',
    });
  }

  sendPcm16(seq: number, samples: Int16Array, rmsDbfs?: number): boolean {
    const bytes = new Uint8Array(
      samples.buffer,
      samples.byteOffset,
      samples.byteLength,
    );
    return this.sendFrame({
      type: 'audio_chunk',
      seq,
      pcm_base64: Buffer.from(bytes).toString('base64'),
      rms_dbfs: rmsDbfs,
      captured_at_ms: Date.now(),
    });
  }

  stop(tEnd: string, outputAction: UtteranceOutputAction = 'pasted'): boolean {
    return this.sendFrame({
      type: 'stop',
      t_end: tEnd,
      output_action: outputAction,
    });
  }

  cancel(reason = 'escape'): boolean {
    return this.sendFrame({
      type: 'cancel',
      reason,
    });
  }

  close(): void {
    if (this.ws) {
      try {
        this.ws.close(1000, 'desktop_close');
      } catch {
        // ignore
      }
      this.ws = null;
    }
  }
}
