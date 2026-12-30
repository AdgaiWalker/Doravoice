import {
  LexiconHotwordBias,
  VadEnergyGate,
  type AsrProvider,
  type AsrStreamSession,
} from '@doravoice/core/asr';
import { PersonalContextWriter, isBlacklistedApp } from '@doravoice/core/privacy';
import { DeterministicCleaner } from '@doravoice/core/refine';
import { encodeOggOpus } from '@doravoice/core/storage';
import type {
  RefineProvider,
  StorageEngine,
  UtteranceDevice,
  UtteranceOutputAction,
  UtteranceScene,
  UtteranceSegment,
  WsClientFrame,
  WsServerFrame,
} from '@doravoice/core/types';
import type { DesktopActivityTracker } from './remoteScene.ts';
import { buildUtterance, concatInt16Arrays, generateUtteranceId } from './utteranceBuilder.ts';

interface ActiveSession {
  utteranceId: string;
  tStartIso: string;
  startEpochMs: number;
  device: UtteranceDevice;
  rawScene?: Partial<UtteranceScene>;
  refineMode: 'local_only' | 'cloud_with_local_fallback';
  asrSession: AsrStreamSession;
  vadGate: VadEnergyGate;
  hotwordBias: LexiconHotwordBias;
  lexiconTerms: string[];
  pcmChunks: Int16Array[];
  elapsedMs: number;
  seq: number;
  committedPrefix: string;
  verbatimParts: string[];
  removedFillers: string[];
  selfCorrected: boolean;
  maxPauseMs: number;
  pendingPauseMs: number | null;
  lastProvisionalText: string;
  lastProvisionalStartMs: number;
  segments: UtteranceSegment[];
  anyDegradedToLocal: boolean;
  lastRefineProvider: string;
  refineChain: Promise<void>;
}

function pcmBytesToInt16(buf: Uint8Array): Int16Array {
  const count = Math.floor(buf.byteLength / 2);
  const view = new DataView(buf.buffer, buf.byteOffset, buf.byteLength);
  const out = new Int16Array(count);
  for (let i = 0; i < count; i += 1) {
    out[i] = view.getInt16(i * 2, true);
  }
  return out;
}

export class WsStreamingHandler {
  private readonly asr: AsrProvider;
  private readonly refine: RefineProvider;
  private readonly storage: StorageEngine;
  private readonly activityTracker: DesktopActivityTracker;
  private readonly contextDir?: string;
  private readonly defaultRefineMode: 'local_only' | 'cloud_with_local_fallback';
  private readonly opusBitrate: number;
  private readonly sendFrame: (frame: WsServerFrame) => void;
  private active: ActiveSession | null = null;

  constructor(opts: {
    asr: AsrProvider;
    refine: RefineProvider;
    storage: StorageEngine;
    activityTracker: DesktopActivityTracker;
    contextDir?: string;
    defaultRefineMode?: 'local_only' | 'cloud_with_local_fallback';
    opusBitrate?: number;
    sendFrame: (frame: WsServerFrame) => void;
  }) {
    this.asr = opts.asr;
    this.refine = opts.refine;
    this.storage = opts.storage;
    this.activityTracker = opts.activityTracker;
    this.contextDir = opts.contextDir;
    this.defaultRefineMode = opts.defaultRefineMode ?? 'local_only';
    this.opusBitrate = opts.opusBitrate ?? 24000;
    this.sendFrame = opts.sendFrame;
  }

