import { createHash } from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import { OctokitGitHubColdVault } from '@doravoice/core/github';
import { encodeOggOpus, LocalStorageEngine } from '@doravoice/core/storage';
import type { GitHubConfig } from '@doravoice/core/types';
import type { AcceptanceCaseDefinition } from './types.ts';
import { assert, makeUtterance, makeVoicedPcm16, sha256Hex, withIsolatedEnv } from './helpers.ts';

interface MockAsset {
  id: number;
  name: string;
  data: Uint8Array;
  sha256: string;
}

interface MockRelease {
  id: number;
  tag_name: string;
  assets: MockAsset[];
}

interface MockGitHubServer {
  apiBaseUrl: string;
  files: Map<string, { sha: string; content: string }>;
  releasesByTag: Map<string, MockRelease>;
  assetsById: Map<number, MockAsset>;
  stop: () => Promise<void>;
}

async function startMockGitHubServer(): Promise<MockGitHubServer> {
  const files = new Map<string, { sha: string; content: string }>();
  const releasesByTag = new Map<string, MockRelease>();
  const assetsById = new Map<number, MockAsset>();
  let nextReleaseId = 100;
  let nextAssetId = 2000;
  let apiBaseUrl = '';

  const server = http.createServer(async (req, res) => {
    const url = new URL(req.url ?? '/', apiBaseUrl || 'http://127.0.0.1');
    const chunks: Buffer[] = [];
    for await (const chunk of req) chunks.push(Buffer.from(chunk));
    const rawBody = Buffer.concat(chunks);

    const sendJson = (status: number, body: unknown) => {
      res.statusCode = status;
      res.setHeader('Content-Type', 'application/json');
      res.end(JSON.stringify(body));
    };

    const p = url.pathname;

    // 1. Contents API: /repos/:owner/:repo/contents/*
    const contentMatch = p.match(/^\/repos\/([^/]+)\/([^/]+)\/contents\/(.+)$/);
    if (contentMatch) {
      const filePath = decodeURIComponent(contentMatch[3]!);
      if (req.method === 'GET') {
        const entry = files.get(filePath);
        if (!entry) return sendJson(404, { message: 'Not Found' });
        return sendJson(200, {
          type: 'file',
          path: filePath,
          sha: entry.sha,
          encoding: 'base64',
          content: Buffer.from(entry.content, 'utf8').toString('base64'),
        });
      }
      if (req.method === 'PUT') {
        const body = JSON.parse(rawBody.toString('utf8')) as { content: string };
        const decoded = Buffer.from(body.content, 'base64').toString('utf8');
        const sha = createHash('sha1').update(decoded).digest('hex');
        files.set(filePath, { sha, content: decoded });
        return sendJson(200, { content: { path: filePath, sha } });
      }
    }

    // 2. Get release by tag: /repos/:owner/:repo/releases/tags/:tag
    const relTagMatch = p.match(/^\/repos\/([^/]+)\/([^/]+)\/releases\/tags\/([^/]+)$/);
    if (relTagMatch && req.method === 'GET') {
      const tag = decodeURIComponent(relTagMatch[3]!);
      const rel = releasesByTag.get(tag);
      if (!rel) return sendJson(404, { message: 'Not Found' });
      return sendJson(200, {
        id: rel.id,
        tag_name: rel.tag_name,
        upload_url: `${apiBaseUrl}/uploads/repos/${relTagMatch[1]}/${relTagMatch[2]}/releases/${rel.id}/assets{?name,label}`,
        assets: rel.assets.map((a) => ({ id: a.id, name: a.name, size: a.data.length })),
      });
    }

    // 3. Create release: /repos/:owner/:repo/releases
    const relListMatch = p.match(/^\/repos\/([^/]+)\/([^/]+)\/releases$/);
    if (relListMatch && req.method === 'POST') {
      const body = JSON.parse(rawBody.toString('utf8')) as { tag_name: string };
      let rel = releasesByTag.get(body.tag_name);
      if (!rel) {
        rel = { id: ++nextReleaseId, tag_name: body.tag_name, assets: [] };
        releasesByTag.set(body.tag_name, rel);
      }
      return sendJson(201, {
        id: rel.id,
        tag_name: rel.tag_name,
        upload_url: `${apiBaseUrl}/uploads/repos/${relListMatch[1]}/${relListMatch[2]}/releases/${rel.id}/assets{?name,label}`,
        assets: rel.assets.map((a) => ({ id: a.id, name: a.name, size: a.data.length })),
      });
    }

    // 4. List release assets: /repos/:owner/:repo/releases/:id/assets
    const listAssetsMatch = p.match(/^\/repos\/([^/]+)\/([^/]+)\/releases\/(\d+)\/assets$/);
    if (listAssetsMatch && req.method === 'GET') {
      const relId = Number(listAssetsMatch[3]);
      const rel = [...releasesByTag.values()].find((r) => r.id === relId);
      if (!rel) return sendJson(404, { message: 'Release not found' });
      return sendJson(
        200,
        rel.assets.map((a) => ({ id: a.id, name: a.name, size: a.data.length })),
      );
    }

    // 5. Upload release asset: supports both /uploads/repos/:owner/:repo/releases/:id/assets
    //    and /repos/:owner/:repo/releases/:id/assets (used by Octokit when baseUrl is overridden)
    const uploadMatch = p.match(/^\/(?:uploads\/)?repos\/([^/]+)\/([^/]+)\/releases\/(\d+)\/assets$/);
    if (uploadMatch && req.method === 'POST') {
      const relId = Number(uploadMatch[3]);
      const rel = [...releasesByTag.values()].find((r) => r.id === relId);
      if (!rel) return sendJson(404, { message: 'Release not found' });
      const name = url.searchParams.get('name') ?? `asset_${nextAssetId}.opus`;
      const data = new Uint8Array(rawBody);
      const asset: MockAsset = {
        id: ++nextAssetId,
        name,
        data,
        sha256: sha256Hex(data),
      };
      rel.assets.push(asset);
      assetsById.set(asset.id, asset);
      return sendJson(201, {
        id: asset.id,
        name: asset.name,
        size: asset.data.length,
        state: 'uploaded',
      });
    }

    // 6. Get/Download asset: /repos/:owner/:repo/releases/assets/:asset_id
    const assetMatch = p.match(/^\/repos\/([^/]+)\/([^/]+)\/releases\/assets\/(\d+)$/);
    if (assetMatch && req.method === 'GET') {
      const assetId = Number(assetMatch[3]);
      const asset = assetsById.get(assetId);
      if (!asset) return sendJson(404, { message: 'Asset not found' });
      const accept = req.headers.accept ?? '';
      if (accept.includes('application/octet-stream')) {
        res.statusCode = 200;
        res.setHeader('Content-Type', 'application/octet-stream');
        res.setHeader('Content-Length', String(asset.data.length));
        res.end(Buffer.from(asset.data));
        return;
      }
      return sendJson(200, { id: asset.id, name: asset.name, size: asset.data.length });
    }

    sendJson(404, { message: `Unhandled mock GitHub route: ${req.method} ${p}` });
  });

  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  const addr = server.address() as { port: number };
  apiBaseUrl = `http://127.0.0.1:${addr.port}`;

  return {
    apiBaseUrl,
    files,
    releasesByTag,
    assetsById,
    stop: () => new Promise<void>((resolve) => server.close(() => resolve())),
  };
}

