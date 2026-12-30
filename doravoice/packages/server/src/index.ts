import * as fs from 'node:fs';
import * as path from 'node:path';
import { pathToFileURL } from 'node:url';
import { SkillSelfRegistrar } from '@doravoice/core/privacy';
import {
  DORAVOICE_SERVER_VERSION,
  createDoraVoiceServer,
  type DoraVoiceServerHandle,
  type DoraVoiceServerOptions,
} from './app.ts';

export {
  DORAVOICE_SERVER_VERSION,
  createDoraVoiceServer,
  type DoraVoiceServerHandle,
  type DoraVoiceServerOptions,
} from './app.ts';
export { DesktopActivityTracker, DESKTOP_ACTIVITY_TTL_MS } from './remoteScene.ts';
export {
  DORAVOICE_WS_PROTOCOL_PREFIX,
  extractBearerFromAuthHeader,
  extractUpgradeToken,
  extractWsProtocolBearer,
  resolveGatewayToken,
  timingSafeTokenEqual,
} from './auth.ts';

function autoRegisterSkillsOnStartup(): void {
  if (process.env.DORAVOICE_SKIP_SKILL_SYNC === '1') {
    return;
  }
  const envCliPath = process.env.DORAVOICE_CLI_PATH?.trim();
  const candidates = [
    ...(envCliPath ? [envCliPath] : []),
    path.resolve(import.meta.dir ?? process.cwd(), '../../../dist/doravoice'),
    path.resolve(process.cwd(), 'dist/doravoice'),
    path.resolve(process.cwd(), '../../dist/doravoice'),
  ];
  const cliPath = candidates.find((p) => fs.existsSync(p));
  if (!cliPath) {
    return;
  }
  try {
    const report = SkillSelfRegistrar.sync({
      cliPath,
      version: DORAVOICE_SERVER_VERSION,
    });
    const managed = report.targets.filter(
      (t) => t.action === 'created' || t.action === 'updated' || t.action === 'up_to_date',
    ).length;
    process.stdout.write(
      `DoraVoice skills synced: ${managed} host(s), symlink=${report.symlink_state} (${report.symlink_path})\n`,
    );
  } catch (err: unknown) {
    process.stderr.write(
      `DoraVoice skill auto-register skipped: ${err instanceof Error ? err.message : String(err)}\n`,
    );
  }
}

export async function startServer(
  opts: DoraVoiceServerOptions = {},
): Promise<DoraVoiceServerHandle> {
  const server = await createDoraVoiceServer(opts);
  await server.start();
  return server;
}

const isDirectEntry =
  typeof (import.meta as { main?: boolean }).main === 'boolean'
    ? Boolean((import.meta as { main?: boolean }).main)
    : Boolean(process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href);

if (isDirectEntry) {
  startServer()
    .then((handle) => {
      autoRegisterSkillsOnStartup();
      process.stdout.write(
        `DoraVoice server listening on http://${handle.host}:${handle.port} (ws://${handle.host}:${handle.port}/ws)\n`,
      );
      const shutdown = async () => {
        await handle.close();
        process.exit(0);
      };
      process.on('SIGINT', () => void shutdown());
      process.on('SIGTERM', () => void shutdown());
    })
    .catch((err: unknown) => {
      process.stderr.write(`Server failed to start: ${err instanceof Error ? err.message : String(err)}\n`);
      process.exit(1);
    });
}
