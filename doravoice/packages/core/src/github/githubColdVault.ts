import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import https from 'node:https';
import path from 'node:path';
import { Octokit } from '@octokit/rest';
import type {
  CredentialStore,
  DoraVoiceUtterance,
  EvictionResult,
  GitHubColdVault,
  GitHubConfig,
  StorageEngine,
  SyncResult,
} from '../types/index.ts';
import { resolveDoraVoiceHomeSafe } from '../storage/privacyBridge.ts';

interface OctokitLike {
  rest: {
    repos: {
      getContent(params: {
        owner: string;
        repo: string;
        path: string;
        ref?: string;
      }): Promise<{ data: unknown }>;
      createOrUpdateFileContents(params: {
        owner: string;
        repo: string;
        path: string;
        message: string;
        content: string;
        branch?: string;
        sha?: string;
      }): Promise<{ data: unknown }>;
      getReleaseByTag(params: {
        owner: string;
        repo: string;
        tag: string;
      }): Promise<{
        data: {
          id: number;
          tag_name: string;
          upload_url?: string;
          assets?: Array<{ id: number; name: string; size?: number; digest?: string | null }>;
        };
      }>;
      createRelease(params: {
        owner: string;
        repo: string;
        tag_name: string;
        name?: string;
        body?: string;
        draft?: boolean;
        prerelease?: boolean;
      }): Promise<{
        data: {
          id: number;
          tag_name: string;
          upload_url?: string;
          assets?: Array<{ id: number; name: string; size?: number; digest?: string | null }>;
        };
      }>;
      uploadReleaseAsset(params: {
        owner: string;
        repo: string;
        release_id: number;
        name: string;
        data: Uint8Array | Buffer | string;
        headers?: Record<string, string | number>;
        url?: string;
        baseUrl?: string;
      }): Promise<{
        data: { id: number; name: string; size: number; digest?: string | null };
      }>;
      getReleaseAsset(params: {
        owner: string;
        repo: string;
        asset_id: number;
        headers?: Record<string, string>;
      }): Promise<{ data: unknown }>;
    };
  };
}

function isLoopbackHost(hostname: string): boolean {
  const h = hostname.replace(/^\[|\]$/g, '').toLowerCase();
  return h === '127.0.0.1' || h === 'localhost' || h === '::1';
}

async function readRequestBody(init?: RequestInit): Promise<Buffer | undefined> {
  if (!init || init.body == null) return undefined;
  const b = init.body;
  if (typeof b === 'string') return Buffer.from(b, 'utf8');
  if (b instanceof Uint8Array) return Buffer.from(b.buffer, b.byteOffset, b.byteLength);
  if (b instanceof ArrayBuffer) return Buffer.from(b);
  if (ArrayBuffer.isView(b)) return Buffer.from(b.buffer, b.byteOffset, b.byteLength);
  // Fallback for ReadableStream / Blob
  const resp = new Response(b as BodyInit);
  return Buffer.from(await resp.arrayBuffer());
}

function nodeDirectRequest(urlStr: string, init?: RequestInit): Promise<Response> {
  return new Promise((resolve, reject) => {
    const parsed = new URL(urlStr);
    const mod = parsed.protocol === 'https:' ? https : http;
    const headers: Record<string, string> = {};
    if (init?.headers) {
      const h = new Headers(init.headers);
      h.forEach((v, k) => {
        headers[k] = v;
      });
    }

    readRequestBody(init)
      .then((bodyBuf) => {
        if (bodyBuf && headers['content-length'] === undefined) {
          headers['content-length'] = String(bodyBuf.byteLength);
        }

        const req = mod.request(
          parsed,
          {
            method: init?.method ?? 'GET',
            headers,
          },
          (res) => {
            const chunks: Buffer[] = [];
            res.on('data', (chunk: Buffer) => chunks.push(chunk));
            res.on('end', () => {
              const resBody = Buffer.concat(chunks);
              const resHeaders = new Headers();
              for (const [k, v] of Object.entries(res.headers)) {
                if (Array.isArray(v)) {
                  for (const item of v) resHeaders.append(k, item);
                } else if (typeof v === 'string') {
                  resHeaders.set(k, v);
                }
              }
              const status = res.statusCode ?? 200;
              if (status >= 300 && status < 400 && res.headers.location) {
                const redirectUrl = new URL(res.headers.location, parsed).toString();
                resolve(
                  loopbackSafeFetch(redirectUrl, {
                    method: 'GET',
                    headers: { accept: headers['accept'] ?? 'application/octet-stream' },
                  }),
                );
                return;
              }
              resolve(
                new Response(resBody, {
                  status,
                  statusText: res.statusMessage ?? '',
                  headers: resHeaders,
                }),
              );
            });
          },
        );

        req.on('error', reject);
        if (init?.signal) {
          if (init.signal.aborted) {
            req.destroy(new Error('Aborted'));
            return;
          }
          init.signal.addEventListener('abort', () => req.destroy(new Error('Aborted')), {
            once: true,
          });
        }
        if (bodyBuf) req.write(bodyBuf);
        req.end();
      })
      .catch(reject);
  });
}

