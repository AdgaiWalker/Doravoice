import { isBlacklistedApp } from '@doravoice/core/privacy';
import type {
  ForegroundContext,
  UtteranceDevice,
  UtteranceOutputAction,
} from '@doravoice/core/types';
import { HotkeyStateMachine } from '../hotkey/stateMachine.ts';
import { DesktopWsClient } from '../ws/desktopWsClient.ts';
import {
  BluetoothMicGuard,
  type AudioInputDeviceInfo,
  type AudioOutputDeviceInfo,
  type BluetoothMicSelectionResult,
} from './btMicGuard.ts';
import { PreRollAudioRing } from './preRollRing.ts';

export const DEFAULT_SPEECH_ACTIVITY_THRESHOLD_DBFS = -45;

export function computePcm16RmsDbfs(samples: Int16Array): number {
  if (samples.length === 0) {
    return -240;
  }
  let sumSq = 0;
  for (let i = 0; i < samples.length; i += 1) {
    const norm = samples[i]! / 32768;
    sumSq += norm * norm;
  }
  const rms = Math.sqrt(sumSq / samples.length);
  return 20 * Math.log10(rms + 1e-12);
}

export interface DesktopAudioCaptureBridgeOptions {
  preRollRing: PreRollAudioRing;
  wsClient: DesktopWsClient;
  machine: HotkeyStateMachine;
  btMicGuard?: BluetoothMicGuard;
  speechActivityThresholdDbfs?: number;
}

export interface ArmCaptureOptions {
  tStartIso: string;
  checkForeground: () => Promise<ForegroundContext>;
  device: UtteranceDevice;
  gatewayToken: string;
  mode?: 'ptt' | 'locked';
  refineMode?: 'local_only' | 'cloud_with_local_fallback';
  isBlacklisted?: (appId: string, appName?: string) => boolean;
  onAllowed?: (fg: ForegroundContext) => void;
  onBlocked?: (fg: ForegroundContext) => void;
  onError?: (err: unknown) => void;
}

export interface SealCaptureOptions {
  tEndIso: string;
  checkForeground: () => Promise<ForegroundContext>;
  isBlacklisted?: (appId: string, appName?: string) => boolean;
  onSecureAbort?: (fg: ForegroundContext) => void;
}

export interface SealCaptureResult {
  stopped: boolean;
  outputAction?: UtteranceOutputAction;
  context?: ForegroundContext;
}

export class DesktopAudioCaptureBridge {
  private readonly preRollRing: PreRollAudioRing;
  private readonly wsClient: DesktopWsClient;
  private readonly machine: HotkeyStateMachine;
  private readonly btMicGuard: BluetoothMicGuard;
  private readonly speechActivityThresholdDbfs: number;

  private seq = 0;
  private wsSessionActive = false;
  private secureBlocked = false;
  private armAttemptId = 0;
  private connectAndStartPromise: Promise<boolean> | null = null;

  constructor(options: DesktopAudioCaptureBridgeOptions) {
    this.preRollRing = options.preRollRing;
    this.wsClient = options.wsClient;
    this.machine = options.machine;
    this.btMicGuard =
      options.btMicGuard ??
      new BluetoothMicGuard({ preferBuiltInMicOverBluetooth: true });
    this.speechActivityThresholdDbfs =
      options.speechActivityThresholdDbfs ??
      DEFAULT_SPEECH_ACTIVITY_THRESHOLD_DBFS;
  }

  isSecureBlocked(): boolean {
    return this.secureBlocked;
  }

  isStreamingActive(): boolean {
    return this.wsSessionActive;
  }

  getArmAttemptId(): number {
    return this.armAttemptId;
  }

  getConnectAndStartPromise(): Promise<boolean> | null {
    return this.connectAndStartPromise;
  }

  selectPreferredMic(
    inputs: AudioInputDeviceInfo[],
    outputs: AudioOutputDeviceInfo[] = [],
  ): BluetoothMicSelectionResult {
    return this.btMicGuard.selectInputDevice({
      preferBuiltInMicOverBluetooth: true,
      inputs,
      outputs,
    });
  }

  handleMicPcmChunk(
    samples: Int16Array,
    rmsDbfs?: number,
    _capturedAtMs?: number,
  ): void {
    if (this.secureBlocked || samples.length === 0) {
      return;
    }

    const state = this.machine.getState();
    const isActiveStreamingState =
      this.wsSessionActive &&
      (state === 'StreamingPTT' ||
        state === 'StreamingLocked' ||
        state === 'ArmedCapture');

    if (isActiveStreamingState) {
      const effectiveRmsDbfs =
        rmsDbfs !== undefined && Number.isFinite(rmsDbfs)
          ? rmsDbfs
          : computePcm16RmsDbfs(samples);

      const preRoll = this.preRollRing.drainPreRoll();
      if (preRoll.length > 0) {
        this.seq += 1;
        this.wsClient.sendPcm16(this.seq, preRoll);
      }

      this.seq += 1;
      this.wsClient.sendPcm16(this.seq, samples, effectiveRmsDbfs);
      this.preRollRing.markActivity();
      this.machine.onAudioActivity(
        effectiveRmsDbfs > this.speechActivityThresholdDbfs,
      );
      return;
    }

    // Idle / pre-arm buffering: MUST omit capturedAtMs so idle frames do not reset the 60s idle timer.
    this.preRollRing.push(samples);
  }

