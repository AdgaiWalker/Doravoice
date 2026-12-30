import { execFile } from 'node:child_process';
import * as fs from 'node:fs/promises';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { isBlacklistedApp } from '@doravoice/core/privacy';
import type {
  DesktopInputBridge,
  ForegroundContext,
  UtteranceDevice,
} from '@doravoice/core/types';
import type {
  AudioInputDeviceInfo,
  AudioOutputDeviceInfo,
} from '../src/audio/btMicGuard.ts';
import { DesktopAudioCaptureBridge } from '../src/audio/captureBridge.ts';
import { PreRollAudioRing } from '../src/audio/preRollRing.ts';
import { HotkeyStateMachine } from '../src/hotkey/stateMachine.ts';
import { UiohookHotkeyAdapter } from '../src/hotkey/uiohookAdapter.ts';
import { ClipboardTransactionPaste } from '../src/paste/clipboardTx.ts';
import { DesktopWsClient } from '../src/ws/desktopWsClient.ts';
import {
  createCapsuleWindow,
  type NonFocusableCapsuleController,
} from './capsuleWindow.ts';

const execFileAsync = promisify(execFile);

export const DEFAULT_FG_CACHE_TTL_MS = 150;
export const DEFAULT_OSASCRIPT_TIMEOUT_MS = 400;

export interface ElectronOsInputBridgeOptions {
  fgCacheTtlMs?: number;
  osascriptTimeoutMs?: number;
  nowFn?: () => number;
  execOsascript?: (script: string, timeoutMs: number) => Promise<string>;
}

const TERMINAL_APP_IDS = new Set([
  'com.apple.Terminal',
  'com.googlecode.iterm2',
  'dev.warp.Warp-Stable',
  'net.kovidgoyal.kitty',
  'com.mitchellh.ghostty',
  'io.alacritty',
  'org.alacritty',
  'com.microsoft.WindowsTerminal',
  'org.gnome.Terminal',
]);

const FALLBACK_FOREGROUND_CONTEXT: ForegroundContext = {
  has_editable_focus: false,
  is_secure_input: false,
  is_terminal: false,
  app_id: '',
  app_name: '',
  window_title: '',
  last_input_idle_ms: 0,
};

function detectDesktopDevice(): UtteranceDevice {
  if (process.platform === 'darwin') {
    return { kind: 'desktop_mac', model: 'macOS Electron' };
  }
  if (process.platform === 'win32') {
    return { kind: 'desktop_win', model: 'Windows Electron' };
  }
  return { kind: 'desktop_linux', model: 'Linux Electron' };
}

export class ElectronOsInputBridge implements DesktopInputBridge {
  private readonly clipboardApi: Electron.Clipboard;
  private readonly ClipboardItemCtor: typeof Electron.ClipboardItem;
  private readonly fgCacheTtlMs: number;
  private readonly osascriptTimeoutMs: number;
  private readonly nowFn: () => number;
  private readonly execOsascriptFn:
    | ((script: string, timeoutMs: number) => Promise<string>)
    | undefined;

  private fgCache: { ctx: ForegroundContext; fetchedAtMs: number } | null = null;
  private inFlightFgPromise: Promise<ForegroundContext> | null = null;
  private fgProbeGeneration = 0;

  constructor(
    clipboardApi: Electron.Clipboard,
    ClipboardItemCtor: typeof Electron.ClipboardItem,
    options: ElectronOsInputBridgeOptions = {},
  ) {
    this.clipboardApi = clipboardApi;
    this.ClipboardItemCtor = ClipboardItemCtor;
    this.fgCacheTtlMs = options.fgCacheTtlMs ?? DEFAULT_FG_CACHE_TTL_MS;
    this.osascriptTimeoutMs =
      options.osascriptTimeoutMs ?? DEFAULT_OSASCRIPT_TIMEOUT_MS;
    this.nowFn = options.nowFn ?? (() => Date.now());
    this.execOsascriptFn = options.execOsascript;
  }

