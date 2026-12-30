import type { HotkeyStateMachine } from './stateMachine.ts';

export interface UiohookKeyEventLike {
  keycode: number;
}

export interface UiohookEmitterLike {
  on(event: 'keydown' | 'keyup', listener: (ev: UiohookKeyEventLike) => void): void;
  off?(event: 'keydown' | 'keyup', listener: (ev: UiohookKeyEventLike) => void): void;
  removeListener?(
    event: 'keydown' | 'keyup',
    listener: (ev: UiohookKeyEventLike) => void,
  ): void;
  start(): void;
  stop(): void;
}

export interface UiohookAdapterOptions {
  machine: HotkeyStateMachine;
  triggerKeycode?: number;
  escapeKeycode?: number;
  hook?: UiohookEmitterLike;
  tickIntervalMs?: number;
}

export const DEFAULT_ESCAPE_KEYCODE = 1; // UiohookKey.Escape
export const DEFAULT_TRIGGER_KEYCODE = 3640; // UiohookKey.AltRight

export class UiohookHotkeyAdapter {
  private readonly machine: HotkeyStateMachine;
  private triggerKeycode: number;
  private escapeKeycode: number;
  private hook: UiohookEmitterLike | null;
  private readonly tickIntervalMs: number;

  private started = false;
  private triggerHeld = false;
  private tickTimer: ReturnType<typeof setInterval> | null = null;

  private readonly onKeyDown = (ev: UiohookKeyEventLike): void => {
    if (ev.keycode === this.escapeKeycode) {
      this.triggerHeld = false;
      this.machine.onEscape();
      this.syncTickTimer();
      return;
    }

    if (ev.keycode === this.triggerKeycode) {
      if (this.triggerHeld) {
        return; // Ignore OS key-repeat while holding hotkey
      }
      this.triggerHeld = true;
      this.machine.onTriggerDown();
      this.syncTickTimer();
    }
  };

  private readonly onKeyUp = (ev: UiohookKeyEventLike): void => {
    if (ev.keycode === this.triggerKeycode) {
      if (!this.triggerHeld) return;
      this.triggerHeld = false;
      this.machine.onTriggerUp();
      this.syncTickTimer();
    }
  };

  constructor(options: UiohookAdapterOptions) {
    this.machine = options.machine;
    this.triggerKeycode = options.triggerKeycode ?? DEFAULT_TRIGGER_KEYCODE;
    this.escapeKeycode = options.escapeKeycode ?? DEFAULT_ESCAPE_KEYCODE;
    this.hook = options.hook ?? null;
    this.tickIntervalMs = options.tickIntervalMs ?? 40;
  }

  async start(): Promise<void> {
    if (this.started) return;
    if (!this.hook) {
      const mod = (await import('uiohook-napi')) as {
        uIOhook: UiohookEmitterLike;
        UiohookKey: Record<string, number>;
      };
      this.hook = mod.uIOhook;
      if (typeof mod.UiohookKey?.Escape === 'number') {
        this.escapeKeycode = mod.UiohookKey.Escape;
      }
      if (
        this.triggerKeycode === DEFAULT_TRIGGER_KEYCODE &&
        typeof mod.UiohookKey?.AltRight === 'number'
      ) {
        this.triggerKeycode = mod.UiohookKey.AltRight;
      }
    }
    this.hook.on('keydown', this.onKeyDown);
    this.hook.on('keyup', this.onKeyUp);
    this.hook.start();
    this.started = true;
  }

  stop(): void {
    this.stopTickTimer();
    if (!this.started || !this.hook) return;
    if (typeof this.hook.off === 'function') {
      this.hook.off('keydown', this.onKeyDown);
      this.hook.off('keyup', this.onKeyUp);
    } else if (typeof this.hook.removeListener === 'function') {
      this.hook.removeListener('keydown', this.onKeyDown);
      this.hook.removeListener('keyup', this.onKeyUp);
    }
    try {
      this.hook.stop();
    } catch {
      // ignore
    }
    this.started = false;
    this.triggerHeld = false;
  }

  private syncTickTimer(): void {
    const state = this.machine.getState();
    const needsTimer = state === 'ArmedCapture' || state === 'StreamingLocked';
    if (needsTimer && this.tickTimer === null) {
      this.tickTimer = setInterval(() => {
        this.machine.tick();
        const next = this.machine.getState();
        if (next !== 'ArmedCapture' && next !== 'StreamingLocked') {
          this.stopTickTimer();
        }
      }, this.tickIntervalMs);
      if (typeof (this.tickTimer as { unref?: () => void }).unref === 'function') {
        (this.tickTimer as { unref: () => void }).unref();
      }
    } else if (!needsTimer) {
      this.stopTickTimer();
    }
  }

  private stopTickTimer(): void {
    if (this.tickTimer !== null) {
      clearInterval(this.tickTimer);
      this.tickTimer = null;
    }
  }
}
