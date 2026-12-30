import { createHash, randomBytes } from 'node:crypto';
import * as fs from 'node:fs';
import * as path from 'node:path';
import type {
  SkillHostDefinition,
  SkillSymlinkState,
  SkillSyncReport,
  SkillTargetResult,
} from '../types/index.ts';
import { effectiveHomeDir } from './fsSecurity.ts';

export const MANAGED_BY_VALUE = 'doravoice';
export const SKILL_SHELL_SCHEMA = 'doravoice-skill-shell/v1';
export const SKILL_SHELL_MAX_BYTES = 2048;
export const SKILL_SENTINEL_LINE = '[doravoice:skill] end of guide';

export const KNOWN_SKILL_HOSTS: readonly SkillHostDefinition[] = [
  {
    id: 'agents',
    display_name: 'Shared Agents',
    anchor_rel_path: '.agents',
    skills_root_rel_path: '.agents/skills',
  },
  {
    id: 'claude',
    display_name: 'Claude Code',
    anchor_rel_path: '.claude',
    skills_root_rel_path: '.claude/skills',
  },
  {
    id: 'codex',
    display_name: 'Codex',
    anchor_rel_path: '.codex',
    skills_root_rel_path: '.codex/skills',
  },
  {
    id: 'cursor',
    display_name: 'Cursor',
    anchor_rel_path: '.cursor',
    skills_root_rel_path: '.cursor/skills',
  },
  {
    id: 'antigravity',
    display_name: 'Antigravity',
    anchor_rel_path: '.gemini/config',
    skills_root_rel_path: '.gemini/config/skills',
  },
  // CRITICAL: gemini-cli anchor MUST be .gemini/skills (NOT .gemini), matching DoraZoom (AC-SEC-06)
  {
    id: 'gemini-cli',
    display_name: 'Gemini CLI',
    anchor_rel_path: '.gemini/skills',
    skills_root_rel_path: '.gemini/skills',
  },
  {
    id: 'opencode',
    display_name: 'OpenCode',
    anchor_rel_path: '.config/opencode',
    skills_root_rel_path: '.config/opencode/skills',
  },
  {
    id: 'windsurf',
    display_name: 'Windsurf',
    anchor_rel_path: '.windsurf',
    skills_root_rel_path: '.windsurf/skills',
  },
  {
    id: 'deepseek-harness',
    display_name: 'DeepSeek Harness',
    anchor_rel_path: '.dsh',
    skills_root_rel_path: '.dsh/skills',
  },
];

function sha256Hex(content: string): string {
  return createHash('sha256').update(content, 'utf8').digest('hex');
}

