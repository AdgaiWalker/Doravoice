use serde::{Deserialize, Serialize};

/// WeChat-parity onset pre-roll protection (prevents clipping the first syllable).
pub const VAD_PRE_ROLL_MS: usize = 150;
/// WeChat-parity tail retention protection (prevents clipping final vowels/particles).
pub const VAD_END_PADDING_MS: usize = 480;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AdaptiveVadConfig {
    pub frame_ms: usize,
    pub snr_margin_db: f64,
    pub min_threshold_db: f64,
    pub quiet_global_rms_floor_db: f64,
    pub quiet_peak_floor_db: f64,
    pub min_active_frames: usize,
    pub min_active_ratio: f64,
}

impl Default for AdaptiveVadConfig {
    fn default() -> Self {
        Self {
            frame_ms: 20,
            snr_margin_db: 8.0,
            min_threshold_db: -58.0,
            quiet_global_rms_floor_db: -52.0,
            quiet_peak_floor_db: -30.0,
            min_active_frames: 5,
            min_active_ratio: 0.05,
        }
    }
}

/// Unified VAD config for quiet / whisper speech mode (prevents global floor from rejecting whispers).
pub fn quiet_whisper_vad_config() -> AdaptiveVadConfig {
    AdaptiveVadConfig {
        snr_margin_db: 6.0,
        min_threshold_db: -62.0,
        quiet_global_rms_floor_db: -64.0,
        quiet_peak_floor_db: -60.0,
        min_active_frames: 4,
        min_active_ratio: 0.04,
        ..AdaptiveVadConfig::default()
    }
}

/// Shared SSOT speech floor for both live rolling preview gating and hands-free auto-stop.
fn shared_live_speech_floor_dbfs(quiet_whisper: bool) -> f32 {
    if quiet_whisper {
        -61.0
    } else {
        -48.0
    }
}

/// SSOT speech floor for live rolling preview gating.
pub fn preview_speech_floor_dbfs(quiet_whisper: bool) -> f32 {
    shared_live_speech_floor_dbfs(quiet_whisper)
}

