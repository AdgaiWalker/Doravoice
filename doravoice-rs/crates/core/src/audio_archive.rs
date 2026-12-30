use serde::{Deserialize, Serialize};
use std::io::Cursor;
use symphonia::core::audio::sample::Sample;
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureApplication {
    Audio,
    Voip,
}

pub const CANONICAL_ARCHIVE_BITRATE_BPS: u32 = 48_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureProfile {
    pub sample_rate: u32,
    pub bitrate: u32,
    pub application: CaptureApplication,
    pub noise_suppression: bool,
    pub auto_gain_control: bool,
    pub echo_cancellation: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_sample_rate: Option<u32>,
}

impl Default for CaptureProfile {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            bitrate: CANONICAL_ARCHIVE_BITRATE_BPS,
            application: CaptureApplication::Audio,
            noise_suppression: false,
            auto_gain_control: false,
            echo_cancellation: false,
            source_sample_rate: None,
        }
    }
}

impl CaptureProfile {
    pub fn validate_archive_invariants(&self) -> Result<(), AudioArchiveError> {
        if self.sample_rate != 48_000
            || self.bitrate != 48_000
            || self.application != CaptureApplication::Audio
            || self.noise_suppression
            || self.auto_gain_control
            || self.echo_cancellation
        {
            return Err(AudioArchiveError::InvalidCaptureProfile);
        }
        Ok(())
    }
}

#[derive(Debug, Error)]
pub enum AudioArchiveError {
    #[error("capture profile violates 48kHz/48kbps/audio/no-DSP archive invariant")]
    InvalidCaptureProfile,
    #[error("invalid OggS page at offset {offset}: {reason}")]
    InvalidOggPage { offset: usize, reason: String },
    #[error("Ogg page CRC32 mismatch at offset {offset}: expected 0x{expected:08x}, got 0x{actual:08x}")]
    OggCrcMismatch {
        offset: usize,
        expected: u32,
        actual: u32,
    },
    #[error("invalid OggOpus stream: {0}")]
    InvalidOggOpus(String),
    #[error("invalid WAV stream: {0}")]
    InvalidWav(String),
    #[error("audio decode failed: {0}")]
    DecodeFailed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OggOpusInfo {
    pub version: u8,
    pub channels: u8,
    pub pre_skip_48k: u16,
    pub input_sample_rate: u32,
    pub output_gain_q78: i16,
    pub vendor: String,
    pub audio_packet_count: usize,
    pub eos_granule: Option<i64>,
}

const fn build_ogg_crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut r = (i as u32) << 24;
        let mut j = 0;
        while j < 8 {
            if (r & 0x8000_0000) != 0 {
                r = (r << 1) ^ 0x04c1_1db7;
            } else {
                r <<= 1;
            }
            j += 1;
        }
        table[i] = r;
        i += 1;
    }
    table
}

const OGG_CRC_TABLE: [u32; 256] = build_ogg_crc_table();

pub fn compute_ogg_crc32(page_bytes: &[u8]) -> u32 {
    let mut crc = 0u32;
    for (idx, &b) in page_bytes.iter().enumerate() {
        let byte = if (22..=25).contains(&idx) { 0 } else { b };
        let table_idx = (((crc >> 24) as u8) ^ byte) as usize;
        crc = (crc << 8) ^ OGG_CRC_TABLE[table_idx];
    }
    crc
}

