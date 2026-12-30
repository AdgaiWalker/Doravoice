import * as fs from 'node:fs';
import * as path from 'node:path';
import { resolveDoraVoiceHome, writeAtomicPrivateFile } from './fsSecurity.ts';

export const DORAVOICE_CONFIG_SCHEMA = 'doravoice-config/v1' as const;

export const CONFIG_ALLOWED_KEYS = [
  'github.enabled',
  'github.owner',
  'github.repo',
  'github.branch',
  'github.retention_days',
  'github.api_base_url',
  'github.sync_interval_minutes',
  'asr.mode',
  'asr.dashscope_model',
  'asr.dashscope_ws_url',
  'audio.opus_bitrate',
  'audio.archive_sample_rate',
  'llm.base_url',
  'llm.model',
  'llm.refine_mode',
] as const;

export type DoraVoiceConfigKey = (typeof CONFIG_ALLOWED_KEYS)[number];

const ALLOWED_KEY_SET = new Set<string>(CONFIG_ALLOWED_KEYS);
const SECRET_KEY_PATTERN = /(token|secret|password|api_?key|pat|credential|auth)/i;

export interface DoraVoiceConfig {
  schema: 'doravoice-config/v1';
  github: {
    enabled: boolean;
    owner: string;
    repo: string;
    branch: string;
    retention_days: number;
    api_base_url?: string;
    sync_interval_minutes: number;
  };
  asr: {
    mode: 'auto' | 'online' | 'sensevoice' | 'mock' | 'qwen3_local' | 'dashscope_qwen31';
    dashscope_model?: string;
    dashscope_ws_url?: string;
  };
  audio: {
    opus_bitrate: number;
    archive_sample_rate: 16000 | 24000 | 48000;
  };
  llm: {
    base_url?: string;
    model?: string;
    refine_mode: 'local_only' | 'cloud_with_local_fallback';
  };
}

export class ConfigValidationError extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'ConfigValidationError';
  }
}

export function resolveConfigFilePath(homeDir?: string): string {
  return path.join(resolveDoraVoiceHome(homeDir), 'config.json');
}

export function defaultDoraVoiceConfig(): DoraVoiceConfig {
  return {
    schema: DORAVOICE_CONFIG_SCHEMA,
    github: {
      enabled: false,
      owner: '',
      repo: '',
      branch: 'main',
      retention_days: 7,
      sync_interval_minutes: 15,
    },
    asr: {
      mode: 'auto',
    },
    audio: {
      opus_bitrate: 48000,
      archive_sample_rate: 48000,
    },
    llm: {
      refine_mode: 'local_only',
    },
  };
}

function cloneConfig(cfg: DoraVoiceConfig): DoraVoiceConfig {
  return {
    schema: DORAVOICE_CONFIG_SCHEMA,
    github: {
      enabled: cfg.github.enabled,
      owner: cfg.github.owner,
      repo: cfg.github.repo,
      branch: cfg.github.branch,
      retention_days: cfg.github.retention_days,
      ...(cfg.github.api_base_url !== undefined ? { api_base_url: cfg.github.api_base_url } : {}),
      sync_interval_minutes: cfg.github.sync_interval_minutes,
    },
    asr: {
      mode: cfg.asr.mode,
      ...(cfg.asr.dashscope_model !== undefined
        ? { dashscope_model: cfg.asr.dashscope_model }
        : {}),
      ...(cfg.asr.dashscope_ws_url !== undefined
        ? { dashscope_ws_url: cfg.asr.dashscope_ws_url }
        : {}),
    },
    audio: {
      opus_bitrate: cfg.audio.opus_bitrate,
      archive_sample_rate: cfg.audio.archive_sample_rate,
    },
    llm: {
      ...(cfg.llm.base_url !== undefined ? { base_url: cfg.llm.base_url } : {}),
      ...(cfg.llm.model !== undefined ? { model: cfg.llm.model } : {}),
      refine_mode: cfg.llm.refine_mode,
    },
  };
}

function isValidHttpUrl(raw: string): boolean {
  try {
    const parsed = new URL(raw);
    return parsed.protocol === 'http:' || parsed.protocol === 'https:';
  } catch {
    return false;
  }
}

function isValidWsUrl(raw: string): boolean {
  try {
    const parsed = new URL(raw);
    return parsed.protocol === 'ws:' || parsed.protocol === 'wss:';
  } catch {
    return false;
  }
}

