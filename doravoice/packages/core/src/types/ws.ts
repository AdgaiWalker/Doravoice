import type { StatsLedger } from './storage.ts';
import type {
  DoraVoiceUtterance,
  UtteranceDevice,
  UtteranceOutputAction,
  UtteranceScene,
  UtteranceSegment,
} from './utterance.ts';

export type WsClientFrame =
  | { type: 'auth'; token: string }
  | {
      type: 'start';
      utterance_id?: string;
      t_start?: string; // ISO-8601 UTC locked at mic trigger
      sample_rate: 16000;
      channels: 1;
      device: UtteranceDevice;
      scene?: Partial<UtteranceScene>;
      mode?: 'ptt' | 'locked' | 'web';
      refine_mode?: 'local_only' | 'cloud_with_local_fallback';
    }
  | {
      type: 'audio_chunk';
      seq: number;
      pcm_base64: string; // Int16LE 16kHz mono PCM (e.g. 3200 bytes = 100ms)
      rms_dbfs?: number;
      captured_at_ms?: number;
    }
  | { type: 'stop'; t_end?: string; output_action?: UtteranceOutputAction }
  | { type: 'cancel'; reason?: string }
  | { type: 'ping'; ts_ms: number };

// Also supports binary WS frames after `start`: raw Int16LE 16kHz mono PCM chunk (3200 bytes / 100ms).

export type WsServerFrame =
  | { type: 'auth_ok'; server_version: string; asr_ready: boolean }
  | {
      type: 'provisional';
      utterance_id: string;
      seq: number;
      provisional_text: string;
      committed_prefix: string;
      emitted_at_ms: number;
    }
  | {
      type: 'committed';
      utterance_id: string;
      seq: number;
      committed_prefix: string; // INVARIANT: next.startsWith(prev) ALWAYS
      segment: UtteranceSegment;
      removed_fillers: string[];
      degraded_to_local: boolean;
      emitted_at_ms: number;
    }
  | {
      type: 'final';
      utterance: DoraVoiceUtterance;
      stats: StatsLedger;
      degraded_to_local: boolean;
      emitted_at_ms: number;
    }
  | { type: 'cancelled'; utterance_id: string }
  | { type: 'stats_update'; stats: StatsLedger }
  | { type: 'pong'; ts_ms: number; server_ts_ms: number }
  | { type: 'error'; code: string; message: string; fatal: boolean };