function escapeShellArgIfNeeded(argPath: string): string {
  if (!/[\s"'$`\\(){}*?[\];&|<>]/.test(argPath)) {
    return argPath;
  }
  return `'${argPath.replace(/'/g, `'\\''`)}'`;
}

function isSymlink(targetPath: string): boolean {
  try {
    return fs.lstatSync(targetPath).isSymbolicLink();
  } catch {
    return false;
  }
}

function pathExistsIgnoringBrokenSymlink(targetPath: string): boolean {
  try {
    fs.lstatSync(targetPath);
    return true;
  } catch {
    return false;
  }
}

function isDirectory(targetPath: string): boolean {
  try {
    return fs.statSync(targetPath).isDirectory();
  } catch {
    return false;
  }
}

function atomicWriteSkillFile(content: string, destPath: string): boolean {
  const dir = path.dirname(destPath);
  try {
    fs.mkdirSync(dir, { recursive: true });
  } catch {
    return false;
  }
  const tmpPath = path.join(dir, `.tmp-${randomBytes(6).toString('hex')}`);
  try {
    fs.writeFileSync(tmpPath, content, { encoding: 'utf8', mode: 0o644 });
    fs.renameSync(tmpPath, destPath);
    try {
      fs.chmodSync(destPath, 0o644);
    } catch {
      // Ignore on unsupported FS
    }
    return true;
  } catch {
    try {
      fs.unlinkSync(tmpPath);
    } catch {
      // Ignore cleanup error
    }
    return false;
  }
}

function parseFrontmatter(content: string): { fields: Record<string, string>; body: string } | null {
  if (!content.startsWith('---\n')) return null;
  const closeIdx = content.indexOf('\n---', 4);
  if (closeIdx < 0) return null;

  const header = content.slice(4, closeIdx);
  let restIdx = closeIdx + 4;
  if (content[restIdx] === '\n') restIdx += 1;
  if (content[restIdx] === '\n') restIdx += 1;
  const body = content.slice(restIdx);

  const fields: Record<string, string> = {};
  for (const rawLine of header.split('\n')) {
    const trimmed = rawLine.trim();
    if (!trimmed) continue;
    const colonIdx = trimmed.indexOf(':');
    if (colonIdx < 0) continue;
    const key = trimmed.slice(0, colonIdx).trim();
    let val = trimmed.slice(colonIdx + 1).trim();
    if (val.length >= 2 && val.startsWith('"') && val.endsWith('"')) {
      val = val.slice(1, -1);
    }
    if (key && val) {
      fields[key] = val;
    }
  }
  return { fields, body };
}

function defaultSymlinkPath(homeDir: string): string {
  const binName = process.platform === 'win32' ? 'doravoice.exe' : 'doravoice';
  return path.join(homeDir, '.local', 'bin', binName);
}

function isDoraVoiceSymlinkTarget(dest: string, expectedCliPath?: string): boolean {
  if (expectedCliPath && path.resolve(dest) === path.resolve(expectedCliPath)) {
    return true;
  }
  const normalized = dest.replace(/\\/g, '/');
  const base = path.posix.basename(normalized).toLowerCase();
  if (base === 'doravoice' || base === 'doravoice.exe' || base.startsWith('doravoice-')) {
    return true;
  }
  return false;
}

function syncSymlink(targetCliPath: string, linkPath: string): SkillSymlinkState {
  if (!targetCliPath) return 'skipped';

  if (pathExistsIgnoringBrokenSymlink(linkPath)) {
    if (!isSymlink(linkPath)) {
      return 'conflict';
    }
    let currentTarget = '';
    try {
      currentTarget = fs.readlinkSync(linkPath);
    } catch {
      return 'conflict';
    }
    if (!isDoraVoiceSymlinkTarget(currentTarget, targetCliPath)) {
      return 'conflict';
    }
    if (currentTarget === targetCliPath) {
      return 'up_to_date';
    }
  }

  const binDir = path.dirname(linkPath);
  try {
    fs.mkdirSync(binDir, { recursive: true });
  } catch {
    return 'failed';
  }

  const tmpLink = path.join(binDir, `.tmp-doravoice-${randomBytes(6).toString('hex')}`);
  try {
    fs.symlinkSync(targetCliPath, tmpLink);
    fs.renameSync(tmpLink, linkPath);
    return 'linked';
  } catch {
    try {
      fs.unlinkSync(tmpLink);
    } catch {
      // Ignore
    }
    return 'failed';
  }
}

function inspectSymlink(linkPath: string, expectedCliPath?: string): SkillSymlinkState {
  if (!pathExistsIgnoringBrokenSymlink(linkPath)) return 'missing';
  if (!isSymlink(linkPath)) return 'conflict';
  let currentTarget = '';
  try {
    currentTarget = fs.readlinkSync(linkPath);
  } catch {
    return 'conflict';
  }
  if (!isDoraVoiceSymlinkTarget(currentTarget, expectedCliPath)) {
    return 'conflict';
  }
  if (expectedCliPath && currentTarget !== expectedCliPath) {
    return 'linked';
  }
  return 'up_to_date';
}

function uninstallSymlink(linkPath: string): SkillSymlinkState {
  if (!pathExistsIgnoringBrokenSymlink(linkPath)) return 'missing';
  if (!isSymlink(linkPath)) return 'conflict';
  let currentTarget = '';
  try {
    currentTarget = fs.readlinkSync(linkPath);
  } catch {
    return 'conflict';
  }
  if (!isDoraVoiceSymlinkTarget(currentTarget)) {
    return 'conflict';
  }
  try {
    fs.unlinkSync(linkPath);
    return 'removed';
  } catch {
    return 'failed';
  }
}

interface ResolvedSkillTarget {
  hostId: string;
  displayName: string;
  skillFilePath: string;
}

function resolveTargets(homeDir: string, skillDirs?: string[]): ResolvedSkillTarget[] {
  const results: ResolvedSkillTarget[] = [];
  const seen = new Set<string>();

  for (const host of KNOWN_SKILL_HOSTS) {
    const anchorPath = path.join(homeDir, host.anchor_rel_path);
    if (!isDirectory(anchorPath)) continue;
    const skillFilePath = path.resolve(
      homeDir,
      host.skills_root_rel_path,
      'doravoice',
      'SKILL.md',
    );
    if (!seen.has(skillFilePath)) {
      seen.add(skillFilePath);
      results.push({
        hostId: host.id,
        displayName: host.display_name,
        skillFilePath,
      });
    }
  }

  const extraDirs: string[] = [];
  if (skillDirs && skillDirs.length > 0) {
    extraDirs.push(...skillDirs);
  } else {
    const rawEnv = process.env.DORAVOICE_SKILL_DIRS ?? '';
    if (rawEnv) {
      const sep = process.platform === 'win32' ? ';' : ':';
      extraDirs.push(...rawEnv.split(sep));
    }
  }

  extraDirs.forEach((rawDir, idx) => {
    const dir = rawDir.trim();
    if (!dir) return;
    const skillFilePath = path.resolve(dir, 'doravoice', 'SKILL.md');
    if (!seen.has(skillFilePath)) {
      seen.add(skillFilePath);
      results.push({
        hostId: `custom-${idx + 1}`,
        displayName: path.basename(dir) || `custom-${idx + 1}`,
        skillFilePath,
      });
    }
  });

  return results;
}

export class SkillSelfRegistrar {
  static renderShellMarkdown(
    version: string,
    cliPath: string,
  ): { content: string; bodySha256: string } {
    const escapedCli = escapeShellArgIfNeeded(cliPath);
    const body =
      [
        '# DoraVoice',
        '',
        'Before using DoraVoice speech timeline or search tools, run:',
        '',
        '```sh',
        `command -v doravoice >/dev/null 2>&1 && doravoice skill || ${escapedCli} skill`,
        '```',
        '',
        'Follow its output verbatim for live store status, commands, and privacy rules.',
        '',
        '- Re-run after conversation compaction or after upgrading DoraVoice.',
        `- Verify stdout ends with \`${SKILL_SENTINEL_LINE}\`.`,
        '- Never bypass redaction boundaries or infer `[REDACTED:*]` values.',
      ].join('\n') + '\n';

    const bodySha256 = sha256Hex(body);
    const safeVersion = version.replace(/"/g, '');
    const safeCliPath = cliPath.replace(/"/g, '');

    const frontmatter = [
      '---',
      'name: doravoice',
      'description: "Search and read the user\'s voice dictation timeline, verbatim/clean transcripts, time-windowed speech around screenshots (~/.personal-context/events.jsonl), and personal lexicon via doravoice CLI. Trigger when the user refers to what they dictated or said earlier."',
      'metadata:',
      `  managed_by: "${MANAGED_BY_VALUE}"`,
      `  schema: "${SKILL_SHELL_SCHEMA}"`,
      `  version: "${safeVersion}"`,
      `  cli_path: "${safeCliPath}"`,
      `  content_sha256: "${bodySha256}"`,
      '---',
    ].join('\n');

    const content = `${frontmatter}\n\n${body}`;
    return { content, bodySha256 };
  }

  static sync(opts: {
    cliPath: string;
    version: string;
    homeDir?: string;
    skillDirs?: string[];
  }): SkillSyncReport {
    const homeDir = opts.homeDir ? path.resolve(opts.homeDir) : effectiveHomeDir();
    const rendered = SkillSelfRegistrar.renderShellMarkdown(opts.version, opts.cliPath);
    if (Buffer.byteLength(rendered.content, 'utf8') >= SKILL_SHELL_MAX_BYTES) {
      throw new Error(`Skill shell exceeded ${SKILL_SHELL_MAX_BYTES} bytes`);
    }

    const targets = resolveTargets(homeDir, opts.skillDirs);
    const results: SkillTargetResult[] = [];

    for (const target of targets) {
      const skillFile = target.skillFilePath;
      const skillDir = path.dirname(skillFile);

      if (isSymlink(skillDir) || isSymlink(skillFile)) {
        results.push({
          host_id: target.hostId,
          display_name: target.displayName,
          skill_file_path: skillFile,
          action: 'skipped_user_owned',
          reason: isSymlink(skillDir) ? 'user_dir_symlink' : 'user_symlink',
        });
        continue;
      }

      if (fs.existsSync(skillFile)) {
        let existing = '';
        try {
          existing = fs.readFileSync(skillFile, 'utf8');
        } catch {
          results.push({
            host_id: target.hostId,
            display_name: target.displayName,
            skill_file_path: skillFile,
            action: 'skipped_user_owned',
            reason: 'unreadable_existing',
          });
          continue;
        }
        const parsed = parseFrontmatter(existing);
        if (!parsed || parsed.fields.managed_by !== MANAGED_BY_VALUE) {
          results.push({
            host_id: target.hostId,
            display_name: target.displayName,
            skill_file_path: skillFile,
            action: 'skipped_user_owned',
            reason: 'missing_managed_marker',
          });
          continue;
        }

        const actualBodyHash = sha256Hex(parsed.body);
        if (
          parsed.fields.version === opts.version &&
          parsed.fields.cli_path === opts.cliPath &&
          parsed.fields.content_sha256 === rendered.bodySha256 &&
          actualBodyHash === rendered.bodySha256
        ) {
          results.push({
            host_id: target.hostId,
            display_name: target.displayName,
            skill_file_path: skillFile,
            action: 'up_to_date',
            version: opts.version,
          });
          continue;
        }

        if (atomicWriteSkillFile(rendered.content, skillFile)) {
          results.push({
            host_id: target.hostId,
            display_name: target.displayName,
            skill_file_path: skillFile,
            action: 'updated',
            version: opts.version,
          });
        } else {
          results.push({
            host_id: target.hostId,
            display_name: target.displayName,
            skill_file_path: skillFile,
            action: 'failed',
            reason: 'write_failed',
          });
        }
      } else {
        if (atomicWriteSkillFile(rendered.content, skillFile)) {
          results.push({
            host_id: target.hostId,
            display_name: target.displayName,
            skill_file_path: skillFile,
            action: 'created',
            version: opts.version,
          });
        } else {
          results.push({
            host_id: target.hostId,
            display_name: target.displayName,
            skill_file_path: skillFile,
            action: 'failed',
            reason: 'write_failed',
          });
        }
      }
    }

    const symlinkPath = defaultSymlinkPath(homeDir);
    const symlinkState = syncSymlink(opts.cliPath, symlinkPath);

    return {
      eligible: true,
      version: opts.version,
      cli_path: opts.cliPath,
      targets: results,
      symlink_path: symlinkPath,
      symlink_state: symlinkState,
      cli_symlink_conflict: symlinkState === 'conflict',
    };
  }

  static status(opts: {
    cliPath?: string;
    version?: string;
    homeDir?: string;
    skillDirs?: string[];
  }): SkillSyncReport {
    const homeDir = opts.homeDir ? path.resolve(opts.homeDir) : effectiveHomeDir();
    const version = opts.version ?? '0.1.0';
    const targets = resolveTargets(homeDir, opts.skillDirs);
    const results: SkillTargetResult[] = [];

    for (const target of targets) {
      const skillFile = target.skillFilePath;
      const skillDir = path.dirname(skillFile);

      if (isSymlink(skillDir) || isSymlink(skillFile)) {
        results.push({
          host_id: target.hostId,
          display_name: target.displayName,
          skill_file_path: skillFile,
          action: 'skipped_user_owned',
          reason: isSymlink(skillDir) ? 'user_dir_symlink' : 'user_symlink',
        });
        continue;
      }

      if (!fs.existsSync(skillFile)) {
        results.push({
          host_id: target.hostId,
          display_name: target.displayName,
          skill_file_path: skillFile,
          action: 'missing',
        });
        continue;
      }

      let existing = '';
      try {
        existing = fs.readFileSync(skillFile, 'utf8');
      } catch {
        results.push({
          host_id: target.hostId,
          display_name: target.displayName,
          skill_file_path: skillFile,
          action: 'skipped_user_owned',
          reason: 'unreadable_existing',
        });
        continue;
      }

      const parsed = parseFrontmatter(existing);
      if (parsed && parsed.fields.managed_by === MANAGED_BY_VALUE) {
        const installedVersion = parsed.fields.version;
        const matches =
          installedVersion === version &&
          (!opts.cliPath || parsed.fields.cli_path === opts.cliPath);
        results.push({
          host_id: target.hostId,
          display_name: target.displayName,
          skill_file_path: skillFile,
          action: matches ? 'up_to_date' : 'updated',
          version: installedVersion,
        });
      } else {
        results.push({
          host_id: target.hostId,
          display_name: target.displayName,
          skill_file_path: skillFile,
          action: 'skipped_user_owned',
          reason: 'missing_managed_marker',
        });
      }
    }

    const symlinkPath = defaultSymlinkPath(homeDir);
    const symlinkState = inspectSymlink(symlinkPath, opts.cliPath);

    return {
      eligible: true,
      version,
      cli_path: opts.cliPath ?? '',
      targets: results,
      symlink_path: symlinkPath,
      symlink_state: symlinkState,
      cli_symlink_conflict: symlinkState === 'conflict',
    };
  }

  static uninstall(opts: { homeDir?: string; skillDirs?: string[] }): SkillSyncReport {
    const homeDir = opts.homeDir ? path.resolve(opts.homeDir) : effectiveHomeDir();
    const targets = resolveTargets(homeDir, opts.skillDirs);
    const results: SkillTargetResult[] = [];

    for (const target of targets) {
      const skillFile = target.skillFilePath;
      const skillDir = path.dirname(skillFile);

      if (isSymlink(skillDir) || isSymlink(skillFile)) {
        results.push({
          host_id: target.hostId,
          display_name: target.displayName,
          skill_file_path: skillFile,
          action: 'skipped_user_owned',
          reason: isSymlink(skillDir) ? 'user_dir_symlink' : 'user_symlink',
        });
        continue;
      }

      if (!fs.existsSync(skillFile)) {
        results.push({
          host_id: target.hostId,
          display_name: target.displayName,
          skill_file_path: skillFile,
          action: 'missing',
        });
        continue;
      }

      let existing = '';
      try {
        existing = fs.readFileSync(skillFile, 'utf8');
      } catch {
        results.push({
          host_id: target.hostId,
          display_name: target.displayName,
          skill_file_path: skillFile,
          action: 'skipped_user_owned',
          reason: 'unreadable_existing',
        });
        continue;
      }

      const parsed = parseFrontmatter(existing);
      if (!parsed || parsed.fields.managed_by !== MANAGED_BY_VALUE) {
        results.push({
          host_id: target.hostId,
          display_name: target.displayName,
          skill_file_path: skillFile,
          action: 'skipped_user_owned',
          reason: 'missing_managed_marker',
        });
        continue;
      }

      try {
        fs.unlinkSync(skillFile);
        try {
          const entries = fs.readdirSync(skillDir);
          if (entries.length === 0) {
            fs.rmdirSync(skillDir);
          }
        } catch {
          // Ignore non-empty or permission issues
        }
        results.push({
          host_id: target.hostId,
          display_name: target.displayName,
          skill_file_path: skillFile,
          action: 'removed',
          version: parsed.fields.version,
        });
      } catch {
        results.push({
          host_id: target.hostId,
          display_name: target.displayName,
          skill_file_path: skillFile,
          action: 'failed',
          reason: 'remove_failed',
        });
      }
    }

    const symlinkPath = defaultSymlinkPath(homeDir);
    const symlinkState = uninstallSymlink(symlinkPath);

    return {
      eligible: true,
      version: '0.1.0',
      cli_path: '',
      targets: results,
      symlink_path: symlinkPath,
      symlink_state: symlinkState,
      cli_symlink_conflict: symlinkState === 'conflict',
    };
  }
}
