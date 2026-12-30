const TARGET_SAMPLE_RATE = 16000;
const CHUNK_SAMPLES = 1600; // 100ms @ 16kHz = 3200 bytes PCM16LE

class Pcm16kProcessor extends AudioWorkletProcessor {
  constructor() {
    super();
    this._buffer = new Int16Array(CHUNK_SAMPLES);
    this._offset = 0;
    this._resampleFrac = 0;
    this._prevSample = 0;
    this._seq = 0;

    // Native-rate raw archive buffer (~100ms chunks at device hardware rate, e.g. 48kHz)
    const nativeRate = Math.max(8000, Math.round(sampleRate || TARGET_SAMPLE_RATE));
    this._rawChunkSamples = Math.max(800, Math.round(nativeRate / 10));
    this._rawBuffer = new Int16Array(this._rawChunkSamples);
    this._rawOffset = 0;
    this._rawSeq = 0;
    this._nativeRate = nativeRate;

    this.port.onmessage = (event) => {
      if (event.data && event.data.type === 'flush') {
        if (this._offset > 0) {
          this._emitChunk(this._offset);
          this._offset = 0;
        }
        if (this._rawOffset > 0) {
          this._emitRawChunk(this._rawOffset);
          this._rawOffset = 0;
        }
      }
    };
  }

  _emitChunk(sampleCount) {
    const out = this._buffer.slice(0, sampleCount);
    let sumSq = 0;
    for (let i = 0; i < out.length; i++) {
      const f = out[i] / 32768;
      sumSq += f * f;
    }
    const rmsDbfs = 20 * Math.log10(Math.sqrt(sumSq / Math.max(1, out.length)) + 1e-12);
    this._seq += 1;
    this.port.postMessage(
      {
        type: 'pcm16',
        seq: this._seq,
        buffer: out.buffer,
        rmsDbfs,
        capturedAtMs: Date.now(),
      },
      [out.buffer],
    );
  }

  _emitRawChunk(sampleCount) {
    const out = this._rawBuffer.slice(0, sampleCount);
    this._rawSeq += 1;
    this.port.postMessage(
      {
        type: 'raw_pcm16',
        seq: this._rawSeq,
        sampleRate: this._nativeRate,
        buffer: out.buffer,
      },
      [out.buffer],
    );
  }

  process(inputs) {
    const input = inputs[0];
    if (!input || input.length === 0) return true;
    const channel = input[0];
    if (!channel || channel.length === 0) return true;

    const inputRate = sampleRate || TARGET_SAMPLE_RATE;
    const ratio = inputRate / TARGET_SAMPLE_RATE;

    // 1. Capture untouched native-rate PCM16 for high-fidelity 48kHz Opus archival
    for (let i = 0; i < channel.length; i++) {
      const clamped = Math.max(-1, Math.min(1, channel[i]));
      this._rawBuffer[this._rawOffset++] = clamped < 0 ? clamped * 32768 : clamped * 32767;
      if (this._rawOffset >= this._rawChunkSamples) {
        this._emitRawChunk(this._rawChunkSamples);
        this._rawOffset = 0;
      }
    }

    // 2. Emit 16kHz PCM16 for low-latency live ASR streaming
    if (Math.abs(ratio - 1) < 0.001) {
      for (let i = 0; i < channel.length; i++) {
        const clamped = Math.max(-1, Math.min(1, channel[i]));
        this._buffer[this._offset++] = clamped < 0 ? clamped * 32768 : clamped * 32767;
        if (this._offset >= CHUNK_SAMPLES) {
          this._emitChunk(CHUNK_SAMPLES);
          this._offset = 0;
        }
      }
      return true;
    }

    let pos = this._resampleFrac;
    while (pos < channel.length) {
      const idx = Math.floor(pos);
      const frac = pos - idx;
      const s0 = idx === 0 && pos < 1 ? this._prevSample : channel[idx];
      const s1 = idx + 1 < channel.length ? channel[idx + 1] : channel[channel.length - 1];
      const sample = s0 + (s1 - s0) * frac;
      const clamped = Math.max(-1, Math.min(1, sample));
      this._buffer[this._offset++] = clamped < 0 ? clamped * 32768 : clamped * 32767;
      if (this._offset >= CHUNK_SAMPLES) {
        this._emitChunk(CHUNK_SAMPLES);
        this._offset = 0;
      }
      pos += ratio;
    }

    this._resampleFrac = pos - channel.length;
    this._prevSample = channel[channel.length - 1];
    return true;
  }
}

registerProcessor('pcm-16k-processor', Pcm16kProcessor);