pub fn validate_ogg_opus(bytes: &[u8]) -> Result<OggOpusInfo, AudioArchiveError> {
    if bytes.is_empty() {
        return Err(AudioArchiveError::InvalidOggOpus("empty stream".to_string()));
    }

    let mut packets: Vec<Vec<u8>> = Vec::new();
    let mut pending: Vec<u8> = Vec::new();
    let mut eos_granule: Option<i64> = None;
    let mut offset = 0usize;

    while offset < bytes.len() {
        if offset + 27 > bytes.len() {
            return Err(AudioArchiveError::InvalidOggPage {
                offset,
                reason: "truncated Ogg page header".to_string(),
            });
        }
        if &bytes[offset..offset + 4] != b"OggS" {
            return Err(AudioArchiveError::InvalidOggPage {
                offset,
                reason: "missing OggS magic".to_string(),
            });
        }
        if bytes[offset + 4] != 0 {
            return Err(AudioArchiveError::InvalidOggPage {
                offset,
                reason: format!("unsupported stream_structure_version {}", bytes[offset + 4]),
            });
        }

        let header_type = bytes[offset + 5];
        let granule_pos = i64::from_le_bytes(bytes[offset + 6..offset + 14].try_into().unwrap());
        let expected_crc =
            u32::from_le_bytes(bytes[offset + 22..offset + 26].try_into().unwrap());
        let page_segments = bytes[offset + 26] as usize;

        let seg_table_start = offset + 27;
        let payload_start = seg_table_start + page_segments;
        if payload_start > bytes.len() {
            return Err(AudioArchiveError::InvalidOggPage {
                offset,
                reason: "truncated Ogg segment table".to_string(),
            });
        }

        let payload_len: usize = bytes[seg_table_start..payload_start]
            .iter()
            .map(|&x| x as usize)
            .sum();
        let page_end = payload_start + payload_len;
        if page_end > bytes.len() {
            return Err(AudioArchiveError::InvalidOggPage {
                offset,
                reason: "truncated Ogg page payload".to_string(),
            });
        }

        let actual_crc = compute_ogg_crc32(&bytes[offset..page_end]);
        if actual_crc != expected_crc {
            return Err(AudioArchiveError::OggCrcMismatch {
                offset,
                expected: expected_crc,
                actual: actual_crc,
            });
        }

        if (header_type & 0x04) != 0 {
            eos_granule = Some(granule_pos);
        }

        let mut seg_off = payload_start;
        for &seg_len_u8 in &bytes[seg_table_start..payload_start] {
            let seg_len = seg_len_u8 as usize;
            if seg_len > 0 {
                pending.extend_from_slice(&bytes[seg_off..seg_off + seg_len]);
                seg_off += seg_len;
            }
            if seg_len < 255 {
                packets.push(std::mem::take(&mut pending));
            }
        }

        offset = page_end;
    }

    if !pending.is_empty() {
        packets.push(pending);
    }

    if packets.len() < 2 {
        return Err(AudioArchiveError::InvalidOggOpus(
            "missing OpusHead / OpusTags header packets".to_string(),
        ));
    }

    let head = &packets[0];
    if head.len() < 19 || &head[0..8] != b"OpusHead" {
        return Err(AudioArchiveError::InvalidOggOpus(
            "packet 0 is not a valid OpusHead".to_string(),
        ));
    }
    let version = head[8];
    if (version & 0xF0) != 0 || version == 0 {
        return Err(AudioArchiveError::InvalidOggOpus(format!(
            "unsupported OpusHead version {version}"
        )));
    }
    let channels = head[9];
    if channels == 0 || channels > 2 {
        return Err(AudioArchiveError::InvalidOggOpus(format!(
            "unsupported channel count {channels}"
        )));
    }
    let pre_skip_48k = u16::from_le_bytes([head[10], head[11]]);
    let input_sample_rate = u32::from_le_bytes([head[12], head[13], head[14], head[15]]);
    let output_gain_q78 = i16::from_le_bytes([head[16], head[17]]);

    let tags = &packets[1];
    if tags.len() < 16 || &tags[0..8] != b"OpusTags" {
        return Err(AudioArchiveError::InvalidOggOpus(
            "packet 1 is not a valid OpusTags".to_string(),
        ));
    }
    let vendor_len = u32::from_le_bytes([tags[8], tags[9], tags[10], tags[11]]) as usize;
    if 12 + vendor_len + 4 > tags.len() {
        return Err(AudioArchiveError::InvalidOggOpus(
            "truncated OpusTags vendor string".to_string(),
        ));
    }
    let vendor = String::from_utf8_lossy(&tags[12..12 + vendor_len]).into_owned();

    let audio_packet_count = packets[2..].iter().filter(|p| !p.is_empty()).count();
    if audio_packet_count == 0 {
        return Err(AudioArchiveError::InvalidOggOpus(
            "OggOpus stream contains zero non-empty audio packets".to_string(),
        ));
    }
    let Some(eos) = eos_granule else {
        return Err(AudioArchiveError::InvalidOggOpus(
            "OggOpus stream missing EOS page flag".to_string(),
        ));
    };
    if eos <= i64::from(pre_skip_48k) {
        return Err(AudioArchiveError::InvalidOggOpus(format!(
            "OggOpus EOS granule ({eos}) does not exceed pre-skip ({pre_skip_48k})"
        )));
    }

    Ok(OggOpusInfo {
        version,
        channels,
        pre_skip_48k,
        input_sample_rate,
        output_gain_q78,
        vendor,
        audio_packet_count,
        eos_granule,
    })
}