  async handleJsonFrame(frame: WsClientFrame): Promise<void> {
    if (frame.type === 'ping') {
      this.sendFrame({
        type: 'pong',
        ts_ms: frame.ts_ms,
        server_ts_ms: Date.now(),
      });
      return;
    }

    if (frame.type === 'auth') {
      this.sendFrame({
        type: 'auth_ok',
        server_version: '0.1.0',
        asr_ready: this.asr.isReady(),
      });
      return;
    }

    if (frame.type === 'start') {
      this.cleanupActiveSession();
      const lexicon = this.storage.getLexicon();
      const entries = Object.values(lexicon.entries);
      const tStartIso = frame.t_start || new Date().toISOString();
      const parsedStart = Date.parse(tStartIso);
      const startEpochMs = Number.isFinite(parsedStart) ? parsedStart : Date.now();

      const asrSession = this.asr.createSession(entries);
      const sess: ActiveSession = {
        utteranceId: frame.utterance_id || generateUtteranceId(),
        tStartIso,
        startEpochMs,
        device: frame.device,
        rawScene: frame.scene,
        refineMode: frame.refine_mode ?? this.defaultRefineMode,
        asrSession,
        vadGate: new VadEnergyGate(),
        hotwordBias: new LexiconHotwordBias(entries),
        lexiconTerms: entries.map((e) => e.term),
        pcmChunks: [],
        elapsedMs: 0,
        seq: 0,
        committedPrefix: '',
        verbatimParts: [],
        removedFillers: [],
        selfCorrected: false,
        maxPauseMs: 0,
        pendingPauseMs: null,
        lastProvisionalText: '',
        lastProvisionalStartMs: 0,
        segments: [],
        anyDegradedToLocal: false,
        lastRefineProvider: 'deterministic',
        refineChain: Promise.resolve(),
      };
      this.active = sess;
      asrSession.onEvent?.((ev) => {
        if (this.active !== sess) return;
        this.handleAsrEvent(sess, ev, sess.elapsedMs, sess.seq);
      });
      return;
    }

    if (frame.type === 'audio_chunk') {
      const bytes = Buffer.from(frame.pcm_base64, 'base64');
      this.handleBinaryPcm(bytes, frame.seq);
      return;
    }

    if (frame.type === 'cancel') {
      const id = this.active?.utteranceId ?? '';
      this.cleanupActiveSession();
      if (id) {
        this.sendFrame({ type: 'cancelled', utterance_id: id });
      }
      return;
    }

    if (frame.type === 'stop') {
      await this.finalizeSession(frame.t_end, frame.output_action);
    }
  }

  handleBinaryPcm(rawBytes: Uint8Array, explicitSeq?: number): void {
    const sess = this.active;
    if (!sess) return;

    const pcm16 = pcmBytesToInt16(rawBytes);
    if (pcm16.length === 0) return;

    sess.pcmChunks.push(pcm16);
    const chunkMs = Math.max(1, Math.round((pcm16.length / 16000) * 1000));
    const chunkStartMs = sess.elapsedMs;
    sess.elapsedMs += chunkMs;
    sess.seq = explicitSeq ?? sess.seq + 1;
    const currentSeq = sess.seq;

    const vad = sess.vadGate.analyzeChunk(pcm16, chunkMs);
    if (vad.pause_ms_ended !== null && vad.pause_ms_ended >= 500) {
      sess.maxPauseMs = Math.max(sess.maxPauseMs, vad.pause_ms_ended);
      sess.pendingPauseMs = vad.pause_ms_ended;
    }

    const partial = sess.asrSession.acceptPcm16(pcm16, sess.elapsedMs);
    if (!partial || !partial.text) return;
    this.handleAsrEvent(sess, partial, chunkStartMs, currentSeq);
  }

  private handleAsrEvent(
    sess: ActiveSession,
    partial: {
      text: string;
      is_endpoint: boolean;
      start_ms: number;
      end_ms: number;
      already_polished?: boolean;
    },
    chunkStartMs: number,
    currentSeq: number,
  ): void {
    const biased = sess.hotwordBias.apply(partial.text).trim();
    if (!biased) return;

    if (partial.is_endpoint) {
      const pauseMs = sess.pendingPauseMs;
      const pausePrefix =
        sess.pendingPauseMs !== null && sess.verbatimParts.length > 0
          ? `[pause:${sess.pendingPauseMs}ms] `
          : '';
      sess.pendingPauseMs = null;
      sess.lastProvisionalText = '';
      const segStartMs = partial.start_ms >= 0 ? partial.start_ms : chunkStartMs;
      const segEndMs = partial.end_ms >= segStartMs ? partial.end_ms : sess.elapsedMs;
      sess.lastProvisionalStartMs = segEndMs;

      sess.refineChain = sess.refineChain.then(async () => {
        await this.commitClause(
          sess,
          biased,
          pausePrefix,
          segStartMs,
          segEndMs,
          currentSeq,
          false,
          pauseMs,
          Boolean(partial.already_polished),
        );
      });
    } else {
      sess.lastProvisionalText = biased;
      if (sess.lastProvisionalStartMs === 0 && sess.segments.length === 0) {
        sess.lastProvisionalStartMs = partial.start_ms >= 0 ? partial.start_ms : chunkStartMs;
      }
      this.sendFrame({
        type: 'provisional',
        utterance_id: sess.utteranceId,
        seq: currentSeq,
        provisional_text: biased,
        committed_prefix: sess.committedPrefix,
        emitted_at_ms: Date.now(),
      });
    }
  }