function countGitDirs(dir: string): number {
  if (!fs.existsSync(dir)) return 0;
  let count = 0;
  for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, ent.name);
    if (ent.isDirectory()) {
      if (ent.name === '.git') count++;
      count += countGitDirs(p);
    }
  }
  return count;
}

function dirSizeBytes(dir: string): number {
  if (!fs.existsSync(dir)) return 0;
  let total = 0;
  for (const ent of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, ent.name);
    if (ent.isDirectory()) total += dirSizeBytes(p);
    else total += fs.statSync(p).size;
  }
  return total;
}

export const githubCases: AcceptanceCaseDefinition[] = [
  {
    id: 'AC-GH-01',
    level: 'P0',
    domain: 'github',
    suites: ['all', 'github'],
    threshold: 'local .git dirs == 0 && remote branch has jsonl, daily-md, lexicon.json, stats.json',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const gh = await startMockGitHubServer();
        const storage = new LocalStorageEngine({ homeDir: ctx.doravoiceHome });
        try {
          const config: GitHubConfig = {
            enabled: true,
            owner: 'test-owner',
            repo: 'doravoice-vault',
            branch: 'main',
            retention_days: 7,
            api_base_url: gh.apiBaseUrl,
          };

          const dateStr = '2026-12-26';
          await storage.insertUtterance(
            makeUtterance({
              t_start: `${dateStr}T10:00:00.000Z`,
              t_end: `${dateStr}T10:00:05.000Z`,
              ingested_at: `${dateStr}T10:00:05.100Z`,
              clean_text: 'GitHub 冷金库文本归档验证。',
            }),
          );
          storage.recordLexiconTerms('GitHub 冷金库文本归档验证。');

          const vault = new OctokitGitHubColdVault({
            config,
            storage,
            homeDir: ctx.doravoiceHome,
            token: 'ghp_mock_token_123456',
          });
          const res = await vault.sync(new Date(`${dateStr}T12:00:00.000Z`));
          assert(res.errors.length === 0, `GitHub sync returned errors: ${res.errors.join('; ')}`);

          const gitDirCount = countGitDirs(ctx.doravoiceHome);
          assert(gitDirCount === 0, `Found ${gitDirCount} .git directories under ~/.doravoice`);

          const paths = [...gh.files.keys()];
          assert(
            paths.includes('utterances/2026/12/2026-12-26.jsonl'),
            `Missing remote utterances JSONL: ${paths.join(', ')}`,
          );
          assert(
            paths.includes('daily-md/2026-12-26.md'),
            `Missing remote daily-md: ${paths.join(', ')}`,
          );
          assert(paths.includes('lexicon.json'), 'Missing remote lexicon.json');
          assert(paths.includes('stats.json'), 'Missing remote stats.json');

          return {
            measured: `local_git_dirs=0, remote_files=${paths.length}`,
          };
        } finally {
          storage.close();
          await gh.stop();
        }
      }, 'ac-gh-01');
    },
  },

  {
    id: 'AC-GH-02',
    level: 'P0',
    domain: 'github',
    suites: ['all', 'github'],
    threshold: 'asset_sha256 === local_sha256 (100%) && opus_in_git_tree === 0',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const gh = await startMockGitHubServer();
        const storage = new LocalStorageEngine({ homeDir: ctx.doravoiceHome });
        try {
          const config: GitHubConfig = {
            enabled: true,
            owner: 'test-owner',
            repo: 'doravoice-vault',
            branch: 'main',
            retention_days: 7,
            api_base_url: gh.apiBaseUrl,
          };

          const oggBytes = await encodeOggOpus(makeVoicedPcm16(1200), { sampleRate: 16000, bitrate: 24000 });
          const localSha = sha256Hex(oggBytes);
          const dateStr = '2026-12-26';
          const ins = await storage.insertUtterance(
            makeUtterance({
              t_start: `${dateStr}T10:15:00.000Z`,
              t_end: `${dateStr}T10:15:02.000Z`,
              ingested_at: `${dateStr}T10:15:02.050Z`,
              clean_text: '校验 Release Asset 二进制哈希一致。',
            }),
            oggBytes,
          );

          const vault = new OctokitGitHubColdVault({
            config,
            storage,
            homeDir: ctx.doravoiceHome,
            token: 'ghp_mock_token_123456',
          });
          const syncRes = await vault.sync(new Date(`${dateStr}T12:00:00.000Z`));
          assert(syncRes.uploaded_audio_assets === 1, `Expected 1 uploaded asset, got ${syncRes.uploaded_audio_assets}`);

          const updated = storage.getById(ins.utterance.id);
          assert(updated && updated.audio.github_asset_id !== null, 'github_asset_id not persisted in SQLite');
          const assetRes = await fetch(
            `${gh.apiBaseUrl}/repos/test-owner/doravoice-vault/releases/assets/${updated.audio.github_asset_id}`,
            { headers: { Accept: 'application/octet-stream' } },
          );
          assert(assetRes.ok, `Asset download failed: HTTP ${assetRes.status}`);
          const downloaded = new Uint8Array(await assetRes.arrayBuffer());
          const remoteSha = sha256Hex(downloaded);

          assert(remoteSha === localSha, `Asset SHA-256 mismatch: remote=${remoteSha} local=${localSha}`);
          const opusInBranch = [...gh.files.keys()].filter((p) => p.endsWith('.opus'));
          assert(opusInBranch.length === 0, `Found ${opusInBranch.length} .opus files in Git branch tree`);

          return {
            measured: `asset_id=${updated.audio.github_asset_id}, sha256_match=true, opus_in_git_tree=0`,
          };
        } finally {
          storage.close();
          await gh.stop();
        }
      }, 'ac-gh-02');
    },
  },

  {
    id: 'AC-GH-03',
    level: 'P0',
    domain: 'github',
    suites: ['all', 'github'],
    threshold: '20/20 8d-old .opus evicted && tier=="cold_github" && offline search <= 10ms && local < 100MB',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const gh = await startMockGitHubServer();
        const storage = new LocalStorageEngine({ homeDir: ctx.doravoiceHome });
        try {
          const nowMs = Date.parse('2026-12-26T12:00:00.000Z');
          const eightDaysAgoMs = nowMs - 8 * 86_400_000;
          const oggBytes = await encodeOggOpus(makeVoicedPcm16(600));

          const ids: string[] = [];
          for (let i = 0; i < 20; i++) {
            const tStart = new Date(eightDaysAgoMs + i * 60_000).toISOString();
            const tEnd = new Date(eightDaysAgoMs + i * 60_000 + 2000).toISOString();
            const ins = await storage.insertUtterance(
              makeUtterance({
                t_start: tStart,
                t_end: tEnd,
                ingested_at: tEnd,
                clean_text: `八天前冷驱逐验证第${i + 1}条冷归档检索语料`,
              }),
              oggBytes,
            );
            ids.push(ins.utterance.id);
          }

          const vault = new OctokitGitHubColdVault({
            config: {
              enabled: true,
              owner: 'test-owner',
              repo: 'doravoice-vault',
              branch: 'main',
              retention_days: 7,
              api_base_url: gh.apiBaseUrl,
            },
            storage,
            homeDir: ctx.doravoiceHome,
            token: 'ghp_mock_token_123456',
          });

          const syncRes = await vault.sync(new Date(nowMs));
          assert(syncRes.errors.length === 0, `GitHub sync errors: ${syncRes.errors.join('; ')}`);
          const evictRes = await vault.evictExpiredHotAudio(new Date(nowMs));
          assert(evictRes.evicted_count === 20, `Expected 20 evicted audio files, got ${evictRes.evicted_count}`);

          for (const id of ids) {
            const u = storage.getById(id)!;
            assert(u.audio.tier === 'cold_github', `Expected tier=cold_github for ${id}, got ${u.audio.tier}`);
            assert(u.audio.local_rel_path === null, `Expected local_rel_path=null after eviction`);
          }

          // Verify local hot-audio has 0 remaining .opus files
          const hotAudioDir = path.join(ctx.doravoiceHome, 'hot-audio');
          const remainingOpus = fs.existsSync(hotAudioDir)
            ? fs.readdirSync(hotAudioDir, { recursive: true }).filter((f) => String(f).endsWith('.opus'))
            : [];
          assert(remainingOpus.length === 0, `Remaining hot .opus files: ${remainingOpus.length}`);

          // Search offline in <= 10ms
          const t0 = performance.now();
          const found = storage.search({ query: '冷归档检索语料', since: 'all', limit: 30 });
          const searchMs = performance.now() - t0;
          assert(found.length === 20, `Expected all 20 records searchable offline, got ${found.length}`);
          assert(searchMs <= 10, `Offline search took ${searchMs.toFixed(2)}ms (> 10ms)`);

          const localBytes = dirSizeBytes(ctx.doravoiceHome);
          assert(localBytes < 100 * 1024 * 1024, `Local dir size ${localBytes} >= 100MB`);

          return {
            measured: `evicted=20/20, search_found=20/20 in ${searchMs.toFixed(2)}ms, local_bytes=${localBytes}`,
          };
        } finally {
          storage.close();
          await gh.stop();
        }
      }, 'ac-gh-03');
    },
  },

  {
    id: 'AC-GH-04',
    level: 'P0',
    domain: 'github',
    suites: ['all', 'github'],
    threshold: 'unverified 15d-old .opus retention === 100% across 5 eviction runs',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const storage = new LocalStorageEngine({ homeDir: ctx.doravoiceHome });
        try {
          const nowMs = Date.parse('2026-12-26T12:00:00.000Z');
          const fifteenDaysAgoMs = nowMs - 15 * 86_400_000;
          const oggBytes = await encodeOggOpus(makeVoicedPcm16(500));

          const paths: string[] = [];
          for (let i = 0; i < 10; i++) {
            const tStart = new Date(fifteenDaysAgoMs + i * 60_000).toISOString();
            const tEnd = new Date(fifteenDaysAgoMs + i * 60_000 + 2000).toISOString();
            const ins = await storage.insertUtterance(
              makeUtterance({
                t_start: tStart,
                t_end: tEnd,
                ingested_at: tEnd,
                clean_text: `未归档保护测试第${i + 1}条`,
              }),
              oggBytes,
            );
            assert(ins.utterance.audio.github_asset_id === null, 'Expected github_asset_id === null');
            paths.push(path.join(ctx.doravoiceHome, ins.utterance.audio.local_rel_path!));
          }

          const vault = new OctokitGitHubColdVault({
            config: {
              enabled: false,
              owner: '',
              repo: '',
              branch: 'main',
              retention_days: 7,
            },
            storage,
            homeDir: ctx.doravoiceHome,
            token: null,
          });

          for (let run = 0; run < 5; run++) {
            const ev = await vault.evictExpiredHotAudio(new Date(nowMs));
            assert(ev.evicted_count === 0, `Evicted ${ev.evicted_count} unverified audio files on run ${run + 1}`);
          }

          let retained = 0;
          for (const p of paths) {
            if (fs.existsSync(p)) retained++;
          }
          assert(retained === 10, `Only retained ${retained}/10 unverified .opus files`);

          return {
            measured: `retained=10/10 (100%) across 5 eviction runs, deleted=0`,
          };
        } finally {
          storage.close();
        }
      }, 'ac-gh-04');
    },
  },

  {
    id: 'AC-GH-05',
    level: 'P1',
    domain: 'github',
    suites: ['all', 'github'],
    threshold: 'cold_audio_fetch <= 1500ms && sha256_match && valid OggOpus decode',
    run: async () => {
      return await withIsolatedEnv(async (ctx) => {
        const gh = await startMockGitHubServer();
        const storage = new LocalStorageEngine({ homeDir: ctx.doravoiceHome });
        try {
          const nowMs = Date.parse('2026-12-26T12:00:00.000Z');
          const tenDaysAgoMs = nowMs - 10 * 86_400_000;
          const oggBytes = await encodeOggOpus(makeVoicedPcm16(800));
          const origSha = sha256Hex(oggBytes);

          const ins = await storage.insertUtterance(
            makeUtterance({
              t_start: new Date(tenDaysAgoMs).toISOString(),
              t_end: new Date(tenDaysAgoMs + 2000).toISOString(),
              ingested_at: new Date(tenDaysAgoMs + 2050).toISOString(),
              clean_text: '冷金库按需回放音频流验证。',
            }),
            oggBytes,
          );

          const vault = new OctokitGitHubColdVault({
            config: {
              enabled: true,
              owner: 'test-owner',
              repo: 'doravoice-vault',
              branch: 'main',
              retention_days: 7,
              api_base_url: gh.apiBaseUrl,
            },
            storage,
            homeDir: ctx.doravoiceHome,
            token: 'ghp_mock_token_123456',
          });

          const syncRes = await vault.sync(new Date(nowMs));
          assert(syncRes.errors.length === 0, `GitHub sync errors: ${syncRes.errors.join('; ')}`);
          await vault.evictExpiredHotAudio(new Date(nowMs));

          const coldUtt = storage.getById(ins.utterance.id)!;
          assert(coldUtt.audio.tier === 'cold_github', `Expected cold_github, got ${coldUtt.audio.tier}`);

          const t0 = performance.now();
          const fetched = await vault.fetchColdAudio(coldUtt);
          const fetchMs = performance.now() - t0;

          assert(fetchMs <= 1500, `Cold audio fetch took ${fetchMs.toFixed(1)}ms (> 1500ms)`);
          assert(sha256Hex(fetched) === origSha, 'Fetched cold audio SHA-256 mismatch');

          return {
            measured: `fetch=${fetchMs.toFixed(1)}ms, bytes=${fetched.length}, sha256_match=true`,
          };
        } finally {
          storage.close();
          await gh.stop();
        }
      }, 'ac-gh-05');
    },
  },
];