/// Builds a valid Ogg page with RFC 3533 CRC32 checksum.
pub fn build_ogg_page(
    header_type_flag: u8,
    granule_position: i64,
    serial_number: u32,
    page_sequence: u32,
    packets: &[&[u8]],
) -> Result<Vec<u8>, AudioArchiveError> {
    let mut lacing = Vec::new();
    let mut payload_len = 0usize;
    for pkt in packets {
        payload_len += pkt.len();
        let mut rem = pkt.len();
        while rem >= 255 {
            lacing.push(255u8);
            rem -= 255;
        }
        lacing.push(rem as u8);
    }
    if lacing.len() > 255 {
        return Err(AudioArchiveError::InvalidOggOpus(format!(
            "Ogg page segment count exceeded 255: {}",
            lacing.len()
        )));
    }

    let header_len = 27 + lacing.len();
    let mut page = Vec::with_capacity(header_len + payload_len);
    page.extend_from_slice(b"OggS");
    page.push(0);
    page.push(header_type_flag);
    page.extend_from_slice(&granule_position.to_le_bytes());
    page.extend_from_slice(&serial_number.to_le_bytes());
    page.extend_from_slice(&page_sequence.to_le_bytes());
    page.extend_from_slice(&[0u8; 4]); // CRC placeholder
    page.push(lacing.len() as u8);
    page.extend_from_slice(&lacing);
    for pkt in packets {
        page.extend_from_slice(pkt);
    }
    let crc = compute_ogg_crc32(&page);
    page[22..26].copy_from_slice(&crc.to_le_bytes());
    Ok(page)
}

pub fn build_opus_head(channels: u8, pre_skip_48k: u16, input_sample_rate: u32) -> [u8; 19] {
    let mut head = [0u8; 19];
    head[0..8].copy_from_slice(b"OpusHead");
    head[8] = 1;
    head[9] = channels;
    head[10..12].copy_from_slice(&pre_skip_48k.to_le_bytes());
    head[12..16].copy_from_slice(&input_sample_rate.to_le_bytes());
    head[16..18].copy_from_slice(&0i16.to_le_bytes());
    head[18] = 0;
    head
}

pub fn build_opus_tags(vendor: &str) -> Vec<u8> {
    let vb = vendor.as_bytes();
    let mut tags = Vec::with_capacity(8 + 4 + vb.len() + 4);
    tags.extend_from_slice(b"OpusTags");
    tags.extend_from_slice(&(vb.len() as u32).to_le_bytes());
    tags.extend_from_slice(vb);
    tags.extend_from_slice(&0u32.to_le_bytes());
    tags
}

pub fn wrap_opus_packets_in_ogg(
    packets: &[&[u8]],
    channels: u8,
    pre_skip_48k: u16,
    input_sample_rate: u32,
    eos_granule: i64,
    vendor: &str,
) -> Result<Vec<u8>, AudioArchiveError> {
    let serial = 0x4456_4f50u32; // "DVOP"
    let head = build_opus_head(channels, pre_skip_48k, input_sample_rate);
    let tags = build_opus_tags(vendor);
    let mut out = Vec::new();
    out.extend_from_slice(&build_ogg_page(0x02, 0, serial, 0, &[&head])?);
    out.extend_from_slice(&build_ogg_page(0x00, 0, serial, 1, &[&tags])?);
    out.extend_from_slice(&build_ogg_page(0x04, eos_granule, serial, 2, packets)?);
    Ok(out)
}

