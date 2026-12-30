const OGG_CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let i = 0; i < 256; i++) {
    let r = i << 24;
    for (let j = 0; j < 8; j++) {
      r = (r & 0x80000000) !== 0 ? (r << 1) ^ 0x04c11db7 : r << 1;
    }
    table[i] = r >>> 0;
  }
  return table;
})();

function computeOggCrc32(pageBytes: Uint8Array): number {
  let crc = 0;
  for (let i = 0; i < pageBytes.length; i++) {
    const byte = i >= 22 && i <= 25 ? 0 : pageBytes[i]!;
    crc = ((crc << 8) ^ OGG_CRC_TABLE[((crc >>> 24) ^ byte) & 0xff]!) >>> 0;
  }
  return crc >>> 0;
}

function encodeLacingValues(packets: Uint8Array[]): Uint8Array {
  const lacing: number[] = [];
  for (const pkt of packets) {
    let rem = pkt.length;
    while (rem >= 255) {
      lacing.push(255);
      rem -= 255;
    }
    lacing.push(rem);
  }
  return Uint8Array.from(lacing);
}

function buildOggPage(opts: {
  headerTypeFlag: number;
  granulePosition: bigint;
  serialNumber: number;
  pageSequence: number;
  packets: Uint8Array[];
}): Uint8Array {
  const lacingTable = encodeLacingValues(opts.packets);
  if (lacingTable.length > 255) {
    throw new Error(`Ogg page segment count exceeded 255: ${lacingTable.length}`);
  }
  let payloadLen = 0;
  for (const pkt of opts.packets) {
    payloadLen += pkt.length;
  }
  const headerLen = 27 + lacingTable.length;
  const page = new Uint8Array(headerLen + payloadLen);
  const dv = new DataView(page.buffer, page.byteOffset, page.byteLength);

  // "OggS"
  page[0] = 0x4f;
  page[1] = 0x67;
  page[2] = 0x67;
  page[3] = 0x53;
  page[4] = 0; // stream_structure_version
  page[5] = opts.headerTypeFlag & 0xff;
  dv.setBigInt64(6, opts.granulePosition, true);
  dv.setUint32(14, opts.serialNumber >>> 0, true);
  dv.setUint32(18, opts.pageSequence >>> 0, true);
  dv.setUint32(22, 0, true); // CRC placeholder
  page[26] = lacingTable.length;
  page.set(lacingTable, 27);

  let offset = headerLen;
  for (const pkt of opts.packets) {
    page.set(pkt, offset);
    offset += pkt.length;
  }

  const crc = computeOggCrc32(page);
  dv.setUint32(22, crc, true);
  return page;
}

function buildOpusHead(channels: 1 | 2, preSkip48k: number, inputSampleRate: number): Uint8Array {
  const head = new Uint8Array(19);
  const dv = new DataView(head.buffer);
  const magic = [0x4f, 0x70, 0x75, 0x73, 0x48, 0x65, 0x61, 0x64]; // "OpusHead"
  for (let i = 0; i < magic.length; i++) {
    head[i] = magic[i]!;
  }
  head[8] = 1; // Version
  head[9] = channels;
  dv.setUint16(10, preSkip48k & 0xffff, true);
  dv.setUint32(12, inputSampleRate >>> 0, true);
  dv.setInt16(16, 0, true); // Output gain
  head[18] = 0; // Channel mapping family 0
  return head;
}

function buildOpusTags(vendor = 'doravoice'): Uint8Array {
  const vendorBytes = new TextEncoder().encode(vendor);
  const tags = new Uint8Array(8 + 4 + vendorBytes.length + 4);
  const dv = new DataView(tags.buffer);
  const magic = [0x4f, 0x70, 0x75, 0x73, 0x54, 0x61, 0x67, 0x73]; // "OpusTags"
  for (let i = 0; i < magic.length; i++) {
    tags[i] = magic[i]!;
  }
  dv.setUint32(8, vendorBytes.length, true);
  tags.set(vendorBytes, 12);
  dv.setUint32(12 + vendorBytes.length, 0, true); // User comment list length = 0
  return tags;
}

