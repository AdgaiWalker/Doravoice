import type { BrowserWindowConstructorOptions } from 'electron';

export interface CapsulePayload {
  visible: boolean;
  mode: 'armed' | 'ptt' | 'locked' | 'settling' | 'toast' | 'hidden';
  committedPrefix: string;
  provisionalText: string;
  toastText?: string;
}

export interface CapsuleWindowLike {
  showInactive(): void;
  hide(): void;
  isVisible?(): boolean;
  setAlwaysOnTop?(flag: boolean, level?: string): void;
  setVisibleOnAllWorkspaces?(
    visible: boolean,
    options?: { visibleOnFullScreen?: boolean },
  ): void;
  loadFile?(filePath: string): Promise<void> | void;
  webContents: {
    send(channel: string, ...args: unknown[]): void;
  };
  destroy?(): void;
}

export type BrowserWindowCtorLike<T extends CapsuleWindowLike = CapsuleWindowLike> =
  new (options: BrowserWindowConstructorOptions) => T;

export function buildCapsuleWindowOptions(
  platform: NodeJS.Platform = process.platform,
): BrowserWindowConstructorOptions {
  const base: BrowserWindowConstructorOptions = {
    width: 440,
    height: 112,
    frame: false,
    transparent: true,
    alwaysOnTop: true,
    focusable: false,
    skipTaskbar: true,
    hasShadow: false,
    resizable: false,
    movable: true,
    show: false,
  };

  if (platform === 'darwin') {
    return {
      ...base,
      type: 'panel',
    };
  }

  return base;
}

export const getCapsuleWindowOptions = buildCapsuleWindowOptions;

export const CAPSULE_WINDOW_OPTIONS: BrowserWindowConstructorOptions =
  buildCapsuleWindowOptions();

export class NonFocusableCapsuleController {
  private readonly win: CapsuleWindowLike;
  private visible = false;
  private hideTimer: ReturnType<typeof setTimeout> | null = null;

  constructor(win: CapsuleWindowLike) {
    this.win = win;
  }

  isVisible(): boolean {
    return this.visible;
  }

  show(): void {
    this.showUpdate({
      visible: true,
      mode: 'armed',
      committedPrefix: '',
      provisionalText: '',
    });
  }

  updateText(committedPrefix: string, provisionalText: string): void {
    this.showUpdate({
      visible: true,
      mode: 'ptt',
      committedPrefix,
      provisionalText,
    });
  }

  showUpdate(payload: CapsulePayload): void {
    this.clearHideTimer();
    if (!payload.visible || payload.mode === 'hidden') {
      this.hide();
      return;
    }
    this.win.webContents.send('capsule:update', payload);
    if (!this.visible) {
      // Strictly non-focusable activation: never calls focus() or show()
      this.win.showInactive();
      this.visible = true;
    }
  }

  showToast(text: string, durationMs = 4000): void {
    this.showUpdate({
      visible: true,
      mode: 'toast',
      committedPrefix: '',
      provisionalText: '',
      toastText: text,
    });
    this.clearHideTimer();
    this.hideTimer = setTimeout(() => {
      this.hide();
    }, durationMs);
    if (typeof (this.hideTimer as { unref?: () => void }).unref === 'function') {
      (this.hideTimer as { unref: () => void }).unref();
    }
  }

  hide(): void {
    this.clearHideTimer();
    this.win.webContents.send('capsule:update', {
      visible: false,
      mode: 'hidden',
      committedPrefix: '',
      provisionalText: '',
    } satisfies CapsulePayload);
    if (this.visible) {
      this.win.hide();
      this.visible = false;
    }
  }

  private clearHideTimer(): void {
    if (this.hideTimer !== null) {
      clearTimeout(this.hideTimer);
      this.hideTimer = null;
    }
  }
}

export async function createCapsuleWindow<T extends CapsuleWindowLike>(
  BrowserWindowCtor: BrowserWindowCtorLike<T>,
  htmlPath: string,
  preloadPath: string,
  platform: NodeJS.Platform = process.platform,
): Promise<{ window: T; controller: NonFocusableCapsuleController }> {
  const baseOpts = buildCapsuleWindowOptions(platform);
  const win = new BrowserWindowCtor({
    ...baseOpts,
    webPreferences: {
      preload: preloadPath,
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
      backgroundThrottling: false,
    },
  });

  if (typeof win.setAlwaysOnTop === 'function') {
    win.setAlwaysOnTop(true, 'floating');
  }
  if (typeof win.setVisibleOnAllWorkspaces === 'function') {
    win.setVisibleOnAllWorkspaces(true, { visibleOnFullScreen: true });
  }
  if (typeof win.loadFile === 'function') {
    await win.loadFile(htmlPath);
  }

  return {
    window: win,
    controller: new NonFocusableCapsuleController(win),
  };
}

export class CapsuleWindowController extends NonFocusableCapsuleController {}