pub fn encode_wav_pcm16(samples: &[i16], sample_rate: u32, channels: u16) -> Vec<u8> {
    let bytes_per_sample = 2u32;
    let data_bytes = (samples.len() as u32) * bytes_per_sample;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    wav.extend_from_slice(b"WAVE");
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&channels.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * u32::from(channels) * bytes_per_sample).to_le_bytes());
    wav.extend_from_slice(&(channels * 2).to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        wav.extend_from_slice(&s.to_le_bytes());
    }
    wav
}

pub fn decode_wav_pcm16(bytes: &[u8]) -> Result<(Vec<i16>, u32, u16), AudioArchiveError> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(AudioArchiveError::InvalidWav(
            "missing RIFF/WAVE header".to_string(),
        ));
    }
    let mut pos = 12usize;
    let mut sample_rate = 0u32;
    let mut channels = 0u16;
    let mut audio_format = 0u16;
    let mut bits_per_sample = 0u16;
    let mut data_slice: Option<&[u8]> = None;

    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        pos += 8;
        if pos + size > bytes.len() {
            break;
        }
        if id == b"fmt " && size >= 16 {
            audio_format = u16::from_le_bytes([bytes[pos], bytes[pos + 1]]);
            channels = u16::from_le_bytes([bytes[pos + 2], bytes[pos + 3]]);
            sample_rate = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap());
            bits_per_sample = u16::from_le_bytes([bytes[pos + 14], bytes[pos + 15]]);
        } else if id == b"data" {
            data_slice = Some(&bytes[pos..pos + size]);
        }
        pos += size + (size % 2);
    }

    let data = data_slice.ok_or_else(|| AudioArchiveError::InvalidWav("missing data chunk".to_string()))?;
    if audio_format != 1 || bits_per_sample != 16 || sample_rate == 0 || channels == 0 {
        return Err(AudioArchiveError::InvalidWav(format!(
            "unsupported WAV fmt: format={audio_format} bits={bits_per_sample} sr={sample_rate} ch={channels}"
        )));
    }
    let samples = data
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect();
    Ok((samples, sample_rate, channels))
}

#[derive(Debug, Clone)]
pub struct DecodedAudio {
    pub mono_f32: Vec<f32>,
    pub sample_rate: u32,
    pub source_channels: usize,
}

/// Pure-Rust linear resampler (single source of truth across core, gateway, and dictation).
pub fn resample_linear_mono(samples: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if samples.is_empty() || src_rate == dst_rate || src_rate == 0 {
        return samples.to_vec();
    }
    let out_len = ((samples.len() as f64 * f64::from(dst_rate)) / f64::from(src_rate))
        .round()
        .max(1.0) as usize;
    let mut out = Vec::with_capacity(out_len);
    let ratio = samples.len() as f64 / out_len as f64;
    for i in 0..out_len {
        let pos = i as f64 * ratio;
        let idx = pos.floor() as usize;
        let frac = (pos - idx as f64) as f32;
        let a = samples.get(idx).copied().unwrap_or(0.0);
        let b = samples
            .get((idx + 1).min(samples.len() - 1))
            .copied()
            .unwrap_or(a);
        out.push(a + (b - a) * frac);
    }
    out
}

/// Encodes PCM audio into canonical 48 kHz mono 48 kbps OggOpus for immutable archival.
pub fn encode_canonical_48k_ogg_opus(
    samples: &[f32],
    source_sample_rate: u32,
) -> Result<Vec<u8>, AudioArchiveError> {
    encode_pcm_f32_to_ogg_opus(samples, source_sample_rate, CANONICAL_ARCHIVE_BITRATE_BPS)
}

/// Validates both OggOpus framing/CRC/EOS invariants AND actual Opus packet playability.
pub fn validate_playable_ogg_opus(bytes: &[u8]) -> Result<(OggOpusInfo, DecodedAudio), AudioArchiveError> {
    let info = validate_ogg_opus(bytes)?;
    let decoded = decode_ogg_opus_to_mono_f32(bytes)?;
    if decoded.mono_f32.is_empty() {
        return Err(AudioArchiveError::InvalidOggOpus(
            "OggOpus decoded to zero audio samples".to_string(),
        ));
    }
    Ok((info, decoded))
}

