import type {
  EvictionResult,
  ExportOptions,
  LexiconEntry,
  LexiconFile,
  SearchOptions,
  StatsLedger,
  SyncResult,
  WindowOptions,
} from './storage.ts';
import type {
  DoraVoiceUtterance,
  UtteranceCaptureProfile,
  UtteranceCues,
  UtteranceDerivation,
  UtteranceSegment,
} from './utterance.ts';

export interface AsrPartialEvent {
  text: string;
  is_endpoint: boolean;
  start_ms: number;
  end_ms: number;
  replace_utterance?: boolean;
  already_polished?: boolean;
}

export interface AsrStreamSession {
  acceptPcm16(pcm16: Int16Array, timestampMs?: number): AsrPartialEvent | null;
  flush(): AsrPartialEvent | null;
  flushAsync?(): Promise<AsrPartialEvent | null>;
  onEvent?(cb: (event: AsrPartialEvent) => void): void;
  updateHotwords(lexicon: LexiconEntry[]): void;
  close(): void;
}

export interface AsrProvider {
  readonly name: string;
  init(): Promise<void>;
  isReady(): boolean;
  getModelId?(): string;
  createSession(hotwords?: LexiconEntry[]): AsrStreamSession;
  transcribeOffline(pcm16: Int16Array, hotwords?: LexiconEntry[]): Promise<string>;
  dispose(): Promise<void>;
}

export interface RefineRequest {
  raw_clause: string;
  context_prefix?: string;
  lexicon_terms?: string[];
  mode: 'local_only' | 'cloud_with_local_fallback';
}

export interface RefineResult {
  clean_text: string;
  removed_fillers: string[];
  self_corrected: boolean;
  degraded_to_local: boolean;
  guardrail_triggered: boolean;
  provider_used: 'deterministic' | 'ollama' | 'cloud_openai';
  latency_ms: number;
}

export interface RefineProvider {
  refineClause(req: RefineRequest): Promise<RefineResult>;
}

export interface StorageEngine {
  insertUtterance(
    utterance: DoraVoiceUtterance,
    audioOggOpus?: Uint8Array,
    clientUtteranceId?: string,
  ): Promise<{ inserted: boolean; utterance: DoraVoiceUtterance }>;
  getLatest(count?: number): DoraVoiceUtterance[];
  search(opts: SearchOptions): DoraVoiceUtterance[];
  window(opts: WindowOptions): DoraVoiceUtterance[];
  getById(id: string): DoraVoiceUtterance | null;
  getStats(): StatsLedger;
  getLexicon(): LexiconFile;
  recordLexiconTerms(cleanText: string): LexiconFile;
  recordLexiconCorrection(beforeText: string, afterText: string): LexiconFile;
  listPendingColdAudio(): DoraVoiceUtterance[];
  listEvictableHotAudio(olderThanMs: number): DoraVoiceUtterance[];
  listUtterancesByDate(dateUtc: string): DoraVoiceUtterance[];
  listDatesNeedingSync(): string[];
  markAudioColdArchived(id: string, releaseTag: string, assetId: number): void;
  markAudioEvicted(id: string): void;
  updateDerivedTranscript(
    id: string,
    patch: {
      verbatim_raw: string;
      clean_text: string;
      removed_fillers: string[];
      cues: UtteranceCues;
      segments: UtteranceSegment[];
      derivation: UtteranceDerivation;
    },
  ): DoraVoiceUtterance | null;
  replaceHotAudio(
    id: string,
    audioOggOpus: Uint8Array,
    captureProfile?: UtteranceCaptureProfile,
  ): DoraVoiceUtterance | null;
  rebuildIndexFromDisk(): Promise<{ rebuilt_count: number; duration_ms: number }>;
  exportUtterances(opts: ExportOptions): string;
  close(): void;
}

export interface GitHubColdVault {
  sync(now?: Date): Promise<SyncResult>;
  evictExpiredHotAudio(now?: Date): Promise<EvictionResult>;
  fetchColdAudio(utterance: DoraVoiceUtterance): Promise<Uint8Array>;
}

export interface CredentialStore {
  setSecret(
    key: 'llm_api_key' | 'github_pat' | 'gateway_token' | 'dashscope_api_key',
    value: string,
  ): Promise<void>;
  getSecret(
    key: 'llm_api_key' | 'github_pat' | 'gateway_token' | 'dashscope_api_key',
  ): Promise<string | null>;
  deleteSecret(
    key: 'llm_api_key' | 'github_pat' | 'gateway_token' | 'dashscope_api_key',
  ): Promise<void>;
}

export interface ForegroundContext {
  has_editable_focus: boolean;
  is_secure_input: boolean;
  is_terminal: boolean;
  app_id: string;
  app_name: string;
  window_title: string;
  window_handle?: string | number;
  last_input_idle_ms: number;
}

export interface DesktopInputBridge {
  getForegroundContext(): Promise<ForegroundContext>;
  windowExists(handle: string | number | undefined): Promise<boolean>;
  readAllClipboardFormats(): Promise<Array<{ format: string; data: Uint8Array }>>;
  writeAllClipboardFormats(items: Array<{ format: string; data: Uint8Array }>): Promise<void>;
  writeClipboardText(text: string): Promise<void>;
  readClipboardText(): Promise<string>;
  sendPasteKeystroke(): Promise<void>;
}