function normalizeLoadedConfig(raw: unknown): DoraVoiceConfig {
  const out = defaultDoraVoiceConfig();
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) {
    return out;
  }
  const obj = raw as Record<string, unknown>;

  if (obj.github && typeof obj.github === 'object' && !Array.isArray(obj.github)) {
    const gh = obj.github as Record<string, unknown>;
    if (typeof gh.enabled === 'boolean') {
      out.github.enabled = gh.enabled;
    }
    if (typeof gh.owner === 'string') {
      out.github.owner = gh.owner.trim();
    }
    if (typeof gh.repo === 'string') {
      out.github.repo = gh.repo.trim();
    }
    if (typeof gh.branch === 'string' && gh.branch.trim()) {
      out.github.branch = gh.branch.trim();
    }
    if (typeof gh.retention_days === 'number' && Number.isFinite(gh.retention_days)) {
      out.github.retention_days = Math.min(30, Math.max(3, Math.floor(gh.retention_days)));
    }
    if (typeof gh.api_base_url === 'string' && gh.api_base_url.trim()) {
      const trimmed = gh.api_base_url.trim();
      if (isValidHttpUrl(trimmed)) {
        out.github.api_base_url = trimmed;
      }
    }
    if (typeof gh.sync_interval_minutes === 'number' && Number.isFinite(gh.sync_interval_minutes)) {
      out.github.sync_interval_minutes = Math.max(1, Math.floor(gh.sync_interval_minutes));
    }
  }

  if (obj.asr && typeof obj.asr === 'object' && !Array.isArray(obj.asr)) {
    const asr = obj.asr as Record<string, unknown>;
    if (
      asr.mode === 'auto' ||
      asr.mode === 'online' ||
      asr.mode === 'sensevoice' ||
      asr.mode === 'mock' ||
      asr.mode === 'qwen3_local' ||
      asr.mode === 'dashscope_qwen31'
    ) {
      out.asr.mode = asr.mode;
    }
    if (typeof asr.dashscope_model === 'string' && asr.dashscope_model.trim()) {
      out.asr.dashscope_model = asr.dashscope_model.trim();
    }
    if (typeof asr.dashscope_ws_url === 'string' && asr.dashscope_ws_url.trim()) {
      const trimmed = asr.dashscope_ws_url.trim();
      if (isValidWsUrl(trimmed)) {
        out.asr.dashscope_ws_url = trimmed;
      }
    }
  }

  if (obj.audio && typeof obj.audio === 'object' && !Array.isArray(obj.audio)) {
    const audio = obj.audio as Record<string, unknown>;
    if (typeof audio.opus_bitrate === 'number' && Number.isFinite(audio.opus_bitrate)) {
      out.audio.opus_bitrate = Math.min(128000, Math.max(12000, Math.round(audio.opus_bitrate)));
    }
    if (
      audio.archive_sample_rate === 16000 ||
      audio.archive_sample_rate === 24000 ||
      audio.archive_sample_rate === 48000
    ) {
      out.audio.archive_sample_rate = audio.archive_sample_rate;
    }
  }

  if (obj.llm && typeof obj.llm === 'object' && !Array.isArray(obj.llm)) {
    const llm = obj.llm as Record<string, unknown>;
    if (typeof llm.base_url === 'string' && llm.base_url.trim()) {
      const trimmed = llm.base_url.trim();
      if (isValidHttpUrl(trimmed)) {
        out.llm.base_url = trimmed;
      }
    }
    if (typeof llm.model === 'string' && llm.model.trim()) {
      out.llm.model = llm.model.trim();
    }
    if (
      llm.refine_mode === 'local_only' ||
      llm.refine_mode === 'cloud_with_local_fallback'
    ) {
      out.llm.refine_mode = llm.refine_mode;
    }
  }

  return out;
}

export function assertValidConfigKey(dotKey: string): DoraVoiceConfigKey {
  const trimmed = dotKey.trim();
  if (!trimmed) {
    throw new ConfigValidationError('Config key cannot be empty');
  }
  const segments = trimmed.split('.');
  if (SECRET_KEY_PATTERN.test(trimmed) || segments.some((s) => SECRET_KEY_PATTERN.test(s))) {
    throw new ConfigValidationError(
      `Refusing secret-like config key '${trimmed}'; store secrets in Keychain or environment variables instead of config.json`,
    );
  }
  if (!ALLOWED_KEY_SET.has(trimmed)) {
    throw new ConfigValidationError(
      `Unknown config key '${trimmed}'. Allowed keys: ${CONFIG_ALLOWED_KEYS.join(', ')}`,
    );
  }
  return trimmed as DoraVoiceConfigKey;
}

