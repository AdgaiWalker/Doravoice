import { resolveApiUrl } from '../bridge/runtimeBridge.ts';

export interface UxEpisodeEvent {
  episode: string;
  outcome: 'direct_hit' | 'recovered' | 'fallback_used' | 'abandoned' | 'cancelled' | 'completed';
  default_attempt?: string;
  triggers?: string[];
  frictions?: string[];
  hesitation_ms?: number;
  infra_code?: string;
  surface?: 'desktop' | 'web';
}

export function reportUxEpisode(
  baseUrl: string,
  token: string,
  event: UxEpisodeEvent,
): void {
  if (!token) return;
  try {
    void fetch(resolveApiUrl('/api/v1/ux/episode', baseUrl), {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${token}`,
        'Content-Type': 'application/json',
      },
      body: JSON.stringify({
        episode: event.episode,
        outcome: event.outcome,
        default_attempt: event.default_attempt ?? 'none',
        triggers: event.triggers ?? [],
        frictions: event.frictions ?? [],
        hesitation_ms: event.hesitation_ms ?? 0,
        infra_code: event.infra_code ?? 'none',
        surface: event.surface ?? 'desktop',
      }),
    }).catch(() => undefined);
  } catch {
    // Telemetry must never interrupt user flow.
  }
}
