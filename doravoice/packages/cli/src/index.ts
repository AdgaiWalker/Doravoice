#!/usr/bin/env bun
import * as fs from 'node:fs';
import * as path from 'node:path';
import type {
  DoraVoiceUtterance,
  ExportOptions,
  GitHubConfig,
  UtteranceDeviceKind,
} from '@doravoice/core/types';
import {
  getPositiveNumberFlag,
  getStringFlag,
  hasFlag,
  parseArgv,
  parseRadiusSeconds,
} from './args.ts';

export const DORAVOICE_CLI_VERSION = '0.1.0';
const SKILL_SENTINEL = '[doravoice:skill] end of guide';

function printHelp(): void {
  const text = `DoraVoice CLI ${DORAVOICE_CLI_VERSION}

Usage:
  doravoice skill
  doravoice latest [--count N] [--verbatim] [--json]
  doravoice window [--around <ISO> --radius <Ns|N>] [--from <ISO> --to <ISO>] [--limit N] [--verbatim] [--json]
  doravoice search <query> [--since 24h|7d|30d|all] [--device <kind>] [--app <id>] [--limit N] [--verbatim] [--json]
  doravoice timeline [--minutes N] [--with-visual] [--query <text>] [--json]
  doravoice stats [--json]
  doravoice lexicon [--top N] [--json]
  doravoice export --format md|jsonl|csv [--since 7d] [--from <ISO>] [--to <ISO>] [--device <kind>] [--app <id>] [--query <q>] [--out <path>] [--json]
  doravoice sync [--now] [--json]
  doravoice reprocess [--id <id> | --since <window> | --all] [--asr sensevoice|online|auto] [--dry-run] [--json]
  doravoice config path|show|get <key>|set <key> <value> [--json]
  doravoice service install|uninstall|status [--dry-run] [--port <N>] [--host <addr>] [--skip-launchctl] [--json]
  doravoice skills sync|status|uninstall [--json]
  doravoice doctor [--rebuild-index] [--json]
  doravoice --version
  doravoice --help
`;
  process.stdout.write(text);
}

function resolveSelfCliPath(): string {
  const execPath = process.execPath || process.argv[1] || 'doravoice';
  try {
    return fs.realpathSync(execPath);
  } catch {
    return path.resolve(execPath);
  }
}

function octalMode(targetPath: string): string {
  try {
    const st = fs.statSync(targetPath);
    return (st.mode & 0o777).toString(8);
  } catch {
    return 'missing';
  }
}

function writeJson(value: unknown): void {
  process.stdout.write(`${JSON.stringify(value, null, 2)}\n`);
}

function formatUtterancesMarkdown(
  title: string,
  utterances: DoraVoiceUtterance[],
  includeVerbatim: boolean,
): string {
  if (utterances.length === 0) {
    return `${title}\n\n_No matching utterances found._\n`;
  }
  const lines: string[] = [`# ${title} (${utterances.length})`, ''];
  for (const u of utterances) {
    const sceneLabel =
      u.scene.state === 'remote_mobile'
        ? 'remote_mobile'
        : [u.scene.app_name || u.scene.app_id, u.scene.window_title].filter(Boolean).join(' — ');
    lines.push(
      `## [${u.t_start} -> ${u.t_end}] (${u.id}) · ${u.device.kind}${sceneLabel ? ` · ${sceneLabel}` : ''}`,
    );
    lines.push(u.clean_text);
    if (includeVerbatim) {
      lines.push(`- **Verbatim**: ${u.verbatim_raw}`);
    }
    lines.push(
      `- **Counts**: ${u.counts.clean_chars} clean / ${u.counts.verbatim_chars} verbatim · **Audio**: ${u.audio.tier}`,
    );
    lines.push('');
  }
  return lines.join('\n');
}

function loadGitHubConfigFromDisk(
  homeDir: string,
  diskCfg?: {
    github: {
      enabled: boolean;
      owner: string;
      repo: string;
      branch: string;
      retention_days: number;
      api_base_url?: string;
    };
  },
): GitHubConfig {
  let gh = diskCfg?.github;
  if (!gh) {
    const configPath = path.join(homeDir, 'config.json');
    let parsed: Record<string, unknown> = {};
    if (fs.existsSync(configPath)) {
      try {
        const raw = JSON.parse(fs.readFileSync(configPath, 'utf8'));
        if (raw && typeof raw === 'object') {
          parsed = raw as Record<string, unknown>;
        }
      } catch {
        // Ignore malformed config
      }
    }
    const rawGh =
      parsed.github && typeof parsed.github === 'object'
        ? (parsed.github as Record<string, unknown>)
        : {};
    const retentionRaw =
      typeof rawGh.retention_days === 'number' && Number.isFinite(rawGh.retention_days)
        ? rawGh.retention_days
        : 7;
    gh = {
      enabled: typeof rawGh.enabled === 'boolean' ? rawGh.enabled : false,
      owner: typeof rawGh.owner === 'string' ? rawGh.owner.trim() : '',
      repo: typeof rawGh.repo === 'string' ? rawGh.repo.trim() : '',
      branch:
        typeof rawGh.branch === 'string' && rawGh.branch.trim() ? rawGh.branch.trim() : 'main',
      retention_days: Math.min(30, Math.max(3, Math.floor(retentionRaw))),
      ...(typeof rawGh.api_base_url === 'string' && rawGh.api_base_url.trim()
        ? { api_base_url: rawGh.api_base_url.trim() }
        : {}),
    };
  }

  const envOwner = process.env.DORAVOICE_GITHUB_OWNER?.trim() || '';
  const envRepo = process.env.DORAVOICE_GITHUB_REPO?.trim() || '';
  const owner = envOwner || gh.owner;
  const repo = envRepo || gh.repo;
  const branch = process.env.DORAVOICE_GITHUB_BRANCH?.trim() || gh.branch || 'main';
  const retention_days = Math.min(30, Math.max(3, Math.floor(gh.retention_days || 7)));
  const api_base_url =
    process.env.DORAVOICE_GITHUB_API_URL?.trim() || gh.api_base_url || undefined;

  const envConfigured = Boolean(envOwner && envRepo);
  const enabled = Boolean((envConfigured || gh.enabled) && owner && repo);

  return {
    enabled,
    owner,
    repo,
    branch,
    retention_days,
    ...(api_base_url ? { api_base_url } : {}),
  };
}