async function loopbackSafeFetch(
  input: string | URL | Request,
  init?: RequestInit,
): Promise<Response> {
  const urlStr =
    typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
  const parsed = new URL(urlStr);
  if (isLoopbackHost(parsed.hostname)) {
    return nodeDirectRequest(urlStr, init);
  }
  return fetch(input, init);
}

function sha256Hex(bytes: Uint8Array): string {
  return crypto.createHash('sha256').update(bytes).digest('hex');
}

function gitBlobSha1(contentBytes: Uint8Array): string {
  const header = Buffer.from(`blob ${contentBytes.byteLength}\0`, 'utf8');
  return crypto.createHash('sha1').update(header).update(contentBytes).digest('hex');
}

function toUint8Array(data: unknown): Uint8Array {
  if (data instanceof Uint8Array) return data;
  if (data instanceof ArrayBuffer) return new Uint8Array(data);
  if (ArrayBuffer.isView(data)) {
    return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  }
  if (typeof data === 'string') {
    return Buffer.from(data, 'binary');
  }
  throw new Error(`Unsupported binary response payload type: ${typeof data}`);
}

function isHttp404(err: unknown): boolean {
  if (!err || typeof err !== 'object') return false;
  const status = (err as { status?: number }).status;
  return status === 404;
}

function getDirSizeBytes(dirPath: string): number {
  if (!fs.existsSync(dirPath)) return 0;
  let total = 0;
  const entries = fs.readdirSync(dirPath, { withFileTypes: true });
  for (const ent of entries) {
    const full = path.join(dirPath, ent.name);
    if (ent.isDirectory()) {
      total += getDirSizeBytes(full);
    } else if (ent.isFile()) {
      try {
        total += fs.statSync(full).size;
      } catch {
        // Ignore vanished file
      }
    }
  }
  return total;
}

function formatDailyMarkdown(dateUtc: string, utterances: DoraVoiceUtterance[]): string {
  const lines: string[] = [
    `# DoraVoice Daily Log (${dateUtc})`,
    '',
    `Total utterances: ${utterances.length}`,
    '',
  ];
  for (const u of utterances) {
    const sceneLabel = u.scene.app_name || u.scene.state;
    lines.push(`## ${u.t_start} · ${u.device.kind} · ${sceneLabel}`);
    lines.push('');
    lines.push(u.clean_text);
    lines.push('');
  }
  return `${lines.join('\n')}\n`;
}

export class OctokitGitHubColdVault implements GitHubColdVault {
  private readonly config: GitHubConfig;
  private readonly storage: StorageEngine;
  private readonly homeDir: string;
  private readonly explicitToken: string | null | undefined;
  private readonly credentialStore: CredentialStore | undefined;
  private readonly injectedOctokit: OctokitLike | undefined;

  constructor(opts: {
    config: GitHubConfig;
    storage: StorageEngine;
    homeDir?: string;
    token?: string | null;
    credentialStore?: CredentialStore;
    octokit?: unknown;
  }) {
    this.config = opts.config;
    this.storage = opts.storage;
    this.homeDir = resolveDoraVoiceHomeSafe(opts.homeDir);
    this.explicitToken = opts.token;
    this.credentialStore = opts.credentialStore;
    this.injectedOctokit = opts.octokit as OctokitLike | undefined;
  }

  private async resolveToken(): Promise<string | null> {
    if (this.explicitToken !== undefined) {
      return this.explicitToken;
    }
    if (this.credentialStore) {
      const secret = await this.credentialStore.getSecret('github_pat');
      if (secret) return secret;
    }
    const envTok = process.env.DORAVOICE_GITHUB_TOKEN?.trim();
    return envTok && envTok.length > 0 ? envTok : null;
  }