/// SSOT silence floor for hands-free locked auto-stop countdown.
pub fn silence_auto_stop_floor_dbfs(quiet_whisper: bool) -> f32 {
    shared_live_speech_floor_dbfs(quiet_whisper)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VadReport {
    pub sample_rate: u32,
    pub duration_s: f64,
    pub global_rms_db: f64,
    pub peak_db: f64,
    pub noise_floor_db: f64,
    pub adaptive_threshold_db: f64,
    pub total_frames: usize,
    pub active_frames: usize,
    pub active_ratio: f64,
    pub has_speech: bool,
    pub reason: String,
}

fn linear_to_db(v: f64) -> f64 {
    if v <= 1e-6 {
        -120.0
    } else {
        20.0 * v.log10()
    }
}

/// Analyze 16-bit mono PCM using adaptive 10th-percentile noise floor + SNR margin.
/// Fixes the brittle hardcoded -38 dBFS gate that sat right on top of normal -38.4 dBFS speech.
pub fn analyze_pcm_i16(samples: &[i16], sample_rate: u32, cfg: &AdaptiveVadConfig) -> VadReport {
    if samples.is_empty() || sample_rate == 0 {
        return VadReport {
            sample_rate,
            duration_s: 0.0,
            global_rms_db: -120.0,
            peak_db: -120.0,
            noise_floor_db: -120.0,
            adaptive_threshold_db: cfg.min_threshold_db,
            total_frames: 0,
            active_frames: 0,
            active_ratio: 0.0,
            has_speech: false,
            reason: "empty_audio".to_string(),
        };
    }

    let mut global_sq = 0.0f64;
    let mut peak = 0.0f64;
    for &s in samples {
        let v = (s as f64) / 32768.0;
        global_sq += v * v;
        if v.abs() > peak {
            peak = v.abs();
        }
    }
    let global_rms_db = linear_to_db((global_sq / samples.len() as f64).sqrt());
    let peak_db = linear_to_db(peak);

    let frame_len = ((sample_rate as usize) * cfg.frame_ms / 1000).max(1);
    let mut frame_dbs = Vec::with_capacity(samples.len() / frame_len + 1);
    for chunk in samples.chunks_exact(frame_len) {
        let mut f_sq = 0.0f64;
        for &s in chunk {
            let v = (s as f64) / 32768.0;
            f_sq += v * v;
        }
        frame_dbs.push(linear_to_db((f_sq / frame_len as f64).sqrt()));
    }

    let mut sorted = frame_dbs.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let p10_idx = ((sorted.len() as f64) * 0.10).floor() as usize;
    let noise_floor_db = sorted.get(p10_idx).copied().unwrap_or(-120.0);

    // Require BOTH above dynamic noise floor AND above hard minimum acoustic floor.
    let adaptive_threshold_db = (noise_floor_db + cfg.snr_margin_db).max(cfg.min_threshold_db);
    let active_frames = frame_dbs
        .iter()
        .filter(|&&db| db > adaptive_threshold_db)
        .count();
    let total_frames = frame_dbs.len();
    let active_ratio = if total_frames == 0 {
        0.0
    } else {
        active_frames as f64 / total_frames as f64
    };

    // Guard against near-silent room-tone recordings (e.g. utt_d2b47dc5385b at -53.7 dBFS global RMS)
    // without dropping soft speech or utterances that contain long thinking pauses.
    let is_too_quiet =
        global_rms_db < cfg.quiet_global_rms_floor_db && peak_db < cfg.quiet_peak_floor_db;
    let ratio_ok = active_ratio >= cfg.min_active_ratio
        || active_frames >= cfg.min_active_frames.saturating_mul(3);
    let has_speech = !is_too_quiet && active_frames >= cfg.min_active_frames && ratio_ok;

    let reason = if is_too_quiet {
        "global_rms_below_quiet_floor".to_string()
    } else if active_frames < cfg.min_active_frames {
        "too_few_active_frames".to_string()
    } else if !ratio_ok {
        "active_ratio_below_threshold".to_string()
    } else {
        "speech_detected".to_string()
    };

    VadReport {
        sample_rate,
        duration_s: samples.len() as f64 / sample_rate as f64,
        global_rms_db,
        peak_db,
        noise_floor_db,
        adaptive_threshold_db,
        total_frames,
        active_frames,
        active_ratio,
        has_speech,
        reason,
    }
}

/// Minimal RIFF/WAVE PCM16 reader (zero external crate dependency).
pub fn analyze_wav_bytes(bytes: &[u8], cfg: &AdaptiveVadConfig) -> Result<VadReport, String> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("invalid_wav_header".to_string());
    }
    let mut pos = 12usize;
    let mut sample_rate = 0u32;
    let mut bits_per_sample = 0u16;
    let mut data_slice: &[u8] = &[];
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]]) as usize;
        pos += 8;
        if pos + size > bytes.len() {
            break;
        }
        if id == b"fmt " && size >= 16 {
            sample_rate = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]]);
            bits_per_sample = u16::from_le_bytes([bytes[pos + 14], bytes[pos + 15]]);
        } else if id == b"data" {
            data_slice = &bytes[pos..pos + size];
        }
        pos += size + (size % 2);
    }
    if sample_rate == 0 || bits_per_sample != 16 || data_slice.is_empty() {
        return Err("unsupported_wav_format".to_string());
    }
    let samples: Vec<i16> = data_slice
        .chunks_exact(2)
        .map(|b| i16::from_le_bytes([b[0], b[1]]))
        .collect();
    Ok(analyze_pcm_i16(&samples, sample_rate, cfg))
}

