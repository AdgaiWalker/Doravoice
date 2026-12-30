import { isBlacklistedApp as coreIsBlacklistedApp } from '@doravoice/core/privacy';
import type {
  DesktopInputBridge,
  ForegroundContext,
  UtteranceOutputAction,
  UtteranceScene,
} from '@doravoice/core/types';

const FALLBACK_BLACKLIST_PREFIXES = [
  'com.agilebits.onepassword',
  'com.apple.keychainaccess',
  'com.apple.passwords',
  'com.bitwarden.desktop',
  'com.lastpass.lastpass',
  'com.dashlane.',
  'com.keepassxc.',
  'org.keepassx.',
];

const FALLBACK_BLACKLIST_NAMES = [
  '1password',
  'keychain access',
  'passwords',
  'bitwarden',
  'lastpass',
  'dashlane',
  'keepassxc',
];

function checkBlacklisted(appId: string, appName?: string): boolean {
  try {
    return coreIsBlacklistedApp(appId, appName);
  } catch {
    const idLower = (appId || '').toLowerCase();
    const nameLower = (appName || '').toLowerCase();
    if (FALLBACK_BLACKLIST_PREFIXES.some((p) => idLower.startsWith(p))) {
      return true;
    }
    return FALLBACK_BLACKLIST_NAMES.some((n) => nameLower.includes(n));
  }
}

export interface BackspaceWatchOptions {
  injectedText: string;
  windowMs?: number;
  nowFn?: () => number;
  onCorrectionLearned?: (beforeText: string, afterText: string) => Promise<void> | void;
}

export class BackspaceWatch {
  private readonly injectedText: string;
  private readonly windowMs: number;
  private readonly nowFn: () => number;
  private readonly onCorrectionLearned:
    | ((beforeText: string, afterText: string) => Promise<void> | void)
    | undefined;
  private readonly startedAtMs: number;
  private backspaceSeen = false;
  private committed = false;

  constructor(options: BackspaceWatchOptions) {
    this.injectedText = options.injectedText;
    this.windowMs = options.windowMs ?? 15_000;
    this.nowFn = options.nowFn ?? (() => Date.now());
    this.onCorrectionLearned = options.onCorrectionLearned;
    this.startedAtMs = this.nowFn();
  }

  isActive(nowMs = this.nowFn()): boolean {
    return !this.committed && nowMs - this.startedAtMs <= this.windowMs;
  }

  recordBackspace(nowMs = this.nowFn()): void {
    if (!this.isActive(nowMs)) return;
    this.backspaceSeen = true;
  }

  async reportEditedText(afterText: string, nowMs = this.nowFn()): Promise<boolean> {
    if (!this.isActive(nowMs) || !this.backspaceSeen) {
      return false;
    }
    const trimmed = afterText.trim();
    if (!trimmed || trimmed === this.injectedText) {
      return false;
    }
    this.committed = true;
    await this.onCorrectionLearned?.(this.injectedText, trimmed);
    return true;
  }

  close(): void {
    this.committed = true;
  }
}

export interface ClipboardTransactionParams {
  utteranceId: string;
  cleanText: string;
  bridge: DesktopInputBridge;
  isWaylandBlocked?: boolean;
  restoreDelayMs?: number;
  backspaceWindowMs?: number;
  nowFn?: () => number;
  onArchiveHandoff?: (payload: {
    utteranceId: string;
    cleanText: string;
    outputAction: UtteranceOutputAction;
    scene: UtteranceScene;
  }) => Promise<void> | void;
  onShowToast?: (payload: { title: string; text: string; durationMs: number }) => void;
  onCorrectionLearned?: (beforeText: string, afterText: string) => Promise<void> | void;
}

export type ClipboardTransactionOutcome =
  | 'aborted_secure'
  | 'silent_archive'
  | 'fallback_toast'
  | 'pasted';

export interface ClipboardTransactionResult {
  action: ClipboardTransactionOutcome;
  output_action: UtteranceOutputAction | 'aborted_secure';
  pasted: boolean;
  pasted_text: string;
  archived: boolean;
  clipboardModified: boolean;
  injectedText: string;
  context: ForegroundContext;
  restorePromise: Promise<boolean>;
  backspaceWatch: BackspaceWatch | null;
}

export interface ClipboardTransactionConstructorOptions {
  bridge?: DesktopInputBridge;
  restoreDelayMs?: number;
  backspaceWindowMs?: number;
  isWaylandBlocked?: boolean;
  nowFn?: () => number;
  onArchiveHandoff?: ClipboardTransactionParams['onArchiveHandoff'];
  onShowToast?: ClipboardTransactionParams['onShowToast'];
  onCorrectionLearned?: ClipboardTransactionParams['onCorrectionLearned'];
}

export class ClipboardTransactionPaste {
  private readonly defaults: ClipboardTransactionConstructorOptions;

  constructor(defaults: ClipboardTransactionConstructorOptions = {}) {
    this.defaults = defaults;
  }

