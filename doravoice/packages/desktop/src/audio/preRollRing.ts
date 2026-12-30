export const PRE_ROLL_SAMPLE_RATE = 16000;
export const PRE_ROLL_DURATION_MS = 350;
export const PRE_ROLL_CAPACITY_SAMPLES =
  (PRE_ROLL_SAMPLE_RATE * PRE_ROLL_DURATION_MS) / 1000; // 5600 samples
export const IDLE_MIC_TIMEOUT_MS = 60_000;

export interface PreRollAudioRingOptions {
  capacityMs?: number;
  sampleRate?: number;
  capacitySamples?: number;
  idleTimeoutMs?: number;
  nowFn?: () => number;
  nowMs?: () => number;
  onIdleStop?: (reason: string) => void;
  onMicStart?: () => void;
}

export class PreRollAudioRing {
  private readonly capacity: number;
  private readonly idleTimeoutMs: number;
  private readonly nowFn: () => number;
  private readonly onIdleStop: ((reason: string) => void) | undefined;
  private readonly onMicStart: (() => void) | undefined;

  private readonly ring: Int16Array;
  private writeIdx = 0;
  private filledCount = 0;
  private micActive = false;
  private lastActivityMs = 0;
  private idleTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(options: PreRollAudioRingOptions = {}) {
    const sampleRate = options.sampleRate ?? PRE_ROLL_SAMPLE_RATE;
    const computedCapacity =
      options.capacitySamples ??
      (options.capacityMs !== undefined
        ? Math.max(1, Math.round((sampleRate * options.capacityMs) / 1000))
        : PRE_ROLL_CAPACITY_SAMPLES);
    this.capacity = computedCapacity;
    this.idleTimeoutMs = options.idleTimeoutMs ?? IDLE_MIC_TIMEOUT_MS;
    this.nowFn = options.nowMs ?? options.nowFn ?? (() => Date.now());
    this.onIdleStop = options.onIdleStop;
    this.onMicStart = options.onMicStart;
    this.ring = new Int16Array(this.capacity);
  }

  getCapacity(): number {
    return this.capacity;
  }

  getSampleCount(): number {
    return this.filledCount;
  }

  isMicActive(): boolean {
    return this.micActive;
  }

  isMicOpen(): boolean {
    return this.micActive;
  }

  startMicStream(nowMs = this.nowFn()): void {
    const wasActive = this.micActive;
    this.micActive = true;
    this.lastActivityMs = nowMs;
    if (!wasActive) {
      this.onMicStart?.();
    }
    this.scheduleIdleTimer();
  }

  markActivity(nowMs = this.nowFn()): void {
    this.lastActivityMs = nowMs;
    if (this.micActive) {
      this.scheduleIdleTimer();
    }
  }

  stopMicStream(reason = 'manual'): void {
    this.clearIdleTimer();
    if (!this.micActive) return;
    this.micActive = false;
    this.onIdleStop?.(reason);
  }

  tickIdle(nowMs = this.nowFn()): boolean {
    if (!this.micActive) return false;
    if (nowMs - this.lastActivityMs >= this.idleTimeoutMs) {
      this.stopMicStream('idle_timeout');
      return true;
    }
    return false;
  }

  checkIdle(nowMs = this.nowFn()): boolean {
    return this.tickIdle(nowMs);
  }

  push(samples: Int16Array, tsMs?: number): void {
    if (!this.micActive) {
      this.startMicStream(tsMs ?? this.nowFn());
    } else if (tsMs !== undefined) {
      this.markActivity(tsMs);
    }
    if (samples.length === 0 || this.capacity <= 0) return;

    if (samples.length >= this.capacity) {
      const tail = samples.subarray(samples.length - this.capacity);
      this.ring.set(tail, 0);
      this.writeIdx = 0;
      this.filledCount = this.capacity;
      return;
    }

    const firstPart = Math.min(samples.length, this.capacity - this.writeIdx);
    this.ring.set(samples.subarray(0, firstPart), this.writeIdx);
    const remaining = samples.length - firstPart;
    if (remaining > 0) {
      this.ring.set(samples.subarray(firstPart), 0);
    }

    this.writeIdx = (this.writeIdx + samples.length) % this.capacity;
    this.filledCount = Math.min(this.capacity, this.filledCount + samples.length);
  }

  peekPreRoll(): Int16Array {
    if (this.filledCount === 0) {
      return new Int16Array(0);
    }
    const out = new Int16Array(this.filledCount);
    if (this.filledCount < this.capacity) {
      out.set(this.ring.subarray(0, this.filledCount), 0);
      return out;
    }
    const tailLen = this.capacity - this.writeIdx;
    out.set(this.ring.subarray(this.writeIdx), 0);
    if (this.writeIdx > 0) {
      out.set(this.ring.subarray(0, this.writeIdx), tailLen);
    }
    return out;
  }

  drainPreRoll(): Int16Array {
    const out = this.peekPreRoll();
    this.clear();
    return out;
  }

  drain(): Int16Array {
    return this.drainPreRoll();
  }

  snapshot(): Int16Array {
    return this.peekPreRoll();
  }

  markHotkeyTrigger(tsMs = this.nowFn()): Int16Array {
    this.markActivity(tsMs);
    return this.drainPreRoll();
  }

  clear(): void {
    this.writeIdx = 0;
    this.filledCount = 0;
    this.ring.fill(0);
  }

  dispose(): void {
    this.clearIdleTimer();
    this.micActive = false;
    this.clear();
  }

  private scheduleIdleTimer(): void {
    this.clearIdleTimer();
    if (this.idleTimeoutMs <= 0) return;
    this.idleTimer = setTimeout(() => {
      this.tickIdle();
    }, this.idleTimeoutMs);
    if (typeof (this.idleTimer as { unref?: () => void }).unref === 'function') {
      (this.idleTimer as { unref: () => void }).unref();
    }
  }

  private clearIdleTimer(): void {
    if (this.idleTimer !== null) {
      clearTimeout(this.idleTimer);
      this.idleTimer = null;
    }
  }
}
