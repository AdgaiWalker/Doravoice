import type {
  GatewayInfo,
  OverlayStatePayload,
  RuntimeStatus,
} from '../types/doravoice.ts';

interface TauriInternalsLike {
  invoke?: <T = unknown>(cmd: string, args?: Record<string, unknown>) => Promise<T>;
  transformCallback?: (callback: (payload: unknown) => void, once?: boolean) => number;
}

interface TauriGlobalLike {
  core?: {
    invoke?: <T = unknown>(cmd: string, args?: Record<string, unknown>) => Promise<T>;
  };
  event?: {
    listen?: <T = unknown>(
      event: string,
      handler: (ev: { payload: T }) => void,
    ) => Promise<() => void>;
  };
}

function getTauriWindow(): Window & {
  __TAURI_INTERNALS__?: TauriInternalsLike;
  __TAURI__?: TauriGlobalLike;
} {
  return window as unknown as Window & {
    __TAURI_INTERNALS__?: TauriInternalsLike;
    __TAURI__?: TauriGlobalLike;
  };
}

export function isTauriRuntime(): boolean {
  if (typeof window === 'undefined') return false;
  return '__TAURI_INTERNALS__' in window || '__TAURI__' in window;
}

export function isOverlayView(): boolean {
  if (typeof window === 'undefined') return false;
  return new URLSearchParams(window.location.search).get('view') === 'overlay';
}

export async function invokeTauri<T = unknown>(
  cmd: string,
  args?: Record<string, unknown>,
): Promise<T> {
  if (!isTauriRuntime()) {
    throw new Error(`Tauri runtime unavailable for command: ${cmd}`);
  }
  const win = getTauriWindow();
  const invoker = win.__TAURI_INTERNALS__?.invoke ?? win.__TAURI__?.core?.invoke;
  if (typeof invoker !== 'function') {
    throw new Error(`Tauri invoke bridge unavailable for command: ${cmd}`);
  }
  return invoker<T>(cmd, args);
}

let cachedGatewayInfoPromise: Promise<GatewayInfo> | null = null;

function normalizeGatewayInfo(raw: unknown): GatewayInfo {
  const obj = (raw ?? {}) as Record<string, unknown>;
  const baseUrl = String(obj.baseUrl ?? obj.base_url ?? '').replace(/\/+$/, '');
  const wsUrlRaw = obj.wsUrl ?? obj.ws_url;
  const wsUrl =
    typeof wsUrlRaw === 'string' && wsUrlRaw.length > 0
      ? wsUrlRaw
      : baseUrl
        ? `${baseUrl.replace(/^http/, 'ws')}/ws`
        : resolveBrowserWsUrl();
  const token = typeof obj.token === 'string' ? obj.token : '';
  return { baseUrl, wsUrl, token };
}

export function resolveBrowserWsUrl(): string {
  if (typeof window === 'undefined') {
    return 'ws://127.0.0.1:47821/ws';
  }
  const proto = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
  return `${proto}//${window.location.host}/ws`;
}

export async function getGatewayInfo(forceRefresh = false): Promise<GatewayInfo> {
  if (!isTauriRuntime()) {
    return {
      baseUrl: '',
      wsUrl: resolveBrowserWsUrl(),
      token: '',
    };
  }
  if (forceRefresh) {
    cachedGatewayInfoPromise = null;
  }
  if (!cachedGatewayInfoPromise) {
    cachedGatewayInfoPromise = invokeTauri<unknown>('get_gateway_info')
      .then((res) => normalizeGatewayInfo(res))
      .catch((err) => {
        cachedGatewayInfoPromise = null;
        throw err;
      });
  }
  return cachedGatewayInfoPromise;
}

export function resolveApiUrl(path: string, gatewayBaseUrl?: string): string {
  if (/^https?:\/\//i.test(path)) return path;
  const normalizedPath = path.startsWith('/') ? path : `/${path}`;
  if (!gatewayBaseUrl) return normalizedPath;
  return `${gatewayBaseUrl.replace(/\/+$/, '')}${normalizedPath}`;
}

export function registerServiceWorkerIfPwa(): void {
  if (isTauriRuntime()) return;
  if (typeof navigator !== 'undefined' && 'serviceWorker' in navigator) {
    navigator.serviceWorker.register('/sw.js').catch(() => undefined);
  }
}

export async function rePasteLatest(): Promise<{ ok: boolean; action?: string }> {
  return invokeTauri<{ ok: boolean; action?: string }>('re_paste_latest');
}

export async function toggleSoundFeedback(): Promise<{ enabled: boolean }> {
  return invokeTauri<{ enabled: boolean }>('toggle_sound_feedback');
}

export async function getRuntimeStatus(): Promise<RuntimeStatus> {
  return invokeTauri<RuntimeStatus>('get_runtime_status');
}

export async function openDataFolder(): Promise<void> {
  await invokeTauri<void>('open_data_folder');
}

export async function startNativeDictation(): Promise<void> {
  await invokeTauri<void>('start_dictation');
}

export async function stopNativeDictation(): Promise<unknown> {
  return invokeTauri<unknown>('stop_dictation');
}

export async function cancelNativeDictation(): Promise<boolean> {
  return invokeTauri<boolean>('cancel_dictation');
}

export async function resetOverlayPosition(): Promise<void> {
  await invokeTauri<void>('reset_overlay_position');
}

export async function startOverlayDrag(): Promise<void> {
  await invokeTauri<void>('start_overlay_drag');
}

export async function subscribeOverlayState(
  onUpdate: (state: OverlayStatePayload) => void,
): Promise<() => void> {
  if (!isTauriRuntime()) {
    return () => undefined;
  }
  const win = getTauriWindow();
  const listen = win.__TAURI__?.event?.listen;
  if (typeof listen === 'function') {
    try {
      return await listen<OverlayStatePayload>('doravoice://overlay-state', (ev) => {
        if (ev?.payload) onUpdate(ev.payload);
      });
    } catch {
      return () => undefined;
    }
  }
  return () => undefined;
}

export async function subscribeUtteranceSettled(
  onSettled: (utteranceId: string) => void,
): Promise<() => void> {
  if (!isTauriRuntime()) {
    return () => undefined;
  }
  const win = getTauriWindow();
  const listen = win.__TAURI__?.event?.listen;
  if (typeof listen === 'function') {
    try {
      return await listen<string>('doravoice://utterance-settled', (ev) => {
        if (typeof ev?.payload === 'string') onSettled(ev.payload);
      });
    } catch {
      return () => undefined;
    }
  }
  return () => undefined;
}
