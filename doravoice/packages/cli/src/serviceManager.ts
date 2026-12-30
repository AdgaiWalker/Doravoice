import { spawnSync } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import * as fs from 'node:fs';
import * as path from 'node:path';
import {
  effectiveHomeDir,
  ensurePrivateDir,
  resolveDoraVoiceHome,
  resolvePersonalContextDir,
} from '@doravoice/core/privacy';

export const DORAVOICE_SERVICE_LABEL = 'com.doravoice.server';
export const DEFAULT_SERVICE_HOST = '127.0.0.1';
export const DEFAULT_SERVICE_PORT = 47820;

export interface ServiceCommandOptions {
  dryRun?: boolean;
  skipLaunchctl?: boolean;
  port?: number;
  host?: string;
  selfCliPath?: string;
}

export interface LaunchctlStepResult {
  command: string[];
  exitCode: number | null;
  stdout: string;
  stderr: string;
  skipped?: boolean;
}

export interface ServiceInstallResult {
  action: 'install';
  ok: boolean;
  dry_run: boolean;
  skip_launchctl: boolean;
  label: string;
  domain: string;
  plist_path: string;
  bun_path: string;
  server_entry: string;
  working_directory: string;
  host: string;
  port: number;
  logs_dir: string;
  plist_xml: string;
  launchctl_steps: LaunchctlStepResult[];
}

export interface ServiceUninstallResult {
  action: 'uninstall';
  ok: boolean;
  dry_run: boolean;
  skip_launchctl: boolean;
  label: string;
  domain: string;
  plist_path: string;
  plist_existed: boolean;
  removed: boolean;
  launchctl_steps: LaunchctlStepResult[];
}

export interface ServiceStatusResult {
  action: 'status';
  ok: boolean;
  skip_launchctl: boolean;
  label: string;
  domain: string;
  plist_path: string;
  plist_exists: boolean;
  loaded: boolean;
  running: boolean;
  pid: number | null;
  host: string;
  port: number;
  healthz_ok: boolean;
  launchctl_exit_code: number | null;
}

function xmlEscape(value: string): string {
  return value
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&apos;');
}

function resolveCurrentUid(): number {
  return typeof process.getuid === 'function' ? process.getuid() : 0;
}

function shouldSkipLaunchctl(explicitSkip?: boolean): boolean {
  return (
    Boolean(explicitSkip) ||
    process.env.DORAVOICE_SERVICE_SKIP_LAUNCHCTL === '1' ||
    process.platform !== 'darwin'
  );
}

export function resolveLaunchAgentPlistPath(): string {
  return path.join(effectiveHomeDir(), 'Library', 'LaunchAgents', `${DORAVOICE_SERVICE_LABEL}.plist`);
}

function resolveDefaultSelfCliPath(): string {
  const execPath = process.execPath || process.argv[1] || 'doravoice';
  try {
    return fs.realpathSync(execPath);
  } catch {
    return path.resolve(execPath);
  }
}

export function resolveBunBinary(): string {
  const envBun = process.env.DORAVOICE_BUN_BIN?.trim();
  if (envBun) {
    return envBun;
  }
  if (typeof Bun !== 'undefined' && typeof Bun.which === 'function') {
    const found = Bun.which('bun');
    if (found) return found;
  }
  const candidates = [
    '/opt/homebrew/bin/bun',
    '/usr/local/bin/bun',
    path.join(effectiveHomeDir(), '.bun', 'bin', 'bun'),
  ];
  for (const c of candidates) {
    if (fs.existsSync(c)) return c;
  }
  return 'bun';
}

export function resolveServerEntrypoint(selfCliPath?: string): string {
  const envEntry = process.env.DORAVOICE_SERVER_ENTRY?.trim();
  if (envEntry) {
    return path.resolve(envEntry);
  }
  const effectiveCliPath = selfCliPath || resolveDefaultSelfCliPath();
  const candidates = [
    path.resolve(import.meta.dir ?? process.cwd(), '../../server/src/index.ts'),
    path.resolve(path.dirname(effectiveCliPath), '../packages/server/src/index.ts'),
    path.resolve(process.cwd(), 'packages/server/src/index.ts'),
  ];
  for (const candidate of candidates) {
    if (!candidate.startsWith('/$bunfs') && fs.existsSync(candidate)) {
      return candidate;
    }
  }
  throw new Error(
    `Unable to locate server entrypoint (checked ${candidates.join(', ')}); set DORAVOICE_SERVER_ENTRY`,
  );
}

