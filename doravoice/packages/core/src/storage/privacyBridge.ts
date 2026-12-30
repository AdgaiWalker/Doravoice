import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import {
  SecretTextRedactor,
  acquireProcessLock as privacyAcquireProcessLock,
  appendAtomicLinePOSIX as privacyAppendAtomicLinePOSIX,
  ensurePrivateDir as privacyEnsurePrivateDir,
  resolveDoraVoiceHome as privacyResolveDoraVoiceHome,
  writeAtomicPrivateFile as privacyWriteAtomicPrivateFile,
} from '../privacy/index.ts';

function isWave1StubError(err: unknown): boolean {
  return err instanceof Error && err.message === 'Not implemented: Wave 1';
}

export function effectiveHomeDirFallback(): string {
  const envHome = process.env.HOME?.trim();
  return envHome && envHome.length > 0 ? envHome : os.homedir();
}

export function resolveDoraVoiceHomeSafe(overrideDir?: string): string {
  if (overrideDir && overrideDir.trim().length > 0) {
    return path.resolve(overrideDir.trim());
  }
  try {
    return privacyResolveDoraVoiceHome(overrideDir);
  } catch (err) {
    if (!isWave1StubError(err)) throw err;
    const envDir = process.env.DORAVOICE_HOME?.trim();
    if (envDir && envDir.length > 0) {
      return path.resolve(envDir);
    }
    return path.join(effectiveHomeDirFallback(), '.doravoice');
  }
}

export function ensurePrivateDirSafe(dirPath: string): void {
  try {
    privacyEnsurePrivateDir(dirPath);
    return;
  } catch (err) {
    if (!isWave1StubError(err)) throw err;
  }
  fs.mkdirSync(dirPath, { recursive: true, mode: 0o700 });
  try {
    fs.chmodSync(dirPath, 0o700);
  } catch {
    // Ignore on platforms without POSIX chmod
  }
}

export function writeAtomicPrivateFileSafe(filePath: string, data: string | Uint8Array): void {
  try {
    privacyWriteAtomicPrivateFile(filePath, data);
    return;
  } catch (err) {
    if (!isWave1StubError(err)) throw err;
  }
  const dir = path.dirname(filePath);
  ensurePrivateDirSafe(dir);
  const tmpPath = path.join(
    dir,
    `.tmp-${process.pid}-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
  );
  const buf = typeof data === 'string' ? Buffer.from(data, 'utf8') : Buffer.from(data);
  const fd = fs.openSync(
    tmpPath,
    fs.constants.O_WRONLY | fs.constants.O_CREAT | fs.constants.O_EXCL,
    0o600,
  );
  try {
    let written = 0;
    while (written < buf.length) {
      written += fs.writeSync(fd, buf, written, buf.length - written);
    }
    try {
      fs.fchmodSync(fd, 0o600);
    } catch {
      // Ignore on non-POSIX
    }
  } finally {
    fs.closeSync(fd);
  }
  fs.renameSync(tmpPath, filePath);
}

export function appendAtomicLinePOSIXSafe(filePath: string, line: string): void {
  try {
    privacyAppendAtomicLinePOSIX(filePath, line);
    return;
  } catch (err) {
    if (!isWave1StubError(err)) throw err;
  }
  const dir = path.dirname(filePath);
  ensurePrivateDirSafe(dir);
  const normalized = line.endsWith('\n') ? line : `${line}\n`;
  const buf = Buffer.from(normalized, 'utf8');
  const fd = fs.openSync(
    filePath,
    fs.constants.O_WRONLY | fs.constants.O_CREAT | fs.constants.O_APPEND,
    0o600,
  );
  try {
    try {
      fs.fchmodSync(fd, 0o600);
    } catch {
      // Ignore on non-POSIX
    }
    fs.writeSync(fd, buf, 0, buf.length);
  } finally {
    fs.closeSync(fd);
  }
}

function sleepSyncMs(ms: number): void {
  const sab = new SharedArrayBuffer(4);
  const view = new Int32Array(sab);
  Atomics.wait(view, 0, 0, Math.max(1, ms));
}

export function acquireProcessLockSafe(lockPath: string, timeoutMs = 8000): () => void {
  try {
    return privacyAcquireProcessLock(lockPath, timeoutMs);
  } catch (err) {
    if (!isWave1StubError(err)) throw err;
  }
  const dir = path.dirname(lockPath);
  ensurePrivateDirSafe(dir);
  const deadline = Date.now() + timeoutMs;
  let backoffMs = 4;

  while (true) {
    try {
      const fd = fs.openSync(
        lockPath,
        fs.constants.O_WRONLY | fs.constants.O_CREAT | fs.constants.O_EXCL,
        0o600,
      );
      try {
        fs.writeSync(fd, `${process.pid}\n${Date.now()}\n`);
      } finally {
        fs.closeSync(fd);
      }
      return () => {
        try {
          fs.unlinkSync(lockPath);
        } catch {
          // Ignore if already removed
        }
      };
    } catch (lockErr) {
      const code = (lockErr as NodeJS.ErrnoException).code;
      if (code !== 'EEXIST') {
        throw lockErr;
      }
      // Clean up stale lock older than 10s
      try {
        const stat = fs.statSync(lockPath);
        if (Date.now() - stat.mtimeMs > 10_000) {
          fs.unlinkSync(lockPath);
          continue;
        }
      } catch {
        // Lock removed by owner; retry immediately
        continue;
      }
      if (Date.now() >= deadline) {
        throw new Error(`Timed out acquiring process lock: ${lockPath}`);
      }
      sleepSyncMs(backoffMs);
      backoffMs = Math.min(50, Math.floor(backoffMs * 1.5));
    }
  }
}

export function redactTextSafe(text: string): { redacted: string; count: number } {
  try {
    return SecretTextRedactor.redactText(text);
  } catch (err) {
    if (!isWave1StubError(err)) throw err;
    return { redacted: text, count: 0 };
  }
}