function concatChunks(chunks: Uint8Array[]): Uint8Array {
  let total = 0;
  for (const c of chunks) total += c.length;
  const out = new Uint8Array(total);
  let off = 0;
  for (const c of chunks) {
    out.set(c, off);
    off += c.length;
  }
  return out;
}

export async function encodeOggOpus(
  pcm16: Int16Array,
  opts?: {
    sampleRate?: 16000 | 24000 | 48000;
    bitrate?: number;
    application?: 'voip' | 'audio';
  },
): Promise<Uint8Array> {
  const sampleRate: 16000 | 24000 | 48000 = opts?.sampleRate ?? 16000;
  if (sampleRate !== 16000 && sampleRate !== 24000 && sampleRate !== 48000) {
    throw new Error(
      `Unsupported sampleRate for OggOpus: ${String(sampleRate)} (expected 16000, 24000, or 48000)`,
    );
  }
  const bitrate = opts?.bitrate ?? (sampleRate === 48000 ? 48000 : sampleRate === 24000 ? 32000 : 24000);
  const application: 'voip' | 'audio' = opts?.application ?? (sampleRate === 48000 ? 'audio' : 'voip');
  const scale48k = 48000 / sampleRate;

  const opusMod = await import('@evan/opus');
  const encoder = new opusMod.Encoder({
    channels: 1,
    sample_rate: sampleRate,
    application,
  });
  encoder.bitrate = bitrate;
  encoder.vbr = true;

  // OPUS_GET_LOOKAHEAD = 4027 -> lookahead in input samples; OggOpus uses 48kHz clock
  let lookaheadSamples = Math.round(104 * (sampleRate / 16000));
  try {
    const lh = encoder.ctl(4027);
    if (typeof lh === 'number' && Number.isFinite(lh) && lh >= 0) {
      lookaheadSamples = lh;
    }
  } catch {
    // Keep default estimate
  }
  const preSkip48k = Math.round(lookaheadSamples * scale48k);
  const frameSamples = (sampleRate / 1000) * 20; // 20ms frame (320/480/960)

  const opusPackets: Uint8Array[] = [];
  const totalSamples = pcm16.length;

  for (let offset = 0; offset < totalSamples; offset += frameSamples) {
    const end = Math.min(offset + frameSamples, totalSamples);
    let frame: Int16Array;
    if (end - offset === frameSamples) {
      frame = pcm16.subarray(offset, end);
    } else {
      frame = new Int16Array(frameSamples);
      frame.set(pcm16.subarray(offset, end));
    }
    const frameBytes = new Uint8Array(frame.buffer, frame.byteOffset, frame.byteLength);
    opusPackets.push(encoder.encode(frameBytes));
  }

  // Feed one trailing silent frame to flush encoder lookahead delay
  const tailFrame = new Int16Array(frameSamples);
  const tailBytes = new Uint8Array(tailFrame.buffer);
  opusPackets.push(encoder.encode(tailBytes));

  const serialNumber = 0x44564f50; // "DVOP"
  const pages: Uint8Array[] = [];
  let pageSeq = 0;

  // Page 0: OpusHead (BOS)
  pages.push(
    buildOggPage({
      headerTypeFlag: 0x02,
      granulePosition: 0n,
      serialNumber,
      pageSequence: pageSeq++,
      packets: [buildOpusHead(1, preSkip48k, sampleRate)],
    }),
  );

  // Page 1: OpusTags
  pages.push(
    buildOggPage({
      headerTypeFlag: 0x00,
      granulePosition: 0n,
      serialNumber,
      pageSequence: pageSeq++,
      packets: [buildOpusTags('doravoice')],
    }),
  );

  // Audio pages: batch up to 50 packets (1s) per page, keeping segment table <= 255
  const packetsPerPage = 50;
  let encodedFrames = 0;
  let idx = 0;

  while (idx < opusPackets.length) {
    const batch: Uint8Array[] = [];
    let batchSegments = 0;

    while (idx < opusPackets.length && batch.length < packetsPerPage) {
      const pkt = opusPackets[idx]!;
      const segsNeeded = Math.floor(pkt.length / 255) + 1;
      if (batchSegments + segsNeeded > 255) {
        if (batch.length === 0) {
          throw new Error(`Opus packet too large for single page: ${pkt.length} bytes`);
        }
        break;
      }
      batch.push(pkt);
      batchSegments += segsNeeded;
      idx++;
      encodedFrames++;
    }

    const isLast = idx >= opusPackets.length;
    // RFC 7845 §4.4: 48kHz granule position; final EOS page reflects exact input sample count
    const granule48k = isLast
      ? BigInt(preSkip48k + Math.round(totalSamples * scale48k))
      : BigInt(preSkip48k + Math.round(encodedFrames * frameSamples * scale48k));

    pages.push(
      buildOggPage({
        headerTypeFlag: isLast ? 0x04 : 0x00,
        granulePosition: granule48k,
        serialNumber,
        pageSequence: pageSeq++,
        packets: batch,
      }),
    );
  }

  return concatChunks(pages);
}

