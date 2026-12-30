export type HotkeyState =
  | 'Idle'
  | 'ArmedCapture'
  | 'StreamingPTT'
  | 'StreamingLocked'
  | 'TailSettling'
  | 'Cancelled';

export type HotkeySealReason =
  | 'ptt_release'
  | 'locked_toggle'
  | 'silence_auto_seal';

export interface HotkeyMachineCallbacks {
  onStateChange?: (next: HotkeyState, prev: HotkeyState, reason?: string) => void;
  onCaptureArm?: (tStartIso: string) => void;
  onCaptureDebounceAbort?: () => void;
  onStreamingStart?: (mode: 'ptt' | 'locked', tStartIso: string) => void;
  onSeal?: (reason: HotkeySealReason, tEndIso: string) => void;
  onCancel?: (reason: 'escape' | 'external') => void;
}

export interface HotkeyStateMachineOptions {
  debounceMs?: number;
  tapDebounceMs?: number;
  pttHoldThresholdMs?: number;
  pttThresholdMs?: number;
  lockedSilenceAutoSealMs?: number;
  lockedSilenceTimeoutMs?: number;
  nowFn?: () => number;
  callbacks?: HotkeyMachineCallbacks;
}

export class HotkeyStateMachine {
  private readonly debounceMs: number;
  private readonly pttHoldThresholdMs: number;
  private readonly lockedSilenceAutoSealMs: number;
  private readonly nowFn: () => number;
  private readonly callbacks: HotkeyMachineCallbacks;

  private state: HotkeyState = 'Idle';
  private triggerDownAtMs = 0;
  private lastSpeechAtMs = 0;
  private tStartIso = '';
  private streamingStarted = false;

  constructor(options: HotkeyStateMachineOptions = {}) {
    this.debounceMs = options.tapDebounceMs ?? options.debounceMs ?? 120;
    this.pttHoldThresholdMs = options.pttThresholdMs ?? options.pttHoldThresholdMs ?? 280;
    this.lockedSilenceAutoSealMs =
      options.lockedSilenceTimeoutMs ?? options.lockedSilenceAutoSealMs ?? 120_000;
    this.nowFn = options.nowFn ?? (() => Date.now());
    this.callbacks = options.callbacks ?? {};
  }

  getState(): HotkeyState {
    return this.state;
  }

  getStartTimestampIso(): string {
    return this.tStartIso;
  }

  onTriggerDown(nowMs = this.nowFn()): void {
    if (this.state === 'Idle' || this.state === 'Cancelled') {
      this.triggerDownAtMs = nowMs;
      this.lastSpeechAtMs = nowMs;
      this.tStartIso = new Date(nowMs).toISOString();
      this.streamingStarted = false;
      this.transition('ArmedCapture', 'trigger_down');
      this.callbacks.onCaptureArm?.(this.tStartIso);
      return;
    }

    if (this.state === 'StreamingLocked') {
      const tEndIso = new Date(nowMs).toISOString();
      this.transition('TailSettling', 'locked_toggle');
      this.callbacks.onSeal?.('locked_toggle', tEndIso);
    }
  }

  tick(nowMs = this.nowFn()): void {
    if (this.state === 'ArmedCapture') {
      const elapsed = nowMs - this.triggerDownAtMs;
      if (elapsed >= this.pttHoldThresholdMs) {
        this.transition('StreamingPTT', 'ptt_hold_threshold');
        if (!this.streamingStarted) {
          this.streamingStarted = true;
          this.callbacks.onStreamingStart?.('ptt', this.tStartIso);
        }
      }
      return;
    }

    if (this.state === 'StreamingLocked') {
      if (nowMs - this.lastSpeechAtMs >= this.lockedSilenceAutoSealMs) {
        const tEndIso = new Date(nowMs).toISOString();
        this.transition('TailSettling', 'silence_auto_seal');
        this.callbacks.onSeal?.('silence_auto_seal', tEndIso);
      }
    }
  }

  onTriggerUp(nowMs = this.nowFn()): void {
    if (this.state === 'ArmedCapture') {
      const elapsed = nowMs - this.triggerDownAtMs;
      if (elapsed < this.debounceMs) {
        this.transition('Idle', 'debounce_abort');
        this.tStartIso = '';
        this.streamingStarted = false;
        this.callbacks.onCaptureDebounceAbort?.();
        return;
      }

      if (elapsed >= this.pttHoldThresholdMs) {
        this.transition('StreamingPTT', 'ptt_hold_threshold');
        if (!this.streamingStarted) {
          this.streamingStarted = true;
          this.callbacks.onStreamingStart?.('ptt', this.tStartIso);
        }
        const tEndIso = new Date(nowMs).toISOString();
        this.transition('TailSettling', 'ptt_release');
        this.callbacks.onSeal?.('ptt_release', tEndIso);
        return;
      }

      // 120ms <= elapsed < 280ms -> tap-to-lock StreamingLocked
      this.lastSpeechAtMs = nowMs;
      this.transition('StreamingLocked', 'tap_to_lock');
      if (!this.streamingStarted) {
        this.streamingStarted = true;
        this.callbacks.onStreamingStart?.('locked', this.tStartIso);
      }
      return;
    }

    if (this.state === 'StreamingPTT') {
      const tEndIso = new Date(nowMs).toISOString();
      this.transition('TailSettling', 'ptt_release');
      this.callbacks.onSeal?.('ptt_release', tEndIso);
    }
  }

  onAudioActivity(hasSpeech: boolean, nowMs = this.nowFn()): void {
    if (!hasSpeech) return;
    if (
      this.state === 'ArmedCapture' ||
      this.state === 'StreamingPTT' ||
      this.state === 'StreamingLocked'
    ) {
      this.lastSpeechAtMs = nowMs;
    }
  }

  onEscape(): void {
    if (
      this.state === 'ArmedCapture' ||
      this.state === 'StreamingPTT' ||
      this.state === 'StreamingLocked'
    ) {
      this.streamingStarted = false;
      this.tStartIso = '';
      this.transition('Cancelled', 'escape');
      this.callbacks.onCancel?.('escape');
    }
  }

  onKeyDown(nowMs = this.nowFn(), _ctx?: Record<string, unknown>): void {
    this.onTriggerDown(nowMs);
  }

  onKeyUp(nowMs = this.nowFn()): void {
    this.onTriggerUp(nowMs);
  }

  onTick(nowMs = this.nowFn(), hasSpeechEnergy?: boolean): void {
    if (hasSpeechEnergy) {
      this.onAudioActivity(true, nowMs);
    }
    this.tick(nowMs);
  }

  onCancelKey(_nowMs = this.nowFn()): {
    pastedChars: number;
    archived: boolean;
    hideCapsule: boolean;
  } {
    this.onEscape();
    return {
      pastedChars: 0,
      archived: false,
      hideCapsule: true,
    };
  }

  completeTailSettle(): void {
    if (this.state === 'TailSettling' || this.state === 'Cancelled') {
      this.streamingStarted = false;
      this.tStartIso = '';
      this.transition('Idle', 'settle_complete');
    }
  }

  reset(): void {
    this.streamingStarted = false;
    this.tStartIso = '';
    this.transition('Idle', 'reset');
  }

  private transition(next: HotkeyState, reason?: string): void {
    const prev = this.state;
    if (prev === next) return;
    this.state = next;
    this.callbacks.onStateChange?.(next, prev, reason);
  }
}