function parseBooleanValue(rawVal: unknown, key: string): boolean {
  if (typeof rawVal === 'boolean') return rawVal;
  if (typeof rawVal === 'string') {
    const s = rawVal.trim().toLowerCase();
    if (s === 'true' || s === '1' || s === 'yes') return true;
    if (s === 'false' || s === '0' || s === 'no') return false;
  }
  throw new ConfigValidationError(`Invalid boolean value for '${key}': ${String(rawVal)}`);
}

function parseIntegerValue(rawVal: unknown, key: string): number {
  if (typeof rawVal === 'number') {
    if (!Number.isInteger(rawVal)) {
      throw new ConfigValidationError(`Expected integer for '${key}', got ${rawVal}`);
    }
    return rawVal;
  }
  if (typeof rawVal === 'string') {
    const trimmed = rawVal.trim();
    if (!/^-?\d+$/.test(trimmed)) {
      throw new ConfigValidationError(`Expected integer for '${key}', got '${rawVal}'`);
    }
    const num = Number(trimmed);
    if (!Number.isSafeInteger(num)) {
      throw new ConfigValidationError(`Out-of-range integer for '${key}': '${rawVal}'`);
    }
    return num;
  }
  throw new ConfigValidationError(`Expected integer for '${key}', got ${typeof rawVal}`);
}

function parseStringValue(rawVal: unknown, key: string): string {
  if (typeof rawVal !== 'string') {
    throw new ConfigValidationError(`Expected string for '${key}', got ${typeof rawVal}`);
  }
  if (/[\r\n\0]/.test(rawVal)) {
    throw new ConfigValidationError(`Invalid control characters in value for '${key}'`);
  }
  return rawVal.trim();
}

export function loadDoraVoiceConfig(homeDir?: string): DoraVoiceConfig {
  const filePath = resolveConfigFilePath(homeDir);
  if (!fs.existsSync(filePath)) {
    return defaultDoraVoiceConfig();
  }
  try {
    const content = fs.readFileSync(filePath, 'utf8');
    const parsed = JSON.parse(content) as unknown;
    return normalizeLoadedConfig(parsed);
  } catch {
    return defaultDoraVoiceConfig();
  }
}

export function saveDoraVoiceConfig(cfg: DoraVoiceConfig, homeDir?: string): DoraVoiceConfig {
  const normalized = normalizeLoadedConfig(cfg);
  const filePath = resolveConfigFilePath(homeDir);
  writeAtomicPrivateFile(filePath, `${JSON.stringify(normalized, null, 2)}\n`);
  return normalized;
}

export function getConfigValueByPath(
  cfg: DoraVoiceConfig,
  dotKey: string,
): boolean | number | string | undefined {
  const key = assertValidConfigKey(dotKey);
  switch (key) {
    case 'github.enabled':
      return cfg.github.enabled;
    case 'github.owner':
      return cfg.github.owner;
    case 'github.repo':
      return cfg.github.repo;
    case 'github.branch':
      return cfg.github.branch;
    case 'github.retention_days':
      return cfg.github.retention_days;
    case 'github.api_base_url':
      return cfg.github.api_base_url;
    case 'github.sync_interval_minutes':
      return cfg.github.sync_interval_minutes;
    case 'asr.mode':
      return cfg.asr.mode;
    case 'asr.dashscope_model':
      return cfg.asr.dashscope_model;
    case 'asr.dashscope_ws_url':
      return cfg.asr.dashscope_ws_url;
    case 'audio.opus_bitrate':
      return cfg.audio.opus_bitrate;
    case 'audio.archive_sample_rate':
      return cfg.audio.archive_sample_rate;
    case 'llm.base_url':
      return cfg.llm.base_url;
    case 'llm.model':
      return cfg.llm.model;
    case 'llm.refine_mode':
      return cfg.llm.refine_mode;
  }
}