  async getForegroundContext(
    opts?: { forceRefresh?: boolean },
  ): Promise<ForegroundContext> {
    const forceRefresh = opts?.forceRefresh === true;
    if (!forceRefresh) {
      if (
        this.fgCache !== null &&
        this.nowFn() - this.fgCache.fetchedAtMs < this.fgCacheTtlMs
      ) {
        return this.fgCache.ctx;
      }
      if (this.inFlightFgPromise !== null) {
        return this.inFlightFgPromise;
      }
    }

    this.fgProbeGeneration += 1;
    const generation = this.fgProbeGeneration;

    const probePromise = this.probeForegroundContext()
      .then((ctx) => {
        if (generation >= this.fgProbeGeneration) {
          this.fgCache = { ctx, fetchedAtMs: this.nowFn() };
        }
        return ctx;
      })
      .finally(() => {
        if (this.inFlightFgPromise === probePromise) {
          this.inFlightFgPromise = null;
        }
      });

    this.inFlightFgPromise = probePromise;
    return probePromise;
  }

  private async probeForegroundContext(): Promise<ForegroundContext> {
    if (process.platform === 'darwin' || this.execOsascriptFn !== undefined) {
      try {
        const script = `
          tell application "System Events"
            set frontProc to first application process whose frontmost is true
            set appName to name of frontProc
            set bundleId to bundle identifier of frontProc
            set winTitle to ""
            try
              set winTitle to name of front window of frontProc
            end try
            set isFocusedEditable to false
            set isSecure to false
            try
              set focusedElem to value of attribute "AXFocusedUIElement" of frontProc
              set elemRole to value of attribute "AXRole" of focusedElem
              if elemRole is "AXTextField" or elemRole is "AXTextArea" or elemRole is "AXComboBox" or elemRole is "AXSearchField" or elemRole is "AXWebArea" then
                set isFocusedEditable to true
              end if
              try
                set subRole to value of attribute "AXSubrole" of focusedElem
                if subRole is "AXSecureTextField" then
                  set isSecure to true
                end if
              end try
            end try
            return bundleId & "||" & appName & "||" & winTitle & "||" & (isFocusedEditable as string) & "||" & (isSecure as string)
          end tell
        `;
        const stdout = this.execOsascriptFn
          ? await this.execOsascriptFn(script, this.osascriptTimeoutMs)
          : (
              await execFileAsync('osascript', ['-e', script], {
                timeout: this.osascriptTimeoutMs,
              })
            ).stdout;
        const [
          appId = '',
          appName = '',
          windowTitle = '',
          editableRaw = 'false',
          secureRaw = 'false',
        ] = stdout.trim().split('||');
        return {
          has_editable_focus: editableRaw === 'true',
          is_secure_input: secureRaw === 'true',
          is_terminal: TERMINAL_APP_IDS.has(appId),
          app_id: appId,
          app_name: appName,
          window_title: windowTitle,
          window_handle: `${appId}:${windowTitle}`,
          last_input_idle_ms: 0,
        };
      } catch {
        // Fallback when Accessibility permission is pending or osascript timed out
      }
    }

    return { ...FALLBACK_FOREGROUND_CONTEXT };
  }

  async windowExists(handle: string | number | undefined): Promise<boolean> {
    if (!handle) return true;
    const ctx = await this.getForegroundContext();
    if (!ctx.window_handle) return true;
    const [expectedApp] = String(handle).split(':');
    return !expectedApp || ctx.app_id === expectedApp;
  }

  async readAllClipboardFormats(): Promise<Array<{ format: string; data: Uint8Array }>> {
    const items: Array<{ format: string; data: Uint8Array }> = [];
    const clipItems = await this.clipboardApi.read();
    for (const clipItem of clipItems) {
      for (const fmt of clipItem.types) {
        try {
          if (fmt === 'electron application/bookmark') {
            const bm = await clipItem.getType('electron application/bookmark');
            items.push({
              format: fmt,
              data: new TextEncoder().encode(JSON.stringify(bm)),
            });
          } else {
            const payload = await clipItem.getType(fmt);
            if (payload instanceof Blob) {
              const ab = await payload.arrayBuffer();
              items.push({ format: fmt, data: new Uint8Array(ab) });
            }
          }
        } catch {
          // skip unreadable format
        }
      }
    }
    return items;
  }

  async writeAllClipboardFormats(
    items: Array<{ format: string; data: Uint8Array }>,
  ): Promise<void> {
    this.clipboardApi.clear();
    if (items.length === 0) return;
    const record: Record<string, Blob | Electron.ClipboardBookmark> = {};
    for (const item of items) {
      try {
        if (item.format === 'electron application/bookmark') {
          const parsed = JSON.parse(
            new TextDecoder().decode(item.data),
          ) as Electron.ClipboardBookmark;
          record[item.format] = parsed;
        } else {
          const copy = new Uint8Array(item.data.byteLength);
          copy.set(item.data);
          record[item.format] = new Blob([copy.buffer], { type: item.format });
        }
      } catch {
        // skip unsupported format
      }
    }
    if (Object.keys(record).length > 0) {
      await this.clipboardApi.write([new this.ClipboardItemCtor(record)]);
    }
  }