  private async getOctokit(): Promise<OctokitLike | null> {
    if (this.injectedOctokit) {
      return this.injectedOctokit;
    }
    if (!this.config.enabled || !this.config.owner || !this.config.repo) {
      return null;
    }
    const token = await this.resolveToken();
    if (!token) {
      return null;
    }
    return new Octokit({
      auth: token,
      ...(this.config.api_base_url ? { baseUrl: this.config.api_base_url } : {}),
      request: {
        fetch: loopbackSafeFetch,
      },
    }) as unknown as OctokitLike;
  }

  private async upsertRepoFile(
    octokit: OctokitLike,
    filePath: string,
    contentStr: string,
    commitMessage: string,
  ): Promise<void> {
    const owner = this.config.owner;
    const repo = this.config.repo;
    const branch = this.config.branch || 'main';
    const contentBytes = Buffer.from(contentStr, 'utf8');
    const targetBlobSha = gitBlobSha1(contentBytes);

    let existingSha: string | undefined;
    try {
      const existing = await octokit.rest.repos.getContent({
        owner,
        repo,
        path: filePath,
        ref: branch,
      });
      const data = existing.data as { sha?: string; content?: string } | Array<unknown>;
      if (!Array.isArray(data) && typeof data?.sha === 'string') {
        existingSha = data.sha;
        if (existingSha === targetBlobSha) {
          return; // Idempotent no-op
        }
      }
    } catch (err) {
      if (!isHttp404(err)) {
        throw err;
      }
    }

    await octokit.rest.repos.createOrUpdateFileContents({
      owner,
      repo,
      path: filePath,
      message: commitMessage,
      content: contentBytes.toString('base64'),
      branch,
      ...(existingSha ? { sha: existingSha } : {}),
    });
  }

  private async ensureRelease(
    octokit: OctokitLike,
    tag: string,
  ): Promise<{
    id: number;
    tag_name: string;
    upload_url?: string;
    assets?: Array<{ id: number; name: string; size?: number; digest?: string | null }>;
  }> {
    const owner = this.config.owner;
    const repo = this.config.repo;
    try {
      const res = await octokit.rest.repos.getReleaseByTag({ owner, repo, tag });
      return res.data;
    } catch (err) {
      if (!isHttp404(err)) throw err;
    }
    const created = await octokit.rest.repos.createRelease({
      owner,
      repo,
      tag_name: tag,
      name: tag,
      body: `DoraVoice cold audio archive for ${tag}`,
      draft: false,
      prerelease: false,
    });
    return created.data;
  }

  private async verifyRemoteAssetSha256(
    octokit: OctokitLike,
    assetId: number,
    expectedSha256: string,
    expectedBytes: number,
    reportedSize?: number,
    reportedDigest?: string | null,
  ): Promise<boolean> {
    if (typeof reportedSize === 'number' && reportedSize !== expectedBytes) {
      return false;
    }
    if (typeof reportedDigest === 'string' && reportedDigest.startsWith('sha256:')) {
      const hex = reportedDigest.slice('sha256:'.length).toLowerCase();
      if (hex !== expectedSha256.toLowerCase()) {
        return false;
      }
    }
    if (typeof octokit.rest.repos.getReleaseAsset === 'function') {
      const res = await octokit.rest.repos.getReleaseAsset({
        owner: this.config.owner,
        repo: this.config.repo,
        asset_id: assetId,
        headers: { accept: 'application/octet-stream' },
      });
      const bytes = toUint8Array(res.data);
      return sha256Hex(bytes).toLowerCase() === expectedSha256.toLowerCase();
    }
    return reportedSize === expectedBytes;
  }