function resolveWorkingDirectory(serverEntry: string): string {
  const normalized = serverEntry.replace(/\\/g, '/');
  if (normalized.endsWith('/packages/server/src/index.ts')) {
    return path.resolve(path.dirname(serverEntry), '../../..');
  }
  return path.dirname(serverEntry);
}

function buildServicePath(bunPath: string, homeDir: string): string {
  const parts: string[] = [
    '/opt/homebrew/bin',
    '/usr/local/bin',
    ...(path.isAbsolute(bunPath) ? [path.dirname(bunPath)] : []),
    path.join(homeDir, '.local', 'bin'),
    path.join(homeDir, '.bun', 'bin'),
    '/usr/bin',
    '/bin',
    '/usr/sbin',
    '/sbin',
  ];
  const envPath = process.env.PATH ?? '';
  for (const seg of envPath.split(path.delimiter)) {
    const trimmed = seg.trim();
    if (trimmed) {
      parts.push(trimmed);
    }
  }
  const seen = new Set<string>();
  const deduped: string[] = [];
  for (const p of parts) {
    if (!seen.has(p)) {
      seen.add(p);
      deduped.push(p);
    }
  }
  return deduped.join(':');
}

export function renderLaunchAgentPlist(opts: {
  bunPath: string;
  serverEntry: string;
  workingDirectory: string;
  host: string;
  port: number;
  homeDir: string;
  doravoiceHome: string;
  contextDir: string;
}): string {
  const envEntries: Array<[string, string]> = [
    ['PATH', buildServicePath(opts.bunPath, opts.homeDir)],
    ['HOME', opts.homeDir],
    ['DORAVOICE_HOME', opts.doravoiceHome],
    ['PERSONAL_CONTEXT_DIR', opts.contextDir],
    ['DORAVOICE_HOST', opts.host],
    ['DORAVOICE_PORT', String(opts.port)],
  ];

  const envXml = envEntries
    .map(([k, v]) => `    <key>${xmlEscape(k)}</key>\n    <string>${xmlEscape(v)}</string>`)
    .join('\n');

  const stdoutLog = path.join(opts.doravoiceHome, 'logs', 'server.stdout.log');
  const stderrLog = path.join(opts.doravoiceHome, 'logs', 'server.stderr.log');

  return [
    '<?xml version="1.0" encoding="UTF-8"?>',
    '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">',
    '<plist version="1.0">',
    '<dict>',
    '  <key>Label</key>',
    `  <string>${xmlEscape(DORAVOICE_SERVICE_LABEL)}</string>`,
    '  <key>ProgramArguments</key>',
    '  <array>',
    `    <string>${xmlEscape(opts.bunPath)}</string>`,
    '    <string>run</string>',
    `    <string>${xmlEscape(opts.serverEntry)}</string>`,
    '  </array>',
    '  <key>WorkingDirectory</key>',
    `  <string>${xmlEscape(opts.workingDirectory)}</string>`,
    '  <key>RunAtLoad</key>',
    '  <true/>',
    '  <key>KeepAlive</key>',
    '  <true/>',
    '  <key>EnvironmentVariables</key>',
    '  <dict>',
    envXml,
    '  </dict>',
    '  <key>StandardOutPath</key>',
    `  <string>${xmlEscape(stdoutLog)}</string>`,
    '  <key>StandardErrorPath</key>',
    `  <string>${xmlEscape(stderrLog)}</string>`,
    '</dict>',
    '</plist>',
    '',
  ].join('\n');
}

function writeAtomicLaunchAgentPlist(plistPath: string, content: string): void {
  const dir = path.dirname(plistPath);
  if (!fs.existsSync(dir)) {
    fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
  }
  const tmpPath = path.join(dir, `.${path.basename(plistPath)}.${process.pid}.${randomBytes(4).toString('hex')}.tmp`);
  try {
    fs.writeFileSync(tmpPath, content, { encoding: 'utf8', mode: 0o644 });
    fs.renameSync(tmpPath, plistPath);
  } catch (err) {
    try {
      fs.unlinkSync(tmpPath);
    } catch {
      // Ignore cleanup error
    }
    throw err;
  }
}