  async execute(
    paramsOrText: ClipboardTransactionParams | string,
    ctxOverride?: ForegroundContext,
  ): Promise<ClipboardTransactionResult> {
    const params: ClipboardTransactionParams =
      typeof paramsOrText === 'string'
        ? {
            utteranceId: `utt_${Date.now().toString(36)}`,
            cleanText: paramsOrText,
            bridge: this.defaults.bridge as DesktopInputBridge,
            restoreDelayMs: this.defaults.restoreDelayMs,
            backspaceWindowMs: this.defaults.backspaceWindowMs,
            isWaylandBlocked: this.defaults.isWaylandBlocked,
            nowFn: this.defaults.nowFn,
            onArchiveHandoff: this.defaults.onArchiveHandoff,
            onShowToast: this.defaults.onShowToast,
            onCorrectionLearned: this.defaults.onCorrectionLearned,
          }
        : paramsOrText;

    const { bridge, cleanText, utteranceId } = params;
    if (!bridge) {
      throw new Error('DesktopInputBridge is required');
    }
    const ctx = ctxOverride ?? (await bridge.getForegroundContext());

    // 1. Secure input / blacklisted password manager -> hard abort (0 paste, 0 archive)
    if (ctx.is_secure_input || checkBlacklisted(ctx.app_id, ctx.app_name)) {
      return {
        action: 'aborted_secure',
        output_action: 'aborted_secure',
        pasted: false,
        pasted_text: '',
        archived: false,
        clipboardModified: false,
        injectedText: '',
        context: ctx,
        restorePromise: Promise.resolve(false),
        backspaceWatch: null,
      };
    }

    // 2. Closed target window or Wayland paste restriction -> fallback toast + archive
    const windowExists = await bridge.windowExists(ctx.window_handle);
    if (!windowExists || params.isWaylandBlocked) {
      await params.onArchiveHandoff?.({
        utteranceId,
        cleanText,
        outputAction: 'fallback_toast',
        scene: {
          state: ctx.has_editable_focus ? 'active_window' : 'no_focus',
          app_id: ctx.app_id,
          app_name: ctx.app_name,
          window_title: ctx.window_title,
        },
      });
      params.onShowToast?.({
        title: 'DoraVoice 已归档（点击复制）',
        text: cleanText,
        durationMs: 4000,
      });
      return {
        action: 'fallback_toast',
        output_action: 'fallback_toast',
        pasted: false,
        pasted_text: '',
        archived: true,
        clipboardModified: false,
        injectedText: '',
        context: ctx,
        restorePromise: Promise.resolve(false),
        backspaceWatch: null,
      };
    }

    // 3. No editable focus -> silent archive (0 paste keystrokes, clipboard untouched)
    if (!ctx.has_editable_focus) {
      await params.onArchiveHandoff?.({
        utteranceId,
        cleanText,
        outputAction: 'silent_archive',
        scene: {
          state: 'no_focus',
          app_id: ctx.app_id,
          app_name: ctx.app_name,
          window_title: ctx.window_title,
        },
      });
      return {
        action: 'silent_archive',
        output_action: 'silent_archive',
        pasted: false,
        pasted_text: '',
        archived: true,
        clipboardModified: false,
        injectedText: '',
        context: ctx,
        restorePromise: Promise.resolve(false),
        backspaceWatch: null,
      };
    }

    // 4. Editable focus -> snapshot clipboard, inject once, restore after 450ms if unchanged
    const snapshot = await bridge.readAllClipboardFormats();
    const textToInject = ctx.is_terminal
      ? cleanText.replace(/[\r\n]+$/g, '')
      : cleanText;

    await bridge.writeClipboardText(textToInject);
    await bridge.sendPasteKeystroke();

    await params.onArchiveHandoff?.({
      utteranceId,
      cleanText,
      outputAction: 'pasted',
      scene: {
        state: 'active_window',
        app_id: ctx.app_id,
        app_name: ctx.app_name,
        window_title: ctx.window_title,
      },
    });

    const restoreDelayMs = params.restoreDelayMs ?? this.defaults.restoreDelayMs ?? 450;
    const restorePromise = new Promise<boolean>((resolve) => {
      const timer = setTimeout(() => {
        void (async () => {
          try {
            const current = await bridge.readClipboardText();
            if (current === textToInject) {
              await bridge.writeAllClipboardFormats(snapshot);
              resolve(true);
            } else {
              // User copied something else within 450ms; keep user's new clipboard
              resolve(false);
            }
          } catch {
            resolve(false);
          }
        })();
      }, restoreDelayMs);
      if (typeof (timer as { unref?: () => void }).unref === 'function') {
        (timer as { unref: () => void }).unref();
      }
    });

    const backspaceWatch = new BackspaceWatch({
      injectedText: textToInject,
      windowMs: params.backspaceWindowMs ?? this.defaults.backspaceWindowMs ?? 15_000,
      nowFn: params.nowFn ?? this.defaults.nowFn,
      onCorrectionLearned: params.onCorrectionLearned ?? this.defaults.onCorrectionLearned,
    });

    return {
      action: 'pasted',
      output_action: 'pasted',
      pasted: true,
      pasted_text: textToInject,
      archived: true,
      clipboardModified: true,
      injectedText: textToInject,
      context: ctx,
      restorePromise,
      backspaceWatch,
    };
  }
}