  async sync(_now?: Date): Promise<SyncResult> {
    const result: SyncResult = {
      synced_dates: [],
      uploaded_utterances: 0,
      uploaded_audio_assets: 0,
      verified_sha256_count: 0,
      errors: [],
    };

    if (!this.config.enabled || !this.config.owner || !this.config.repo) {
      return result;
    }

    const octokit = await this.getOctokit();
    if (!octokit) {
      result.errors.push('github_pat_missing');
      return result;
    }

    const pendingAudio = this.storage.listPendingColdAudio();
    const releaseCache = new Map<
      string,
      {
        id: number;
        tag_name: string;
        upload_url?: string;
        assets?: Array<{ id: number; name: string; size?: number; digest?: string | null }>;
      }
    >();

    for (const utt of pendingAudio) {
      if (!utt.audio.local_rel_path) continue;
      const absPath = path.join(this.homeDir, utt.audio.local_rel_path);
      if (!fs.existsSync(absPath)) {
        result.errors.push(`missing_local_audio:${utt.id}`);
        continue;
      }

      try {
        const opusBytes = new Uint8Array(fs.readFileSync(absPath));
        const localSha = sha256Hex(opusBytes);
        if (localSha.toLowerCase() !== utt.audio.sha256.toLowerCase()) {
          result.errors.push(`local_sha256_mismatch:${utt.id}`);
          continue;
        }

        const releaseTag = `audio-${utt.t_start.slice(0, 7)}`;
        let release = releaseCache.get(releaseTag);
        if (!release) {
          release = await this.ensureRelease(octokit, releaseTag);
          releaseCache.set(releaseTag, release);
        }

        const assetName = `${utt.id}.opus`;
        const existingAsset = release.assets?.find((a) => a.name === assetName);

        let assetId: number;
        let reportedSize: number | undefined;
        let reportedDigest: string | null | undefined;

        if (existingAsset) {
          assetId = existingAsset.id;
          reportedSize = existingAsset.size;
          reportedDigest = existingAsset.digest;
        } else {
          const uploaded = await octokit.rest.repos.uploadReleaseAsset({
            owner: this.config.owner,
            repo: this.config.repo,
            release_id: release.id,
            name: assetName,
            data: opusBytes,
            headers: {
              'content-type': 'audio/opus',
              'content-length': opusBytes.byteLength,
            },
            ...(release.upload_url
              ? { url: release.upload_url }
              : this.config.api_base_url
                ? { baseUrl: this.config.api_base_url }
                : {}),
          });
          assetId = uploaded.data.id;
          reportedSize = uploaded.data.size;
          reportedDigest = uploaded.data.digest;
          result.uploaded_audio_assets += 1;
        }

        const verified = await this.verifyRemoteAssetSha256(
          octokit,
          assetId,
          utt.audio.sha256,
          opusBytes.byteLength,
          reportedSize,
          reportedDigest,
        );

        if (!verified) {
          result.errors.push(`remote_sha256_mismatch:${utt.id}`);
          continue;
        }

        result.verified_sha256_count += 1;
        this.storage.markAudioColdArchived(utt.id, releaseTag, assetId);
      } catch (err) {
        result.errors.push(
          `upload_audio_${utt.id}: ${err instanceof Error ? err.message : String(err)}`,
        );
      }
    }

    const dates = this.storage.listDatesNeedingSync();
    for (const dateUtc of dates) {
      try {
        const utterances = this.storage.listUtterancesByDate(dateUtc);
        const year = dateUtc.slice(0, 4);
        const month = dateUtc.slice(5, 7);
        const jsonlPath = `utterances/${year}/${month}/${dateUtc}.jsonl`;
        const mdPath = `daily-md/${dateUtc}.md`;

        const jsonlContent =
          utterances.length > 0 ? `${utterances.map((u) => JSON.stringify(u)).join('\n')}\n` : '';
        const mdContent = formatDailyMarkdown(dateUtc, utterances);

        await this.upsertRepoFile(
          octokit,
          jsonlPath,
          jsonlContent,
          `chore(doravoice): sync utterances ${dateUtc}`,
        );
        await this.upsertRepoFile(
          octokit,
          mdPath,
          mdContent,
          `chore(doravoice): sync daily markdown ${dateUtc}`,
        );

        result.synced_dates.push(dateUtc);
        result.uploaded_utterances += utterances.length;
      } catch (err) {
        result.errors.push(
          `sync_date_${dateUtc}: ${err instanceof Error ? err.message : String(err)}`,
        );
      }
    }

    try {
      const lexicon = this.storage.getLexicon();
      await this.upsertRepoFile(
        octokit,
        'lexicon.json',
        `${JSON.stringify(lexicon, null, 2)}\n`,
        'chore(doravoice): sync lexicon.json',
      );
      const stats = this.storage.getStats();
      await this.upsertRepoFile(
        octokit,
        'stats.json',
        `${JSON.stringify(stats, null, 2)}\n`,
        'chore(doravoice): sync stats.json',
      );
    } catch (err) {
      result.errors.push(`sync_meta: ${err instanceof Error ? err.message : String(err)}`);
    }

    return result;
  }

