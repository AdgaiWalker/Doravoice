import { createServer, type IncomingMessage, type Server as HttpServer } from 'node:http';
import * as fs from 'node:fs';
import * as path from 'node:path';
import type { Duplex } from 'node:stream';
import { getRequestListener } from '@hono/node-server';
import { Hono, type Context } from 'hono';
import { WebSocketServer, type WebSocket } from 'ws';
import {
  DEFAULT_DASHSCOPE_MODEL,
  DEFAULT_DASHSCOPE_WS_URL,
  LexiconHotwordBias,
  MockAsrProvider,
  SherpaAsrProvider,
  SwitchableAsrProvider,
  type AsrProvider,
  type SwitchableAsrMode,
} from '@doravoice/core/asr';
import { OctokitGitHubColdVault } from '@doravoice/core/github';
import {
  KeychainCredentialStore,
  PersonalContextWriter,
  SecretTextRedactor,
  isBlacklistedApp,
  loadDoraVoiceConfig,
  resolveDoraVoiceHome,
  resolvePersonalContextDir,
  saveDoraVoiceConfig,
  setConfigValueByPath,
} from '@doravoice/core/privacy';
import { DeterministicCleaner, RefineEngine } from '@doravoice/core/refine';
import { LocalStorageEngine, decodeOggOpus, encodeOggOpus, encodeWavPcm16 } from '@doravoice/core/storage';
import type {
  CredentialStore,
  DoraVoiceUtterance,
  GitHubColdVault,
  GitHubConfig,
  RefineProvider,
  StorageEngine,
  UtteranceCaptureProfile,
  UtteranceDevice,
  UtteranceDeviceKind,
  UtteranceOutputAction,
  UtteranceScene,
  WsClientFrame,
  WsServerFrame,
} from '@doravoice/core/types';
import {
  InvalidAudioPayloadError,
  UnsupportedAudioFormatError,
  decodeAudioToPcm16,
  decodeM4aMp4ToPcm16,
} from './audioDecode.ts';
import {
  extractBearerFromAuthHeader,
  extractUpgradeToken,
  resolveGatewayToken,
  timingSafeTokenEqual,
} from './auth.ts';
import { DesktopActivityTracker } from './remoteScene.ts';
import { WsStreamingHandler } from './streamingSession.ts';
import { buildUtterance, generateUtteranceId } from './utteranceBuilder.ts';

export const DORAVOICE_SERVER_VERSION = '0.1.0';

export interface DoraVoiceServerOptions {
  port?: number;
  host?: string;
  homeDir?: string;
  contextDir?: string;
  token?: string;
  asr?: AsrProvider;
  asrMode?:
    | 'mock'
    | 'sherpa'
    | 'auto'
    | 'online'
    | 'sensevoice'
    | 'qwen3_local'
    | 'dashscope_qwen31';
  llmBaseUrl?: string;
  llmModel?: string;
  llmApiKey?: string | null;
  refineMode?: 'local_only' | 'cloud_with_local_fallback';
  opusBitrate?: number;
  archiveSampleRate?: 16000 | 24000 | 48000;
  refine?: RefineProvider;
  storage?: StorageEngine;
  githubConfig?: GitHubConfig;
  githubVault?: GitHubColdVault | null;
  githubSyncIntervalMs?: number;
  credentialStore?: CredentialStore;
  webDistDir?: string;
}

export interface DoraVoiceServerHandle {
  app: Hono;
  httpServer: HttpServer;
  wss: WebSocketServer;
  port: number;
  host: string;
  token: string;
  storage: StorageEngine;
  asr: AsrProvider;
  activityTracker: DesktopActivityTracker;
  start(): Promise<{ port: number; host: string; url: string; wsUrl: string }>;
  close(): Promise<void>;
}

const MIME_TYPES: Record<string, string> = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'application/javascript; charset=utf-8',
  '.mjs': 'application/javascript; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.webmanifest': 'application/manifest+json; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.ico': 'image/x-icon',
  '.wasm': 'application/wasm',
};

function redactUtterance(utt: DoraVoiceUtterance, includeVerbatim: boolean): DoraVoiceUtterance {
  let count = 0;
  const cleanRes = SecretTextRedactor.redactText(utt.clean_text);
  count += cleanRes.count;
  const rawRes = SecretTextRedactor.redactText(utt.verbatim_raw);
  count += rawRes.count;
  const appRes = SecretTextRedactor.redactText(utt.scene.app_name);
  count += appRes.count;
  const titleRes = SecretTextRedactor.redactText(utt.scene.window_title);
  count += titleRes.count;

  const segments = utt.segments.map((seg) => {
    const sClean = SecretTextRedactor.redactText(seg.clean);
    const sRaw = SecretTextRedactor.redactText(seg.raw);
    count += sClean.count + sRaw.count;
    return {
      ...seg,
      clean: sClean.redacted,
      raw: includeVerbatim ? sRaw.redacted : '',
    };
  });

  return {
    ...utt,
    scene: {
      ...utt.scene,
      app_name: appRes.redacted,
      window_title: titleRes.redacted,
    },
    verbatim_raw: includeVerbatim ? rawRes.redacted : '',
    clean_text: cleanRes.redacted,
    segments,
    redacted_count: Math.max(utt.redacted_count ?? 0, count),
  };
}

function resolveDefaultWebDistDir(): string {
  const candidates = [
    path.resolve(import.meta.dir ?? process.cwd(), '../../web/dist'),
    path.resolve(process.cwd(), 'packages/web/dist'),
    path.resolve(process.cwd(), '../web/dist'),
  ];
  for (const c of candidates) {
    if (fs.existsSync(c)) return c;
  }
  return candidates[0]!;
}

type IngestAudioFormat = 'ogg_opus' | 'webm_opus' | 'wav' | 'pcm_s16le' | 'm4a' | 'mp4';

function normalizeIngestAudioFormat(raw?: string | null): IngestAudioFormat | null {
  if (!raw) return null;
  const s = raw.trim().toLowerCase();
  if (!s) return null;
  if (s === 'ogg_opus' || s === 'ogg' || s.includes('ogg')) return 'ogg_opus';
  if (s === 'webm_opus' || s === 'webm' || s.includes('webm')) return 'webm_opus';
  if (s === 'pcm_s16le' || s === 'pcm' || s.includes('pcm')) return 'pcm_s16le';
  if (s === 'wav' || s === 'wave' || s.includes('wav')) return 'wav';
  if (
    s === 'm4a' ||
    s === 'audio/x-m4a' ||
    s === 'audio/m4a' ||
    s === 'audio/aac' ||
    s.includes('x-m4a') ||
    s.includes('m4a') ||
    s.includes('aac')
  ) {
    return 'm4a';
  }
  if (s === 'mp4' || s === 'audio/mp4' || s === 'video/mp4' || s.includes('mp4')) {
    return 'mp4';
  }
  return null;
}

function isIsoBmffFtyp(bytes: Uint8Array): boolean {
  return (
    bytes.byteLength >= 8 &&
    bytes[4] === 0x66 &&
    bytes[5] === 0x74 &&
    bytes[6] === 0x79 &&
    bytes[7] === 0x70
  );
}

