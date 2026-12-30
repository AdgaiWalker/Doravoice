import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import type { UtteranceDevice, UtteranceScene } from '@doravoice/core/types';

const execFileAsync = promisify(execFile);

export const DESKTOP_ACTIVITY_TTL_MS = 120_000;

export class DesktopActivityTracker {
  private lastActivityMs = 0;
  private isLocked = false;
  private lastScene: Partial<UtteranceScene> | null = null;

  recordActivity(opts?: {
    locked?: boolean;
    idle_ms?: number;
    scene?: Partial<UtteranceScene>;
    timestamp_ms?: number;
  }): void {
    const now = opts?.timestamp_ms ?? Date.now();
    this.isLocked = Boolean(opts?.locked);
    if (this.isLocked) {
      this.lastActivityMs = 0;
    } else if (typeof opts?.idle_ms === 'number' && Number.isFinite(opts.idle_ms)) {
      this.lastActivityMs = Math.max(0, now - Math.max(0, opts.idle_ms));
    } else {
      this.lastActivityMs = now;
    }
    if (opts?.scene) {
      this.lastScene = { ...opts.scene };
    }
  }

  getLastScene(): Partial<UtteranceScene> | null {
    return this.lastScene;
  }

  async isDesktopActive(explicitDesktopIsActive?: boolean): Promise<boolean> {
    if (typeof explicitDesktopIsActive === 'boolean') {
      return explicitDesktopIsActive;
    }

    if (this.isLocked) {
      return false;
    }

    if (this.lastActivityMs > 0) {
      return Date.now() - this.lastActivityMs <= DESKTOP_ACTIVITY_TTL_MS;
    }

    if (process.platform === 'darwin') {
      return this.checkMacOsActive();
    }

    return false;
  }

  private async checkMacOsActive(): Promise<boolean> {
    try {
      const [hidRes, rootRes] = await Promise.all([
        execFileAsync('ioreg', ['-c', 'IOHIDSystem', '-r', '-d', '1'], { timeout: 1000 }),
        execFileAsync('ioreg', ['-n', 'Root', '-d', '1'], { timeout: 1000 }),
      ]);

      if (/"IOConsoleLocked"\s*=\s*Yes/i.test(rootRes.stdout)) {
        return false;
      }

      const match = /"HIDIdleTime"\s*=\s*(\d+)/.exec(hidRes.stdout);
      if (!match?.[1]) {
        return false;
      }
      const idleNs = Number(match[1]);
      if (!Number.isFinite(idleNs)) return false;
      const idleMs = idleNs / 1_000_000;
      return idleMs <= DESKTOP_ACTIVITY_TTL_MS;
    } catch {
      return false;
    }
  }

  async resolveScene(opts: {
    device: UtteranceDevice;
    scene?: Partial<UtteranceScene>;
    desktopIsActive?: boolean;
  }): Promise<UtteranceScene> {
    const incoming = opts.scene ?? {};

    if (opts.device.kind === 'mobile_web') {
      const active = await this.isDesktopActive(opts.desktopIsActive);
      if (!active) {
        return {
          state: 'remote_mobile',
          app_id: '',
          app_name: '',
          window_title: '',
        };
      }

      const fallbackScene = this.lastScene ?? {};
      const app_id = incoming.app_id ?? fallbackScene.app_id ?? '';
      const app_name = incoming.app_name ?? fallbackScene.app_name ?? '';
      const window_title = incoming.window_title ?? fallbackScene.window_title ?? '';

      if (!app_id && !app_name && !window_title) {
        return {
          state: 'remote_mobile',
          app_id: '',
          app_name: '',
          window_title: '',
        };
      }

      return {
        state: incoming.state ?? 'active_window',
        app_id,
        app_name,
        window_title,
      };
    }

    const app_id = incoming.app_id ?? '';
    const app_name = incoming.app_name ?? '';
    const window_title = incoming.window_title ?? '';
    const defaultState = app_id || app_name || window_title ? 'active_window' : 'no_focus';

    return {
      state: incoming.state ?? defaultState,
      app_id,
      app_name,
      window_title,
    };
  }
}
