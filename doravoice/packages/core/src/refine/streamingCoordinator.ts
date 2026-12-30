import crypto from 'node:crypto';
import type {
  AsrProvider,
  AsrStreamSession,
  DoraVoiceUtterance,
  LexiconEntry,
  RefineProvider,
  UtteranceAudioMeta,
  UtteranceDevice,
  UtteranceOutputAction,
  UtteranceScene,
  UtteranceSegment,
} from '../types/index.ts';
import { LexiconHotwordBias } from '../asr/lexiconBias.ts';
import { VadEnergyGate } from '../asr/vadGate.ts';

const SAMPLE_RATE = 16000;

export interface CoordinatorProvisionalEvent {
  kind: 'provisional';
  utterance_id: string;
  seq: number;
  provisional_text: string;
  committed_prefix: string;
  emitted_at_ms: number;
}

export interface CoordinatorCommittedEvent {
  kind: 'committed';
  utterance_id: string;
  seq: number;
  committed_prefix: string;
  segment: UtteranceSegment;
  removed_fillers: string[];
  degraded_to_local: boolean;
  emitted_at_ms: number;
}

export type CoordinatorEvent = CoordinatorProvisionalEvent | CoordinatorCommittedEvent;

export interface StartSessionOptions {
  utteranceId?: string;
  tStart?: string;
  device?: UtteranceDevice;
  scene?: Partial<UtteranceScene>;
  mode?: 'local_only' | 'cloud_with_local_fallback';
}

export interface FinishSessionOptions {
  tEnd?: string;
  outputAction?: UtteranceOutputAction;
  audioMeta?: Partial<UtteranceAudioMeta>;
  redactedCount?: number;
}

function generateUtteranceId(): string {
  return `utt_${crypto.randomBytes(8).toString('hex')}`;
}

function joinVerbatimParts(parts: string[]): string {
  let out = '';
  for (const part of parts) {
    if (!part) continue;
    if (!out) {
      out = part;
      continue;
    }
    const lastChar = out[out.length - 1]!;
    const firstChar = part[0]!;
    const needsSpace = /[A-Za-z0-9]/.test(lastChar) && /[A-Za-z0-9]/.test(firstChar);
    out += needsSpace ? ` ${part}` : part;
  }
  return out;
}

export class StreamingSessionCoordinator {
  private readonly asr: AsrProvider;
  private readonly refine: RefineProvider;
  private readonly bias: LexiconHotwordBias;
  private readonly vadGate: VadEnergyGate;
  private readonly defaultMode: 'local_only' | 'cloud_with_local_fallback';

  private activeSession: AsrStreamSession | null;
  private utteranceId: string;
  private tStartIso: string;
  private tStartMs: number;
  private device: UtteranceDevice;
  private scene: UtteranceScene;
  private mode: 'local_only' | 'cloud_with_local_fallback';
  private committedPrefix: string;
  private rollbackCount: number;
  private segments: UtteranceSegment[];
  private verbatimParts: string[];
  private removedFillers: string[];
  private selfCorrected: boolean;
  private maxPauseMs: number;
  private degradedToLocal: boolean;
  private seq: number;
  private totalSamples: number;
  private commitChain: Promise<void>;

  constructor(opts: {
    asr: AsrProvider;
    refine: RefineProvider;
    hotwords?: LexiconEntry[];
    mode?: 'local_only' | 'cloud_with_local_fallback';
  }) {
    this.asr = opts.asr;
    this.refine = opts.refine;
    this.bias = new LexiconHotwordBias(opts.hotwords ?? []);
    this.vadGate = new VadEnergyGate();
    this.defaultMode = opts.mode ?? 'local_only';

    this.activeSession = null;
    this.utteranceId = generateUtteranceId();
    this.tStartIso = new Date().toISOString();
    this.tStartMs = Date.parse(this.tStartIso);
    this.device = { kind: 'desktop_mac', model: 'unknown' };
    this.scene = { state: 'headless', app_id: '', app_name: '', window_title: '' };
    this.mode = this.defaultMode;
    this.committedPrefix = '';
    this.rollbackCount = 0;
    this.segments = [];
    this.verbatimParts = [];
    this.removedFillers = [];
    this.selfCorrected = false;
    this.maxPauseMs = 0;
    this.degradedToLocal = false;
    this.seq = 0;
    this.totalSamples = 0;
    this.commitChain = Promise.resolve();
  }