async function handleSkill(rest: string[]): Promise<number> {
  if (rest.length > 0) {
    process.stderr.write(
      "error: 'doravoice skill' takes no subtopics; run 'doravoice skill' for the live guide\n",
    );
    return 2;
  }

  const { LocalStorageEngine } = await import('@doravoice/core/storage');
  const { loadDoraVoiceConfig, resolveDoraVoiceHome, resolvePersonalContextDir } = await import(
    '@doravoice/core/privacy'
  );

  const homeDir = resolveDoraVoiceHome();
  const contextDir = resolvePersonalContextDir();
  const storage = new LocalStorageEngine({ homeDir });
  let statsSummary = 'unavailable';
  let latestMeta = 'empty';
  try {
    const stats = storage.getStats();
    statsSummary = `today=${stats.today.utterances} (${stats.today.clean_chars} chars), lifetime=${stats.lifetime.utterances} (${stats.lifetime.clean_chars} chars)`;
    const latest = storage.getLatest(1)[0];
    if (latest) {
      latestMeta = `id=${latest.id}, at=${latest.t_start}..${latest.t_end}, device=${latest.device.kind}, chars=${latest.counts.clean_chars}`;
    }
  } finally {
    storage.close();
  }

  const diskCfg = loadDoraVoiceConfig(homeDir);
  const ghCfg = loadGitHubConfigFromDisk(homeDir, diskCfg);
  const ghStatus = ghCfg.enabled ? `${ghCfg.owner}/${ghCfg.repo} (${ghCfg.branch})` : 'unconfigured';

  const body = [
    '# DoraVoice Agent Guide',
    '',
    '## Live Status',
    `- Version: \`${DORAVOICE_CLI_VERSION}\``,
    `- CLI: \`${resolveSelfCliPath()}\``,
    `- Home: \`${homeDir}\` · Context: \`${contextDir}\``,
    `- Latest utterance: ${latestMeta}`,
    `- Ledger: ${statsSummary}`,
    `- Config: asr=${diskCfg.asr.mode}, refine=${diskCfg.llm.refine_mode}, bitrate=${diskCfg.audio.opus_bitrate}`,
    `- GitHub Vault: ${ghStatus}`,
    '',
    '## Commands',
    '- `doravoice latest [--count N] [--verbatim] [--json]` — Recent auto-redacted voice utterances.',
    '- `doravoice window [--around <ISO> --radius 30s] [--from <ISO> --to <ISO>] [--verbatim] [--json]` — Speech in a physical UTC time window (aligns with DoraZoom screenshots).',
    '- `doravoice search <query> [--since 24h|7d|30d|all] [--device <kind>] [--app <id>] [--limit N] [--verbatim] [--json]` — FTS5 trigram search over redacted transcripts.',
    '- `doravoice timeline [--minutes 60] [--with-visual] [--json]` — 5-minute episodes and ±15s cross-modal alignment with `~/.personal-context/events.jsonl`.',
    '- `doravoice stats [--json]` / `doravoice lexicon [--top 50] [--json]` — Word-count ledger & learned vocabulary.',
    '- `doravoice export --format md|jsonl|csv [--since 7d] [--out <path>]` — Export timestamped timeline.',
    '- `doravoice config path|show|get|set` / `doravoice service install|uninstall|status` — Persistent settings & macOS LaunchAgent.',
    '- `doravoice sync [--now] [--json]` / `doravoice skills status|sync|uninstall` / `doravoice doctor [--rebuild-index] [--json]`',
    '',
    '## Privacy Boundaries',
    '- Credentials & PII are redacted as `[REDACTED:*]` before FTS indexing, timeline storage, and CLI output (Zero-Oracle search).',
    '- Password managers and secure inputs are never recorded or stored.',
    '- Every `latest`, `window`, `search`, and `timeline` read appends an audit entry to `~/.personal-context/audit.jsonl` (`0600`).',
    '',
    SKILL_SENTINEL,
    '',
  ].join('\n');

  process.stdout.write(body);
  return 0;
}