/// Pure-Rust RFC 7845 multi-page OggOpus encoder (48 kHz mono, 20 ms frames, zero C deps).
pub fn encode_pcm_f32_to_ogg_opus(
    samples: &[f32],
    sample_rate: u32,
    bitrate_bps: u32,
) -> Result<Vec<u8>, AudioArchiveError> {
    if samples.is_empty() || sample_rate == 0 {
        return Err(AudioArchiveError::InvalidOggOpus(
            "cannot encode empty PCM audio".to_string(),
        ));
    }

    let pcm_48k = resample_linear_mono(samples, sample_rate, 48_000);
    let mut encoder = opus1::OpusEncoder::new(
        opus1::SampleRate::Hz48000,
        opus1::Channels::Mono,
        opus1::Application::Audio,
    )
    .map_err(|e| AudioArchiveError::InvalidOggOpus(format!("opus encoder init failed: {e}")))?;
    let clamped_bps = bitrate_bps.clamp(12_000, 128_000);
    if let Some(nz) = std::num::NonZeroU32::new(clamped_bps) {
        encoder.set_bitrate(opus1::Bitrate::BitsPerSecond(nz));
    }
    encoder.set_vbr(true);

    let pre_skip = encoder.lookahead().min(u16::MAX as usize) as u16;
    let serial = 0x4456_4f50u32; // "DVOP"
    let head = build_opus_head(1, pre_skip, sample_rate);
    let tags = build_opus_tags("doravoice-opus1");

    let mut out = Vec::new();
    out.extend_from_slice(&build_ogg_page(0x02, 0, serial, 0, &[&head])?);
    out.extend_from_slice(&build_ogg_page(0x00, 0, serial, 1, &[&tags])?);

    const FRAME_SIZE_48K: usize = 960; // 20ms @ 48kHz
    const PACKETS_PER_PAGE: usize = 50; // ~1s per Ogg page
    let total_input_samples = pcm_48k.len();
    let padded_len = total_input_samples + pre_skip as usize;
    let mut padded = Vec::with_capacity(padded_len + FRAME_SIZE_48K);
    padded.extend_from_slice(&pcm_48k);
    padded.resize(padded_len, 0.0f32);

    let mut packets_buf: Vec<Vec<u8>> = Vec::with_capacity(PACKETS_PER_PAGE);
    let mut enc_scratch = [0u8; 4000];
    let mut page_seq: u32 = 2;
    let mut granule_pos: i64 = 0;

    let total_frames = (padded.len() + FRAME_SIZE_48K - 1) / FRAME_SIZE_48K;
    for frame_idx in 0..total_frames {
        let start = frame_idx * FRAME_SIZE_48K;
        let end = (start + FRAME_SIZE_48K).min(padded.len());
        let mut frame = [0.0f32; FRAME_SIZE_48K];
        frame[..end - start].copy_from_slice(&padded[start..end]);

        let encoded_len = encoder
            .encode(&frame, FRAME_SIZE_48K, &mut enc_scratch)
            .map_err(|e| AudioArchiveError::InvalidOggOpus(format!("opus encode failed: {e}")))?;
        packets_buf.push(enc_scratch[..encoded_len].to_vec());
        granule_pos += FRAME_SIZE_48K as i64;

        let is_last = frame_idx + 1 == total_frames;
        let approx_bytes: usize = packets_buf.iter().map(|p| p.len()).sum();
        if is_last || packets_buf.len() >= PACKETS_PER_PAGE || approx_bytes >= 32 * 1024 {
            let final_granule = if is_last {
                (total_input_samples as i64) + i64::from(pre_skip)
            } else {
                granule_pos
            };
            let refs: Vec<&[u8]> = packets_buf.iter().map(|p| p.as_slice()).collect();
            let flag = if is_last { 0x04 } else { 0x00 };
            out.extend_from_slice(&build_ogg_page(flag, final_granule, serial, page_seq, &refs)?);
            page_seq += 1;
            packets_buf.clear();
        }
    }

    Ok(out)
}