  async evictExpiredHotAudio(now?: Date): Promise<EvictionResult> {
    const referenceNowMs = (now ?? new Date()).getTime();
    const retentionDays = Math.max(3, Math.min(30, this.config.retention_days || 7));
    const retentionMs = retentionDays * 86_400_000;

    // If caller simulates a future `now`, query all hot audio and filter against referenceNowMs
    const queryAgeMs = referenceNowMs > Date.now() + 5000 ? 0 : retentionMs;
    const candidates = this.storage.listEvictableHotAudio(queryAgeMs);

    let scannedCount = 0;
    let evictedCount = 0;
    let retainedUnverifiedCount = 0;
    let freedBytes = 0;

    const githubConfigured =
      this.config.enabled &&
      Boolean(this.config.owner?.trim()) &&
      Boolean(this.config.repo?.trim());

    for (const utt of candidates) {
      const tStartMs = Date.parse(utt.t_start);
      if (!Number.isFinite(tStartMs) || referenceNowMs - tStartMs <= retentionMs) {
        continue;
      }

      scannedCount += 1;

      const hasVerifiedRemote =
        githubConfigured &&
        utt.audio.github_asset_id !== null &&
        typeof utt.audio.github_asset_id === 'number' &&
        utt.audio.github_asset_id > 0 &&
        Boolean(utt.audio.github_release_tag) &&
        /^[a-f0-9]{64}$/i.test(utt.audio.sha256) &&
        Boolean(utt.audio.local_rel_path);

      if (!hasVerifiedRemote || !utt.audio.local_rel_path) {
        retainedUnverifiedCount += 1;
        continue;
      }

      const absPath = path.join(this.homeDir, utt.audio.local_rel_path);
      if (!fs.existsSync(absPath)) {
        retainedUnverifiedCount += 1;
        continue;
      }

      const localBytes = new Uint8Array(fs.readFileSync(absPath));
      if (sha256Hex(localBytes).toLowerCase() !== utt.audio.sha256.toLowerCase()) {
        retainedUnverifiedCount += 1;
        continue;
      }

      fs.unlinkSync(absPath);
      freedBytes += localBytes.byteLength;
      this.storage.markAudioEvicted(utt.id);
      evictedCount += 1;
    }

    return {
      scanned_count: scannedCount,
      evicted_count: evictedCount,
      retained_unverified_count: retainedUnverifiedCount,
      freed_bytes: freedBytes,
      local_dir_bytes: getDirSizeBytes(this.homeDir),
    };
  }

  async fetchColdAudio(utterance: DoraVoiceUtterance): Promise<Uint8Array> {
    if (utterance.audio.tier === 'hot_local' && utterance.audio.local_rel_path) {
      const absPath = path.join(this.homeDir, utterance.audio.local_rel_path);
      if (fs.existsSync(absPath)) {
        const bytes = new Uint8Array(fs.readFileSync(absPath));
        if (sha256Hex(bytes).toLowerCase() !== utterance.audio.sha256.toLowerCase()) {
          throw new Error(`Hot audio SHA-256 mismatch for ${utterance.id}`);
        }
        return bytes;
      }
    }

    const assetId = utterance.audio.github_asset_id;
    if (assetId === null || assetId <= 0) {
      throw new Error(`Utterance ${utterance.id} has no github_asset_id for cold audio fetch`);
    }

    const octokit = await this.getOctokit();
    if (!octokit) {
      throw new Error('GitHub Cold Vault is not configured or PAT is missing');
    }

    const res = await octokit.rest.repos.getReleaseAsset({
      owner: this.config.owner,
      repo: this.config.repo,
      asset_id: assetId,
      headers: { accept: 'application/octet-stream' },
    });

    const bytes = toUint8Array(res.data);
    if (
      utterance.audio.sha256 &&
      sha256Hex(bytes).toLowerCase() !== utterance.audio.sha256.toLowerCase()
    ) {
      throw new Error(`Cold audio SHA-256 mismatch for ${utterance.id}`);
    }
    return bytes;
  }
}