async function handleLatest(rest: string[]): Promise<number> {
  const parsed = parseArgv(rest);
  const asJson = hasFlag(parsed, 'json');
  const verbatim = hasFlag(parsed, 'verbatim');
  const count = Math.floor(getPositiveNumberFlag(parsed, 'count') ?? 1);

  const { LocalStorageEngine } = await import('@doravoice/core/storage');
  const { PersonalContextWriter } = await import('@doravoice/core/privacy');
  const { redactUtterance } = await import('./redactUtterance.ts');

  const storage = new LocalStorageEngine();
  try {
    const rawItems = storage.getLatest(count);
    const redacted = rawItems.map(redactUtterance);

    PersonalContextWriter.appendAudit({
      ts: new Date().toISOString(),
      reader: 'doravoice',
      client: 'cli',
      tool: 'cli.latest',
      returned_count: redacted.length,
    });

    if (asJson) {
      writeJson({ count: redacted.length, utterances: redacted });
    } else {
      process.stdout.write(formatUtterancesMarkdown('Latest DoraVoice Utterances', redacted, verbatim));
    }
    return 0;
  } finally {
    storage.close();
  }
}

async function handleWindow(rest: string[]): Promise<number> {
  const parsed = parseArgv(rest);
  const asJson = hasFlag(parsed, 'json');
  const verbatim = hasFlag(parsed, 'verbatim');
  const around = getStringFlag(parsed, 'around');
  const radius = parseRadiusSeconds(getStringFlag(parsed, 'radius'), 30);
  const from = getStringFlag(parsed, 'from');
  const to = getStringFlag(parsed, 'to');
  const limit = getPositiveNumberFlag(parsed, 'limit');

  const { LocalStorageEngine } = await import('@doravoice/core/storage');
  const { PersonalContextWriter } = await import('@doravoice/core/privacy');
  const { redactUtterance } = await import('./redactUtterance.ts');

  const storage = new LocalStorageEngine();
  try {
    const rawItems = storage.window({
      ...(around ? { around, radius_seconds: radius } : {}),
      ...(from ? { from } : {}),
      ...(to ? { to } : {}),
      ...(limit ? { limit: Math.floor(limit) } : {}),
    });
    const redacted = rawItems.map(redactUtterance);

    PersonalContextWriter.appendAudit({
      ts: new Date().toISOString(),
      reader: 'doravoice',
      client: 'cli',
      tool: 'cli.window',
      returned_count: redacted.length,
    });

    if (asJson) {
      writeJson({ count: redacted.length, utterances: redacted });
    } else {
      process.stdout.write(formatUtterancesMarkdown('DoraVoice Time Window', redacted, verbatim));
    }
    return 0;
  } finally {
    storage.close();
  }
}

async function handleSearch(rest: string[]): Promise<number> {
  const parsed = parseArgv(rest);
  const asJson = hasFlag(parsed, 'json');
  const verbatim = hasFlag(parsed, 'verbatim');
  const query = getStringFlag(parsed, 'query') ?? parsed.positionals.join(' ').trim();
  if (!query) {
    process.stderr.write("error: 'doravoice search' requires a <query> argument\n");
    return 2;
  }
  const since = getStringFlag(parsed, 'since');
  const device = getStringFlag(parsed, 'device') as UtteranceDeviceKind | undefined;
  const appId = getStringFlag(parsed, 'app');
  const limit = Math.floor(getPositiveNumberFlag(parsed, 'limit') ?? 20);

  const { LocalStorageEngine } = await import('@doravoice/core/storage');
  const { PersonalContextWriter, SecretTextRedactor } = await import('@doravoice/core/privacy');
  const { redactUtterance } = await import('./redactUtterance.ts');

  const queryRedacted = SecretTextRedactor.redactText(query);
  const needleLower = query.trim().toLowerCase();

  const storage = new LocalStorageEngine();
  try {
    let results: DoraVoiceUtterance[] = [];
    // Zero-Oracle: never leak or match on secret literals
    if (queryRedacted.count === 0) {
      const rawMatches = storage.search({
        query,
        ...(since ? { since } : {}),
        ...(device ? { device } : {}),
        ...(appId ? { app_id: appId } : {}),
        limit,
      });
      results = rawMatches
        .map(redactUtterance)
        .filter((u) => {
          const hay = [
            u.clean_text,
            u.verbatim_raw,
            u.scene.app_name,
            u.scene.window_title,
          ]
            .join('\n')
            .toLowerCase();
          return hay.includes(needleLower);
        });
    }

    PersonalContextWriter.appendAudit({
      ts: new Date().toISOString(),
      reader: 'doravoice',
      client: 'cli',
      tool: 'cli.search',
      query: queryRedacted.redacted,
      ...(appId ? { app_id: appId } : {}),
      returned_count: results.length,
    });

    if (asJson) {
      writeJson({ query: queryRedacted.redacted, count: results.length, utterances: results });
    } else {
      process.stdout.write(
        formatUtterancesMarkdown(`Search Results for "${queryRedacted.redacted}"`, results, verbatim),
      );
    }
    return 0;
  } finally {
    storage.close();
  }
}