  private async commitClause(
    sess: ActiveSession,
    rawClause: string,
    pausePrefix: string,
    t0Ms: number,
    t1Ms: number,
    seq: number,
    isFinalClause = false,
    pauseMs: number | null = null,
    alreadyPolished = false,
  ): Promise<void> {
    let cleanText = '';
    let removedFillers: string[] = [];
    let selfCorrected = false;
    let degraded = false;

    if (alreadyPolished) {
      cleanText = rawClause.trim();
      sess.lastRefineProvider = 'dashscope_native_polish';
    } else {
      try {
        const res = await this.refine.refineClause({
          raw_clause: rawClause,
          context_prefix: sess.committedPrefix,
          lexicon_terms: sess.lexiconTerms.slice(0, 64),
          mode: sess.refineMode,
        });
        cleanText = res.clean_text;
        removedFillers = res.removed_fillers;
        selfCorrected = res.self_corrected;
        degraded = res.degraded_to_local;
        sess.lastRefineProvider = res.provider_used;
      } catch {
        const fallback = DeterministicCleaner.clean(rawClause);
        cleanText = fallback.clean_text;
        removedFillers = fallback.removed_fillers;
        selfCorrected = fallback.self_corrected;
        degraded = true;
        sess.lastRefineProvider = 'deterministic';
      }
    }

    if (degraded) sess.anyDegradedToLocal = true;
    if (selfCorrected) sess.selfCorrected = true;
    sess.removedFillers.push(...removedFillers);
    sess.verbatimParts.push(`${pausePrefix}${rawClause}`);
    if (!cleanText) return;
    if (!isFinalClause && (pauseMs ?? 0) < 3000) {
      cleanText = cleanText.replace(/。$/, '，').replace(/(?<!\.)\.$/, ', ');
    }

    const segment: UtteranceSegment = {
      t0_ms: Math.max(0, Math.round(t0Ms)),
      t1_ms: Math.max(Math.round(t0Ms), Math.round(t1Ms)),
      t_abs_start: new Date(sess.startEpochMs + Math.max(0, t0Ms)).toISOString(),
      t_abs_end: new Date(sess.startEpochMs + Math.max(t0Ms, t1Ms)).toISOString(),
      raw: rawClause,
      clean: cleanText,
    };
    sess.segments.push(segment);

    // Monotonic committed prefix invariant: next.startsWith(prev) ALWAYS
    const nextPrefix = sess.committedPrefix + cleanText;
    sess.committedPrefix = nextPrefix;

    this.sendFrame({
      type: 'committed',
      utterance_id: sess.utteranceId,
      seq,
      committed_prefix: nextPrefix,
      segment,
      removed_fillers: removedFillers,
      degraded_to_local: degraded,
      emitted_at_ms: Date.now(),
    });
  }