interface ParsedOggStream {
  packets: Uint8Array[];
  eosGranule: bigint;
}

function parseOggPages(oggBytes: Uint8Array): ParsedOggStream {
  const packets: Uint8Array[] = [];
  let pendingChunks: Uint8Array[] = [];
  let eosGranule = -1n;
  let offset = 0;

  while (offset < oggBytes.length) {
    if (offset + 27 > oggBytes.length) {
      throw new Error(`Truncated Ogg page header at offset ${offset}`);
    }
    if (
      oggBytes[offset] !== 0x4f ||
      oggBytes[offset + 1] !== 0x67 ||
      oggBytes[offset + 2] !== 0x67 ||
      oggBytes[offset + 3] !== 0x53
    ) {
      throw new Error(`Invalid OggS magic at offset ${offset}`);
    }

    const dv = new DataView(oggBytes.buffer, oggBytes.byteOffset + offset, oggBytes.length - offset);
    const headerType = oggBytes[offset + 5]!;
    const granulePos = dv.getBigInt64(6, true);
    const expectedCrc = dv.getUint32(22, true);
    const pageSegments = oggBytes[offset + 26]!;

    const segTableStart = offset + 27;
    const payloadStart = segTableStart + pageSegments;
    if (payloadStart > oggBytes.length) {
      throw new Error(`Truncated Ogg segment table at offset ${offset}`);
    }

    let payloadLen = 0;
    for (let s = 0; s < pageSegments; s++) {
      payloadLen += oggBytes[segTableStart + s]!;
    }
    const pageEnd = payloadStart + payloadLen;
    if (pageEnd > oggBytes.length) {
      throw new Error(`Truncated Ogg page payload at offset ${offset}`);
    }

    const pageSlice = oggBytes.subarray(offset, pageEnd);
    const actualCrc = computeOggCrc32(pageSlice);
    if (actualCrc !== expectedCrc) {
      throw new Error(
        `Ogg page CRC mismatch at offset ${offset}: expected ${expectedCrc}, got ${actualCrc}`,
      );
    }

    if ((headerType & 0x04) !== 0) {
      eosGranule = granulePos;
    }

    let segOffset = payloadStart;
    let curPacketChunks = pendingChunks;
    pendingChunks = [];

    for (let s = 0; s < pageSegments; s++) {
      const segLen = oggBytes[segTableStart + s]!;
      if (segLen > 0) {
        curPacketChunks.push(oggBytes.subarray(segOffset, segOffset + segLen));
        segOffset += segLen;
      }
      if (segLen < 255) {
        packets.push(curPacketChunks.length === 1 ? curPacketChunks[0]! : concatChunks(curPacketChunks));
        curPacketChunks = [];
      }
    }

    if (curPacketChunks.length > 0) {
      pendingChunks = curPacketChunks;
    }

    offset = pageEnd;
  }

  if (pendingChunks.length > 0) {
    packets.push(concatChunks(pendingChunks));
  }

  return { packets, eosGranule };
}