function runLaunchctl(args: string[]): LaunchctlStepResult {
  const res = spawnSync('launchctl', args, { encoding: 'utf8' });
  return {
    command: ['launchctl', ...args],
    exitCode: res.status,
    stdout: res.stdout ?? '',
    stderr: res.stderr ?? '',
  };
}

function parseHostPortFromPlist(plistPath: string): { host?: string; port?: number } {
  if (!fs.existsSync(plistPath)) return {};
  try {
    const xml = fs.readFileSync(plistPath, 'utf8');
    const hostMatch = xml.match(
      /<key>DORAVOICE_HOST<\/key>\s*<string>([^<]+)<\/string>/,
    );
    const portMatch = xml.match(
      /<key>DORAVOICE_PORT<\/key>\s*<string>(\d+)<\/string>/,
    );
    const portVal = portMatch?.[1] ? Number(portMatch[1]) : undefined;
    return {
      ...(hostMatch?.[1] ? { host: hostMatch[1].trim() } : {}),
      ...(portVal && Number.isInteger(portVal) && portVal > 0 ? { port: portVal } : {}),
    };
  } catch {
    return {};
  }
}

export async function installLaunchAgentService(
  opts: ServiceCommandOptions = {},
): Promise<ServiceInstallResult> {
  const dryRun = Boolean(opts.dryRun);
  const skipLaunchctl = shouldSkipLaunchctl(opts.skipLaunchctl);
  const homeDir = effectiveHomeDir();
  const doravoiceHome = resolveDoraVoiceHome();
  const contextDir = resolvePersonalContextDir();
  const plistPath = resolveLaunchAgentPlistPath();
  const bunPath = resolveBunBinary();
  const serverEntry = resolveServerEntrypoint(opts.selfCliPath);
  const workingDirectory = resolveWorkingDirectory(serverEntry);
  const host = opts.host?.trim() || DEFAULT_SERVICE_HOST;
  const port = opts.port ?? DEFAULT_SERVICE_PORT;
  const logsDir = path.join(doravoiceHome, 'logs');
  const uid = resolveCurrentUid();
  const guiDomain = `gui/${uid}`;
  const serviceTarget = `${guiDomain}/${DORAVOICE_SERVICE_LABEL}`;

  const plistXml = renderLaunchAgentPlist({
    bunPath,
    serverEntry,
    workingDirectory,
    host,
    port,
    homeDir,
    doravoiceHome,
    contextDir,
  });

  const launchctlSteps: LaunchctlStepResult[] = [];

  if (!dryRun) {
    ensurePrivateDir(logsDir);
    writeAtomicLaunchAgentPlist(plistPath, plistXml);

    if (!skipLaunchctl) {
      // Unload any stale registration cleanly before bootstrapping
      const bootoutTarget = runLaunchctl(['bootout', serviceTarget]);
      launchctlSteps.push(bootoutTarget);
      if (bootoutTarget.exitCode !== 0) {
        const bootoutPlist = runLaunchctl(['bootout', guiDomain, plistPath]);
        launchctlSteps.push(bootoutPlist);
      }

      const bootstrapRes = runLaunchctl(['bootstrap', guiDomain, plistPath]);
      launchctlSteps.push(bootstrapRes);
      if (bootstrapRes.exitCode !== 0) {
        throw new Error(
          `launchctl bootstrap failed (${bootstrapRes.exitCode}): ${bootstrapRes.stderr || bootstrapRes.stdout}`,
        );
      }

      const kickstartRes = runLaunchctl(['kickstart', '-k', serviceTarget]);
      launchctlSteps.push(kickstartRes);
      if (kickstartRes.exitCode !== 0) {
        throw new Error(
          `launchctl kickstart failed (${kickstartRes.exitCode}): ${kickstartRes.stderr || kickstartRes.stdout}`,
        );
      }
    }
  }

  return {
    action: 'install',
    ok: true,
    dry_run: dryRun,
    skip_launchctl: skipLaunchctl,
    label: DORAVOICE_SERVICE_LABEL,
    domain: guiDomain,
    plist_path: plistPath,
    bun_path: bunPath,
    server_entry: serverEntry,
    working_directory: workingDirectory,
    host,
    port,
    logs_dir: logsDir,
    plist_xml: plistXml,
    launchctl_steps: launchctlSteps,
  };
}