async function handleTimeline(rest: string[]): Promise<number> {
  const parsed = parseArgv(rest);
  const asJson = hasFlag(parsed, 'json');
  const minutes = getPositiveNumberFlag(parsed, 'minutes') ?? 60;
  const withVisual = hasFlag(parsed, 'with-visual');
  const query = getStringFlag(parsed, 'query');

  const { PersonalContextWriter } = await import('@doravoice/core/privacy');
  const result = PersonalContextWriter.readTimeline({
    minutes,
    withVisual: withVisual ? true : undefined,
    ...(query ? { query } : {}),
  }) as {
    events: Array<{
      id: string;
      t_start: string;
      t_end: string;
      modality: string;
      intent: string;
      scene: { app_id: string; app_name: string; window_title?: string };
      focus: { emphasized_text: string[]; typed_notes: string[]; surrounding_text: string };
    }>;
    episodes: Array<{
      index: number;
      start_iso: string;
      end_iso: string;
      app_flow: string[];
      events: Array<{
        id: string;
        t_start: string;
        t_end: string;
        modality: string;
        intent: string;
        scene: { app_id: string; app_name: string; window_title?: string };
        focus: { emphasized_text: string[]; typed_notes: string[]; surrounding_text: string };
      }>;
    }>;
    alignments_by_event_id: Record<string, Array<{ event_id: string; modality: string; snippet: string }>>;
    bad_lines: number;
    episode_gap_minutes: number;
    align_window_seconds: number;
  };

  if (asJson) {
    writeJson(result);
    return 0;
  }

  if (result.events.length === 0) {
    process.stdout.write(`No personal context timeline events found (window: last ${minutes}m).\n`);
    return 0;
  }

  const lines: string[] = [
    `# Personal Interaction Timeline (${result.events.length} events, last ${minutes}m)`,
    `- **Episodes**: ${result.episodes.length} (gap <= ${result.episode_gap_minutes}m)`,
    '',
  ];
  for (const ep of result.episodes) {
    lines.push(
      `### Episode ${ep.index} (${ep.start_iso} -> ${ep.end_iso} · ${ep.events.length} events · ${ep.app_flow.join(' -> ')})`,
    );
    lines.push('');
    for (const evt of ep.events) {
      const appLabel = evt.scene.app_name || evt.scene.app_id || 'Unknown';
      const titlePart = evt.scene.window_title ? ` — ${evt.scene.window_title}` : '';
      lines.push(
        `## [${evt.t_start} -> ${evt.t_end}] ${appLabel}${titlePart} · ${evt.modality} · ${evt.intent}`,
      );
      if (evt.focus.emphasized_text.length > 0) {
        lines.push(`- **Emphasized Focus**: ${evt.focus.emphasized_text.join(' | ')}`);
      }
      if (evt.focus.typed_notes.length > 0) {
        lines.push(`- **Notes**: ${evt.focus.typed_notes.join(' | ')}`);
      }
      if (evt.focus.surrounding_text) {
        lines.push(`- **Context**: ${evt.focus.surrounding_text}`);
      }
      const aligned = result.alignments_by_event_id[evt.id] ?? [];
      for (const m of aligned.slice(0, 3)) {
        lines.push(`- **Aligned ${m.modality} (±${result.align_window_seconds}s)**: ${m.snippet}`);
      }
      lines.push('');
    }
  }
  process.stdout.write(lines.join('\n'));
  return 0;
}

async function handleStats(rest: string[]): Promise<number> {
  const parsed = parseArgv(rest);
  const asJson = hasFlag(parsed, 'json');

  const { LocalStorageEngine } = await import('@doravoice/core/storage');
  const storage = new LocalStorageEngine();
  try {
    const stats = storage.getStats();
    if (asJson) {
      writeJson(stats);
    } else {
      const lines = [
        `DoraVoice Stats (${stats.updated_at})`,
        `  Today (${stats.today.date_utc}): ${stats.today.utterances} utterances, ${stats.today.clean_chars} clean chars (${stats.today.verbatim_chars} verbatim), ${Math.round(stats.today.duration_ms / 1000)}s`,
        `  Lifetime: ${stats.lifetime.utterances} utterances, ${stats.lifetime.clean_chars} clean chars (${stats.lifetime.verbatim_chars} verbatim), ${Math.round(stats.lifetime.duration_ms / 1000)}s`,
        stats.last_utterance
          ? `  Last: ${stats.last_utterance.id} (${stats.last_utterance.clean_chars} clean chars at ${stats.last_utterance.t_end})`
          : '  Last: (none)',
      ];
      process.stdout.write(`${lines.join('\n')}\n`);
    }
    return 0;
  } finally {
    storage.close();
  }
}

async function handleLexicon(rest: string[]): Promise<number> {
  const parsed = parseArgv(rest);
  const asJson = hasFlag(parsed, 'json');
  const top = Math.floor(getPositiveNumberFlag(parsed, 'top') ?? 50);

  const { LocalStorageEngine } = await import('@doravoice/core/storage');
  const storage = new LocalStorageEngine();
  try {
    const lex = storage.getLexicon();
    const sorted = Object.values(lex.entries)
      .sort((a, b) => (b.freq !== a.freq ? b.freq - a.freq : a.term.localeCompare(b.term)))
      .slice(0, top);

    if (asJson) {
      writeJson({ schema: lex.schema, updated_at: lex.updated_at, total: Object.keys(lex.entries).length, entries: sorted });
    } else {
      const lines = [`DoraVoice Lexicon (${sorted.length} / ${Object.keys(lex.entries).length} terms)`];
      for (const entry of sorted) {
        const homophones = entry.homophones.length > 0 ? ` [${entry.homophones.join(', ')}]` : '';
        lines.push(`  - ${entry.term} (freq=${entry.freq}, sources=${entry.sources.join(',')})${homophones}`);
      }
      process.stdout.write(`${lines.join('\n')}\n`);
    }
    return 0;
  } finally {
    storage.close();
  }
}

