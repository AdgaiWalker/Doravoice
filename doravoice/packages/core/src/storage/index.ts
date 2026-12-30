export { openSqliteAdapter } from './sqliteAdapter.ts';
export { LocalStorageEngine } from './localStorageEngine.ts';
export { encodeWavPcm16 } from './oggOpus.ts';

export async function encodeOggOpus(
  pcm16: Int16Array,
  opts?: {
    sampleRate?: 16000 | 24000 | 48000;
    bitrate?: number;
    application?: 'voip' | 'audio';
  },
): Promise<Uint8Array> {
  const mod = await import('./oggOpus.ts');
  return mod.encodeOggOpus(pcm16, opts);
}

export async function decodeOggOpus(
  oggBytes: Uint8Array,
  opts?: { sampleRate?: 16000 | 24000 | 48000 | 'native' },
): Promise<{
  pcm16: Int16Array;
  sampleRate: 16000 | 24000 | 48000;
  channels: 1;
  packetCount: number;
}> {
  const mod = await import('./oggOpus.ts');
  return mod.decodeOggOpus(oggBytes, opts);
}