  async writeClipboardText(text: string): Promise<void> {
    await this.clipboardApi.writeText(text);
  }

  async readClipboardText(): Promise<string> {
    return this.clipboardApi.readText();
  }

  async sendPasteKeystroke(): Promise<void> {
    if (process.platform === 'darwin') {
      await execFileAsync(
        'osascript',
        [
          '-e',
          'tell application "System Events" to keystroke "v" using {command down}',
        ],
        { timeout: 1000 },
      );
      return;
    }
    if (process.platform === 'win32') {
      await execFileAsync(
        'powershell',
        [
          '-NoProfile',
          '-Command',
          'Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.SendKeys]::SendWait("^v")',
        ],
        { timeout: 1000 },
      );
      return;
    }
    await execFileAsync('xdotool', ['key', '--clearmodifiers', 'ctrl+v'], {
      timeout: 1000,
    });
  }
}

export async function startElectronDesktopApp(): Promise<void> {
  const electron = await import('electron');
  const { app, BrowserWindow, ClipboardItem, clipboard, ipcMain } = electron;

  const __dirname = path.dirname(fileURLToPath(import.meta.url));
  const htmlPath = path.join(__dirname, 'capsule.html');
  const preloadPath = path.join(__dirname, 'preload.ts');
  const workletPath = path.resolve(__dirname, '../../web/public/pcm-worklet.js');

  await app.whenReady();

  const { window: capsuleWindow, controller: capsule } =
    await createCapsuleWindow(BrowserWindow as never, htmlPath, preloadPath);

  ipcMain.on('capsule:copy-toast', (_event, text: unknown) => {
    if (typeof text === 'string' && text.length > 0) {
      void clipboard.writeText(text);
    }
  });

  ipcMain.handle('audio:get-worklet-code', async () => {
    return await fs.readFile(workletPath, 'utf8');
  });

  const gatewayToken = process.env.DORAVOICE_GATEWAY_TOKEN?.trim() ?? '';
  const wsUrl = process.env.DORAVOICE_WS_URL?.trim() || 'ws://127.0.0.1:47820/ws';
  const bridge = new ElectronOsInputBridge(clipboard, ClipboardItem);
  const pasteTx = new ClipboardTransactionPaste();
  const preRollRing = new PreRollAudioRing({
    onMicStart: () => {
      capsuleWindow.webContents.send('audio:mic-control', { action: 'start' });
    },
    onIdleStop: () => {
      capsuleWindow.webContents.send('audio:mic-control', { action: 'stop' });
    },
  });
  const wsClient = new DesktopWsClient({
    wsUrl,
    token: gatewayToken,
  });

  let activeCapsule: NonFocusableCapsuleController = capsule;
  let captureBridge!: DesktopAudioCaptureBridge;

  const machine = new HotkeyStateMachine({
    callbacks: {
      onCaptureArm: (tStartIso) => {
        preRollRing.startMicStream();
        void captureBridge.armCapture({
          tStartIso,
          checkForeground: () =>
            bridge.getForegroundContext({ forceRefresh: true }),
          device: detectDesktopDevice(),
          gatewayToken,
          isBlacklisted: isBlacklistedApp,
          onAllowed: () => {
            activeCapsule.showUpdate({
              visible: true,
              mode: 'armed',
              committedPrefix: '',
              provisionalText: '',
            });
          },
          onBlocked: () => {
            activeCapsule.hide();
            machine.reset();
          },
        });
      },
      onCaptureDebounceAbort: () => {
        captureBridge.cancelCapture('debounce');
        activeCapsule.hide();
      },
      onStateChange: (next) => {
        if (next === 'StreamingLocked') {
          activeCapsule.showUpdate({
            visible: true,
            mode: 'locked',
            committedPrefix: '',
            provisionalText: '',
          });
        } else if (next === 'StreamingPTT') {
          activeCapsule.showUpdate({
            visible: true,
            mode: 'ptt',
            committedPrefix: '',
            provisionalText: '',
          });
        }
      },
      onSeal: (_reason, tEndIso) => {
        preRollRing.markActivity();
        activeCapsule.showUpdate({
          visible: true,
          mode: 'settling',
          committedPrefix: '',
          provisionalText: '',
        });
        void captureBridge
          .sealCapture({
            tEndIso,
            checkForeground: () =>
              bridge.getForegroundContext({ forceRefresh: true }),
            isBlacklisted: isBlacklistedApp,
            onSecureAbort: () => {
              activeCapsule.hide();
              machine.completeTailSettle();
            },
          })
          .then((res) => {
            if (!res.stopped && !captureBridge.isSecureBlocked()) {
              machine.completeTailSettle();
            }
          });
      },
      onCancel: () => {
        captureBridge.cancelCapture('escape');
        activeCapsule.hide();
        machine.completeTailSettle();
      },
    },
  });

  captureBridge = new DesktopAudioCaptureBridge({
    preRollRing,
    wsClient,
    machine,
  });

  ipcMain.handle(
    'audio:select-input-device',
    (
      _event,
      payload: {
        inputs?: AudioInputDeviceInfo[];
        outputs?: AudioOutputDeviceInfo[];
      },
    ) => {
      const selection = captureBridge.selectPreferredMic(
        payload?.inputs ?? [],
        payload?.outputs ?? [],
      );
      return {
        selectedId: selection.selected?.id ?? null,
        bypassedBluetooth: selection.bypassedBluetooth,
        reason: selection.reason,
      };
    },
  );

  ipcMain.on(
    'audio:pcm-chunk',
    (
      _event,
      payload: {
        buffer?: ArrayBuffer | ArrayBufferView;
        rmsDbfs?: number;
        capturedAtMs?: number;
      },
    ) => {
      if (!payload || !payload.buffer) return;
      let samples: Int16Array;
      if (payload.buffer instanceof ArrayBuffer) {
        samples = new Int16Array(payload.buffer);
      } else if (ArrayBuffer.isView(payload.buffer)) {
        const view = payload.buffer;
        if (view.byteOffset % 2 === 0) {
          samples = new Int16Array(
            view.buffer,
            view.byteOffset,
            Math.floor(view.byteLength / 2),
          );
        } else {
          const copy = new Uint8Array(view.byteLength);
          copy.set(
            new Uint8Array(view.buffer, view.byteOffset, view.byteLength),
          );
          samples = new Int16Array(copy.buffer);
        }
      } else {
        return;
      }
      captureBridge.handleMicPcmChunk(
        samples,
        payload.rmsDbfs,
        payload.capturedAtMs,
      );
    },
  );

  wsClient.setCallbacks({
    onProvisional: (frame) => {
      activeCapsule.showUpdate({
        visible: true,
        mode: machine.getState() === 'StreamingLocked' ? 'locked' : 'ptt',
        committedPrefix: frame.committed_prefix,
        provisionalText: frame.provisional_text,
      });
    },
    onCommitted: (frame) => {
      activeCapsule.showUpdate({
        visible: true,
        mode: machine.getState() === 'StreamingLocked' ? 'locked' : 'ptt',
        committedPrefix: frame.committed_prefix,
        provisionalText: '',
      });
    },
    onFinal: (frame) => {
      void bridge
        .getForegroundContext({ forceRefresh: true })
        .catch(() => undefined)
        .then((freshFg) => {
          if (
            freshFg &&
            (freshFg.is_secure_input ||
              isBlacklistedApp(freshFg.app_id, freshFg.app_name))
          ) {
            activeCapsule.hide();
            machine.completeTailSettle();
            return;
          }
          return pasteTx
            .execute(
              {
                utteranceId: frame.utterance.id,
                cleanText: frame.utterance.clean_text,
                bridge,
                onShowToast: (toast) => {
                  activeCapsule.showToast(toast.text, toast.durationMs);
                },
              },
              freshFg,
            )
            .then((res) => {
              if (res.action !== 'fallback_toast') {
                activeCapsule.hide();
              }
              machine.completeTailSettle();
            });
        });
    },
    onCancelled: () => {
      activeCapsule.hide();
      machine.completeTailSettle();
    },
  });

  const adapter = new UiohookHotkeyAdapter({ machine });
  await adapter.start();

  app.on('will-quit', () => {
    adapter.stop();
    preRollRing.stopMicStream('quit');
    preRollRing.dispose();
    wsClient.close();
  });
}

if (typeof process !== 'undefined' && process.versions?.electron) {
  void startElectronDesktopApp();
}
