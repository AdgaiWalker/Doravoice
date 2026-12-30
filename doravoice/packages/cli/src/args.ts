export interface ParsedArgs {
  positionals: string[];
  flags: Map<string, string | boolean>;
}

export function parseArgv(argv: string[]): ParsedArgs {
  const positionals: string[] = [];
  const flags = new Map<string, string | boolean>();

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i]!;
    if (arg === '--') {
      positionals.push(...argv.slice(i + 1));
      break;
    }
    if (arg.startsWith('--')) {
      const eqIdx = arg.indexOf('=');
      if (eqIdx > 2) {
        const key = arg.slice(2, eqIdx);
        const val = arg.slice(eqIdx + 1);
        flags.set(key, val);
      } else {
        const key = arg.slice(2);
        const next = argv[i + 1];
        if (next !== undefined && !next.startsWith('-')) {
          flags.set(key, next);
          i += 1;
        } else {
          flags.set(key, true);
        }
      }
    } else if (arg.startsWith('-') && arg.length === 2) {
      const key = arg.slice(1);
      flags.set(key, true);
    } else {
      positionals.push(arg);
    }
  }

  return { positionals, flags };
}

export function hasFlag(parsed: ParsedArgs, name: string): boolean {
  return parsed.flags.has(name);
}

export function getStringFlag(parsed: ParsedArgs, name: string): string | undefined {
  const v = parsed.flags.get(name);
  return typeof v === 'string' ? v : undefined;
}

export function getPositiveNumberFlag(parsed: ParsedArgs, name: string): number | undefined {
  const raw = getStringFlag(parsed, name);
  if (raw === undefined) return undefined;
  const num = Number(raw);
  if (!Number.isFinite(num) || num <= 0) {
    throw new Error(`Invalid positive number for --${name}: '${raw}'`);
  }
  return num;
}

export function parseRadiusSeconds(raw: string | undefined, defaultSec = 30): number {
  if (!raw) return defaultSec;
  const trimmed = raw.trim().toLowerCase();
  const match = /^(\d+(?:\.\d+)?)(s|m|h)?$/.exec(trimmed);
  if (!match) {
    throw new Error(`Invalid --radius value '${raw}' (expected e.g. 30s, 5m, or 30)`);
  }
  const num = Number(match[1]);
  const unit = match[2] ?? 's';
  if (!Number.isFinite(num) || num <= 0) {
    throw new Error(`Invalid --radius value '${raw}'`);
  }
  if (unit === 'm') return num * 60;
  if (unit === 'h') return num * 3600;
  return num;
}