/// Extracts `(OggOpusInfo, audio_packets)` from a validated OggOpus byte stream.
fn extract_ogg_opus_packets(bytes: &[u8]) -> Result<(OggOpusInfo, Vec<Vec<u8>>), AudioArchiveError> {
    let info = validate_ogg_opus(bytes)?;
    let mut packets: Vec<Vec<u8>> = Vec::new();
    let mut pending: Vec<u8> = Vec::new();
    let mut offset = 0usize;

    while offset < bytes.len() {
        let page_segments = bytes[offset + 26] as usize;
        let seg_table_start = offset + 27;
        let payload_start = seg_table_start + page_segments;
        let payload_len: usize = bytes[seg_table_start..payload_start]
            .iter()
            .map(|&x| x as usize)
            .sum();
        let page_end = payload_start + payload_len;

        let mut seg_off = payload_start;
        for &seg_len_u8 in &bytes[seg_table_start..payload_start] {
            let seg_len = seg_len_u8 as usize;
            if seg_len > 0 {
                pending.extend_from_slice(&bytes[seg_off..seg_off + seg_len]);
                seg_off += seg_len;
            }
            if seg_len < 255 {
                packets.push(std::mem::take(&mut pending));
            }
        }
        offset = page_end;
    }
    if !pending.is_empty() {
        packets.push(pending);
    }

    let audio_packets = if packets.len() > 2 {
        packets.into_iter().skip(2).collect()
    } else {
        Vec::new()
    };
    Ok((info, audio_packets))
}

/// Pure-Rust OggOpus decoder (48 kHz mono f32 output, pre-skip & EOS granule trimmed).
pub fn decode_ogg_opus_to_mono_f32(bytes: &[u8]) -> Result<DecodedAudio, AudioArchiveError> {
    let (info, audio_packets) = extract_ogg_opus_packets(bytes)?;
    let channels_enum = if info.channels == 2 {
        opus1::Channels::Stereo
    } else {
        opus1::Channels::Mono
    };
    let source_channels = usize::from(info.channels);

    let mut decoder = opus1::OpusDecoder::new(opus1::SampleRate::Hz48000, channels_enum)
        .map_err(|e| AudioArchiveError::DecodeFailed(format!("opus decoder init failed: {e}")))?;

    const MAX_FRAME_48K: usize = 5760; // 120ms @ 48kHz
    let mut pcm_buf = vec![0.0f32; MAX_FRAME_48K * source_channels];
    let mut mono_f32 = Vec::new();

    for pkt in &audio_packets {
        if pkt.is_empty() {
            continue;
        }
        let max_samples = decoder
            .nb_samples(pkt)
            .unwrap_or(960)
            .clamp(120, MAX_FRAME_48K);
        let decoded_per_ch = decoder
            .decode(pkt, max_samples, &mut pcm_buf[..max_samples * source_channels])
            .map_err(|e| AudioArchiveError::DecodeFailed(format!("opus decode failed: {e}")))?;
        if source_channels == 1 {
            mono_f32.extend_from_slice(&pcm_buf[..decoded_per_ch]);
        } else {
            for frame in pcm_buf[..decoded_per_ch * source_channels].chunks_exact(source_channels) {
                let sum: f32 = frame.iter().copied().sum();
                mono_f32.push(sum / (source_channels as f32));
            }
        }
    }

    let skip = (info.pre_skip_48k as usize).min(mono_f32.len());
    if skip > 0 {
        mono_f32.drain(..skip);
    }
    if let Some(eos) = info.eos_granule {
        let valid_len = (eos - i64::from(info.pre_skip_48k)).max(0) as usize;
        if valid_len > 0 && valid_len < mono_f32.len() {
            mono_f32.truncate(valid_len);
        }
    }

    Ok(DecodedAudio {
        mono_f32,
        sample_rate: 48_000,
        source_channels,
    })
}

