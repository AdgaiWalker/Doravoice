import type { UtteranceDevice, UtteranceScene } from '../types/doravoice.ts';

export type OfflineAudioFormat = 'ogg_opus' | 'webm_opus' | 'wav' | 'pcm_s16le';

export interface OfflineUtteranceRecord {
  seq_id: number;
  client_utterance_id: string;
  t_start: string;
  t_end: string;
  audio_blob: Blob | Uint8Array;
  audio_format: OfflineAudioFormat;
  sample_rate?: number;
  device: UtteranceDevice;
  scene?: Partial<UtteranceScene>;
  status: 'pending' | 'uploading' | 'failed';
  permanent_error?: boolean;
  attempts?: number;
  last_error?: string;
}

export interface OfflineQueueStorageAdapter {
  init(): Promise<void>;
  put(record: OfflineUtteranceRecord): Promise<void>;
  getAll(): Promise<OfflineUtteranceRecord[]>;
  delete(clientUtteranceId: string): Promise<void>;
  count(): Promise<number>;
  clear(): Promise<void>;
}

const DB_NAME = 'doravoice_offline_v1';
const STORE_NAME = 'pending_utterances';

export class MemoryQueueStorageAdapter implements OfflineQueueStorageAdapter {
  private readonly records = new Map<string, OfflineUtteranceRecord>();

  async init(): Promise<void> {
    return;
  }

  async put(record: OfflineUtteranceRecord): Promise<void> {
    this.records.set(record.client_utterance_id, { ...record });
  }

  async getAll(): Promise<OfflineUtteranceRecord[]> {
    return Array.from(this.records.values()).map((r) => ({ ...r }));
  }

  async delete(clientUtteranceId: string): Promise<void> {
    this.records.delete(clientUtteranceId);
  }

  async count(): Promise<number> {
    return this.records.size;
  }

  async clear(): Promise<void> {
    this.records.clear();
  }
}

export class IndexedDbQueueStorageAdapter implements OfflineQueueStorageAdapter {
  private readonly idbFactory: IDBFactory;
  private dbPromise: Promise<IDBDatabase> | null = null;

  constructor(idbFactory?: IDBFactory) {
    const resolved = idbFactory ?? globalThis.indexedDB;
    if (!resolved) {
      throw new Error('IndexedDB is not available in this environment');
    }
    this.idbFactory = resolved;
  }

  async init(): Promise<void> {
    await this.openDb();
  }

  private openDb(): Promise<IDBDatabase> {
    if (this.dbPromise) return this.dbPromise;
    this.dbPromise = new Promise<IDBDatabase>((resolve, reject) => {
      const req = this.idbFactory.open(DB_NAME, 1);
      req.onupgradeneeded = () => {
        const db = req.result;
        if (!db.objectStoreNames.contains(STORE_NAME)) {
          const store = db.createObjectStore(STORE_NAME, {
            keyPath: 'client_utterance_id',
          });
          store.createIndex('by_t_start', 't_start', { unique: false });
        }
      };
      req.onsuccess = () => resolve(req.result);
      req.onerror = () => reject(req.error ?? new Error('Failed to open IndexedDB'));
    });
    return this.dbPromise;
  }

  async put(record: OfflineUtteranceRecord): Promise<void> {
    const db = await this.openDb();
    await new Promise<void>((resolve, reject) => {
      const tx = db.transaction(STORE_NAME, 'readwrite');
      const store = tx.objectStore(STORE_NAME);
      store.put(record);
      tx.oncomplete = () => resolve();
      tx.onerror = () => reject(tx.error ?? new Error('IndexedDB put failed'));
    });
  }

  async getAll(): Promise<OfflineUtteranceRecord[]> {
    const db = await this.openDb();
    return new Promise<OfflineUtteranceRecord[]>((resolve, reject) => {
      const tx = db.transaction(STORE_NAME, 'readonly');
      const store = tx.objectStore(STORE_NAME);
      const req = store.getAll();
      req.onsuccess = () => resolve((req.result ?? []) as OfflineUtteranceRecord[]);
      req.onerror = () => reject(req.error ?? new Error('IndexedDB getAll failed'));
    });
  }

  async delete(clientUtteranceId: string): Promise<void> {
    const db = await this.openDb();
    await new Promise<void>((resolve, reject) => {
      const tx = db.transaction(STORE_NAME, 'readwrite');
      const store = tx.objectStore(STORE_NAME);
      store.delete(clientUtteranceId);
      tx.oncomplete = () => resolve();
      tx.onerror = () => reject(tx.error ?? new Error('IndexedDB delete failed'));
    });
  }

  async count(): Promise<number> {
    const db = await this.openDb();
    return new Promise<number>((resolve, reject) => {
      const tx = db.transaction(STORE_NAME, 'readonly');
      const store = tx.objectStore(STORE_NAME);
      const req = store.count();
      req.onsuccess = () => resolve(req.result);
      req.onerror = () => reject(req.error ?? new Error('IndexedDB count failed'));
    });
  }

