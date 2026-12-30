import { OctokitGitHubColdVault } from '@doravoice/core/github';
import { KeychainCredentialStore } from '@doravoice/core/privacy';
import { LocalStorageEngine } from '@doravoice/core/storage';
import type { GitHubConfig } from '@doravoice/core/types';

interface SyncRunnerArgs {
  homeDir: string;
  config: GitHubConfig;
}

function parseArgsJson(raw: string): SyncRunnerArgs {
  const parsed = JSON.parse(raw) as Partial<SyncRunnerArgs>;
  if (!parsed.homeDir || !parsed.config) {
    throw new Error('syncRunner requires { homeDir, config } JSON argument');
  }
  return {
    homeDir: parsed.homeDir,
    config: parsed.config,
  };
}

async function run(): Promise<void> {
  const opts = parseArgsJson(process.argv[2] ?? '{}');
  const credentialStore = new KeychainCredentialStore();
  const token = await credentialStore.getSecret('github_pat');
  if (!token) {
    process.stderr.write('error: github_pat secret not configured in keychain\n');
    process.exit(1);
  }

  const storage = new LocalStorageEngine({ homeDir: opts.homeDir });
  try {
    const vault = new OctokitGitHubColdVault({
      config: opts.config,
      storage,
      homeDir: opts.homeDir,
      token,
      credentialStore,
    });
    const now = new Date();
    const sync = await vault.sync(now);
    const eviction = await vault.evictExpiredHotAudio(now);
    process.stdout.write(JSON.stringify({ skipped: false, sync, eviction }));
  } finally {
    storage.close();
  }
}

run().catch((err: unknown) => {
  process.stderr.write(`error: ${err instanceof Error ? err.message : String(err)}\n`);
  process.exit(1);
});