/// Pure-Rust audio decoder via `opus1` (`.opus`/OggOpus) and Symphonia (`.wav`, `.ogg`, `.m4a`, `.mp4`), downmixing to mono f32.
pub fn decode_audio_bytes_to_mono_f32(
    bytes: &[u8],
    extension_hint: Option<&str>,
) -> Result<DecodedAudio, AudioArchiveError> {
    if bytes.starts_with(b"OggS") && validate_ogg_opus(bytes).is_ok() {
        return decode_ogg_opus_to_mono_f32(bytes);
    }
    let cursor = Cursor::new(bytes.to_vec());
    let mss = MediaSourceStream::new(Box::new(cursor), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = extension_hint {
        let trimmed = ext.trim().trim_start_matches('.');
        if !trimmed.is_empty() {
            hint.with_extension(trimmed);
        }
    }

    let mut format = symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| AudioArchiveError::DecodeFailed(e.to_string()))?;

    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| AudioArchiveError::DecodeFailed("no audio track".to_string()))?;

    let track_id = track.id;
    let audio_params = track
        .codec_params
        .as_ref()
        .and_then(|cp| cp.audio())
        .ok_or_else(|| AudioArchiveError::DecodeFailed("missing audio codec parameters".to_string()))?;

    let sample_rate = audio_params.sample_rate.unwrap_or(16_000);
    let source_channels = audio_params
        .channels
        .as_ref()
        .map(|c| c.count())
        .unwrap_or(1)
        .max(1);

    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(audio_params, &AudioDecoderOptions::default())
        .map_err(|e| AudioArchiveError::DecodeFailed(e.to_string()))?;

    let mut mono_f32 = Vec::new();
    let mut interleaved = Vec::<f32>::new();

    loop {
        let packet = match format.next_packet() {
            Ok(Some(pkt)) => pkt,
            Ok(None) => break,
            Err(SymphoniaError::ResetRequired) => break,
            Err(e) => return Err(AudioArchiveError::DecodeFailed(e.to_string())),
        };
        if packet.track_id != track_id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(audio_buf) => {
                let ch = audio_buf.spec().channels().count().max(1);
                let total = audio_buf.samples_interleaved();
                interleaved.resize(total, f32::MID);
                audio_buf.copy_to_slice_interleaved(&mut interleaved);
                for frame in interleaved.chunks_exact(ch) {
                    let sum: f32 = frame.iter().copied().sum();
                    mono_f32.push(sum / (ch as f32));
                }
            }
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(SymphoniaError::IoError(_)) => continue,
            Err(e) => return Err(AudioArchiveError::DecodeFailed(e.to_string())),
        }
    }

    Ok(DecodedAudio {
        mono_f32,
        sample_rate,
        source_channels,
    })
}