/// Trims leading/trailing silence for ASR input while expanding speech boundaries
/// backward by `pre_roll_ms` and forward by `end_padding_ms` (never mutates archive audio).
pub fn trim_speech_with_padding(
    samples: &[f32],
    sample_rate: u32,
    cfg: &AdaptiveVadConfig,
    pre_roll_ms: usize,
    end_padding_ms: usize,
) -> Vec<f32> {
    if samples.is_empty() || sample_rate == 0 {
        return Vec::new();
    }
    let frame_len = ((sample_rate as usize) * cfg.frame_ms.max(1) / 1000).max(1);
    if samples.len() <= frame_len * 2 {
        return samples.to_vec();
    }

    let mut frame_dbs = Vec::with_capacity(samples.len() / frame_len + 1);
    for chunk in samples.chunks_exact(frame_len) {
        let mut f_sq = 0.0f64;
        for &s in chunk {
            let v = s as f64;
            f_sq += v * v;
        }
        frame_dbs.push(linear_to_db((f_sq / frame_len as f64).sqrt()));
    }

    if frame_dbs.is_empty() {
        return samples.to_vec();
    }

    let mut sorted = frame_dbs.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let p10_idx = ((sorted.len() as f64) * 0.10).floor() as usize;
    let noise_floor_db = sorted.get(p10_idx).copied().unwrap_or(-120.0);
    let threshold_db = (noise_floor_db + cfg.snr_margin_db).max(cfg.min_threshold_db);

    let first_active = frame_dbs.iter().position(|&db| db > threshold_db);
    let last_active = frame_dbs.iter().rposition(|&db| db > threshold_db);
    let (Some(first_idx), Some(last_idx)) = (first_active, last_active) else {
        return samples.to_vec();
    };

    let pre_samples = (sample_rate as usize) * pre_roll_ms / 1000;
    let tail_samples = (sample_rate as usize) * end_padding_ms / 1000;
    let start_sample = (first_idx * frame_len).saturating_sub(pre_samples);
    let end_sample = ((last_idx + 1) * frame_len)
        .saturating_add(tail_samples)
        .min(samples.len());

    if start_sample >= end_sample {
        return samples.to_vec();
    }
    samples[start_sample..end_sample].to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vad_pre_roll_150ms_and_tail_padding_480ms_preserve_speech_edges() {
        let sr = 16_000u32;
        // 1.0s silence + 0.4s speech tone + 1.0s silence = 2.4s total (38,400 samples)
        let mut buf = vec![0.0001f32; sr as usize * 2 + (sr as usize * 4 / 10)];
        let speech_start = sr as usize; // 1.0s
        let speech_end = speech_start + (sr as usize * 4 / 10); // 1.4s
        for (i, slot) in buf[speech_start..speech_end].iter_mut().enumerate() {
            let t = i as f32 / sr as f32;
            *slot = 0.25 * (2.0 * std::f32::consts::PI * 300.0 * t).sin();
        }

        let trimmed = trim_speech_with_padding(
            &buf,
            sr,
            &AdaptiveVadConfig::default(),
            VAD_PRE_ROLL_MS,
            VAD_END_PADDING_MS,
        );
        // Expected span: [1.0 - 0.15, 1.4 + 0.48] = [0.85s, 1.88s] => 1.03s = ~16,480 samples
        let expected_len = (sr as usize * (400 + VAD_PRE_ROLL_MS + VAD_END_PADDING_MS)) / 1000;
        let diff = (trimmed.len() as isize - expected_len as isize).abs();
        assert!(
            diff <= 640,
            "trimmed len {} deviated from expected {} by {} samples",
            trimmed.len(),
            expected_len,
            diff
        );
        // Verify edges don't panic on short/all-silence inputs
        assert_eq!(
            trim_speech_with_padding(&[0.0; 100], sr, &AdaptiveVadConfig::default(), 150, 480).len(),
            100
        );
        assert!(trim_speech_with_padding(&[], sr, &AdaptiveVadConfig::default(), 150, 480).is_empty());
    }

    #[test]
    fn vad_accepts_soft_speech_with_long_pause_and_rejects_room_tone() {
        let sr = 16_000u32;
        let cfg = AdaptiveVadConfig::default();

        // 2s near-silent room tone (~ -54 dBFS) must be rejected.
        let room_tone = vec![65i16; sr as usize * 2];
        let rt_rep = analyze_pcm_i16(&room_tone, sr, &cfg);
        assert!(!rt_rep.has_speech, "room tone should be rejected: {rt_rep:?}");

        // 6s silence + 0.8s soft speech (~ -28 dBFS peak) must be accepted.
        let mut soft_paused = vec![10i16; sr as usize * 6 + (sr as usize * 8 / 10)];
        let start = sr as usize * 6;
        let amp = (32768.0 * 10f32.powf(-28.0 / 20.0)) as f32;
        for (i, slot) in soft_paused[start..].iter_mut().enumerate() {
            let t = i as f32 / sr as f32;
            *slot = (amp * (2.0 * std::f32::consts::PI * 260.0 * t).sin()) as i16;
        }
        let sp_rep = analyze_pcm_i16(&soft_paused, sr, &cfg);
        assert!(sp_rep.has_speech, "soft paused speech should pass: {sp_rep:?}");
    }

    #[test]
    fn quiet_whisper_vad_accepts_minus_57dbfs_global_rms_that_normal_mode_rejects() {
        let sr = 16_000u32;
        // 500ms silence + 500ms -54 dBFS peak tone => ~ -57 dBFS global RMS
        let mut whisper = vec![0i16; sr as usize];
        let amp = (32768.0 * 10f32.powf(-54.0 / 20.0)) as f32;
        for (i, slot) in whisper[sr as usize / 2..].iter_mut().enumerate() {
            let t = i as f32 / sr as f32;
            *slot = (amp * (2.0 * std::f32::consts::PI * 280.0 * t).sin()) as i16;
        }
        let normal_rep = analyze_pcm_i16(&whisper, sr, &AdaptiveVadConfig::default());
        let quiet_rep = analyze_pcm_i16(&whisper, sr, &quiet_whisper_vad_config());
        assert!(!normal_rep.has_speech, "normal mode should reject -57 dBFS whisper");
        assert!(quiet_rep.has_speech, "quiet whisper mode must accept -57 dBFS whisper: {quiet_rep:?}");
    }
}
