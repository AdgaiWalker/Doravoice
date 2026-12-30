import { createHash, randomBytes } from 'node:crypto';
import type {
  DoraVoiceUtterance,
  UtteranceCaptureProfile,
  UtteranceDerivation,
  UtteranceDevice,
  UtteranceOutputAction,
  UtteranceScene,
  UtteranceSegment,
} from '@doravoice/core/types';
import { SecretTextRedactor } from '@doravoice/core/privacy';

export function generateUtteranceId(): string {
  return `utt_${randomBytes(6).toString('hex')}`;
}

export function concatInt16Arrays(chunks: Int16Array[]): Int16Array {
  let total = 0;
  for (const c of chunks) {
    total += c.length;
  }
  const out = new Int16Array(total);
  let offset = 0;
  for (const c of chunks) {
    out.set(c, offset);
    offset += c.length;
  }
  return out;
}

export function sha256BytesHex(data: Uint8Array): string {
  return createHash('sha256').update(data).digest('hex');
}

export function buildUtterance(params: {
  id?: string;
  t_start: string;
  t_end: string;
  ingested_at?: string;
  duration_ms: number;
  device: UtteranceDevice;
  output_action: UtteranceOutputAction;
  scene: UtteranceScene;
  verbatim_raw: string;
  clean_text: string;
  removed_fillers: string[];
  self_corrected: boolean;
  max_pause_ms: number;
  segments: UtteranceSegment[];
  ogg_opus_bytes: Uint8Array;
  capture_profile?: UtteranceCaptureProfile;
  derivation?: UtteranceDerivation;
}): DoraVoiceUtterance {
  const id = params.id?.trim() || generateUtteranceId();
  const ingested_at = params.ingested_at || new Date().toISOString();
  const tStartMs = Date.parse(params.t_start);
  const tEndMs = Date.parse(params.t_end);
  const dateUtc = Number.isFinite(tStartMs)
    ? new Date(tStartMs).toISOString().slice(0, 10)
    : new Date().toISOString().slice(0, 10);

  const computedDuration =
    Number.isFinite(tStartMs) && Number.isFinite(tEndMs) && tEndMs >= tStartMs
      ? tEndMs - tStartMs
      : params.duration_ms;

  const duration_ms = Math.max(params.duration_ms, computedDuration, 0);
  const hasAudio = params.ogg_opus_bytes.byteLength > 0;
  const audioSha = hasAudio ? sha256BytesHex(params.ogg_opus_bytes) : sha256BytesHex(new Uint8Array(0));

  const redactionProbe =
    SecretTextRedactor.redactText(params.clean_text).count +
    SecretTextRedactor.redactText(params.verbatim_raw).count +
    SecretTextRedactor.redactText(params.scene.app_name).count +
    SecretTextRedactor.redactText(params.scene.window_title).count;

  return {
    schema: 'doravoice-utterance/v1',
    id,
    t_start: params.t_start,
    t_end: params.t_end,
    ingested_at,
    duration_ms,
    device: params.device,
    output_action: params.output_action,
    scene: params.scene,
    verbatim_raw: params.verbatim_raw,
    clean_text: params.clean_text,
    removed_fillers: params.removed_fillers,
    cues: {
      self_corrected: params.self_corrected,
      max_pause_ms: Math.max(0, Math.round(params.max_pause_ms)),
    },
    segments: params.segments,
    counts: {
      verbatim_chars: Array.from(params.verbatim_raw).length,
      clean_chars: Array.from(params.clean_text).length,
    },
    audio: {
      tier: hasAudio ? 'hot_local' : 'none',
      local_rel_path: hasAudio ? `hot-audio/${dateUtc}/${id}.opus` : null,
      sha256: audioSha,
      bytes: params.ogg_opus_bytes.byteLength,
      github_release_tag: null,
      github_asset_id: null,
      ...(params.capture_profile !== undefined ? { capture_profile: params.capture_profile } : {}),
    },
    ...(params.derivation !== undefined ? { derivation: params.derivation } : {}),
    redacted_count: redactionProbe,
  };
}
