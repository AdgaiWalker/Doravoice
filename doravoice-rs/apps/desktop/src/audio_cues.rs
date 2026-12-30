// Adapted from cjpais/Handy (MIT) — low-latency rodio audio cues + mute toggle.

use rodio::source::{SineWave, Source};
use rodio::{OutputStream, Sink};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioCueKind {
    Start,
    Complete,
    Cancel,
    Fallback,
}

/// Non-blocking `rodio` synthesized audio cue player.
///
/// Degrades gracefully to a silent no-op in headless/CI environments with no audio output device.
pub struct AudioCuePlayer {
    enabled: Arc<AtomicBool>,
    tx: Option<SyncSender<AudioCueKind>>,
}

impl AudioCuePlayer {
    pub fn new(initial_enabled: bool) -> Self {
        let enabled = Arc::new(AtomicBool::new(initial_enabled));
        let (tx, rx) = mpsc::sync_channel::<AudioCueKind>(16);

        let spawned = thread::Builder::new()
            .name("dv-audio-cues".to_string())
            .spawn(move || {
                // Lazy-init OutputStream inside worker thread (`OutputStream` may be `!Send`).
                let mut stream: Option<(OutputStream, rodio::OutputStreamHandle)> = None;
                let mut probed = false;

                while let Ok(kind) = rx.recv() {
                    if !probed {
                        probed = true;
                        match OutputStream::try_default() {
                            Ok(pair) => stream = Some(pair),
                            Err(err) => {
                                tracing::debug!(
                                    "audio cue output unavailable (graceful no-op): {err}"
                                );
                                stream = None;
                            }
                        }
                    }

                    let Some((_, handle)) = &stream else {
                        continue;
                    };
                    let Ok(sink) = Sink::try_new(handle) else {
                        continue;
                    };
                    enqueue_cue_tones(&sink, kind);
                    sink.detach();
                }
            });

        Self {
            enabled,
            tx: spawned.ok().map(|_| tx),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Release);
    }

    pub fn toggle(&self) -> bool {
        let prev = self.enabled.fetch_xor(true, Ordering::AcqRel);
        !prev
    }

    pub fn play(&self, kind: AudioCueKind) {
        if !self.is_enabled() {
            return;
        }
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(kind);
        }
    }
}

fn enqueue_cue_tones(sink: &Sink, kind: AudioCueKind) {
    match kind {
        AudioCueKind::Start => {
            // Crisp single short cue (<= 40ms) matching WeChat Voice Input restraint.
            sink.append(tone(784.00, 36, 0.11)); // G5
        }
        AudioCueKind::Complete => {
            // Gentle soft drop confirmation.
            sink.append(tone(987.77, 48, 0.11)); // B5
        }
        AudioCueKind::Cancel => {
            // Intentional silence on cancel/accidental tap.
        }
        AudioCueKind::Fallback => {
            // Soft single low notification instead of harsh triple beep.
            sink.append(tone(523.25, 45, 0.09)); // C5
        }
    }
}

fn tone(freq_hz: f32, dur_ms: u64, gain: f32) -> impl Source<Item = f32> + Send {
    SineWave::new(freq_hz)
        .take_duration(Duration::from_millis(dur_ms))
        .fade_in(Duration::from_millis(5))
        .amplify(gain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_cue_player_toggles_and_degrades_gracefully() {
        let player = AudioCuePlayer::new(true);
        assert!(player.is_enabled());
        player.play(AudioCueKind::Start);
        assert!(!player.toggle());
        assert!(!player.is_enabled());
        player.play(AudioCueKind::Cancel);
        assert!(player.toggle());
        assert!(player.is_enabled());
        player.play(AudioCueKind::Complete);
        player.play(AudioCueKind::Fallback);
    }
}