async function handleExport(rest: string[]): Promise<number> {
  const parsed = parseArgv(rest);
  const asJson = hasFlag(parsed, 'json');
  const formatRaw = getStringFlag(parsed, 'format') ?? 'md';
  if (formatRaw !== 'md' && formatRaw !== 'jsonl' && formatRaw !== 'csv') {
    process.stderr.write(`error: unsupported --format '${formatRaw}' (expected md|jsonl|csv)\n`);
    return 2;
  }
  const since = getStringFlag(parsed, 'since');
  const from = getStringFlag(parsed, 'from');
  const to = getStringFlag(parsed, 'to');
  const device = getStringFlag(parsed, 'device') as UtteranceDeviceKind | undefined;
  const appId = getStringFlag(parsed, 'app');
  const query = getStringFlag(parsed, 'query');
  const outPath = getStringFlag(parsed, 'out');

  const opts: ExportOptions = {
    format: formatRaw,
    ...(since ? { since } : {}),
    ...(from ? { from } : {}),
    ...(to ? { to } : {}),
    ...(device ? { device } : {}),
    ...(appId ? { app_id: appId } : {}),
    ...(query ? { query } : {}),
    ...(outPath ? { out_path: outPath } : {}),
  };

  const { LocalStorageEngine } = await import('@doravoice/core/storage');
  const storage = new LocalStorageEngine();
  try {
    const content = storage.exportUtterances(opts);
    if (outPath) {
      const resolvedOut = path.resolve(outPath);
      fs.mkdirSync(path.dirname(resolvedOut), { recursive: true });
      fs.writeFileSync(resolvedOut, content, 'utf8');
      if (asJson) {
        writeJson({
          ok: true,
          format: formatRaw,
          out_path: resolvedOut,
          bytes: Buffer.byteLength(content, 'utf8'),
        });
      } else {
        process.stdout.write(`Exported ${formatRaw} to ${resolvedOut} (${Buffer.byteLength(content, 'utf8')} bytes)\n`);
      }
    } else if (asJson && formatRaw !== 'jsonl') {
      writeJson({ ok: true, format: formatRaw, content });
    } else {
      process.stdout.write(content.endsWith('\n') || content === '' ? content : `${content}\n`);
    }
    return 0;
  } finally {
    storage.close();
  }
}

async function handleSync(rest: string[]): Promise<number> {
  const parsed = parseArgv(rest);
  const asJson = hasFlag(parsed, 'json');

  const { KeychainCredentialStore, loadDoraVoiceConfig, resolveDoraVoiceHome } = await import(
    '@doravoice/core/privacy'
  );
  const homeDir = resolveDoraVoiceHome();
  const diskCfg = loadDoraVoiceConfig(homeDir);
  const config = loadGitHubConfigFromDisk(homeDir, diskCfg);
  const credStore = new KeychainCredentialStore();
  const token = await credStore.getSecret('github_pat');

  if (!config.enabled || !token) {
    if (asJson) {
      writeJson({ skipped: true, reason: 'github_not_configured' });
    } else {
      process.stdout.write('GitHub cold vault is not configured (skipped).\n');
    }
    return 0;
  }

  // Delegate heavy GitHub/Octokit execution to a separate Bun script so the compiled
  // doravoice CLI binary stays tiny with <35ms cold start (AC-ENV-04).
  const { spawnSync } = await import('node:child_process');
  const execDir = path.dirname(resolveSelfCliPath());
  const candidates = [
    path.resolve(import.meta.dir ?? process.cwd(), 'syncRunner.ts'),
    path.resolve(execDir, '../packages/cli/src/syncRunner.ts'),
    path.resolve(process.cwd(), 'packages/cli/src/syncRunner.ts'),
    path.resolve(homeDir, 'runtime/packages/cli/src/syncRunner.ts'),
  ];
  const runnerPath = candidates.find((p) => fs.existsSync(p));
  if (!runnerPath) {
    process.stderr.write(
      'error: syncRunner.ts not found (run from doravoice repo or keep dist/ next to packages/)\n',
    );
    return 1;
  }

  const repoCwd = path.resolve(path.dirname(runnerPath), '../../..');
  const payload = JSON.stringify({ homeDir, config });
  const res = spawnSync('bun', ['run', runnerPath, payload], {
    cwd: repoCwd,
    encoding: 'utf8',
    maxBuffer: 16 * 1024 * 1024,
  });
  if (res.status !== 0) {
    if (res.stderr) process.stderr.write(res.stderr);
    return res.status ?? 1;
  }

  const data = JSON.parse(res.stdout) as {
    skipped: false;
    sync: {
      uploaded_utterances: number;
      uploaded_audio_assets: number;
    };
    eviction: {
      evicted_count: number;
    };
  };

  if (asJson) {
    writeJson(data);
  } else {
    process.stdout.write(
      `Sync complete: ${data.sync.uploaded_utterances} utterances, ${data.sync.uploaded_audio_assets} audio assets, ${data.eviction.evicted_count} evicted.\n`,
    );
  }
  return 0;
}