  startSession(opts: StartSessionOptions = {}): void {
    if (this.activeSession) {
      this.activeSession.close();
      this.activeSession = null;
    }

    const nowIso = opts.tStart ?? new Date().toISOString();
    const parsedStart = Date.parse(nowIso);
    this.tStartIso = Number.isFinite(parsedStart) ? new Date(parsedStart).toISOString() : nowIso;
    this.tStartMs = Number.isFinite(parsedStart) ? parsedStart : Date.now();
    this.utteranceId = opts.utteranceId ?? generateUtteranceId();
    this.device = opts.device ?? { kind: 'desktop_mac', model: 'unknown' };
    this.scene = {
      state: opts.scene?.state ?? 'headless',
      app_id: opts.scene?.app_id ?? '',
      app_name: opts.scene?.app_name ?? '',
      window_title: opts.scene?.window_title ?? '',
    };
    this.mode = opts.mode ?? this.defaultMode;

    this.vadGate.reset();
    this.committedPrefix = '';
    this.rollbackCount = 0;
    this.segments = [];
    this.verbatimParts = [];
    this.removedFillers = [];
    this.selfCorrected = false;
    this.maxPauseMs = 0;
    this.degradedToLocal = false;
    this.seq = 0;
    this.totalSamples = 0;
    this.commitChain = Promise.resolve();
    this.activeSession = this.asr.createSession(this.bias.getEntries());
  }

  updateHotwords(entries: LexiconEntry[]): void {
    this.bias.update(entries);
    if (this.activeSession) {
      this.activeSession.updateHotwords(entries);
    }
  }

  getCommittedPrefix(): string {
    return this.committedPrefix;
  }

  getRollbackCount(): number {
    return this.rollbackCount;
  }

  getMaxPauseMs(): number {
    return this.maxPauseMs;
  }

  getUtteranceId(): string {
    return this.utteranceId;
  }

  private async commitClause(
    rawClause: string,
    t0Ms: number,
    t1Ms: number,
  ): Promise<CoordinatorCommittedEvent> {
    const biasedRaw = this.bias.apply(rawClause).trim();
    this.verbatimParts.push(biasedRaw);

    const refined = await this.refine.refineClause({
      raw_clause: biasedRaw,
      context_prefix: this.committedPrefix,
      lexicon_terms: this.bias.getTerms(),
      mode: this.mode,
    });

    const cleanClause = this.bias.apply(refined.clean_text);
    const prevPrefix = this.committedPrefix;
    const nextPrefix = prevPrefix + cleanClause;

    if (!nextPrefix.startsWith(prevPrefix)) {
      this.rollbackCount += 1;
    }
    this.committedPrefix = nextPrefix;

    if (refined.removed_fillers.length > 0) {
      this.removedFillers.push(...refined.removed_fillers);
    }
    if (refined.self_corrected) {
      this.selfCorrected = true;
    }
    if (refined.degraded_to_local) {
      this.degradedToLocal = true;
    }

    const safeT0 = Math.max(0, Math.round(t0Ms));
    const safeT1 = Math.max(safeT0, Math.round(t1Ms));
    const segment: UtteranceSegment = {
      t0_ms: safeT0,
      t1_ms: safeT1,
      t_abs_start: new Date(this.tStartMs + safeT0).toISOString(),
      t_abs_end: new Date(this.tStartMs + safeT1).toISOString(),
      raw: biasedRaw,
      clean: cleanClause,
    };
    this.segments.push(segment);
    this.seq += 1;

    return {
      kind: 'committed',
      utterance_id: this.utteranceId,
      seq: this.seq,
      committed_prefix: this.committedPrefix,
      segment,
      removed_fillers: [...refined.removed_fillers],
      degraded_to_local: refined.degraded_to_local,
      emitted_at_ms: Date.now(),
    };
  }