export function setConfigValueByPath(
  cfg: DoraVoiceConfig,
  dotKey: string,
  rawVal: unknown,
): DoraVoiceConfig {
  const key = assertValidConfigKey(dotKey);
  const next = cloneConfig(normalizeLoadedConfig(cfg));

  switch (key) {
    case 'github.enabled': {
      next.github.enabled = parseBooleanValue(rawVal, key);
      return next;
    }
    case 'github.owner': {
      next.github.owner = parseStringValue(rawVal, key);
      return next;
    }
    case 'github.repo': {
      next.github.repo = parseStringValue(rawVal, key);
      return next;
    }
    case 'github.branch': {
      const val = parseStringValue(rawVal, key);
      if (!val) {
        throw new ConfigValidationError("Invalid empty value for 'github.branch'");
      }
      next.github.branch = val;
      return next;
    }
    case 'github.retention_days': {
      const val = parseIntegerValue(rawVal, key);
      if (val < 3 || val > 30) {
        throw new ConfigValidationError(
          `Invalid 'github.retention_days'=${val}; expected integer in 3..30`,
        );
      }
      next.github.retention_days = val;
      return next;
    }
    case 'github.api_base_url': {
      if (rawVal === undefined || rawVal === null) {
        delete next.github.api_base_url;
        return next;
      }
      const val = parseStringValue(rawVal, key);
      if (!val) {
        delete next.github.api_base_url;
        return next;
      }
      if (!isValidHttpUrl(val)) {
        throw new ConfigValidationError(
          `Invalid URL for 'github.api_base_url': '${val}' (expected http:// or https://)`,
        );
      }
      next.github.api_base_url = val;
      return next;
    }
    case 'github.sync_interval_minutes': {
      const val = parseIntegerValue(rawVal, key);
      if (val < 1) {
        throw new ConfigValidationError(
          `Invalid 'github.sync_interval_minutes'=${val}; expected integer >= 1`,
        );
      }
      next.github.sync_interval_minutes = val;
      return next;
    }
    case 'asr.mode': {
      const val = parseStringValue(rawVal, key);
      if (
        val !== 'auto' &&
        val !== 'online' &&
        val !== 'sensevoice' &&
        val !== 'mock' &&
        val !== 'qwen3_local' &&
        val !== 'dashscope_qwen31'
      ) {
        throw new ConfigValidationError(
          `Invalid 'asr.mode'='${val}'; expected auto|online|sensevoice|mock|qwen3_local|dashscope_qwen31`,
        );
      }
      next.asr.mode = val;
      return next;
    }
    case 'asr.dashscope_model': {
      if (rawVal === undefined || rawVal === null) {
        delete next.asr.dashscope_model;
        return next;
      }
      const val = parseStringValue(rawVal, key);
      if (!val) {
        delete next.asr.dashscope_model;
        return next;
      }
      next.asr.dashscope_model = val;
      return next;
    }
    case 'asr.dashscope_ws_url': {
      if (rawVal === undefined || rawVal === null) {
        delete next.asr.dashscope_ws_url;
        return next;
      }
      const val = parseStringValue(rawVal, key);
      if (!val) {
        delete next.asr.dashscope_ws_url;
        return next;
      }
      if (!isValidWsUrl(val)) {
        throw new ConfigValidationError(
          `Invalid URL for 'asr.dashscope_ws_url': '${val}' (expected ws:// or wss://)`,
        );
      }
      next.asr.dashscope_ws_url = val;
      return next;
    }
    case 'audio.opus_bitrate': {
      const val = parseIntegerValue(rawVal, key);
      if (val < 12000 || val > 128000) {
        throw new ConfigValidationError(
          `Invalid 'audio.opus_bitrate'=${val}; expected integer in 12000..128000`,
        );
      }
      next.audio.opus_bitrate = val;
      return next;
    }
    case 'audio.archive_sample_rate': {
      const val = parseIntegerValue(rawVal, key);
      if (val !== 16000 && val !== 24000 && val !== 48000) {
        throw new ConfigValidationError(
          `Invalid 'audio.archive_sample_rate'=${val}; expected 16000, 24000, or 48000`,
        );
      }
      next.audio.archive_sample_rate = val;
      return next;
    }
    case 'llm.base_url': {
      if (rawVal === undefined || rawVal === null) {
        delete next.llm.base_url;
        return next;
      }
      const val = parseStringValue(rawVal, key);
      if (!val) {
        delete next.llm.base_url;
        return next;
      }
      if (!isValidHttpUrl(val)) {
        throw new ConfigValidationError(
          `Invalid URL for 'llm.base_url': '${val}' (expected http:// or https://)`,
        );
      }
      next.llm.base_url = val;
      return next;
    }
    case 'llm.model': {
      if (rawVal === undefined || rawVal === null) {
        delete next.llm.model;
        return next;
      }
      const val = parseStringValue(rawVal, key);
      if (!val) {
        delete next.llm.model;
        return next;
      }
      next.llm.model = val;
      return next;
    }
    case 'llm.refine_mode': {
      const val = parseStringValue(rawVal, key);
      if (val !== 'local_only' && val !== 'cloud_with_local_fallback') {
        throw new ConfigValidationError(
          `Invalid 'llm.refine_mode'='${val}'; expected local_only|cloud_with_local_fallback`,
        );
      }
      next.llm.refine_mode = val;
      return next;
    }
  }
}
