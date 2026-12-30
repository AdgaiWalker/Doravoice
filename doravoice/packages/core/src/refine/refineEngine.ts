import OpenAI from 'openai';
import type {
  CredentialStore,
  RefineProvider,
  RefineRequest,
  RefineResult,
} from '../types/index.ts';
import { DeterministicCleaner } from './deterministicCleaner.ts';

const DEFAULT_TIMEOUT_MS = 800;
const DEFAULT_CLOUD_MODEL = 'gpt-4o-mini';
const DEFAULT_LOCAL_MODEL = 'qwen2.5:7b';

const LEAKAGE_OR_REWRITE_RE =
  /(总而言之|综上所述|作为\s*AI|作为人工智能|以下是|System\s*prompt|assistant:|```|^#{1,6}\s)/im;

function stripForEditDistance(text: string): string[] {
  const stripped = text.replace(/[\s\p{P}\p{S}]+/gu, '');
  return Array.from(stripped);
}

function levenshtein(a: string[], b: string[]): number {
  const m = a.length;
  const n = b.length;
  if (m === 0) return n;
  if (n === 0) return m;

  let prev = new Array<number>(n + 1);
  let curr = new Array<number>(n + 1);
  for (let j = 0; j <= n; j += 1) {
    prev[j] = j;
  }

  for (let i = 1; i <= m; i += 1) {
    curr[0] = i;
    const ai = a[i - 1]!;
    for (let j = 1; j <= n; j += 1) {
      const cost = ai === b[j - 1]! ? 0 : 1;
      const del = prev[j]! + 1;
      const ins = curr[j - 1]! + 1;
      const sub = prev[j - 1]! + cost;
      curr[j] = Math.min(del, ins, sub);
    }
    const tmp = prev;
    prev = curr;
    curr = tmp;
  }
  return prev[n]!;
}

export function computeEditDistanceRatio(a: string, b: string): number {
  const aChars = stripForEditDistance(a);
  const bChars = stripForEditDistance(b);
  if (aChars.length === 0 && bChars.length === 0) {
    return 0;
  }
  const dist = levenshtein(aChars, bChars);
  return dist / Math.max(1, aChars.length);
}

export function isLoopbackUrl(urlStr: string): boolean {
  try {
    const parsed = new URL(urlStr);
    const host = parsed.hostname.toLowerCase();
    return host === '127.0.0.1' || host === 'localhost' || host === '::1' || host === '[::1]';
  } catch {
    return false;
  }
}

function createLoopbackBypassFetch(baseFetch: typeof fetch): typeof fetch {
  const wrapped = (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const urlStr = typeof input === 'string' ? input : input instanceof URL ? input.href : input.url;
    if (isLoopbackUrl(urlStr)) {
      const bypassInit = {
        ...init,
        proxy: undefined,
      } as RequestInit;
      return baseFetch(input, bypassInit);
    }
    return baseFetch(input, init);
  };
  return Object.assign(wrapped, baseFetch);
}

export interface RefineEngineConfig {
  baseUrl?: string;
  model?: string;
  apiKey?: string | null;
  timeoutMs?: number;
  credentialStore?: CredentialStore;
  customFetch?: typeof fetch;
}

export class RefineEngine implements RefineProvider {
  private readonly baseUrl: string | undefined;
  private readonly model: string | undefined;
  private readonly apiKey: string | null | undefined;
  private readonly timeoutMs: number;
  private readonly credentialStore: CredentialStore | undefined;
  private readonly customFetch: typeof fetch | undefined;

  constructor(config: RefineEngineConfig = {}) {
    this.baseUrl = config.baseUrl;
    this.model = config.model;
    this.apiKey = config.apiKey;
    this.timeoutMs = config.timeoutMs ?? DEFAULT_TIMEOUT_MS;
    this.credentialStore = config.credentialStore;
    this.customFetch = config.customFetch;
  }

  private resolveBaseUrl(): string | undefined {
    const raw = this.baseUrl ?? process.env.DORAVOICE_LLM_BASE_URL;
    const trimmed = raw?.trim();
    return trimmed && trimmed.length > 0 ? trimmed : undefined;
  }

  private async resolveApiKey(): Promise<string | null> {
    if (this.apiKey !== undefined) {
      return this.apiKey;
    }
    if (this.credentialStore) {
      try {
        const stored = await this.credentialStore.getSecret('llm_api_key');
        if (stored) return stored;
      } catch {
        // fall through to env
      }
    }
    const envKey =
      process.env.DORAVOICE_LLM_API_KEY?.trim() || process.env.OPENAI_API_KEY?.trim();
    return envKey && envKey.length > 0 ? envKey : null;
  }

  private checkGuardrail(deterministicClean: string, candidateClean: string): boolean {
    if (!candidateClean || !candidateClean.trim()) {
      return true;
    }
    if (LEAKAGE_OR_REWRITE_RE.test(candidateClean)) {
      return true;
    }
    const detChars = stripForEditDistance(deterministicClean);
    const candChars = stripForEditDistance(candidateClean);
    if (candChars.length > detChars.length * 1.35 + 4) {
      return true;
    }
    const ratio = computeEditDistanceRatio(deterministicClean, candidateClean);
    if (ratio > 0.35) {
      return true;
    }
    return false;
  }

  private async callOpenAiWithTimeout(
    req: RefineRequest,
    detClean: string,
    targetBaseUrl: string | undefined,
    apiKey: string,
    isLoopback: boolean,
  ): Promise<{ candidate: string } | { error: true }> {
    const effectiveFetch = this.customFetch
      ? createLoopbackBypassFetch(this.customFetch)
      : createLoopbackBypassFetch(globalThis.fetch);

    const client = new OpenAI({
      apiKey,
      baseURL: targetBaseUrl,
      timeout: this.timeoutMs,
      maxRetries: 0,
      fetch: effectiveFetch,
    });

    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), this.timeoutMs);

    try {
      const systemPrompt =
        '你是语音转写轻量纠偏器。仅修正明显同音错别字和标点，严禁扩写、总结、改写句式或添加解释，只输出最终句子本身。';
      const userParts = [`待纠偏句子：${detClean}`];
      if (req.context_prefix) {
        userParts.push(`前文语境：${req.context_prefix.slice(-80)}`);
      }
      if (req.lexicon_terms && req.lexicon_terms.length > 0) {
        userParts.push(`优先词表：${req.lexicon_terms.slice(0, 30).join('、')}`);
      }

      const model =
        this.model ?? (isLoopback ? DEFAULT_LOCAL_MODEL : DEFAULT_CLOUD_MODEL);

      const completion = await client.chat.completions.create(
        {
          model,
          temperature: 0,
          max_tokens: Math.max(64, Math.min(512, detClean.length * 2 + 32)),
          messages: [
            { role: 'system', content: systemPrompt },
            { role: 'user', content: userParts.join('\n') },
          ],
        },
        { signal: controller.signal },
      );

      const candidate = completion.choices[0]?.message?.content?.trim() ?? '';
      return { candidate };
    } catch {
      return { error: true };
    } finally {
      clearTimeout(timer);
    }
  }

  async refineClause(req: RefineRequest): Promise<RefineResult> {
    const t0 = performance.now();
    const det = DeterministicCleaner.clean(req.raw_clause);

    if (!det.clean_text) {
      return {
        clean_text: '',
        removed_fillers: det.removed_fillers,
        self_corrected: det.self_corrected,
        degraded_to_local: false,
        guardrail_triggered: false,
        provider_used: 'deterministic',
        latency_ms: Math.max(0, Math.round(performance.now() - t0)),
      };
    }

    const effectiveBaseUrl = this.resolveBaseUrl();

    if (req.mode === 'local_only') {
      // Strictly 0 non-loopback network calls in local_only mode
      if (effectiveBaseUrl && isLoopbackUrl(effectiveBaseUrl)) {
        const res = await this.callOpenAiWithTimeout(
          req,
          det.clean_text,
          effectiveBaseUrl,
          (await this.resolveApiKey()) ?? 'ollama',
          true,
        );
        if ('candidate' in res) {
          const guardrailTriggered = this.checkGuardrail(det.clean_text, res.candidate);
          return {
            clean_text: guardrailTriggered ? det.clean_text : res.candidate,
            removed_fillers: det.removed_fillers,
            self_corrected: det.self_corrected,
            degraded_to_local: false,
            guardrail_triggered: guardrailTriggered,
            provider_used: guardrailTriggered ? 'deterministic' : 'ollama',
            latency_ms: Math.max(0, Math.round(performance.now() - t0)),
          };
        }
      }

      return {
        clean_text: det.clean_text,
        removed_fillers: det.removed_fillers,
        self_corrected: det.self_corrected,
        degraded_to_local: false,
        guardrail_triggered: false,
        provider_used: 'deterministic',
        latency_ms: Math.max(0, Math.round(performance.now() - t0)),
      };
    }

    // cloud_with_local_fallback mode
    const apiKey = await this.resolveApiKey();
    if (!effectiveBaseUrl && !apiKey) {
      return {
        clean_text: det.clean_text,
        removed_fillers: det.removed_fillers,
        self_corrected: det.self_corrected,
        degraded_to_local: true,
        guardrail_triggered: false,
        provider_used: 'deterministic',
        latency_ms: Math.max(0, Math.round(performance.now() - t0)),
      };
    }

    const isLoopback = effectiveBaseUrl ? isLoopbackUrl(effectiveBaseUrl) : false;
    const res = await this.callOpenAiWithTimeout(
      req,
      det.clean_text,
      effectiveBaseUrl,
      apiKey ?? 'local-fallback-unused',
      isLoopback,
    );

    if ('error' in res) {
      return {
        clean_text: det.clean_text,
        removed_fillers: det.removed_fillers,
        self_corrected: det.self_corrected,
        degraded_to_local: true,
        guardrail_triggered: false,
        provider_used: 'deterministic',
        latency_ms: Math.max(0, Math.round(performance.now() - t0)),
      };
    }

    const guardrailTriggered = this.checkGuardrail(det.clean_text, res.candidate);
    return {
      clean_text: guardrailTriggered ? det.clean_text : res.candidate,
      removed_fillers: det.removed_fillers,
      self_corrected: det.self_corrected,
      degraded_to_local: false,
      guardrail_triggered: guardrailTriggered,
      provider_used: guardrailTriggered
        ? 'deterministic'
        : isLoopback
          ? 'ollama'
          : 'cloud_openai',
      latency_ms: Math.max(0, Math.round(performance.now() - t0)),
    };
  }
}
