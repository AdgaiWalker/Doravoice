export const DEFAULT_ENERGY_GATE_DBFS = -38;
export const DEFAULT_PAUSE_THRESHOLD_MS = 500;

export interface VadEnergyAnalysis {
  rms_dbfs: number;
  is_speech: boolean;
  pause_ms_ended: number | null;
}

export class VadEnergyGate {
  private readonly thresholdDbfs: number;
  private readonly pauseThresholdMs: number;
  private silenceDurationMs: number;
  private hasHeardSpeech: boolean;

  constructor(
    thresholdDbfs: number = DEFAULT_ENERGY_GATE_DBFS,
    pauseThresholdMs: number = DEFAULT_PAUSE_THRESHOLD_MS,
  ) {
    this.thresholdDbfs = thresholdDbfs;
    this.pauseThresholdMs = pauseThresholdMs;
    this.silenceDurationMs = 0;
    this.hasHeardSpeech = false;
  }

  analyzeChunk(pcm16: Int16Array, durationMs: number): VadEnergyAnalysis {
    const rms_dbfs = computeRmsDbfs(pcm16);
    const is_speech = rms_dbfs >= this.thresholdDbfs;
    const safeDurationMs = Number.isFinite(durationMs) && durationMs > 0 ? durationMs : 0;

    let pause_ms_ended: number | null = null;
    if (!is_speech) {
      this.silenceDurationMs += safeDurationMs;
    } else {
      if (this.hasHeardSpeech && this.silenceDurationMs >= this.pauseThresholdMs) {
        pause_ms_ended = Math.round(this.silenceDurationMs);
      }
      this.silenceDurationMs = 0;
      this.hasHeardSpeech = true;
    }

    return {
      rms_dbfs,
      is_speech,
      pause_ms_ended,
    };
  }

  getCurrentSilenceMs(): number {
    return this.silenceDurationMs;
  }

  reset(): void {
    this.silenceDurationMs = 0;
    this.hasHeardSpeech = false;
  }
}

export function computeRmsDbfs(pcm16: Int16Array): number {
  if (pcm16.length === 0) {
    return -240;
  }
  let sumSq = 0;
  for (let i = 0; i < pcm16.length; i += 1) {
    const norm = pcm16[i]! / 32768;
    sumSq += norm * norm;
  }
  const rms = Math.sqrt(sumSq / pcm16.length);
  return 20 * Math.log10(rms + 1e-12);
}