export async function createDoraVoiceServer(
  opts: DoraVoiceServerOptions = {},
): Promise<DoraVoiceServerHandle> {
  const host = opts.host ?? process.env.DORAVOICE_HOST?.trim() ?? '127.0.0.1';
  const requestedPort =
    opts.port !== undefined ? opts.port : Number(process.env.DORAVOICE_PORT ?? 47820);
  const homeDir = resolveDoraVoiceHome(opts.homeDir);
  const contextDir = resolvePersonalContextDir(opts.contextDir);
  const diskCfg = loadDoraVoiceConfig(homeDir);
  const credentialStore = opts.credentialStore ?? new KeychainCredentialStore();
  const token = await resolveGatewayToken({
    explicitToken: opts.token,
    credentialStore,
  });

  const storage = opts.storage ?? new LocalStorageEngine({ homeDir });
  const envAsrMode = process.env.DORAVOICE_ASR_MODE?.trim();
  const requestedAsrMode = opts.asrMode ?? (envAsrMode || undefined) ?? diskCfg.asr.mode;
  let switchableAsr: SwitchableAsrProvider | null = null;
  let asr: AsrProvider;
  if (opts.asr) {
    asr = opts.asr;
  } else if (requestedAsrMode === 'mock') {
    asr = new MockAsrProvider();
  } else {
    const initialMode: SwitchableAsrMode =
      requestedAsrMode === 'qwen3_local' ||
      requestedAsrMode === 'dashscope_qwen31' ||
      requestedAsrMode === 'sensevoice' ||
      requestedAsrMode === 'online' ||
      requestedAsrMode === 'auto'
        ? requestedAsrMode
        : 'auto';
    const sherpaBase = new SherpaAsrProvider({
      mode: initialMode === 'sensevoice' ? 'sensevoice' : 'online',
    });
    switchableAsr = new SwitchableAsrProvider({
      initialMode,
      credentialStore,
      dashscopeModel: diskCfg.asr.dashscope_model || DEFAULT_DASHSCOPE_MODEL,
      dashscopeWsUrl: diskCfg.asr.dashscope_ws_url || DEFAULT_DASHSCOPE_WS_URL,
      sherpaProvider: sherpaBase,
    });
    asr = switchableAsr;
  }

  const llmBaseUrl =
    opts.llmBaseUrl ??
    (process.env.DORAVOICE_LLM_BASE_URL?.trim() || undefined) ??
    diskCfg.llm.base_url;
  const llmModel =
    opts.llmModel ??
    (process.env.DORAVOICE_LLM_MODEL?.trim() || undefined) ??
    diskCfg.llm.model;
  const llmApiKey =
    opts.llmApiKey !== undefined
      ? opts.llmApiKey
      : process.env.DORAVOICE_LLM_API_KEY?.trim() || undefined;
  const envRefineMode = process.env.DORAVOICE_REFINE_MODE?.trim();
  const resolvedRefineRaw =
    opts.refineMode ??
    (envRefineMode === 'local_only' || envRefineMode === 'cloud_with_local_fallback'
      ? envRefineMode
      : undefined) ??
    diskCfg.llm.refine_mode;
  const defaultRefineMode: 'local_only' | 'cloud_with_local_fallback' =
    resolvedRefineRaw === 'cloud_with_local_fallback'
      ? 'cloud_with_local_fallback'
      : 'local_only';

  const envBitrateRaw = process.env.DORAVOICE_OPUS_BITRATE?.trim();
  const envBitrate =
    envBitrateRaw && /^\d+$/.test(envBitrateRaw) ? Number(envBitrateRaw) : undefined;
  const rawOpusBitrate = opts.opusBitrate ?? envBitrate ?? diskCfg.audio.opus_bitrate;
  const resolvedOpusBitrate = Number.isFinite(rawOpusBitrate)
    ? Math.min(128000, Math.max(12000, Math.round(rawOpusBitrate)))
    : 48000;

  const envArchiveRateRaw = process.env.DORAVOICE_ARCHIVE_SAMPLE_RATE?.trim();
  const envArchiveRate =
    envArchiveRateRaw === '16000' ||
    envArchiveRateRaw === '24000' ||
    envArchiveRateRaw === '48000'
      ? (Number(envArchiveRateRaw) as 16000 | 24000 | 48000)
      : undefined;
  const rawArchiveRate =
    opts.archiveSampleRate ?? envArchiveRate ?? diskCfg.audio.archive_sample_rate;
  const resolvedArchiveSampleRate: 16000 | 24000 | 48000 =
    rawArchiveRate === 16000 || rawArchiveRate === 24000 || rawArchiveRate === 48000
      ? rawArchiveRate
      : 48000;

  const refine =
    opts.refine ??
    new RefineEngine({
      baseUrl: llmBaseUrl,
      model: llmModel,
      apiKey: llmApiKey,
      credentialStore,
    });

  const envGhOwner = process.env.DORAVOICE_GITHUB_OWNER?.trim();
  const envGhRepo = process.env.DORAVOICE_GITHUB_REPO?.trim();
  const envGhBranch = process.env.DORAVOICE_GITHUB_BRANCH?.trim();
  const envGhApiUrl = process.env.DORAVOICE_GITHUB_API_URL?.trim();
  const effectiveGithubConfig: GitHubConfig | undefined =
    opts.githubConfig ??
    (envGhOwner && envGhRepo
      ? {
          enabled: true,
          owner: envGhOwner,
          repo: envGhRepo,
          branch: envGhBranch || diskCfg.github.branch || 'main',
          retention_days: diskCfg.github.retention_days,
          ...(envGhApiUrl || diskCfg.github.api_base_url
            ? { api_base_url: envGhApiUrl || diskCfg.github.api_base_url }
            : {}),
        }
      : diskCfg.github.enabled && diskCfg.github.owner && diskCfg.github.repo
        ? {
            enabled: true,
            owner: diskCfg.github.owner,
            repo: diskCfg.github.repo,
            branch: diskCfg.github.branch || 'main',
            retention_days: diskCfg.github.retention_days,
            ...(diskCfg.github.api_base_url
              ? { api_base_url: diskCfg.github.api_base_url }
              : {}),
          }
        : undefined);

  let githubVault: GitHubColdVault | null =
    opts.githubVault !== undefined ? opts.githubVault : null;
  if (
    githubVault === null &&
    opts.githubVault === undefined &&
    effectiveGithubConfig?.enabled &&
    effectiveGithubConfig.owner &&
    effectiveGithubConfig.repo
  ) {
    githubVault = new OctokitGitHubColdVault({
      config: effectiveGithubConfig,
      storage,
      homeDir,
      credentialStore,
    });
  }

  const activityTracker = new DesktopActivityTracker();
  const webDistDir = opts.webDistDir ?? resolveDefaultWebDistDir();
  const ownsStorage = !opts.storage;
  const ownsAsr = !opts.asr;

  const app = new Hono();

  // CORS headers for PWA / Tailscale / localhost dev
  app.use('*', async (c, next) => {
    c.header('Access-Control-Allow-Origin', '*');
    c.header(
      'Access-Control-Allow-Headers',
      'Authorization, Content-Type, Idempotency-Key, X-Recorded-At, X-Recorded-End, X-Device-Kind, X-Device-Model, X-Audio-Format, X-Sample-Rate, X-Capture-Profile',
    );
    c.header('Access-Control-Allow-Methods', 'GET, POST, OPTIONS');
    if (c.req.method === 'OPTIONS') {
      return c.body(null, 204);
    }
    await next();
  });

  const healthHandler = (c: Context) => {
    return c.json({
      ok: true,
      version: DORAVOICE_SERVER_VERSION,
      asr_ready: asr.isReady(),
      asr_model: asr.getModelId?.() ?? asr.name,
      asr_active_mode: switchableAsr ? switchableAsr.getActiveMode() : requestedAsrMode,
      llm_configured: Boolean(llmBaseUrl || llmApiKey),
    });
  };
  app.get('/healthz', healthHandler);
  app.get('/health', healthHandler);

  // Bearer token auth gate on /api/v1/*
  app.use('/api/v1/*', async (c, next) => {
    const authHeader = c.req.header('authorization');
    const queryToken = c.req.query('token');
    const supplied = extractBearerFromAuthHeader(authHeader) ?? queryToken?.trim() ?? '';
    if (!timingSafeTokenEqual(supplied, token)) {
      return c.json({ ok: false, error: 'unauthorized' }, 401);
    }
    await next();
  });

  app.post('/api/v1/desktop/activity', async (c) => {
    let body: Record<string, unknown> = {};
    try {
      body = (await c.req.json()) as Record<string, unknown>;
    } catch {
      body = {};
    }
    activityTracker.recordActivity({
      locked: typeof body.locked === 'boolean' ? body.locked : false,
      idle_ms: typeof body.idle_ms === 'number' ? body.idle_ms : undefined,
      scene:
        body.scene && typeof body.scene === 'object'
          ? (body.scene as Partial<UtteranceScene>)
          : undefined,
      timestamp_ms: typeof body.timestamp_ms === 'number' ? body.timestamp_ms : Date.now(),
    });
    return c.json({ ok: true });
  });

  app.post('/api/v1/ingest', async (c) => {
    const contentType = (c.req.header('content-type') ?? '').toLowerCase();
    const headerIdempotency = c.req.header('idempotency-key')?.trim();
    const headerRecordedAt = c.req.header('x-recorded-at')?.trim();
    const headerRecordedEnd = c.req.header('x-recorded-end')?.trim();
    const headerDeviceKind = c.req.header('x-device-kind')?.trim();
    const headerDeviceModel = c.req.header('x-device-model')?.trim();
    const headerAudioFormat = c.req.header('x-audio-format')?.trim();
    const headerSampleRate = c.req.header('x-sample-rate')?.trim();

    let clientUtteranceId = headerIdempotency || '';
    let tStart = headerRecordedAt || '';
    let tEnd = headerRecordedEnd || '';
    let device: UtteranceDevice = {
      kind: (headerDeviceKind as UtteranceDeviceKind) || 'external_ingest',
      model: headerDeviceModel || 'External Ingest',
    };
    let rawScene: Partial<UtteranceScene> | undefined;
    let outputAction: UtteranceOutputAction | undefined;
    const parsedHeaderFormat = normalizeIngestAudioFormat(headerAudioFormat);
    let hasExplicitFormat = Boolean(headerAudioFormat);
    let audioFormat: IngestAudioFormat =
      parsedHeaderFormat ?? ((headerAudioFormat as IngestAudioFormat) || 'wav');
    let sampleRate = headerSampleRate ? Number(headerSampleRate) : 16000;
    let desktopIsActive: boolean | undefined;
    let isSecureInput = false;
    let audioBytes = new Uint8Array(0);
    let refineMode: 'local_only' | 'cloud_with_local_fallback' = defaultRefineMode;

    if (contentType.includes('multipart/form-data')) {
      const form = await c.req.formData();
      const audioEntry = form.get('audio') ?? form.get('file');
      if (audioEntry && typeof audioEntry !== 'string') {
        audioBytes = new Uint8Array(await audioEntry.arrayBuffer());
      }
      const getStr = (k: string): string | undefined => {
        const v = form.get(k);
        return typeof v === 'string' && v.trim() ? v.trim() : undefined;
      };
      clientUtteranceId = getStr('client_utterance_id') ?? clientUtteranceId;
      tStart = getStr('t_start') ?? tStart;
      tEnd = getStr('t_end') ?? tEnd;
      const devStr = getStr('device');
      if (devStr) {
        try {
          device = JSON.parse(devStr) as UtteranceDevice;
        } catch {
          device = { kind: (devStr as UtteranceDeviceKind) || device.kind, model: device.model };
        }
      } else {
        const dk = getStr('device_kind');
        const dm = getStr('device_model');
        if (dk) device.kind = dk as UtteranceDeviceKind;
        if (dm) device.model = dm;
      }
      const sceneStr = getStr('scene');
      if (sceneStr) {
        try {
          rawScene = JSON.parse(sceneStr) as Partial<UtteranceScene>;
        } catch {
          // Ignore invalid JSON
        }
      }
      const oa = getStr('output_action');
      if (oa) outputAction = oa as UtteranceOutputAction;
      const af = getStr('audio_format');
      if (af) {
        audioFormat = normalizeIngestAudioFormat(af) ?? (af as IngestAudioFormat);
        hasExplicitFormat = true;
      } else if (!hasExplicitFormat && audioEntry && typeof audioEntry !== 'string') {
        const fileName =
          typeof (audioEntry as { name?: unknown }).name === 'string'
            ? (audioEntry as { name: string }).name.trim().toLowerCase()
            : '';
        if (fileName.endsWith('.m4a')) {
          audioFormat = 'm4a';
          hasExplicitFormat = true;
        } else if (fileName.endsWith('.mp4')) {
          audioFormat = 'mp4';
          hasExplicitFormat = true;
        } else if (fileName.endsWith('.ogg') || fileName.endsWith('.opus')) {
          audioFormat = 'ogg_opus';
          hasExplicitFormat = true;
        } else if (fileName.endsWith('.webm')) {
          audioFormat = 'webm_opus';
          hasExplicitFormat = true;
        } else if (fileName.endsWith('.wav')) {
          audioFormat = 'wav';
          hasExplicitFormat = true;
        } else {
          const mimeType =
            typeof (audioEntry as { type?: unknown }).type === 'string'
              ? (audioEntry as { type: string }).type
              : '';
          const fromMime = normalizeIngestAudioFormat(mimeType);
          if (fromMime) {
            audioFormat = fromMime;
            hasExplicitFormat = true;
          }
        }
      }
      const sr = getStr('sample_rate');
      if (sr) sampleRate = Number(sr);
      const dia = getStr('desktop_is_active');
      if (dia !== undefined) desktopIsActive = dia === 'true' || dia === '1';
      const sec = getStr('is_secure_input');
      if (sec !== undefined) isSecureInput = sec === 'true' || sec === '1';
      const rm = getStr('refine_mode');
      if (rm === 'cloud_with_local_fallback') refineMode = rm;
    } else if (contentType.includes('application/json')) {
      const body = (await c.req.json()) as Record<string, unknown>;
      if (typeof body.client_utterance_id === 'string') {
        clientUtteranceId = body.client_utterance_id.trim();
      }
      if (typeof body.t_start === 'string') tStart = body.t_start.trim();
      if (typeof body.t_end === 'string') tEnd = body.t_end.trim();
      if (body.device && typeof body.device === 'object') {
        device = body.device as UtteranceDevice;
      }
      if (body.scene && typeof body.scene === 'object') {
        rawScene = body.scene as Partial<UtteranceScene>;
      }
      if (typeof body.output_action === 'string') {
        outputAction = body.output_action as UtteranceOutputAction;
      }
      if (typeof body.audio_format === 'string') {
        audioFormat =
          normalizeIngestAudioFormat(body.audio_format) ??
          (body.audio_format as IngestAudioFormat);
        hasExplicitFormat = true;
      }
      if (typeof body.sample_rate === 'number') {
        sampleRate = body.sample_rate;
      }
      if (typeof body.desktop_is_active === 'boolean') {
        desktopIsActive = body.desktop_is_active;
      }
      if (typeof body.is_secure_input === 'boolean') {
        isSecureInput = body.is_secure_input;
      }
      if (body.refine_mode === 'cloud_with_local_fallback') {
        refineMode = 'cloud_with_local_fallback';
      }
      const b64 =
        typeof body.audio_base64 === 'string'
          ? body.audio_base64
          : typeof body.pcm_base64 === 'string'
            ? body.pcm_base64
            : '';
      if (b64) {
        audioBytes = new Uint8Array(Buffer.from(b64, 'base64'));
      } else if (Array.isArray(body.audio_bytes)) {
        audioBytes = new Uint8Array(body.audio_bytes as number[]);
      }
    } else {
      audioBytes = new Uint8Array(await c.req.arrayBuffer());
      if (!hasExplicitFormat) {
        const fromCt = normalizeIngestAudioFormat(contentType);
        if (fromCt) {
          audioFormat = fromCt;
          hasExplicitFormat = true;
        }
      }
    }

    if (!hasExplicitFormat && isIsoBmffFtyp(audioBytes)) {
      audioFormat = 'm4a';
    }

    if (
      isSecureInput ||
      (rawScene && isBlacklistedApp(rawScene.app_id ?? '', rawScene.app_name ?? ''))
    ) {
      return c.json({ ok: false, error: 'blocked_by_privacy_policy' }, 403);
    }

    const resolvedScene = await activityTracker.resolveScene({
      device,
      scene: rawScene,
      desktopIsActive,
    });

    if (isBlacklistedApp(resolvedScene.app_id, resolvedScene.app_name)) {
      return c.json({ ok: false, error: 'blocked_by_privacy_policy' }, 403);
    }

    let finalStart: string;
    if (tStart) {
      const parsedStart = Date.parse(tStart);
      if (!Number.isFinite(parsedStart)) {
        return c.json({ ok: false, error: 'invalid_timestamp' }, 400);
      }
      finalStart = new Date(parsedStart).toISOString();
    } else {
      finalStart = new Date().toISOString();
    }

    let finalEnd = '';
    if (tEnd) {
      const parsedEnd = Date.parse(tEnd);
      if (!Number.isFinite(parsedEnd)) {
        return c.json({ ok: false, error: 'invalid_timestamp' }, 400);
      }
      finalEnd = new Date(parsedEnd).toISOString();
    }

    if (audioBytes.byteLength === 0) {
      return c.json(
        { ok: false, error: 'empty_audio_payload', message: 'Audio payload must not be empty' },
        400,
      );
    }

    let pcm16: Int16Array = new Int16Array(0);
    let m4aDecoded: {
      archivePcm16: Int16Array;
      archiveSampleRate: 16000 | 24000 | 48000;
    } | null = null;

    if (audioBytes.byteLength > 0) {
      try {
        if (audioFormat === 'm4a' || audioFormat === 'mp4') {
          const decoded = await decodeM4aMp4ToPcm16(audioBytes, { ext: audioFormat });
          pcm16 = decoded.pcm16;
          m4aDecoded = {
            archivePcm16: decoded.archivePcm16,
            archiveSampleRate: decoded.archiveSampleRate,
          };
        } else {
          pcm16 = await decodeAudioToPcm16(audioBytes, audioFormat, sampleRate || 16000);
        }
      } catch (err: unknown) {
        if (err instanceof UnsupportedAudioFormatError) {
          return c.json(
            { ok: false, error: 'unsupported_audio_format', message: err.message },
            415,
          );
        }
        if (err instanceof InvalidAudioPayloadError) {
          return c.json(
            { ok: false, error: 'invalid_audio_payload', message: err.message },
            400,
          );
        }
        const msg = err instanceof Error ? err.message : String(err);
        if (msg.startsWith('Unsupported audio format')) {
          return c.json({ ok: false, error: 'unsupported_audio_format', message: msg }, 415);
        }
        return c.json({ ok: false, error: 'invalid_audio_payload', message: msg }, 400);
      }
    }

    const pcmDurationMs = Math.round((pcm16.length / 16000) * 1000);
    if (!finalEnd) {
      const startMs = Date.parse(finalStart);
      finalEnd = new Date(
        (Number.isFinite(startMs) ? startMs : Date.now()) + pcmDurationMs,
      ).toISOString();
    }

    const lexicon = storage.getLexicon();
    const entries = Object.values(lexicon.entries);
    const bias = new LexiconHotwordBias(entries);

    let verbatimRaw = '';
    if (pcm16.length > 0) {
      try {
        const transcribed = await asr.transcribeOffline(pcm16, entries);
        verbatimRaw = bias.apply(transcribed).trim();
      } catch {
        verbatimRaw = '';
      }
    }

    let cleanText = verbatimRaw;
    let removedFillers: string[] = [];
    let selfCorrected = false;
    let refineProviderUsed = 'deterministic';
    if (verbatimRaw) {
      try {
        const refined = await refine.refineClause({
          raw_clause: verbatimRaw,
          lexicon_terms: entries.map((e) => e.term).slice(0, 64),
          mode: refineMode,
        });
        cleanText = refined.clean_text;
        removedFillers = refined.removed_fillers;
        selfCorrected = refined.self_corrected;
        refineProviderUsed = refined.provider_used;
      } catch {
        const cleaned = DeterministicCleaner.clean(verbatimRaw);
        cleanText = cleaned.clean_text;
        removedFillers = cleaned.removed_fillers;
        selfCorrected = cleaned.self_corrected;
        refineProviderUsed = 'deterministic';
      }
    }

    let oggBytes: Uint8Array;
    let captureProfile: UtteranceCaptureProfile | undefined;
    if (audioFormat === 'ogg_opus' && audioBytes.byteLength > 0) {
      oggBytes = audioBytes;
    } else if (m4aDecoded && m4aDecoded.archivePcm16.length > 0) {
      const archiveRate = m4aDecoded.archiveSampleRate;
      const tierBitrate = archiveRate === 48000 ? 48000 : archiveRate === 24000 ? 32000 : 24000;
      const bitrate = Math.max(tierBitrate, resolvedOpusBitrate);
      const application: 'audio' | 'voip' = archiveRate >= 24000 ? 'audio' : 'voip';
      oggBytes = await encodeOggOpus(m4aDecoded.archivePcm16, {
        sampleRate: archiveRate,
        bitrate,
        application,
      });
      captureProfile = {
        sample_rate: archiveRate,
        bitrate,
        application,
        noise_suppression: false,
        auto_gain_control: false,
        echo_cancellation: false,
      };
    } else if (pcm16.length > 0) {
      oggBytes = await encodeOggOpus(pcm16, {
        sampleRate: 16000,
        bitrate: resolvedOpusBitrate,
      });
    } else {
      oggBytes = new Uint8Array(0);
    }

    const uttId = generateUtteranceId();
    const defaultAction: UtteranceOutputAction =
      device.kind === 'mobile_web' || device.kind === 'desktop_web'
        ? 'archived_web'
        : 'ingested';

    const utterance = buildUtterance({
      id: uttId,
      t_start: finalStart,
      t_end: finalEnd,
      duration_ms: pcmDurationMs,
      device,
      output_action: outputAction ?? defaultAction,
      scene: resolvedScene,
      verbatim_raw: verbatimRaw,
      clean_text: cleanText,
      removed_fillers: removedFillers,
      self_corrected: selfCorrected,
      max_pause_ms: 0,
      segments: verbatimRaw
        ? [
            {
              t0_ms: 0,
              t1_ms: pcmDurationMs,
              t_abs_start: finalStart,
              t_abs_end: finalEnd,
              raw: verbatimRaw,
              clean: cleanText,
            },
          ]
        : [],
      ogg_opus_bytes: oggBytes,
      ...(captureProfile ? { capture_profile: captureProfile } : {}),
      derivation: {
        asr_model: asr.getModelId?.() ?? asr.name,
        refine_model: refineProviderUsed,
        derived_at: new Date().toISOString(),
        revision: 1,
      },
    });

    const { inserted, utterance: stored } = await storage.insertUtterance(
      utterance,
      oggBytes.byteLength > 0 ? oggBytes : undefined,
      clientUtteranceId || undefined,
    );

    if (!inserted) {
      return c.json({ ok: true, deduplicated: true, utterance: stored }, 200);
    }

    if (stored.clean_text) {
      storage.recordLexiconTerms(stored.clean_text);
    }
    PersonalContextWriter.appendSpeechEvent(stored, { contextDir });

    return c.json({ ok: true, deduplicated: false, utterance: stored }, 201);
  });

  app.get('/api/v1/settings/asr', async (c) => {
    if (switchableAsr) {
      const status = await switchableAsr.getStatus();
      return c.json({ ok: true, ...status });
    }
    const dashKey = await credentialStore.getSecret('dashscope_api_key');
    return c.json({
      ok: true,
      active_mode: requestedAsrMode,
      active_model: asr.getModelId?.() ?? asr.name,
      qwen3_local_available: false,
      qwen3_local_ready: false,
      dashscope_configured: Boolean(dashKey && dashKey.trim()),
      dashscope_model: diskCfg.asr.dashscope_model || DEFAULT_DASHSCOPE_MODEL,
      dashscope_ws_url: diskCfg.asr.dashscope_ws_url || DEFAULT_DASHSCOPE_WS_URL,
      dashscope_last_error: null,
    });
  });

  app.post('/api/v1/settings/asr', async (c) => {
    let body: Record<string, unknown> = {};
    try {
      body = (await c.req.json()) as Record<string, unknown>;
    } catch {
      return c.json({ ok: false, error: 'invalid_json' }, 400);
    }

    let cfg = loadDoraVoiceConfig(homeDir);
    if (typeof body.dashscope_api_key === 'string') {
      const k = body.dashscope_api_key.trim();
      if (k) {
        await credentialStore.setSecret('dashscope_api_key', k);
      } else {
        await credentialStore.deleteSecret('dashscope_api_key');
      }
    }
    if (body.clear_dashscope_api_key === true) {
      await credentialStore.deleteSecret('dashscope_api_key');
    }
    if (typeof body.dashscope_model === 'string') {
      cfg = setConfigValueByPath(cfg, 'asr.dashscope_model', body.dashscope_model);
      switchableAsr?.updateDashScopeConfig({ model: body.dashscope_model });
    }
    if (typeof body.dashscope_ws_url === 'string') {
      try {
        cfg = setConfigValueByPath(cfg, 'asr.dashscope_ws_url', body.dashscope_ws_url);
        switchableAsr?.updateDashScopeConfig({ wsUrl: body.dashscope_ws_url });
      } catch (err) {
        return c.json(
          { ok: false, error: err instanceof Error ? err.message : 'invalid_ws_url' },
          400,
        );
      }
    }
    let nextMode: SwitchableAsrMode | undefined;
    if (typeof body.mode === 'string') {
      const rawMode = body.mode.trim();
      if (
        rawMode !== 'auto' &&
        rawMode !== 'online' &&
        rawMode !== 'sensevoice' &&
        rawMode !== 'qwen3_local' &&
        rawMode !== 'dashscope_qwen31'
      ) {
        return c.json({ ok: false, error: `invalid_asr_mode: ${rawMode}` }, 400);
      }
      cfg = setConfigValueByPath(cfg, 'asr.mode', rawMode);
      nextMode = rawMode;
    }

    saveDoraVoiceConfig(cfg, homeDir);
    if (switchableAsr && nextMode) {
      const status = await switchableAsr.switchMode(nextMode);
      return c.json({ ok: true, ...status });
    }
    if (switchableAsr) {
      const status = await switchableAsr.getStatus();
      return c.json({ ok: true, ...status });
    }
    const dashKey = await credentialStore.getSecret('dashscope_api_key');
    return c.json({
      ok: true,
      active_mode: cfg.asr.mode,
      active_model: asr.getModelId?.() ?? asr.name,
      qwen3_local_available: false,
      qwen3_local_ready: false,
      dashscope_configured: Boolean(dashKey && dashKey.trim()),
      dashscope_model: cfg.asr.dashscope_model || DEFAULT_DASHSCOPE_MODEL,
      dashscope_ws_url: cfg.asr.dashscope_ws_url || DEFAULT_DASHSCOPE_WS_URL,
      dashscope_last_error: null,
    });
  });

  app.post('/api/v1/reprocess/:id', async (c) => {
    const id = c.req.param('id');
    const utt = storage.getById(id);
    if (!utt) {
      return c.json({ ok: false, error: 'not_found' }, 404);
    }

    let body: Record<string, unknown> = {};
    try {
      const text = await c.req.text();
      if (text.trim()) body = JSON.parse(text) as Record<string, unknown>;
    } catch {
      body = {};
    }

    let opusBytes: Uint8Array | null = null;
    if (utt.audio.tier === 'hot_local' && utt.audio.local_rel_path) {
      const filePath = path.resolve(homeDir, utt.audio.local_rel_path);
      if (filePath.startsWith(path.resolve(homeDir) + path.sep) && fs.existsSync(filePath)) {
        opusBytes = new Uint8Array(fs.readFileSync(filePath));
      }
    }
    if (!opusBytes && utt.audio.tier === 'cold_github' && githubVault) {
      try {
        opusBytes = new Uint8Array(await githubVault.fetchColdAudio(utt));
      } catch {
        opusBytes = null;
      }
    }
    if (!opusBytes || opusBytes.byteLength === 0) {
      return c.json({ ok: false, error: 'audio_unavailable' }, 404);
    }

    const decoded = await decodeOggOpus(opusBytes, { sampleRate: 16000 });
    const entries = Object.values(storage.getLexicon().entries);
    const requested = typeof body.mode === 'string' ? body.mode.trim() : '';

    let rawText = '';
    let usedModelId = asr.getModelId?.() ?? asr.name;
    if (switchableAsr) {
      const targetMode: SwitchableAsrMode =
        requested === 'qwen3_local' ||
        requested === 'dashscope_qwen31' ||
        requested === 'sensevoice' ||
        requested === 'online' ||
        requested === 'auto'
          ? requested
          : switchableAsr.getActiveMode();
      const res = await switchableAsr.transcribeWithMode(targetMode, decoded.pcm16, entries);
      rawText = res.text;
      usedModelId = res.modelId;
    } else {
      rawText = await asr.transcribeOffline(decoded.pcm16, entries);
    }

    if (!rawText.trim()) {
      return c.json({ ok: false, error: 'empty_transcript' }, 422);
    }

    const biased = new LexiconHotwordBias(entries).apply(rawText).trim();
    const cleaned = DeterministicCleaner.clean(biased);
    const nextRevision = (utt.derivation?.revision ?? 1) + 1;
    const updated = storage.updateDerivedTranscript(id, {
      verbatim_raw: biased,
      clean_text: cleaned.clean_text,
      removed_fillers: cleaned.removed_fillers,
      cues: {
        ...utt.cues,
        self_corrected: cleaned.self_corrected,
      },
      segments: cleaned.clean_text
        ? [
            {
              t0_ms: 0,
              t1_ms: utt.duration_ms,
              t_abs_start: utt.t_start,
              t_abs_end: utt.t_end,
              raw: biased,
              clean: cleaned.clean_text,
            },
          ]
        : [],
      derivation: {
        asr_model: usedModelId,
        refine_model: 'deterministic',
        derived_at: new Date().toISOString(),
        revision: nextRevision,
      },
    });
    if (!updated) {
      return c.json({ ok: false, error: 'update_failed' }, 500);
    }
    return c.json({ ok: true, utterance: updated });
  });

  app.get('/api/v1/latest', (c) => {
    const countRaw = Number(c.req.query('count') ?? 10);
    const count = Number.isFinite(countRaw) && countRaw > 0 ? Math.floor(countRaw) : 10;
    const includeVerbatim = c.req.query('verbatim') === '1' || c.req.query('verbatim') === 'true';
    const items = storage.getLatest(count).map((u) => redactUtterance(u, includeVerbatim));
    return c.json({ ok: true, count: items.length, utterances: items });
  });

  app.get('/api/v1/search', (c) => {
    const query = (c.req.query('q') ?? c.req.query('query') ?? '').trim();
    if (!query) {
      return c.json({ ok: false, error: 'missing_query' }, 400);
    }
    const since = c.req.query('since');
    const device = c.req.query('device') as UtteranceDeviceKind | undefined;
    const appId = c.req.query('app');
    const limitRaw = Number(c.req.query('limit') ?? 20);
    const limit = Number.isFinite(limitRaw) && limitRaw > 0 ? Math.floor(limitRaw) : 20;
    const includeVerbatim = c.req.query('verbatim') === '1' || c.req.query('verbatim') === 'true';

    const qRedacted = SecretTextRedactor.redactText(query);
    let results: DoraVoiceUtterance[] = [];
    if (qRedacted.count === 0) {
      const needle = query.toLowerCase();
      results = storage
        .search({
          query,
          ...(since ? { since } : {}),
          ...(device ? { device } : {}),
          ...(appId ? { app_id: appId } : {}),
          limit,
        })
        .map((u) => redactUtterance(u, true))
        .filter((u) => {
          const hay = [u.clean_text, u.verbatim_raw, u.scene.app_name, u.scene.window_title]
            .join('\n')
            .toLowerCase();
          return hay.includes(needle);
        })
        .map((u) => (includeVerbatim ? u : { ...u, verbatim_raw: '' }));
    }

    return c.json({ ok: true, query: qRedacted.redacted, count: results.length, utterances: results });
  });

  app.get('/api/v1/window', (c) => {
    const around = c.req.query('around');
    const radiusRaw = Number(c.req.query('radius') ?? 30);
    const radius_seconds =
      Number.isFinite(radiusRaw) && radiusRaw > 0 ? radiusRaw : 30;
    const from = c.req.query('from');
    const to = c.req.query('to');
    const limitRaw = Number(c.req.query('limit') ?? 50);
    const limit = Number.isFinite(limitRaw) && limitRaw > 0 ? Math.floor(limitRaw) : 50;
    const includeVerbatim = c.req.query('verbatim') === '1' || c.req.query('verbatim') === 'true';

    const items = storage
      .window({
        ...(around ? { around, radius_seconds } : {}),
        ...(from ? { from } : {}),
        ...(to ? { to } : {}),
        limit,
      })
      .map((u) => redactUtterance(u, includeVerbatim));

    return c.json({ ok: true, count: items.length, utterances: items });
  });

  app.get('/api/v1/stats', (c) => {
    return c.json({ ok: true, stats: storage.getStats() });
  });

  app.get('/api/v1/lexicon', (c) => {
    const topRaw = Number(c.req.query('top') ?? 50);
    const top = Number.isFinite(topRaw) && topRaw > 0 ? Math.floor(topRaw) : 50;
    const lex = storage.getLexicon();
    const entries = Object.values(lex.entries)
      .sort((a, b) => (b.freq !== a.freq ? b.freq - a.freq : a.term.localeCompare(b.term)))
      .slice(0, top);
    return c.json({ ok: true, total: Object.keys(lex.entries).length, entries });
  });

  app.get('/api/v1/export', (c) => {
    const formatRaw = c.req.query('format') ?? 'md';
    if (formatRaw !== 'md' && formatRaw !== 'jsonl' && formatRaw !== 'csv') {
      return c.json({ ok: false, error: 'invalid_format' }, 400);
    }
    const since = c.req.query('since');
    const from = c.req.query('from');
    const to = c.req.query('to');
    const device = c.req.query('device') as UtteranceDeviceKind | undefined;
    const appId = c.req.query('app');
    const query = c.req.query('query');

    const content = storage.exportUtterances({
      format: formatRaw,
      ...(since ? { since } : {}),
      ...(from ? { from } : {}),
      ...(to ? { to } : {}),
      ...(device ? { device } : {}),
      ...(appId ? { app_id: appId } : {}),
      ...(query ? { query } : {}),
    });

    const contentType =
      formatRaw === 'jsonl'
        ? 'application/x-ndjson; charset=utf-8'
        : formatRaw === 'csv'
          ? 'text/csv; charset=utf-8'
          : 'text/markdown; charset=utf-8';
    return new Response(content, { status: 200, headers: { 'Content-Type': contentType } });
  });

  app.get('/api/v1/audio/:id', async (c) => {
    const id = c.req.param('id');
    const format = (c.req.query('format') ?? 'ogg').trim().toLowerCase();
    const utt = storage.getById(id);
    if (!utt) {
      return c.json({ ok: false, error: 'not_found' }, 404);
    }

    let opusBytes: Uint8Array | null = null;
    let tierHeader = '';

    if (utt.audio.tier === 'hot_local' && utt.audio.local_rel_path) {
      const filePath = path.resolve(homeDir, utt.audio.local_rel_path);
      if (!filePath.startsWith(path.resolve(homeDir) + path.sep)) {
        return c.json({ ok: false, error: 'invalid_audio_path' }, 403);
      }
      if (fs.existsSync(filePath)) {
        opusBytes = new Uint8Array(fs.readFileSync(filePath));
        tierHeader = 'hot_local';
      }
    }

    if (!opusBytes && utt.audio.tier === 'cold_github' && githubVault) {
      try {
        const raw = await githubVault.fetchColdAudio(utt);
        opusBytes = new Uint8Array(raw);
        tierHeader = 'cold_github';
      } catch (err: unknown) {
        const message = err instanceof Error ? err.message : 'cold_fetch_failed';
        return c.json({ ok: false, error: message }, 502);
      }
    }

    if (!opusBytes) {
      return c.json({ ok: false, error: 'audio_unavailable' }, 404);
    }

    if (format === 'wav') {
      const decoded = await decodeOggOpus(opusBytes, { sampleRate: 'native' });
      const wavBytes = encodeWavPcm16(decoded.pcm16, decoded.sampleRate, 1);
      return new Response(wavBytes as unknown as BodyInit, {
        status: 200,
        headers: {
          'Content-Type': 'audio/wav',
          'Content-Length': String(wavBytes.byteLength),
          'X-Audio-Tier': tierHeader,
          'X-Audio-Sample-Rate': String(decoded.sampleRate),
          'Cache-Control': 'private, max-age=300',
        },
      });
    }

    return new Response(opusBytes as unknown as BodyInit, {
      status: 200,
      headers: {
        'Content-Type': 'audio/ogg',
        'Content-Length': String(opusBytes.byteLength),
        'X-Audio-Tier': tierHeader,
      },
    });
  });

  app.post('/api/v1/audio/:id/upgrade', async (c) => {
    const id = c.req.param('id');
    const existing = storage.getById(id);
    if (!existing) {
      return c.json({ ok: false, error: 'not_found' }, 404);
    }

    const sampleRateRaw = Number(c.req.header('x-sample-rate') ?? 48000);
    const inputRate =
      Number.isFinite(sampleRateRaw) && sampleRateRaw >= 8000 && sampleRateRaw <= 96000
        ? Math.round(sampleRateRaw)
        : 48000;

    let profileInput: Partial<UtteranceCaptureProfile> = {};
    const profileHeader = c.req.header('x-capture-profile');
    if (profileHeader) {
      try {
        profileInput = JSON.parse(profileHeader) as Partial<UtteranceCaptureProfile>;
      } catch {
        profileInput = {};
      }
    }

    const rawBuf = new Uint8Array(await c.req.arrayBuffer());
    const sampleCount = Math.floor(rawBuf.byteLength / 2);
    if (sampleCount < 160) {
      return c.json({ ok: false, error: 'audio_too_short' }, 400);
    }

    const view = new DataView(rawBuf.buffer, rawBuf.byteOffset, rawBuf.byteLength);
    const rawPcm = new Int16Array(sampleCount);
    for (let i = 0; i < sampleCount; i += 1) {
      rawPcm[i] = view.getInt16(i * 2, true);
    }

    // Target archive spec (research/研究结论汇总.md): 48 kHz mono Opus 'audio' 48 kbps VBR
    let targetRate: 16000 | 24000 | 48000 = resolvedArchiveSampleRate;
    let pcmForEncode = rawPcm;
    if (inputRate === 16000 || inputRate === 24000 || inputRate === 48000) {
      targetRate = inputRate;
    } else {
      targetRate = resolvedArchiveSampleRate;
      const outLen = Math.max(1, Math.round((rawPcm.length * targetRate) / inputRate));
      const resampled = new Int16Array(outLen);
      const ratio = rawPcm.length / outLen;
      for (let i = 0; i < outLen; i += 1) {
        const pos = i * ratio;
        const idx = Math.floor(pos);
        const frac = pos - idx;
        const a = rawPcm[idx] ?? 0;
        const b = rawPcm[Math.min(idx + 1, rawPcm.length - 1)] ?? a;
        resampled[i] = Math.round(a + (b - a) * frac);
      }
      pcmForEncode = resampled;
    }

    const tierBitrate = targetRate === 48000 ? 48000 : targetRate === 24000 ? 32000 : 24000;
    const bitrate = Math.max(tierBitrate, resolvedOpusBitrate);
    const application: 'audio' | 'voip' = targetRate >= 24000 ? 'audio' : 'voip';
    const oggBytes = await encodeOggOpus(pcmForEncode, {
      sampleRate: targetRate,
      bitrate,
      application,
    });

    const captureProfile: UtteranceCaptureProfile = {
      sample_rate: targetRate,
      bitrate,
      application,
      noise_suppression: Boolean(profileInput.noise_suppression),
      auto_gain_control: Boolean(profileInput.auto_gain_control),
      echo_cancellation: Boolean(profileInput.echo_cancellation),
    };

    const updated = storage.replaceHotAudio(id, oggBytes, captureProfile);
    if (!updated) {
      return c.json({ ok: false, error: 'upgrade_failed' }, 500);
    }
    return c.json({ ok: true, utterance: updated });
  });

  // Static web dist + SPA fallback (when packages/web/dist exists)
  app.get('*', (c) => {
    if (c.req.path.startsWith('/api/') || c.req.path === '/ws') {
      return c.json({ ok: false, error: 'not_found' }, 404);
    }
    if (!fs.existsSync(webDistDir)) {
      return c.text('DoraVoice Gateway Running (web dist not built)', 200);
    }
    const relPath = c.req.path === '/' ? 'index.html' : c.req.path.replace(/^\/+/, '');
    const resolvedDist = path.resolve(webDistDir);
    const candidate = path.resolve(resolvedDist, relPath);
    if (
      candidate.startsWith(resolvedDist + path.sep) &&
      fs.existsSync(candidate) &&
      fs.statSync(candidate).isFile()
    ) {
      const ext = path.extname(candidate).toLowerCase();
      const mime = MIME_TYPES[ext] ?? 'application/octet-stream';
      const bytes = new Uint8Array(fs.readFileSync(candidate));
      return new Response(bytes, { status: 200, headers: { 'Content-Type': mime } });
    }
    const indexHtml = path.join(resolvedDist, 'index.html');
    if (fs.existsSync(indexHtml)) {
      return new Response(new Uint8Array(fs.readFileSync(indexHtml)), {
        status: 200,
        headers: { 'Content-Type': 'text/html; charset=utf-8' },
      });
    }
    return c.text('Not Found', 404);
  });

  const httpServer = createServer(getRequestListener(app.fetch));

  const wss = new WebSocketServer({
    noServer: true,
    handleProtocols(protocols: Set<string>) {
      for (const proto of protocols) {
        if (proto.startsWith('doravoice.bearer.')) {
          const candidate = proto.slice('doravoice.bearer.'.length).trim();
          if (timingSafeTokenEqual(candidate, token)) {
            return proto;
          }
        }
      }
      return false;
    },
  });

  wss.on('connection', (ws: WebSocket) => {
    const sendFrame = (frame: WsServerFrame): void => {
      if (ws.readyState === ws.OPEN) {
        ws.send(JSON.stringify(frame));
      }
    };

    const handler = new WsStreamingHandler({
      asr,
      refine,
      storage,
      activityTracker,
      contextDir,
      defaultRefineMode,
      opusBitrate: resolvedOpusBitrate,
      sendFrame,
    });

    sendFrame({
      type: 'auth_ok',
      server_version: DORAVOICE_SERVER_VERSION,
      asr_ready: asr.isReady(),
    });

    ws.on('message', (data: Buffer | ArrayBuffer | Buffer[], isBinary: boolean) => {
      if (isBinary) {
        const bytes = Array.isArray(data)
          ? Buffer.concat(data)
          : Buffer.isBuffer(data)
            ? data
            : Buffer.from(data);
        handler.handleBinaryPcm(bytes);
        return;
      }

      const text = Array.isArray(data)
        ? Buffer.concat(data).toString('utf8')
        : Buffer.isBuffer(data)
          ? data.toString('utf8')
          : Buffer.from(data).toString('utf8');

      let frame: WsClientFrame;
      try {
        frame = JSON.parse(text) as WsClientFrame;
      } catch {
        sendFrame({
          type: 'error',
          code: 'invalid_json',
          message: 'Malformed WebSocket JSON frame',
          fatal: false,
        });
        return;
      }

      void handler.handleJsonFrame(frame).catch((err: unknown) => {
        sendFrame({
          type: 'error',
          code: 'session_error',
          message: err instanceof Error ? err.message : String(err),
          fatal: false,
        });
      });
    });

    ws.on('close', () => {
      handler.cleanupActiveSession();
    });
  });

  httpServer.on('upgrade', (req: IncomingMessage, socket: Duplex, head: Buffer) => {
    let pathname = '/';
    try {
      pathname = new URL(req.url || '/', 'http://127.0.0.1').pathname;
    } catch {
      socket.write('HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n');
      socket.destroy();
      return;
    }

    if (pathname !== '/ws' && pathname !== '/ws/') {
      socket.write('HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n');
      socket.destroy();
      return;
    }

    const { token: supplied } = extractUpgradeToken(req.url, req.headers);
    if (!supplied || !timingSafeTokenEqual(supplied, token)) {
      socket.write('HTTP/1.1 401 Unauthorized\r\nConnection: close\r\n\r\n');
      socket.destroy();
      return;
    }

    wss.handleUpgrade(req, socket, head, (ws) => {
      wss.emit('connection', ws, req);
    });
  });

  const EVICTION_INTERVAL_MS = 24 * 60 * 60 * 1000;
  const syncIntervalMs = Math.max(
    10,
    opts.githubSyncIntervalMs ?? diskCfg.github.sync_interval_minutes * 60_000,
  );
  let syncTimer: ReturnType<typeof setInterval> | null = null;
  let closing = false;
  let activeSyncPromise: Promise<void> | null = null;
  let lastEvictionAtMs = 0;

  const runBackgroundSyncTick = (): void => {
    if (closing || activeSyncPromise || !githubVault || !effectiveGithubConfig?.enabled) {
      return;
    }
    const vault = githubVault;
    activeSyncPromise = (async () => {
      try {
        if (closing) return;
        await vault.sync(new Date());
        const nowMs = Date.now();
        if (!closing && nowMs - lastEvictionAtMs >= EVICTION_INTERVAL_MS) {
          lastEvictionAtMs = nowMs;
          await vault.evictExpiredHotAudio(new Date(nowMs));
        }
      } catch {
        // Keep background scheduler resilient to transient network/GitHub failures
      } finally {
        activeSyncPromise = null;
      }
    })();
  };

  let actualPort = requestedPort;
  let started = false;

  const handle: DoraVoiceServerHandle = {
    app,
    httpServer,
    wss,
    get port() {
      return actualPort;
    },
    host,
    token,
    storage,
    asr,
    activityTracker,
    async start() {
      closing = false;
      if (!asr.isReady()) {
        await asr.init();
      }
      if (!started) {
        await new Promise<void>((resolve, reject) => {
          httpServer.once('error', reject);
          httpServer.listen(requestedPort, host, () => {
            httpServer.off('error', reject);
            const addr = httpServer.address();
            if (addr && typeof addr === 'object') {
              actualPort = addr.port;
            }
            started = true;
            resolve();
          });
        });
      }
      if (githubVault && effectiveGithubConfig?.enabled && !syncTimer) {
        syncTimer = setInterval(runBackgroundSyncTick, syncIntervalMs);
        syncTimer.unref?.();
      }
      return {
        port: actualPort,
        host,
        url: `http://${host}:${actualPort}`,
        wsUrl: `ws://${host}:${actualPort}/ws`,
      };
    },
    async close() {
      closing = true;
      if (syncTimer) {
        clearInterval(syncTimer);
        syncTimer = null;
      }
      if (activeSyncPromise) {
        try {
          await activeSyncPromise;
        } catch {
          // Ignore
        }
      }
      for (const client of wss.clients) {
        try {
          client.close();
        } catch {
          // Ignore
        }
      }
      await new Promise<void>((resolve) => {
        wss.close(() => resolve());
      });
      if (started) {
        await new Promise<void>((resolve) => {
          httpServer.close(() => resolve());
        });
        started = false;
      }
      if (ownsAsr) {
        await asr.dispose();
      }
      if (ownsStorage) {
        storage.close();
      }
    },
  };

  return handle;
}