function resolveNativeOpusSampleRate(inputSampleRate: number): 16000 | 24000 | 48000 {
  if (inputSampleRate >= 32000) return 48000;
  if (inputSampleRate >= 20000) return 24000;
  return 16000;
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
  const { packets, eosGranule } = parseOggPages(oggBytes);
  if (packets.length < 2) {
    throw new Error('Invalid OggOpus stream: missing OpusHead/OpusTags headers');
  }

  const head = packets[0]!;
  if (head.length < 19 || new TextDecoder().decode(head.subarray(0, 8)) !== 'OpusHead') {
    throw new Error('Invalid OggOpus stream: missing OpusHead');
  }
  const headDv = new DataView(head.buffer, head.byteOffset, head.byteLength);
  const preSkip48k = headDv.getUint16(10, true);
  const inputSampleRate = headDv.getUint32(12, true);

  const tags = packets[1]!;
  if (tags.length < 8 || new TextDecoder().decode(tags.subarray(0, 8)) !== 'OpusTags') {
    throw new Error('Invalid OggOpus stream: missing OpusTags');
  }

  const outRate: 16000 | 24000 | 48000 =
    opts?.sampleRate === 'native'
      ? resolveNativeOpusSampleRate(inputSampleRate)
      : (opts?.sampleRate ?? 16000);
  const scale48k = 48000 / outRate;

  const opusMod = await import('@evan/opus');
  const decoder = new opusMod.Decoder({ channels: 1, sample_rate: outRate });

  const decodedParts: Int16Array[] = [];
  let totalDecodedSamples = 0;
  const audioPackets = packets.slice(2);

  for (const pkt of audioPackets) {
    const pcmBytes = decoder.decode(pkt);
    const sampleCount = Math.floor(pcmBytes.byteLength / 2);
    const pcmSlice = new Int16Array(sampleCount);
    const dv = new DataView(pcmBytes.buffer, pcmBytes.byteOffset, pcmBytes.byteLength);
    for (let i = 0; i < sampleCount; i++) {
      pcmSlice[i] = dv.getInt16(i * 2, true);
    }
    decodedParts.push(pcmSlice);
    totalDecodedSamples += sampleCount;
  }

  const allPcm = new Int16Array(totalDecodedSamples);
  let writePos = 0;
  for (const part of decodedParts) {
    allPcm.set(part, writePos);
    writePos += part.length;
  }

  const preSkipOut = Math.min(allPcm.length, Math.round(preSkip48k / scale48k));
  let endSample = allPcm.length;
  if (eosGranule >= BigInt(preSkip48k)) {
    const targetSamplesOut = Math.round(Number(eosGranule - BigInt(preSkip48k)) / scale48k);
    endSample = Math.min(allPcm.length, preSkipOut + targetSamplesOut);
  }

  const trimmed = allPcm.slice(preSkipOut, Math.max(preSkipOut, endSample));
  return {
    pcm16: trimmed,
    sampleRate: outRate,
    channels: 1,
    packetCount: audioPackets.length,
  };
}

export function encodeWavPcm16(
  pcm16: Int16Array,
  sampleRate: number,
  channels: 1 | 2 = 1,
): Uint8Array {
  const bytesPerSample = 2;
  const dataBytes = pcm16.length * bytesPerSample;
  const wav = new Uint8Array(44 + dataBytes);
  const dv = new DataView(wav.buffer);

  // "RIFF"
  wav[0] = 0x52;
  wav[1] = 0x49;
  wav[2] = 0x46;
  wav[3] = 0x46;
  dv.setUint32(4, 36 + dataBytes, true);
  // "WAVE"
  wav[8] = 0x57;
  wav[9] = 0x41;
  wav[10] = 0x56;
  wav[11] = 0x45;
  // "fmt "
  wav[12] = 0x66;
  wav[13] = 0x6d;
  wav[14] = 0x74;
  wav[15] = 0x20;
  dv.setUint32(16, 16, true); // PCM chunk size
  dv.setUint16(20, 1, true); // audioFormat = 1 (PCM)
  dv.setUint16(22, channels, true);
  dv.setUint32(24, sampleRate >>> 0, true);
  dv.setUint32(28, (sampleRate * channels * bytesPerSample) >>> 0, true); // byteRate
  dv.setUint16(32, channels * bytesPerSample, true); // blockAlign
  dv.setUint16(34, 16, true); // bitsPerSample
  // "data"
  wav[36] = 0x64;
  wav[37] = 0x61;
  wav[38] = 0x74;
  wav[39] = 0x61;
  dv.setUint32(40, dataBytes, true);

  for (let i = 0; i < pcm16.length; i++) {
    dv.setInt16(44 + i * 2, pcm16[i]!, true);
  }
  return wav;
}