  private async finalizeSession(
    explicitEndIso?: string,
    explicitOutputAction?: UtteranceOutputAction,
  ): Promise<void> {
    const sess = this.active;
    if (!sess) return;
    this.active = null;

    await sess.refineChain;

    let flushedText = '';
    let flushedStart = sess.lastProvisionalStartMs;
    let flushedEnd = sess.elapsedMs;
    let replaceUtterance = false;
    let alreadyPolished = false;
    try {
      const flushed = sess.asrSession.flushAsync
        ? await sess.asrSession.flushAsync()
        : sess.asrSession.flush();
      if (flushed && flushed.text) {
        flushedText = sess.hotwordBias.apply(flushed.text).trim();
        flushedStart = flushed.start_ms >= 0 ? flushed.start_ms : flushedStart;
        flushedEnd = flushed.end_ms >= flushedStart ? flushed.end_ms : flushedEnd;
        replaceUtterance = Boolean(flushed.replace_utterance);
        alreadyPolished = Boolean(flushed.already_polished);
      }
    } finally {
      try {
        sess.asrSession.close();
      } catch {
        // Ignore close errors
      }
    }

    await sess.refineChain;

    if (replaceUtterance && flushedText) {
      let cleanText = '';
      let removedFillers: string[] = [];
      let selfCorrected = false;
      let degraded = false;
      if (alreadyPolished) {
        cleanText = flushedText.trim();
        sess.lastRefineProvider = 'dashscope_native_polish';
      } else {
        try {
          const res = await this.refine.refineClause({
            raw_clause: flushedText,
            context_prefix: '',
            lexicon_terms: sess.lexiconTerms.slice(0, 64),
            mode: sess.refineMode,
          });
          cleanText = res.clean_text;
          removedFillers = res.removed_fillers;
          selfCorrected = res.self_corrected;
          degraded = res.degraded_to_local;
          sess.lastRefineProvider = res.provider_used;
        } catch {
          const fallback = DeterministicCleaner.clean(flushedText);
          cleanText = fallback.clean_text;
          removedFillers = fallback.removed_fillers;
          selfCorrected = fallback.self_corrected;
          degraded = true;
          sess.lastRefineProvider = 'deterministic';
        }
      }
      sess.anyDegradedToLocal = degraded;
      sess.selfCorrected = selfCorrected;
      sess.removedFillers = removedFillers;
      sess.verbatimParts = [flushedText];
      sess.committedPrefix = cleanText;
      const fullSegment: UtteranceSegment = {
        t0_ms: 0,
        t1_ms: Math.max(0, Math.round(sess.elapsedMs)),
        t_abs_start: new Date(sess.startEpochMs).toISOString(),
        t_abs_end: new Date(sess.startEpochMs + Math.max(0, sess.elapsedMs)).toISOString(),
        raw: flushedText,
        clean: cleanText,
      };
      sess.segments = cleanText ? [fullSegment] : [];
      if (cleanText) {
        this.sendFrame({
          type: 'committed',
          utterance_id: sess.utteranceId,
          seq: sess.seq + 1,
          committed_prefix: cleanText,
          segment: fullSegment,
          removed_fillers: removedFillers,
          degraded_to_local: degraded,
          emitted_at_ms: Date.now(),
        });
      }
    } else {
      const tailRaw = flushedText || sess.lastProvisionalText;
      if (tailRaw) {
        const pausePrefix =
          sess.pendingPauseMs !== null && sess.verbatimParts.length > 0
            ? `[pause:${sess.pendingPauseMs}ms] `
            : '';
        await this.commitClause(
          sess,
          tailRaw,
          pausePrefix,
          flushedStart,
          flushedEnd,
          sess.seq + 1,
          true,
          sess.pendingPauseMs,
          alreadyPolished,
        );
      }
    }

    const scene = await this.activityTracker.resolveScene({
      device: sess.device,
      scene: sess.rawScene,
    });

    if (isBlacklistedApp(scene.app_id, scene.app_name)) {
      this.sendFrame({ type: 'cancelled', utterance_id: sess.utteranceId });
      return;
    }

    const tEndIso =
      explicitEndIso ||
      new Date(sess.startEpochMs + Math.max(sess.elapsedMs, 0)).toISOString();
    const allPcm = concatInt16Arrays(sess.pcmChunks);
    const oggBytes =
      allPcm.length > 0 ? await encodeOggOpus(allPcm, { sampleRate: 16000, bitrate: this.opusBitrate }) : new Uint8Array(0);

    const outputAction: UtteranceOutputAction =
      explicitOutputAction ??
      (sess.device.kind === 'mobile_web' || sess.device.kind === 'desktop_web'
        ? 'archived_web'
        : 'pasted');

    const utterance = buildUtterance({
      id: sess.utteranceId,
      t_start: sess.tStartIso,
      t_end: tEndIso,
      duration_ms: sess.elapsedMs,
      device: sess.device,
      output_action: outputAction,
      scene,
      verbatim_raw: sess.verbatimParts.join(' ').trim(),
      clean_text: sess.committedPrefix.trim().replace(/，$/, '。').replace(/,$/, '.'),
      removed_fillers: sess.removedFillers,
      self_corrected: sess.selfCorrected,
      max_pause_ms: sess.maxPauseMs,
      segments: sess.segments,
      ogg_opus_bytes: oggBytes,
      derivation: {
        asr_model: this.asr.getModelId?.() ?? this.asr.name,
        refine_model: sess.lastRefineProvider,
        derived_at: new Date().toISOString(),
        revision: 1,
      },
    });

    const { inserted, utterance: stored } = await this.storage.insertUtterance(
      utterance,
      oggBytes.byteLength > 0 ? oggBytes : undefined,
    );
    if (inserted) {
      if (stored.clean_text) {
        this.storage.recordLexiconTerms(stored.clean_text);
      }
      PersonalContextWriter.appendSpeechEvent(stored, { contextDir: this.contextDir });
    }

    const stats = this.storage.getStats();
    this.sendFrame({
      type: 'final',
      utterance: stored,
      stats,
      degraded_to_local: sess.anyDegradedToLocal,
      emitted_at_ms: Date.now(),
    });
  }

  cleanupActiveSession(): void {
    if (!this.active) return;
    try {
      this.active.asrSession.close();
    } catch {
      // Ignore
    }
    this.active = null;
  }
}