async function handleReprocess(rest: string[]): Promise<number> {
  const parsed = parseArgv(rest);
  const asJson = hasFlag(parsed, 'json');
  const dryRun = hasFlag(parsed, 'dry-run');
  const targetId = getStringFlag(parsed, 'id')?.trim();
  const since = getStringFlag(parsed, 'since')?.trim();
  const allFlag = hasFlag(parsed, 'all');
  const asrFlag = (getStringFlag(parsed, 'asr')?.trim().toLowerCase() ?? 'sensevoice') as
    | 'sensevoice'
    | 'online'
    | 'auto';

  if (!targetId && !since && !allFlag) {
    process.stderr.write(
      'error: reprocess requires one of --id <id>, --since <window>, or --all\n',
    );
    return 2;
  }
  if (asrFlag !== 'sensevoice' && asrFlag !== 'online' && asrFlag !== 'auto') {
    process.stderr.write(
      `error: invalid --asr mode '${asrFlag}' (expected sensevoice|online|auto)\n`,
    );
    return 2;
  }

  // Delegate heavy ASR/refine execution to a separate Bun script so the compiled
  // doravoice CLI binary stays tiny with <35ms cold start (AC-ENV-04).
  const { spawnSync } = await import('node:child_process');
  const execDir = path.dirname(resolveSelfCliPath());
  const candidates = [
    path.resolve(import.meta.dir ?? process.cwd(), 'reprocessRunner.ts'),
    path.resolve(execDir, '../packages/cli/src/reprocessRunner.ts'),
    path.resolve(process.cwd(), 'packages/cli/src/reprocessRunner.ts'),
  ];
  const runnerPath = candidates.find((p) => fs.existsSync(p));
  if (!runnerPath) {
    process.stderr.write('error: reprocessRunner.ts not found (run from doravoice repo or keep dist/ next to packages/)\n');
    return 1;
  }

  const repoCwd = path.resolve(path.dirname(runnerPath), '../../..');
  const payload = JSON.stringify({
    targetId,
    since,
    all: allFlag,
    asrMode: asrFlag,
    dryRun,
  });
  const res = spawnSync('bun', ['run', runnerPath, payload], {
    cwd: repoCwd,
    encoding: 'utf8',
    maxBuffer: 16 * 1024 * 1024,
  });
  if (res.status !== 0) {
    if (res.stderr) process.stderr.write(res.stderr);
    return res.status ?? 1;
  }

  const data = JSON.parse(res.stdout) as {
    dry_run: boolean;
    asr_model: string;
    count: number;
    results: Array<{
      id: string;
      before_clean: string;
      after_clean: string;
      revision: number;
      skipped_reason?: string;
    }>;
  };

  if (asJson) {
    writeJson(data);
  } else {
    process.stdout.write(
      `Reprocess (${data.dry_run ? 'dry-run' : 'applied'}, model=${data.asr_model}): ${data.count} utterance(s)\n`,
    );
    for (const r of data.results) {
      if (r.skipped_reason) {
        process.stdout.write(`  [${r.id}] SKIP (${r.skipped_reason})\n`);
      } else {
        process.stdout.write(
          `  [${r.id}] rev=${r.revision}\n    before: ${r.before_clean}\n    after : ${r.after_clean}\n`,
        );
      }
    }
  }
  return 0;
}

async function handleConfig(rest: string[]): Promise<number> {
  const parsed = parseArgv(rest);
  const asJson = hasFlag(parsed, 'json');
  const sub = parsed.positionals[0];

  const {
    ConfigValidationError,
    getConfigValueByPath,
    loadDoraVoiceConfig,
    resolveConfigFilePath,
    resolveDoraVoiceHome,
    saveDoraVoiceConfig,
    setConfigValueByPath,
  } = await import('@doravoice/core/privacy');

  const homeDir = resolveDoraVoiceHome();
  const configPath = resolveConfigFilePath(homeDir);

  if (!sub || (sub !== 'path' && sub !== 'show' && sub !== 'get' && sub !== 'set')) {
    process.stderr.write(
      `error: invalid config subcommand '${sub ?? ''}' (expected path|show|get|set)\n`,
    );
    return 2;
  }

  if (sub === 'path') {
    if (asJson) {
      writeJson({ path: configPath, exists: fs.existsSync(configPath) });
    } else {
      process.stdout.write(`${configPath}\n`);
    }
    return 0;
  }

  const cfg = loadDoraVoiceConfig(homeDir);

  if (sub === 'show') {
    if (asJson) {
      writeJson({ path: configPath, exists: fs.existsSync(configPath), config: cfg });
    } else {
      process.stdout.write(`${JSON.stringify(cfg, null, 2)}\n`);
    }
    return 0;
  }

  if (sub === 'get') {
    const key = parsed.positionals[1];
    if (!key) {
      process.stderr.write("error: 'doravoice config get' requires <key>\n");
      return 2;
    }
    try {
      const value = getConfigValueByPath(cfg, key);
      if (asJson) {
        writeJson({ key, value: value ?? null });
      } else {
        process.stdout.write(`${value === undefined ? '(unset)' : String(value)}\n`);
      }
      return 0;
    } catch (err: unknown) {
      if (err instanceof ConfigValidationError) {
        process.stderr.write(`error: ${err.message}\n`);
        return 2;
      }
      throw err;
    }
  }

  // sub === 'set'
  const key = parsed.positionals[1];
  if (!key || parsed.positionals.length < 3) {
    process.stderr.write("error: 'doravoice config set' requires <key> <value>\n");
    return 2;
  }
  const rawVal = parsed.positionals[2];
  try {
    const updated = setConfigValueByPath(cfg, key, rawVal);
    const saved = saveDoraVoiceConfig(updated, homeDir);
    const storedValue = getConfigValueByPath(saved, key);
    if (asJson) {
      writeJson({
        ok: true,
        path: configPath,
        key,
        value: storedValue ?? null,
        config: saved,
      });
    } else {
      process.stdout.write(
        `Updated ${key} = ${storedValue === undefined ? '(unset)' : String(storedValue)} (${configPath})\n`,
      );
    }
    return 0;
  } catch (err: unknown) {
    if (err instanceof ConfigValidationError) {
      process.stderr.write(`error: ${err.message}\n`);
      return 2;
    }
    throw err;
  }
}