  async clear(): Promise<void> {
    const db = await this.openDb();
    await new Promise<void>((resolve, reject) => {
      const tx = db.transaction(STORE_NAME, 'readwrite');
      const store = tx.objectStore(STORE_NAME);
      store.clear();
      tx.oncomplete = () => resolve();
      tx.onerror = () => reject(tx.error ?? new Error('IndexedDB clear failed'));
    });
  }
}

export interface EnqueueOfflineUtteranceInput {
  client_utterance_id?: string;
  t_start: string;
  t_end: string;
  audio_blob?: Blob | Uint8Array;
  audio_bytes?: Uint8Array;
  audio_format?: OfflineAudioFormat;
  sample_rate?: number;
  device: UtteranceDevice;
  scene?: Partial<UtteranceScene>;
}

export type FetchLike = (
  input: string | URL | Request,
  init?: RequestInit,
) => Promise<Response>;

export interface DrainOfflineQueueOptions {
  baseUrl?: string;
  token?: string;
  fetchImpl?: FetchLike;
  fetchFn?: FetchLike;
  onItemSuccess?: (record: OfflineUtteranceRecord, responseData: unknown) => void;
  onItemError?: (record: OfflineUtteranceRecord, error: Error) => void;
}

export interface OfflineQueueConstructorOptions {
  baseUrl?: string;
  token?: string;
  fetchFn?: FetchLike;
  fetchImpl?: FetchLike;
  storage?: OfflineQueueStorageAdapter;
}

export interface DrainOfflineQueueResult {
  uploaded: number;
  failed: number;
  remaining: number;
}

function generateClientUtteranceId(): string {
  const rand =
    typeof crypto !== 'undefined' && typeof crypto.randomUUID === 'function'
      ? crypto.randomUUID().replace(/-/g, '').slice(0, 12)
      : Math.random().toString(36).slice(2, 14).padEnd(12, '0');
  return `utt_${rand}`;
}

async function blobOrBytesToUint8Array(data: Blob | Uint8Array): Promise<Uint8Array> {
  if (data instanceof Uint8Array) {
    return data;
  }
  const ab = await data.arrayBuffer();
  return new Uint8Array(ab);
}

function uint8ArrayToBase64(bytes: Uint8Array): string {
  if (typeof Buffer !== 'undefined') {
    return Buffer.from(bytes).toString('base64');
  }
  let binary = '';
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    const slice = bytes.subarray(i, i + chunk);
    binary += String.fromCharCode(...slice);
  }
  return btoa(binary);
}

function isPermanentClientRejection(status: number): boolean {
  if (status < 400 || status >= 500) return false;
  // Retryable / auth / timeout / rate-limit 4xx statuses must still halt and retry later.
  return status !== 401 && status !== 403 && status !== 408 && status !== 429;
}

function compareByRecordedStart(
  a: OfflineUtteranceRecord,
  b: OfflineUtteranceRecord,
): number {
  const ta = Date.parse(a.t_start);
  const tb = Date.parse(b.t_start);
  if (!Number.isNaN(ta) && !Number.isNaN(tb) && ta !== tb) {
    return ta - tb;
  }
  const lex = a.t_start.localeCompare(b.t_start);
  if (lex !== 0) return lex;
  return a.seq_id - b.seq_id;
}

export class OfflineUtteranceQueue {
  private readonly storage: OfflineQueueStorageAdapter;
  private readonly defaultBaseUrl: string;
  private readonly defaultToken: string;
  private readonly defaultFetchFn: FetchLike | undefined;
  private nextSeqId = 1;
  private drainingPromise: Promise<DrainOfflineQueueResult> | null = null;

  constructor(storageOrOptions?: OfflineQueueStorageAdapter | OfflineQueueConstructorOptions) {
    const isAdapter =
      storageOrOptions &&
      typeof (storageOrOptions as OfflineQueueStorageAdapter).put === 'function' &&
      typeof (storageOrOptions as OfflineQueueStorageAdapter).getAll === 'function';

    const opts = isAdapter ? undefined : (storageOrOptions as OfflineQueueConstructorOptions | undefined);
    const providedStorage = isAdapter
      ? (storageOrOptions as OfflineQueueStorageAdapter)
      : opts?.storage;

    this.defaultBaseUrl = opts?.baseUrl ?? '';
    this.defaultToken = opts?.token ?? '';
    this.defaultFetchFn = opts?.fetchFn ?? opts?.fetchImpl;

    if (providedStorage) {
      this.storage = providedStorage;
    } else if (typeof globalThis.indexedDB !== 'undefined') {
      this.storage = new IndexedDbQueueStorageAdapter(globalThis.indexedDB);
    } else {
      this.storage = new MemoryQueueStorageAdapter();
    }
  }

  async init(): Promise<void> {
    await this.storage.init();
    const existing = await this.storage.getAll();
    let maxSeq = 0;
    for (const item of existing) {
      if (item.seq_id > maxSeq) maxSeq = item.seq_id;
    }
    this.nextSeqId = maxSeq + 1;
  }

