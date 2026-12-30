import { execFileSync } from 'node:child_process';
import * as fs from 'node:fs';
import * as path from 'node:path';
import type { CredentialStore } from '../types/index.ts';
import { ensurePrivateDir, resolveDoraVoiceHome, writeAtomicPrivateFile } from './fsSecurity.ts';

export type SecretKeyName =
  | 'llm_api_key'
  | 'github_pat'
  | 'gateway_token'
  | 'dashscope_api_key';

const ENV_VAR_MAP: Record<SecretKeyName, readonly string[]> = {
  llm_api_key: ['DORAVOICE_LLM_API_KEY'],
  github_pat: ['DORAVOICE_GITHUB_TOKEN', 'DORAVOICE_GITHUB_PAT'],
  gateway_token: ['DORAVOICE_GATEWAY_TOKEN'],
  dashscope_api_key: ['DASHSCOPE_API_KEY', 'DORAVOICE_DASHSCOPE_API_KEY'],
};

const SERVICE_PREFIX = 'com.doravoice.secret.';
const ACCOUNT_NAME = 'doravoice';

function envLookup(key: SecretKeyName): string | null {
  for (const envName of ENV_VAR_MAP[key]) {
    const raw = process.env[envName]?.trim();
    if (raw) {
      return raw;
    }
  }
  return null;
}

export class MemoryCredentialStore implements CredentialStore {
  private readonly secrets = new Map<SecretKeyName, string>();

  async setSecret(key: SecretKeyName, value: string): Promise<void> {
    this.secrets.set(key, value);
  }

  async getSecret(key: SecretKeyName): Promise<string | null> {
    if (this.secrets.has(key)) {
      return this.secrets.get(key) ?? null;
    }
    return envLookup(key);
  }

  async deleteSecret(key: SecretKeyName): Promise<void> {
    this.secrets.delete(key);
  }
}

export class KeychainCredentialStore implements CredentialStore {
  private readonly sessionOverrides = new Map<SecretKeyName, string | null>();
  private readonly servicePrefix: string;
  private readonly homeDirOverride?: string;

  constructor(opts?: { servicePrefix?: string; homeDir?: string }) {
    this.servicePrefix = opts?.servicePrefix?.trim() || SERVICE_PREFIX;
    this.homeDirOverride = opts?.homeDir;
  }

  private serviceName(key: SecretKeyName): string {
    return `${this.servicePrefix}${key}`;
  }

  private winDpapiFilePath(key: SecretKeyName): string {
    const homeDir = resolveDoraVoiceHome(this.homeDirOverride);
    return path.join(homeDir, 'secrets', `${key}.dpapi`);
  }

  async setSecret(key: SecretKeyName, value: string): Promise<void> {
    this.sessionOverrides.set(key, value);
    const service = this.serviceName(key);

    if (process.platform === 'darwin') {
      try {
        execFileSync(
          'security',
          ['add-generic-password', '-U', '-a', ACCOUNT_NAME, '-s', service, '-w', value],
          { stdio: ['ignore', 'pipe', 'pipe'], timeout: 3000 },
        );
      } catch {
        // Fallback: retained in memory only (never plaintext on disk)
      }
      return;
    }

    if (process.platform === 'linux') {
      try {
        execFileSync(
          'secret-tool',
          ['store', '--label', `DoraVoice ${key}`, 'service', service, 'account', ACCOUNT_NAME],
          { input: value, stdio: ['pipe', 'pipe', 'pipe'], timeout: 3000 },
        );
      } catch {
        // Headless Linux without D-Bus secret service: retained in memory only
      }
      return;
    }

    if (process.platform === 'win32') {
      try {
        const script = [
          '$s = [Console]::In.ReadToEnd()',
          'if ($s.Length -eq 0) { exit 1 }',
          '$sec = ConvertTo-SecureString -String $s -AsPlainText -Force',
          'ConvertFrom-SecureString -SecureString $sec',
        ].join('; ');
        const encrypted = execFileSync(
          'powershell.exe',
          ['-NoProfile', '-NonInteractive', '-Command', script],
          { input: value, encoding: 'utf8', stdio: ['pipe', 'pipe', 'pipe'], timeout: 5000 },
        ).trim();
        if (encrypted) {
          const dpapiPath = this.winDpapiFilePath(key);
          ensurePrivateDir(path.dirname(dpapiPath));
          writeAtomicPrivateFile(dpapiPath, `${encrypted}\n`);
        }
      } catch {
        // Retained in memory only (never plaintext on disk)
      }
    }
  }