pub fn f32_to_i16_pcm(samples: &[f32]) -> Vec<i16> {
    samples
        .iter()
        .map(|&s| {
            let clamped = s.clamp(-1.0, 1.0);
            (clamped * 32767.0).round() as i16
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_profile_enforces_48khz_48kbps_audio_no_dsp() {
        let p = CaptureProfile::default();
        assert_eq!(p.sample_rate, 48_000);
        assert_eq!(p.bitrate, 48_000);
        assert_eq!(p.application, CaptureApplication::Audio);
        assert!(!p.noise_suppression);
        assert!(!p.auto_gain_control);
        assert!(!p.echo_cancellation);
        p.validate_archive_invariants().unwrap();
    }

    #[test]
    fn ogg_opus_validator_accepts_valid_pages_and_rejects_disguised_or_corrupt_bytes() {
        let fake_pkt = [0xF8u8, 0xFF, 0xFE, 0x01, 0x02];
        let ogg = wrap_opus_packets_in_ogg(&[&fake_pkt], 1, 312, 48_000, 1272, "doravoice")
            .unwrap();
        let info = validate_ogg_opus(&ogg).unwrap();
        assert_eq!(info.version, 1);
        assert_eq!(info.channels, 1);
        assert_eq!(info.pre_skip_48k, 312);
        assert_eq!(info.input_sample_rate, 48_000);
        assert_eq!(info.vendor, "doravoice");
        assert_eq!(info.audio_packet_count, 1);
        assert_eq!(info.eos_granule, Some(1272));

        // Corrupt a byte in page payload -> CRC mismatch
        let mut bad_crc = ogg.clone();
        let last = bad_crc.len() - 1;
        bad_crc[last] ^= 0xFF;
        assert!(matches!(
            validate_ogg_opus(&bad_crc),
            Err(AudioArchiveError::OggCrcMismatch { .. })
        ));

        // Disguised WAV rejected
        let wav = encode_wav_pcm16(&[100, -100, 200, -200], 16_000, 1);
        assert!(validate_ogg_opus(&wav).is_err());
    }

    #[test]
    fn wav_roundtrip_and_symphonia_decode_work_pure_rust() {
        let samples: Vec<i16> = (0..1600)
            .map(|i| ((i as f32 * 0.05).sin() * 12000.0) as i16)
            .collect();
        let wav = encode_wav_pcm16(&samples, 16_000, 1);
        let (dec_i16, sr, ch) = decode_wav_pcm16(&wav).unwrap();
        assert_eq!(sr, 16_000);
        assert_eq!(ch, 1);
        assert_eq!(dec_i16, samples);

        let decoded = decode_audio_bytes_to_mono_f32(&wav, Some("wav")).unwrap();
        assert_eq!(decoded.sample_rate, 16_000);
        assert_eq!(decoded.source_channels, 1);
        assert_eq!(decoded.mono_f32.len(), samples.len());
    }

    #[test]
    fn pure_rust_ogg_opus_multipage_roundtrip_preserves_duration_and_signal() {
        // 3.2s @ 48kHz -> 160 Opus frames -> 4 Ogg audio pages
        let pcm: Vec<f32> = (0..153_600)
            .map(|i| 0.35 * (i as f32 * 0.04).sin())
            .collect();
        let ogg = encode_pcm_f32_to_ogg_opus(&pcm, 48_000, 48_000).unwrap();
        let info = validate_ogg_opus(&ogg).unwrap();
        assert_eq!(info.channels, 1);
        assert_eq!(info.input_sample_rate, 48_000);
        assert!(info.audio_packet_count >= 160);

        let dec = decode_audio_bytes_to_mono_f32(&ogg, Some("opus")).unwrap();
        assert_eq!(dec.sample_rate, 48_000);
        assert_eq!(dec.source_channels, 1);
        let diff = (dec.mono_f32.len() as isize - pcm.len() as isize).abs();
        assert!(diff <= 4, "unexpected decoded length diff: {diff}");

        let rms: f32 = (dec.mono_f32.iter().map(|s| s * s).sum::<f32>()
            / dec.mono_f32.len() as f32)
            .sqrt();
        assert!(rms > 0.15, "decoded Opus audio energy too low: rms={rms}");
    }

    #[test]
    fn validate_ogg_opus_rejects_zero_audio_packets_and_missing_eos() {
        let serial = 0x1122_3344u32;
        let head = build_opus_head(1, 312, 48_000);
        let tags = build_opus_tags("test");

        // Header-only stream with EOS but zero audio packets -> rejected
        let mut zero_audio = Vec::new();
        zero_audio.extend_from_slice(&build_ogg_page(0x02, 0, serial, 0, &[&head]).unwrap());
        zero_audio.extend_from_slice(&build_ogg_page(0x04, 0, serial, 1, &[&tags]).unwrap());
        assert!(validate_ogg_opus(&zero_audio).is_err());

        // Stream with 1 audio packet but missing EOS flag (0x00 instead of 0x04) -> rejected
        let mut no_eos = Vec::new();
        no_eos.extend_from_slice(&build_ogg_page(0x02, 0, serial, 0, &[&head]).unwrap());
        no_eos.extend_from_slice(&build_ogg_page(0x00, 0, serial, 1, &[&tags]).unwrap());
        no_eos.extend_from_slice(&build_ogg_page(0x00, 960, serial, 2, &[&[0xf8, 0xff, 0xfe]]).unwrap());
        assert!(validate_ogg_opus(&no_eos).is_err());
    }
}