async function handleService(rest: string[]): Promise<number> {
  const parsed = parseArgv(rest);
  const asJson = hasFlag(parsed, 'json');
  const dryRun = hasFlag(parsed, 'dry-run');
  const skipLaunchctl = hasFlag(parsed, 'skip-launchctl');
  const sub = parsed.positionals[0];

  if (sub !== 'install' && sub !== 'uninstall' && sub !== 'status') {
    process.stderr.write(
      `error: invalid service subcommand '${sub ?? ''}' (expected install|uninstall|status)\n`,
    );
    return 2;
  }

  if (hasFlag(parsed, 'host') && getStringFlag(parsed, 'host') === undefined) {
    process.stderr.write('error: --host requires an address value\n');
    return 2;
  }
  const host = getStringFlag(parsed, 'host');

  let port: number | undefined;
  if (hasFlag(parsed, 'port')) {
    const rawPort = getStringFlag(parsed, 'port');
    if (!rawPort || !/^\d+$/.test(rawPort.trim())) {
      process.stderr.write(`error: invalid --port '${rawPort ?? ''}' (expected 1..65535)\n`);
      return 2;
    }
    const numPort = Number(rawPort.trim());
    if (!Number.isInteger(numPort) || numPort < 1 || numPort > 65535) {
      process.stderr.write(`error: invalid --port '${rawPort}' (expected 1..65535)\n`);
      return 2;
    }
    port = numPort;
  }

  const {
    installLaunchAgentService,
    statusLaunchAgentService,
    uninstallLaunchAgentService,
  } = await import('./serviceManager.ts');

  const opts = {
    dryRun,
    skipLaunchctl,
    ...(port !== undefined ? { port } : {}),
    ...(host !== undefined ? { host } : {}),
    selfCliPath: resolveSelfCliPath(),
  };

  if (sub === 'install') {
    const res = await installLaunchAgentService(opts);
    if (asJson) {
      writeJson(res);
    } else {
      process.stdout.write(
        `${res.dry_run ? '[dry-run] ' : ''}LaunchAgent ${res.label} -> ${res.plist_path} (host=${res.host}, port=${res.port}, launchctl=${res.skip_launchctl ? 'skipped' : 'loaded'})\n`,
      );
      if (res.dry_run) {
        process.stdout.write(res.plist_xml);
      }
    }
    return 0;
  }

  if (sub === 'uninstall') {
    const res = await uninstallLaunchAgentService(opts);
    if (asJson) {
      writeJson(res);
    } else {
      process.stdout.write(
        `${res.dry_run ? '[dry-run] ' : ''}LaunchAgent ${res.label} uninstalled (plist=${res.plist_path}, removed=${res.removed})\n`,
      );
    }
    return 0;
  }

  const res = await statusLaunchAgentService(opts);
  if (asJson) {
    writeJson(res);
  } else {
    process.stdout.write(
      [
        `LaunchAgent ${res.label} (${res.domain})`,
        `  Plist   : ${res.plist_path} (${res.plist_exists ? 'present' : 'missing'})`,
        `  Loaded  : ${res.loaded}${res.skip_launchctl ? ' (launchctl skipped)' : ''}`,
        `  Running : ${res.running}${res.pid !== null ? ` (pid=${res.pid})` : ''}`,
        `  Endpoint: http://${res.host}:${res.port}/healthz (ok=${res.healthz_ok})`,
      ].join('\n') + '\n',
    );
  }
  return 0;
}

async function handleSkills(rest: string[]): Promise<number> {
  const parsed = parseArgv(rest);
  const asJson = hasFlag(parsed, 'json');
  const sub = parsed.positionals[0] ?? 'status';

  const { SkillSelfRegistrar } = await import('@doravoice/core/privacy');
  const cliPath = resolveSelfCliPath();

  let report;
  if (sub === 'sync') {
    report = SkillSelfRegistrar.sync({ cliPath, version: DORAVOICE_CLI_VERSION });
  } else if (sub === 'status') {
    report = SkillSelfRegistrar.status({ cliPath, version: DORAVOICE_CLI_VERSION });
  } else if (sub === 'uninstall') {
    report = SkillSelfRegistrar.uninstall({});
  } else {
    process.stderr.write(`error: unknown skills subcommand '${sub}' (expected sync|status|uninstall)\n`);
    return 2;
  }

  if (asJson) {
    writeJson(report);
  } else {
    const managed = report.targets.filter(
      (t) => t.action === 'created' || t.action === 'updated' || t.action === 'up_to_date',
    ).length;
    process.stdout.write(
      `Skills ${sub}: ${managed} managed · symlink=${report.symlink_state}${report.cli_symlink_conflict ? ' (CONFLICT)' : ''}\n`,
    );
    for (const t of report.targets) {
      process.stdout.write(`  - ${t.display_name}: ${t.action} (${t.skill_file_path})\n`);
    }
  }
  return 0;
}