export async function uninstallLaunchAgentService(
  opts: ServiceCommandOptions = {},
): Promise<ServiceUninstallResult> {
  const dryRun = Boolean(opts.dryRun);
  const skipLaunchctl = shouldSkipLaunchctl(opts.skipLaunchctl);
  const plistPath = resolveLaunchAgentPlistPath();
  const plistExisted = fs.existsSync(plistPath);
  const uid = resolveCurrentUid();
  const guiDomain = `gui/${uid}`;
  const serviceTarget = `${guiDomain}/${DORAVOICE_SERVICE_LABEL}`;
  const launchctlSteps: LaunchctlStepResult[] = [];
  let removed = false;

  if (!dryRun) {
    if (!skipLaunchctl) {
      const bootoutTarget = runLaunchctl(['bootout', serviceTarget]);
      launchctlSteps.push(bootoutTarget);
      if (bootoutTarget.exitCode !== 0 && plistExisted) {
        launchctlSteps.push(runLaunchctl(['bootout', guiDomain, plistPath]));
      }
    }
    if (fs.existsSync(plistPath)) {
      fs.unlinkSync(plistPath);
      removed = true;
    }
  }

  return {
    action: 'uninstall',
    ok: true,
    dry_run: dryRun,
    skip_launchctl: skipLaunchctl,
    label: DORAVOICE_SERVICE_LABEL,
    domain: guiDomain,
    plist_path: plistPath,
    plist_existed: plistExisted,
    removed,
    launchctl_steps: launchctlSteps,
  };
}

export async function statusLaunchAgentService(
  opts: ServiceCommandOptions = {},
): Promise<ServiceStatusResult> {
  const skipLaunchctl = shouldSkipLaunchctl(opts.skipLaunchctl);
  const plistPath = resolveLaunchAgentPlistPath();
  const plistExists = fs.existsSync(plistPath);
  const parsedFromPlist = parseHostPortFromPlist(plistPath);
  const host = opts.host?.trim() || parsedFromPlist.host || DEFAULT_SERVICE_HOST;
  const port = opts.port ?? parsedFromPlist.port ?? DEFAULT_SERVICE_PORT;
  const uid = resolveCurrentUid();
  const guiDomain = `gui/${uid}`;
  const serviceTarget = `${guiDomain}/${DORAVOICE_SERVICE_LABEL}`;

  let loaded = false;
  let running = false;
  let pid: number | null = null;
  let launchctlExitCode: number | null = null;

  if (!skipLaunchctl) {
    const printRes = runLaunchctl(['print', serviceTarget]);
    launchctlExitCode = printRes.exitCode;
    if (printRes.exitCode === 0) {
      loaded = true;
      running = /\bstate\s*=\s*running\b/i.test(printRes.stdout);
      const pidMatch = printRes.stdout.match(/\bpid\s*=\s*(\d+)\b/i);
      if (pidMatch?.[1]) {
        pid = Number(pidMatch[1]);
      }
    }
  }

  let healthzOk = false;
  try {
    const probeHost = host === '0.0.0.0' ? '127.0.0.1' : host;
    const res = await fetch(`http://${probeHost}:${port}/healthz`, {
      signal: AbortSignal.timeout(1000),
    });
    healthzOk = res.ok;
  } catch {
    healthzOk = false;
  }

  return {
    action: 'status',
    ok: true,
    skip_launchctl: skipLaunchctl,
    label: DORAVOICE_SERVICE_LABEL,
    domain: guiDomain,
    plist_path: plistPath,
    plist_exists: plistExists,
    loaded,
    running,
    pid,
    host,
    port,
    healthz_ok: healthzOk,
    launchctl_exit_code: launchctlExitCode,
  };
}
