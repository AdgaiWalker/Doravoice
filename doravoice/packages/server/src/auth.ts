import { createHash, randomBytes, timingSafeEqual } from 'node:crypto';
import type { CredentialStore } from '@doravoice/core/types';

export const DORAVOICE_WS_PROTOCOL_PREFIX = 'doravoice.bearer.';

function sha256(value: string): Buffer {
  return createHash('sha256').update(value, 'utf8').digest();
}

export function timingSafeTokenEqual(a: string, b: string): boolean {
  if (!a || !b) return false;
  return timingSafeEqual(sha256(a), sha256(b));
}

export async function resolveGatewayToken(opts: {
  explicitToken?: string;
  credentialStore: CredentialStore;
}): Promise<string> {
  const explicit = opts.explicitToken?.trim();
  if (explicit) {
    return explicit;
  }

  const fromEnv = process.env.DORAVOICE_GATEWAY_TOKEN?.trim();
  if (fromEnv) {
    return fromEnv;
  }

  const existing = await opts.credentialStore.getSecret('gateway_token');
  if (existing?.trim()) {
    return existing.trim();
  }

  const generated = `dv_${randomBytes(24).toString('hex')}`;
  await opts.credentialStore.setSecret('gateway_token', generated);
  return generated;
}

export function extractBearerFromAuthHeader(authHeader: string | undefined): string | null {
  if (!authHeader) return null;
  const match = /^Bearer\s+(.+)$/i.exec(authHeader.trim());
  return match?.[1]?.trim() || null;
}

export function extractWsProtocolBearer(
  protocolHeader: string | string[] | undefined,
): { token: string; protocol: string } | null {
  if (!protocolHeader) return null;
  const raw = Array.isArray(protocolHeader) ? protocolHeader.join(',') : protocolHeader;
  const parts = raw
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean);
  for (const part of parts) {
    if (part.startsWith(DORAVOICE_WS_PROTOCOL_PREFIX)) {
      const token = part.slice(DORAVOICE_WS_PROTOCOL_PREFIX.length).trim();
      if (token) {
        return { token, protocol: part };
      }
    }
  }
  return null;
}

export function extractUpgradeToken(
  reqUrl: string | undefined,
  headers: Record<string, string | string[] | undefined>,
): { token: string | null; selectedProtocol: string | null } {
  const authRaw = headers.authorization;
  const authHeader = Array.isArray(authRaw) ? authRaw[0] : authRaw;
  const bearer = extractBearerFromAuthHeader(authHeader);
  if (bearer) {
    return { token: bearer, selectedProtocol: null };
  }

  const protoMatch = extractWsProtocolBearer(headers['sec-websocket-protocol']);
  if (protoMatch) {
    return { token: protoMatch.token, selectedProtocol: protoMatch.protocol };
  }

  if (reqUrl) {
    try {
      const url = new URL(reqUrl, 'http://127.0.0.1');
      const queryTok = url.searchParams.get('token')?.trim();
      if (queryTok) {
        return { token: queryTok, selectedProtocol: null };
      }
    } catch {
      // Ignore malformed URL
    }
  }

  return { token: null, selectedProtocol: null };
}