  armCapture(opts: ArmCaptureOptions): Promise<boolean> {
    this.armAttemptId += 1;
    const attemptId = this.armAttemptId;
    this.secureBlocked = false;
    this.wsSessionActive = false;
    this.preRollRing.startMicStream();

    const blockedCheck = opts.isBlacklisted ?? isBlacklistedApp;
    const task = (async (): Promise<boolean> => {
      try {
        const fg = await opts.checkForeground();
        if (this.secureBlocked || this.armAttemptId !== attemptId) {
          return false;
        }
        if (fg.is_secure_input || blockedCheck(fg.app_id, fg.app_name)) {
          this.abortSecureInput();
          opts.onBlocked?.(fg);
          return false;
        }

        opts.onAllowed?.(fg);

        if (!opts.gatewayToken) {
          return false;
        }

        await this.wsClient.connect();
        if (this.secureBlocked || this.armAttemptId !== attemptId) {
          this.wsClient.cancel('cancelled');
          return false;
        }

        const mode =
          opts.mode ??
          (this.machine.getState() === 'StreamingLocked' ? 'locked' : 'ptt');
        const started = this.wsClient.start({
          t_start: opts.tStartIso,
          device: opts.device,
          scene: {
            state: fg.has_editable_focus ? 'active_window' : 'no_focus',
            app_id: fg.app_id,
            app_name: fg.app_name,
            window_title: fg.window_title,
          },
          mode,
          refine_mode: opts.refineMode,
        });
        if (!started) {
          return false;
        }

        this.wsSessionActive = true;
        const preRoll = this.preRollRing.drainPreRoll();
        if (preRoll.length > 0) {
          this.seq += 1;
          this.wsClient.sendPcm16(this.seq, preRoll);
        }
        return true;
      } catch (err) {
        this.wsSessionActive = false;
        opts.onError?.(err);
        return false;
      }
    })();

    this.connectAndStartPromise = task;
    return task;
  }

  async sealCapture(opts: SealCaptureOptions): Promise<SealCaptureResult> {
    const attemptAtSeal = this.armAttemptId;
    const pendingArm = this.connectAndStartPromise;
    if (pendingArm) {
      const armedOk = await pendingArm;
      if (
        !armedOk ||
        this.secureBlocked ||
        this.armAttemptId !== attemptAtSeal
      ) {
        this.wsSessionActive = false;
        return { stopped: false };
      }
    }

    const blockedCheck = opts.isBlacklisted ?? isBlacklistedApp;
    let fg: ForegroundContext | undefined;
    try {
      fg = await opts.checkForeground();
      if (
        this.secureBlocked ||
        this.armAttemptId !== attemptAtSeal ||
        fg.is_secure_input ||
        blockedCheck(fg.app_id, fg.app_name)
      ) {
        this.abortSecureInput();
        opts.onSecureAbort?.(fg);
        return { stopped: false, context: fg };
      }
    } catch {
      if (this.secureBlocked || this.armAttemptId !== attemptAtSeal) {
        this.wsSessionActive = false;
        return { stopped: false };
      }
    }

    if (!this.wsSessionActive) {
      return { stopped: false, context: fg };
    }

    const remainingPreRoll = this.preRollRing.drainPreRoll();
    if (remainingPreRoll.length > 0) {
      this.seq += 1;
      this.wsClient.sendPcm16(this.seq, remainingPreRoll);
    }

    const outputAction: UtteranceOutputAction = fg?.has_editable_focus
      ? 'pasted'
      : 'silent_archive';
    this.wsClient.stop(opts.tEndIso, outputAction);
    this.wsSessionActive = false;
    return { stopped: true, outputAction, context: fg };
  }

  cancelCapture(reason = 'escape'): void {
    this.armAttemptId += 1;
    this.wsSessionActive = false;
    this.connectAndStartPromise = null;
    this.preRollRing.clear();
    this.wsClient.cancel(reason);
  }

  abortSecureInput(): void {
    this.secureBlocked = true;
    this.armAttemptId += 1;
    this.wsSessionActive = false;
    this.connectAndStartPromise = null;
    this.preRollRing.clear();
    this.wsClient.cancel('secure_input');
  }
}