  async enqueue(input: EnqueueOfflineUtteranceInput): Promise<OfflineUtteranceRecord> {
    await this.storage.init();
    if (!input.t_start || !input.t_end) {
      throw new Error('t_start and t_end must be locked at record start/stop');
    }
    const audioPayload = input.audio_blob ?? input.audio_bytes;
    if (!audioPayload) {
      throw new Error('audio_blob or audio_bytes is required');
    }
    const record: OfflineUtteranceRecord = {
      seq_id: this.nextSeqId++,
      client_utterance_id: input.client_utterance_id ?? generateClientUtteranceId(),
      t_start: input.t_start,
      t_end: input.t_end,
      audio_blob: audioPayload,
      audio_format: input.audio_format ?? 'wav',
      sample_rate: input.sample_rate ?? 16000,
      device: input.device,
      scene: input.scene,
      status: 'pending',
      permanent_error: false,
      attempts: 0,
    };
    await this.storage.put(record);
    return record;
  }

  async listPending(): Promise<OfflineUtteranceRecord[]> {
    await this.storage.init();
    const all = await this.storage.getAll();
    return all.sort(compareByRecordedStart);
  }

  async count(): Promise<number> {
    await this.storage.init();
    return this.storage.count();
  }

  async clear(): Promise<void> {
    await this.storage.init();
    await this.storage.clear();
  }

  async drain(options: DrainOfflineQueueOptions = {}): Promise<DrainOfflineQueueResult> {
    if (this.drainingPromise) {
      return this.drainingPromise;
    }
    this.drainingPromise = this.runDrain(options).finally(() => {
      this.drainingPromise = null;
    });
    return this.drainingPromise;
  }

  async flush(options: DrainOfflineQueueOptions = {}): Promise<DrainOfflineQueueResult> {
    return this.drain(options);
  }

  private async runDrain(
    options: DrainOfflineQueueOptions,
  ): Promise<DrainOfflineQueueResult> {
    const fetchImpl =
      options.fetchFn ?? options.fetchImpl ?? this.defaultFetchFn ?? globalThis.fetch;
    if (!fetchImpl) {
      throw new Error('fetch is not available');
    }
    const baseUrl = (options.baseUrl ?? this.defaultBaseUrl ?? '').replace(/\/+$/, '');
    const token = options.token ?? this.defaultToken;
    const ingestUrl = `${baseUrl}/api/v1/ingest`;
    const ordered = await this.listPending();

    let uploaded = 0;
    let failed = 0;

    for (const item of ordered) {
      if (item.permanent_error) {
        failed += 1;
        continue;
      }
      const bytes = await blobOrBytesToUint8Array(item.audio_blob);
      const audioBase64 = uint8ArrayToBase64(bytes);

      const headers: Record<string, string> = {
        'Content-Type': 'application/json',
        'Idempotency-Key': item.client_utterance_id,
        'X-Recorded-At': item.t_start,
        'X-Recorded-End': item.t_end,
      };
      if (token) {
        headers.Authorization = `Bearer ${token}`;
      }

      const payload = {
        client_utterance_id: item.client_utterance_id,
        t_start: item.t_start,
        t_end: item.t_end,
        device: item.device,
        scene: item.scene,
        audio_format: item.audio_format,
        sample_rate: item.sample_rate ?? 16000,
        audio_base64: audioBase64,
      };

      let responseStatus: number | null = null;
      try {
        const res = await fetchImpl(ingestUrl, {
          method: 'POST',
          headers,
          body: JSON.stringify(payload),
        });
        responseStatus = res.status;
        if (!res.ok) {
          throw new Error(`Ingest HTTP ${res.status}`);
        }
        let parsed: unknown = null;
        const text = await res.text().catch(() => '');
        if (text) {
          try {
            parsed = JSON.parse(text);
          } catch {
            parsed = text;
          }
        }
        await this.storage.delete(item.client_utterance_id);
        uploaded += 1;
        options.onItemSuccess?.(item, parsed);
      } catch (err) {
        const error = err instanceof Error ? err : new Error(String(err));
        failed += 1;
        if (responseStatus !== null && isPermanentClientRejection(responseStatus)) {
          // NEVER delete the user's only offline recording on 4xx/415 — quarantine it so later items proceed.
          await this.storage.put({
            ...item,
            status: 'failed',
            permanent_error: true,
            attempts: (item.attempts ?? 0) + 1,
            last_error: error.message,
          });
          options.onItemError?.(item, error);
          continue;
        }
        await this.storage.put({
          ...item,
          status: 'failed',
          attempts: (item.attempts ?? 0) + 1,
          last_error: error.message,
        });
        options.onItemError?.(item, error);
        break;
      }
    }

    const remaining = await this.storage.count();
    return { uploaded, failed, remaining };
  }
}

export class OfflineQueue extends OfflineUtteranceQueue {}