  async pushAudioChunk(
    pcm16: Int16Array,
    timestampMs?: number,
  ): Promise<CoordinatorEvent | null> {
    if (!this.activeSession) {
      this.startSession();
    }
    if (pcm16.length === 0) {
      return null;
    }

    const durationMs = (pcm16.length / SAMPLE_RATE) * 1000;
    this.totalSamples += pcm16.length;

    const gate = this.vadGate.analyzeChunk(pcm16, durationMs);
    if (gate.pause_ms_ended !== null) {
      if (gate.pause_ms_ended > this.maxPauseMs) {
        this.maxPauseMs = gate.pause_ms_ended;
      }
      this.verbatimParts.push(`[pause:${gate.pause_ms_ended}ms]`);
    }

    const partial = this.activeSession!.acceptPcm16(pcm16, timestampMs);
    if (!partial || !partial.text) {
      return null;
    }

    if (!partial.is_endpoint) {
      this.seq += 1;
      return {
        kind: 'provisional',
        utterance_id: this.utteranceId,
        seq: this.seq,
        provisional_text: this.bias.apply(partial.text),
        committed_prefix: this.committedPrefix,
        emitted_at_ms: Date.now(),
      };
    }

    let committedEvent: CoordinatorCommittedEvent | null = null;
    const run = this.commitChain.then(async () => {
      committedEvent = await this.commitClause(partial.text, partial.start_ms, partial.end_ms);
    });
    this.commitChain = run.catch(() => {});
    await run;
    return committedEvent;
  }

  async finishSession(opts: FinishSessionOptions = {}): Promise<{
    utterance: DoraVoiceUtterance;
    committed_events: CoordinatorCommittedEvent[];
    degraded_to_local: boolean;
  }> {
    if (!this.activeSession) {
      this.startSession();
    }

    await this.commitChain;

    const committedEvents: CoordinatorCommittedEvent[] = [];
    const tail = this.activeSession!.flush();
    if (tail && tail.text.trim()) {
      const ev = await this.commitClause(tail.text, tail.start_ms, tail.end_ms);
      committedEvents.push(ev);
    }

    this.activeSession!.close();
    this.activeSession = null;

    const computedDurationMs = Math.round((this.totalSamples / SAMPLE_RATE) * 1000);
    const tEndIso = opts.tEnd
      ? new Date(Date.parse(opts.tEnd)).toISOString()
      : new Date(this.tStartMs + computedDurationMs).toISOString();
    const tEndMs = Date.parse(tEndIso);
    const durationMs =
      opts.tEnd && Number.isFinite(tEndMs)
        ? Math.max(0, tEndMs - this.tStartMs)
        : computedDurationMs;

    const verbatimRaw = joinVerbatimParts(this.verbatimParts);
    const cleanText = this.committedPrefix.trim();

    const audio: UtteranceAudioMeta = {
      tier: opts.audioMeta?.tier ?? 'none',
      local_rel_path: opts.audioMeta?.local_rel_path ?? null,
      sha256: opts.audioMeta?.sha256 ?? '',
      bytes: opts.audioMeta?.bytes ?? 0,
      github_release_tag: opts.audioMeta?.github_release_tag ?? null,
      github_asset_id: opts.audioMeta?.github_asset_id ?? null,
    };

    const utterance: DoraVoiceUtterance = {
      schema: 'doravoice-utterance/v1',
      id: this.utteranceId,
      t_start: this.tStartIso,
      t_end: tEndIso,
      ingested_at: new Date().toISOString(),
      duration_ms: durationMs,
      device: this.device,
      output_action: opts.outputAction ?? 'silent_archive',
      scene: this.scene,
      verbatim_raw: verbatimRaw,
      clean_text: cleanText,
      removed_fillers: [...this.removedFillers],
      cues: {
        self_corrected: this.selfCorrected,
        max_pause_ms: this.maxPauseMs,
      },
      segments: [...this.segments],
      counts: {
        verbatim_chars: verbatimRaw.length,
        clean_chars: cleanText.length,
      },
      audio,
      redacted_count: opts.redactedCount ?? 0,
    };

    return {
      utterance,
      committed_events: committedEvents,
      degraded_to_local: this.degradedToLocal,
    };
  }

  cancelSession(): void {
    if (this.activeSession) {
      this.activeSession.close();
      this.activeSession = null;
    }
    this.committedPrefix = '';
    this.segments = [];
    this.verbatimParts = [];
    this.removedFillers = [];
  }
}
