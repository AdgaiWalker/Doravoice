import { randomBytes } from 'node:crypto';
import * as fs from 'node:fs';
import * as os from 'node:os';
import * as path from 'node:path';

const SLEEP_BUF = new Int32Array(new SharedArrayBuffer(4));

function sleepSync(ms: number): void {
  if (ms <= 0) return;
  try {
    Atomics.wait(SLEEP_BUF, 0, 0, ms);
  } catch {
    const end = Date.now() + ms;
    while (Date.now() < end) {
      // Fallback busy wait if SharedArrayBuffer Atomics.wait is restricted
    }
  }
}

export function effectiveHomeDir(): string {
  const envHome = process.env.HOME?.trim();
  if (envHome) {
    return path.resolve(envHome);
  }
  if (process.platform === 'win32') {
    const userProfile = process.env.USERPROFILE?.trim();
    if (userProfile) {
      return path.resolve(userProfile);
    }
  }
  return os.homedir();
}

export function resolveDoraVoiceHome(overrideDir?: string): string {
  const explicit = overrideDir?.trim();
  if (explicit) {
    return path.resolve(explicit);
  }
  const envDir = process.env.DORAVOICE_HOME?.trim();
  if (envDir) {
    return path.resolve(envDir);
  }
  return path.join(effectiveHomeDir(), '.doravoice');
}

export function resolvePersonalContextDir(overrideDir?: string): string {
  const explicit = overrideDir?.trim();
  if (explicit) {
    return path.resolve(explicit);
  }
  const envDir = process.env.PERSONAL_CONTEXT_DIR?.trim();
  if (envDir) {
    return path.resolve(envDir);
  }
  return path.join(effectiveHomeDir(), '.personal-context');
}

export function ensurePrivateDir(dirPath: string): void {
  const resolved = path.resolve(dirPath);
  const missingAncestors: string[] = [];
  let cursor = resolved;
  while (true) {
    if (fs.existsSync(cursor)) {
      break;
    }
    missingAncestors.push(cursor);
    const parent = path.dirname(cursor);
    if (parent === cursor) {
      break;
    }
    cursor = parent;
  }

  for (let i = missingAncestors.length - 1; i >= 0; i -= 1) {
    const target = missingAncestors[i]!;
    fs.mkdirSync(target, { recursive: true, mode: 0o700 });
    try {
      fs.chmodSync(target, 0o700);
    } catch {
      // Ignore chmod failures on unsupported filesystems (e.g. Windows)
    }
  }

  try {
    fs.chmodSync(resolved, 0o700);
  } catch {
    // Ignore chmod failures on unsupported filesystems
  }
}

export function writeAtomicPrivateFile(filePath: string, data: string | Uint8Array): void {
  const resolved = path.resolve(filePath);
  const dir = path.dirname(resolved);
  ensurePrivateDir(dir);

  const base = path.basename(resolved);
  const rand = randomBytes(4).toString('hex');
  const tmpPath = path.join(dir, `.${base}.${process.pid}.${rand}.tmp`);

  const buf =
    typeof data === 'string'
      ? Buffer.from(data, 'utf8')
      : Buffer.from(data.buffer, data.byteOffset, data.byteLength);

  const flags = fs.constants.O_WRONLY | fs.constants.O_CREAT | fs.constants.O_EXCL;
  let fd: number | null = null;
  try {
    fd = fs.openSync(tmpPath, flags, 0o600);
    try {
      fs.fchmodSync(fd, 0o600);
    } catch {
      // Ignore on unsupported FS
    }
    let offset = 0;
    while (offset < buf.length) {
      const written = fs.writeSync(fd, buf, offset, buf.length - offset);
      if (written <= 0) {
        throw new Error(`Short write while writing ${tmpPath}`);
      }
      offset += written;
    }
    fs.closeSync(fd);
    fd = null;
    fs.renameSync(tmpPath, resolved);
  } catch (err) {
    if (fd !== null) {
      try {
        fs.closeSync(fd);
      } catch {
        // Ignore close error
      }
    }
    try {
      fs.unlinkSync(tmpPath);
    } catch {
      // Ignore cleanup error
    }
    throw err;
  }
}

export function appendAtomicLinePOSIX(filePath: string, line: string): void {
  const resolved = path.resolve(filePath);
  const dir = path.dirname(resolved);
  ensurePrivateDir(dir);

  const payload = line.endsWith('\n') ? line : `${line}\n`;
  const buf = Buffer.from(payload, 'utf8');
  const flags = fs.constants.O_WRONLY | fs.constants.O_CREAT | fs.constants.O_APPEND;

  const fd = fs.openSync(resolved, flags, 0o600);
  try {
    try {
      fs.fchmodSync(fd, 0o600);
    } catch {
      // Ignore on unsupported FS
    }
    const written = fs.writeSync(fd, buf, 0, buf.length);
    if (written < buf.length) {
      let offset = written;
      while (offset < buf.length) {
        const n = fs.writeSync(fd, buf, offset, buf.length - offset);
        if (n <= 0) {
          throw new Error(`Short append write on ${resolved}`);
        }
        offset += n;
      }
    }
  } finally {
    fs.closeSync(fd);
  }
}

export function acquireProcessLock(lockPath: string, timeoutMs = 5000): () => void {
  const resolved = path.resolve(lockPath);
  ensurePrivateDir(path.dirname(resolved));

  const deadline = Date.now() + Math.max(100, timeoutMs);
  const flags = fs.constants.O_WRONLY | fs.constants.O_CREAT | fs.constants.O_EXCL;
  const token = `${process.pid}:${Date.now()}:${randomBytes(4).toString('hex')}`;
  let backoffMs = 5;

  while (true) {
    try {
      const fd = fs.openSync(resolved, flags, 0o600);
      try {
        try {
          fs.fchmodSync(fd, 0o600);
        } catch {
          // Ignore
        }
        fs.writeSync(fd, token);
      } finally {
        fs.closeSync(fd);
      }
      let released = false;
      return () => {
        if (released) return;
        released = true;
        try {
          fs.unlinkSync(resolved);
        } catch {
          // Already removed
        }
      };
    } catch (err: unknown) {
      const code = (err as NodeJS.ErrnoException)?.code;
      if (code !== 'EEXIST') {
        throw err;
      }

      try {
        const st = fs.statSync(resolved);
        if (Date.now() - st.mtimeMs > 10_000) {
          try {
            fs.unlinkSync(resolved);
            continue;
          } catch {
            // Another process beat us to stale cleanup
          }
        }
      } catch {
        // Lock file disappeared between EEXIST and statSync
        continue;
      }

      if (Date.now() >= deadline) {
        throw new Error(`Timed out acquiring process lock: ${resolved}`);
      }

      sleepSync(backoffMs);
      backoffMs = Math.min(50, backoffMs * 2);
    }
  }
}