async function handleDoctor(rest: string[]): Promise<number> {
  const parsed = parseArgv(rest);
  const asJson = hasFlag(parsed, 'json');
  const rebuildIndex = hasFlag(parsed, 'rebuild-index');

  const {
    PersonalContextWriter,
    SkillSelfRegistrar,
    resolveDoraVoiceHome,
    resolvePersonalContextDir,
  } = await import('@doravoice/core/privacy');
  const { LocalStorageEngine } = await import('@doravoice/core/storage');

  const homeDir = resolveDoraVoiceHome();
  const contextDir = resolvePersonalContextDir();
  const cliPath = resolveSelfCliPath();
  const storage = new LocalStorageEngine({ homeDir });

  try {
    let rebuildResult: { rebuilt_count: number; duration_ms: number } | null = null;
    if (rebuildIndex) {
      rebuildResult = await storage.rebuildIndexFromDisk();
    }
    const stats = storage.getStats();
    const skillReport = SkillSelfRegistrar.status({ cliPath, version: DORAVOICE_CLI_VERSION });
    const eventsPath = PersonalContextWriter.eventsFilePath(contextDir);
    const auditPath = PersonalContextWriter.auditFilePath(contextDir);

    const out = {
      version: DORAVOICE_CLI_VERSION,
      cli_path: cliPath,
      doravoice_home: homeDir,
      doravoice_home_mode: octalMode(homeDir),
      index_sqlite_mode: octalMode(path.join(homeDir, 'index.sqlite')),
      stats_mode: octalMode(path.join(homeDir, 'stats.json')),
      lexicon_mode: octalMode(path.join(homeDir, 'lexicon.json')),
      context_dir: contextDir,
      context_dir_mode: octalMode(contextDir),
      events_mode: octalMode(eventsPath),
      audit_mode: octalMode(auditPath),
      stats,
      rebuild: rebuildResult,
      symlink_path: skillReport.symlink_path,
      symlink_state: skillReport.symlink_state,
      cli_symlink_conflict: skillReport.cli_symlink_conflict,
      skills: skillReport.targets,
    };

    if (asJson) {
      writeJson(out);
    } else {
      const lines = [
        `DoraVoice Doctor ${out.version}`,
        `  CLI          : ${out.cli_path}`,
        `  DoraVoice    : ${out.doravoice_home} (mode=${out.doravoice_home_mode}, sqlite=${out.index_sqlite_mode})`,
        `  Context      : ${out.context_dir} (mode=${out.context_dir_mode}, events=${out.events_mode}, audit=${out.audit_mode})`,
        `  Ledger       : ${stats.lifetime.utterances} lifetime utterances, ${stats.lifetime.clean_chars} clean chars`,
        ...(rebuildResult
          ? [`  Rebuild      : ${rebuildResult.rebuilt_count} utterances in ${rebuildResult.duration_ms}ms`]
          : []),
        `  Symlink      : ${out.symlink_path} (${out.symlink_state})`,
      ];
      for (const s of out.skills) {
        lines.push(`  Skill        : ${s.display_name} = ${s.action} (${s.skill_file_path})`);
      }
      process.stdout.write(`${lines.join('\n')}\n`);
    }
    return 0;
  } finally {
    storage.close();
  }
}

async function main(): Promise<number> {
  const args = process.argv.slice(2);

  if (args.length === 0 || args[0] === '--help' || args[0] === '-h' || args[0] === 'help') {
    printHelp();
    return 0;
  }

  if (args[0] === '--version' || args[0] === '-v' || args[0] === 'version') {
    process.stdout.write(`${DORAVOICE_CLI_VERSION}\n`);
    return 0;
  }

  const subcommand = args[0]!;
  const rest = args.slice(1);

  switch (subcommand) {
    case 'skill':
      return handleSkill(rest);
    case 'latest':
      return handleLatest(rest);
    case 'window':
      return handleWindow(rest);
    case 'search':
      return handleSearch(rest);
    case 'timeline':
      return handleTimeline(rest);
    case 'stats':
      return handleStats(rest);
    case 'lexicon':
      return handleLexicon(rest);
    case 'export':
      return handleExport(rest);
    case 'sync':
      return handleSync(rest);
    case 'reprocess':
      return handleReprocess(rest);
    case 'config':
      return handleConfig(rest);
    case 'service':
      return handleService(rest);
    case 'skills':
      return handleSkills(rest);
    case 'doctor':
      return handleDoctor(rest);
    default:
      process.stderr.write(`error: unknown command '${args.join(' ')}'\n`);
      process.stderr.write("Run 'doravoice --help' for usage.\n");
      return 2;
  }
}

main()
  .then((code) => {
    process.exit(code);
  })
  .catch((err: unknown) => {
    const message = err instanceof Error ? err.message : String(err);
    process.stderr.write(`error: ${message}\n`);
    process.exit(1);
  });
