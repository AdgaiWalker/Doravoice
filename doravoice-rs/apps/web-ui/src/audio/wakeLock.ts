export interface WakeLockSentinelLike {
  readonly released: boolean;
  release(): Promise<void>;
  addEventListener?: (type: 'release', listener: () => void) => void;
  removeEventListener?: (type: 'release', listener: () => void) => void;
}

export interface WakeLockNavigatorLike {
  wakeLock?: {
    request(type: 'screen'): Promise<WakeLockSentinelLike>;
  };
}

export interface WakeLockManagerOptions {
  navigatorObj?: WakeLockNavigatorLike;
  onStateChange?: (active: boolean) => void;
}

export class WakeLockManager {
  private readonly navigatorObj: WakeLockNavigatorLike | undefined;
  private readonly onStateChange: ((active: boolean) => void) | undefined;
  private sentinel: WakeLockSentinelLike | null = null;
  private shouldHold = false;
  private readonly handleReleaseEvent = (): void => {
    this.onStateChange?.(false);
  };

  constructor(options: WakeLockManagerOptions = {}) {
    this.navigatorObj =
      options.navigatorObj ??
      (typeof navigator !== 'undefined'
        ? (navigator as unknown as WakeLockNavigatorLike)
        : undefined);
    this.onStateChange = options.onStateChange;
  }

  isSupported(): boolean {
    return Boolean(this.navigatorObj?.wakeLock?.request);
  }

  isActive(): boolean {
    return this.sentinel !== null && !this.sentinel.released;
  }

  getSentinel(): WakeLockSentinelLike | null {
    return this.sentinel;
  }

  async acquire(): Promise<boolean> {
    this.shouldHold = true;
    if (!this.navigatorObj?.wakeLock?.request) {
      return false;
    }
    if (this.isActive()) {
      return true;
    }
    try {
      const sentinel = await this.navigatorObj.wakeLock.request('screen');
      if (!this.shouldHold) {
        await sentinel.release().catch(() => undefined);
        return false;
      }
      this.sentinel = sentinel;
      sentinel.addEventListener?.('release', this.handleReleaseEvent);
      this.onStateChange?.(!sentinel.released);
      return !sentinel.released;
    } catch {
      this.onStateChange?.(false);
      return false;
    }
  }

  async reacquireIfActive(): Promise<boolean> {
    if (!this.shouldHold || this.isActive()) {
      return this.isActive();
    }
    return this.acquire();
  }

  async release(): Promise<void> {
    this.shouldHold = false;
    const current = this.sentinel;
    if (!current) {
      this.onStateChange?.(false);
      return;
    }
    try {
      current.removeEventListener?.('release', this.handleReleaseEvent);
      if (!current.released) {
        await current.release();
      }
    } catch {
      // Ignore errors from already-released sentinels
    } finally {
      this.sentinel = null;
      this.onStateChange?.(false);
    }
  }
}