  async getSecret(key: SecretKeyName): Promise<string | null> {
    if (this.sessionOverrides.has(key)) {
      const override = this.sessionOverrides.get(key) ?? null;
      if (override !== null) return override;
      // If explicitly deleted in this session, ignore OS keychain/env
      return null;
    }

    const fromEnv = envLookup(key);
    if (fromEnv !== null) {
      return fromEnv;
    }

    const service = this.serviceName(key);

    if (process.platform === 'darwin') {
      try {
        const out = execFileSync(
          'security',
          ['find-generic-password', '-a', ACCOUNT_NAME, '-s', service, '-w'],
          { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 3000 },
        );
        const trimmed = out.replace(/[\r\n]+$/, '');
        return trimmed.length > 0 ? trimmed : null;
      } catch {
        return null;
      }
    }

    if (process.platform === 'linux') {
      try {
        const out = execFileSync(
          'secret-tool',
          ['lookup', 'service', service, 'account', ACCOUNT_NAME],
          { encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'], timeout: 3000 },
        );
        const trimmed = out.replace(/[\r\n]+$/, '');
        return trimmed.length > 0 ? trimmed : null;
      } catch {
        return null;
      }
    }

    if (process.platform === 'win32') {
      const dpapiPath = this.winDpapiFilePath(key);
      if (!fs.existsSync(dpapiPath)) {
        return null;
      }
      try {
        const encrypted = fs.readFileSync(dpapiPath, 'utf8').trim();
        if (!encrypted) return null;
        const script = [
          '$enc = [Console]::In.ReadToEnd().Trim()',
          'if (-not $enc) { exit 1 }',
          '$sec = ConvertTo-SecureString -String $enc',
          '$bstr = [System.Runtime.InteropServices.Marshal]::SecureStringToBSTR($sec)',
          'try { [System.Runtime.InteropServices.Marshal]::PtrToStringAuto($bstr) } finally { [System.Runtime.InteropServices.Marshal]::ZeroFreeBSTR($bstr) }',
        ].join('; ');
        const out = execFileSync(
          'powershell.exe',
          ['-NoProfile', '-NonInteractive', '-Command', script],
          { input: encrypted, encoding: 'utf8', stdio: ['pipe', 'pipe', 'pipe'], timeout: 5000 },
        );
        const trimmed = out.replace(/[\r\n]+$/, '');
        return trimmed.length > 0 ? trimmed : null;
      } catch {
        return null;
      }
    }

    return null;
  }

  async deleteSecret(key: SecretKeyName): Promise<void> {
    this.sessionOverrides.set(key, null);
    const service = this.serviceName(key);

    if (process.platform === 'darwin') {
      try {
        execFileSync(
          'security',
          ['delete-generic-password', '-a', ACCOUNT_NAME, '-s', service],
          { stdio: ['ignore', 'pipe', 'pipe'], timeout: 3000 },
        );
      } catch {
        // Ignore if missing
      }
      return;
    }

    if (process.platform === 'linux') {
      try {
        execFileSync(
          'secret-tool',
          ['clear', 'service', service, 'account', ACCOUNT_NAME],
          { stdio: ['ignore', 'pipe', 'pipe'], timeout: 3000 },
        );
      } catch {
        // Ignore if missing
      }
      return;
    }

    if (process.platform === 'win32') {
      const dpapiPath = this.winDpapiFilePath(key);
      try {
        if (fs.existsSync(dpapiPath)) {
          fs.unlinkSync(dpapiPath);
        }
      } catch {
        // Ignore if missing
      }
      try {
        execFileSync('cmdkey', [`/delete:${service}`], {
          stdio: ['ignore', 'pipe', 'pipe'],
          timeout: 3000,
        });
      } catch {
        // Ignore if missing
      }
    }
  }
}
