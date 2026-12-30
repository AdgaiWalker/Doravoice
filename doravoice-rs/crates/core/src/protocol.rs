// Adapted from cjpais/Handy (MIT) — engine_supervisor framed binary IPC protocol.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::io::{self, Read, Write};
use thiserror::Error;

pub const MAX_JSON_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_PCM_BYTES: usize = 1_073_741_824;
pub const MAX_FRAME_BYTES: usize = MAX_JSON_BYTES + MAX_PCM_BYTES;

#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("unexpected EOF mid-frame")]
    UnexpectedEof,
    #[error("invalid frame: {0}")]
    InvalidFrame(String),
    #[error("frame exceeds maximum size ({size} > {max})")]
    Oversize { size: usize, max: usize },
    #[error("JSON codec error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("I/O error: {0}")]
    Io(#[from] io::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerEngineKind {
    SpeechSwift,
    SherpaOnnx,
    Stub,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum WorkerRequest {
    Ping {
        id: String,
    },
    Warmup {
        id: String,
        engine: WorkerEngineKind,
        model_dir: Option<String>,
        cpu_only: bool,
    },
    Transcribe {
        id: String,
        engine: WorkerEngineKind,
        model_dir: Option<String>,
        sample_rate: u32,
        language: Option<String>,
        hotwords: Vec<String>,
        cpu_only: bool,
    },
    Shutdown {
        id: String,
    },
}

impl WorkerRequest {
    pub fn id(&self) -> &str {
        match self {
            Self::Ping { id }
            | Self::Warmup { id, .. }
            | Self::Transcribe { id, .. }
            | Self::Shutdown { id } => id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerResponse {
    pub id: String,
    pub ok: bool,
    pub status: String,
    pub text: Option<String>,
    pub segments: Vec<WorkerSegment>,
    pub latency_ms: u64,
    pub engine_used: String,
    pub error: Option<String>,
}

pub fn encode_frame_bytes<T: Serialize>(
    header: &T,
    pcm_f32: &[f32],
) -> Result<Vec<u8>, ProtocolError> {
    let json_bytes = serde_json::to_vec(header)?;
    if json_bytes.is_empty() {
        return Err(ProtocolError::InvalidFrame(
            "json header cannot be empty".to_string(),
        ));
    }
    if json_bytes.len() > MAX_JSON_BYTES {
        return Err(ProtocolError::Oversize {
            size: json_bytes.len(),
            max: MAX_JSON_BYTES,
        });
    }
    let pcm_bytes_len = pcm_f32
        .len()
        .checked_mul(4)
        .ok_or(ProtocolError::Oversize {
            size: usize::MAX,
            max: MAX_PCM_BYTES,
        })?;
    if pcm_bytes_len > MAX_PCM_BYTES {
        return Err(ProtocolError::Oversize {
            size: pcm_bytes_len,
            max: MAX_PCM_BYTES,
        });
    }

    let mut out = Vec::with_capacity(8 + json_bytes.len() + pcm_bytes_len);
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(pcm_bytes_len as u32).to_le_bytes());
    for &sample in pcm_f32 {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    Ok(out)
}

pub fn write_frame<W: Write, T: Serialize>(
    writer: &mut W,
    header: &T,
    pcm_f32: &[f32],
) -> Result<(), ProtocolError> {
    let json_bytes = serde_json::to_vec(header)?;
    if json_bytes.is_empty() {
        return Err(ProtocolError::InvalidFrame(
            "json header cannot be empty".to_string(),
        ));
    }
    if json_bytes.len() > MAX_JSON_BYTES {
        return Err(ProtocolError::Oversize {
            size: json_bytes.len(),
            max: MAX_JSON_BYTES,
        });
    }
    let pcm_bytes_len = pcm_f32
        .len()
        .checked_mul(4)
        .ok_or(ProtocolError::Oversize {
            size: usize::MAX,
            max: MAX_PCM_BYTES,
        })?;
    if pcm_bytes_len > MAX_PCM_BYTES {
        return Err(ProtocolError::Oversize {
            size: pcm_bytes_len,
            max: MAX_PCM_BYTES,
        });
    }

    writer.write_all(&(json_bytes.len() as u32).to_le_bytes())?;
    writer.write_all(&json_bytes)?;
    writer.write_all(&(pcm_bytes_len as u32).to_le_bytes())?;
    for &sample in pcm_f32 {
        writer.write_all(&sample.to_le_bytes())?;
    }
    writer.flush()?;
    Ok(())
}

/// Reads a single framed message from `reader`.
/// - Clean EOF before the first byte of `json_len` returns `Ok(None)`.
/// - EOF mid-frame returns `Err(ProtocolError::UnexpectedEof)`.
pub fn read_frame<R: Read, T: DeserializeOwned>(
    reader: &mut R,
) -> Result<Option<(T, Vec<f32>)>, ProtocolError> {
    let mut len_buf = [0u8; 4];
    let mut read_first = 0usize;
    while read_first < 4 {
        match reader.read(&mut len_buf[read_first..]) {
            Ok(0) => {
                if read_first == 0 {
                    return Ok(None);
                }
                return Err(ProtocolError::UnexpectedEof);
            }
            Ok(n) => read_first += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(ProtocolError::Io(e)),
        }
    }

    let json_len = u32::from_le_bytes(len_buf) as usize;
    if json_len == 0 {
        return Err(ProtocolError::InvalidFrame(
            "json_len cannot be 0".to_string(),
        ));
    }
    if json_len > MAX_JSON_BYTES {
        return Err(ProtocolError::Oversize {
            size: json_len,
            max: MAX_JSON_BYTES,
        });
    }

    let mut json_buf = vec![0u8; json_len];
    read_exact_or_eof(reader, &mut json_buf)?;
    let header: T = serde_json::from_slice(&json_buf)?;

    let mut pcm_len_buf = [0u8; 4];
    read_exact_or_eof(reader, &mut pcm_len_buf)?;
    let pcm_len = u32::from_le_bytes(pcm_len_buf) as usize;
    if pcm_len > MAX_PCM_BYTES {
        return Err(ProtocolError::Oversize {
            size: pcm_len,
            max: MAX_PCM_BYTES,
        });
    }
    if pcm_len % 4 != 0 {
        return Err(ProtocolError::InvalidFrame(format!(
            "pcm_len ({pcm_len}) must be a multiple of 4"
        )));
    }

    let mut pcm_bytes = vec![0u8; pcm_len];
    read_exact_or_eof(reader, &mut pcm_bytes)?;
    let pcm_f32: Vec<f32> = pcm_bytes
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect();

    Ok(Some((header, pcm_f32)))
}

fn read_exact_or_eof<R: Read>(reader: &mut R, buf: &mut [u8]) -> Result<(), ProtocolError> {
    let mut pos = 0usize;
    while pos < buf.len() {
        match reader.read(&mut buf[pos..]) {
            Ok(0) => return Err(ProtocolError::UnexpectedEof),
            Ok(n) => pos += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(ProtocolError::Io(e)),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn framed_binary_roundtrip_and_clean_eof() {
        let mut wire = Vec::new();
        let req1 = WorkerRequest::Ping {
            id: "req_1".to_string(),
        };
        let req2 = WorkerRequest::Transcribe {
            id: "req_2".to_string(),
            engine: WorkerEngineKind::SpeechSwift,
            model_dir: Some("/opt/models/qwen3-asr".to_string()),
            sample_rate: 16_000,
            language: Some("zh".to_string()),
            hotwords: vec!["Qwen".to_string(), "DoraVoice".to_string()],
            cpu_only: false,
        };
        let pcm = vec![0.25f32, -0.5, 0.75, 0.0];

        write_frame(&mut wire, &req1, &[]).unwrap();
        write_frame(&mut wire, &req2, &pcm).unwrap();

        let mut cursor = Cursor::new(wire);
        let (r1, p1): (WorkerRequest, Vec<f32>) = read_frame(&mut cursor).unwrap().unwrap();
        assert_eq!(r1, req1);
        assert!(p1.is_empty());

        let (r2, p2): (WorkerRequest, Vec<f32>) = read_frame(&mut cursor).unwrap().unwrap();
        assert_eq!(r2, req2);
        assert_eq!(p2, pcm);

        // Clean EOF after last frame -> Ok(None)
        let eof: Option<(WorkerRequest, Vec<f32>)> = read_frame(&mut cursor).unwrap();
        assert!(eof.is_none());
    }

    #[test]
    fn mid_frame_eof_and_oversize_and_misaligned_pcm_are_rejected() {
        // 1. Mid-frame EOF (only 2 bytes of json_len)
        let mut cur_short_hdr = Cursor::new(vec![0x04u8, 0x00]);
        assert!(matches!(
            read_frame::<_, WorkerRequest>(&mut cur_short_hdr),
            Err(ProtocolError::UnexpectedEof)
        ));

        // 2. Mid-frame EOF in payload
        let mut frame = encode_frame_bytes(
            &WorkerRequest::Ping {
                id: "1".to_string(),
            },
            &[0.1, 0.2],
        )
        .unwrap();
        frame.pop();
        let mut cur_trunc = Cursor::new(frame);
        assert!(matches!(
            read_frame::<_, WorkerRequest>(&mut cur_trunc),
            Err(ProtocolError::UnexpectedEof)
        ));

        // 3. Oversize json_len
        let mut oversize_hdr = Vec::new();
        oversize_hdr.extend_from_slice(&((MAX_JSON_BYTES as u32) + 1).to_le_bytes());
        let mut cur_over = Cursor::new(oversize_hdr);
        assert!(matches!(
            read_frame::<_, WorkerRequest>(&mut cur_over),
            Err(ProtocolError::Oversize { .. })
        ));

        // 4. Zero json_len
        let mut zero_hdr = Cursor::new(0u32.to_le_bytes());
        assert!(matches!(
            read_frame::<_, WorkerRequest>(&mut zero_hdr),
            Err(ProtocolError::InvalidFrame(_))
        ));

        // 5. Misaligned pcm_len (% 4 != 0)
        let json = br#"{"op":"ping","id":"x"}"#;
        let mut bad_pcm = Vec::new();
        bad_pcm.extend_from_slice(&(json.len() as u32).to_le_bytes());
        bad_pcm.extend_from_slice(json);
        bad_pcm.extend_from_slice(&5u32.to_le_bytes());
        bad_pcm.extend_from_slice(&[0u8; 5]);
        let mut cur_bad_pcm = Cursor::new(bad_pcm);
        assert!(matches!(
            read_frame::<_, WorkerRequest>(&mut cur_bad_pcm),
            Err(ProtocolError::InvalidFrame(_))
        ));
    }
}
