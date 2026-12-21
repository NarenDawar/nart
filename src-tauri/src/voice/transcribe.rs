//! Turning recorded speech into text on this computer with whisper.cpp
//! (whisper-rs). The model is loaded on first use and dropped after
//! `IDLE_UNLOAD` with nothing asked of it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::Once;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

/// How long the model may sit unused before it is unloaded.
pub const IDLE_UNLOAD: Duration = Duration::from_secs(120);
/// Whisper's sample rate: 16 kHz mono.
pub const SAMPLE_RATE: u32 = 16_000;

/// How often the idle watcher looks.
const WATCH_EVERY: Duration = Duration::from_secs(15);
/// Shortest clip worth running the model on: 0.3 s.
const MIN_SAMPLES: usize = (SAMPLE_RATE as usize * 3) / 10;
/// Peak below this counts as silence.
const SILENCE_PEAK: f32 = 0.01;
/// Segments Whisper itself rates as more likely silence than speech are
/// dropped: on room noise it otherwise invents text such as "Thank you."
/// (often in a random language).
const NO_SPEECH_MAX: f32 = 0.6;

const MSG_LOAD_FAILED: &str =
    "Nart couldn't open the speech model. Try downloading it again in Settings > Voice.";
const MSG_RUN_FAILED: &str = "Nart couldn't turn that into text.";

struct Loaded {
    ctx: WhisperContext,
    path: PathBuf,
    last_used: Instant,
}

#[derive(Default)]
pub struct Transcriber {
    loaded: Mutex<Option<Loaded>>,
    watcher_running: AtomicBool,
}

impl Transcriber {
    /// 16 kHz mono f32 samples -> text. Loads the model from `model_path` if
    /// not loaded (or loaded from a different path).
    pub async fn transcribe(
        self: &Arc<Self>,
        model_path: PathBuf,
        samples: Vec<f32>,
    ) -> Result<String, String> {
        if is_too_quiet(&samples) {
            return Ok(String::new());
        }
        install_logging();
        let this = Arc::clone(self);
        let path = model_path.clone();
        let out = tokio::task::spawn_blocking(move || this.transcribe_blocking(&path, &samples))
            .await
            .map_err(|e| {
                crate::log_error!("speech transcription task failed: {e}");
                MSG_RUN_FAILED.to_string()
            })?;
        {
            let slot = self.loaded.lock().unwrap_or_else(|e| e.into_inner());
            if slot.is_some() {
                self.ensure_watcher();
            }
        }
        out
    }

    /// Drops the loaded model now (app exit, delete all data).
    pub fn unload_now(&self) {
        self.loaded.lock().unwrap_or_else(|e| e.into_inner()).take();
    }

    fn transcribe_blocking(&self, model_path: &Path, samples: &[f32]) -> Result<String, String> {
        let mut slot = self.loaded.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_none_or(|l| l.path != model_path) {
            match WhisperContext::new_with_params(model_path, WhisperContextParameters::default()) {
                Ok(ctx) => {
                    *slot = Some(Loaded {
                        ctx,
                        path: model_path.to_path_buf(),
                        last_used: Instant::now(),
                    });
                }
                Err(e) => {
                    crate::log_error!(
                        "could not load the speech model {}: {e:?}",
                        model_path.display()
                    );
                    return Err(MSG_LOAD_FAILED.to_string());
                }
            }
        }
        let loaded = slot.as_mut().expect("loaded above");
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_language(Some("auto"));
        params.set_translate(false);
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(8) as i32;
        params.set_n_threads(threads);
        params.set_no_timestamps(true);
        params.set_suppress_blank(true);
        params.set_suppress_nst(true);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);

        let run = (|| -> Result<String, whisper_rs::WhisperError> {
            let mut state = loaded.ctx.create_state()?;
            state.full(params, samples)?;
            let segments: Vec<String> = state
                .as_iter()
                .filter(|s| is_speech(s.no_speech_probability()))
                .map(|s| s.to_string())
                .collect();
            Ok(clean_text(&segments))
        })();
        loaded.last_used = Instant::now();
        match run {
            Ok(text) => Ok(text),
            Err(e) => {
                crate::log_error!("speech transcription failed: {e:?}");
                Err(MSG_RUN_FAILED.to_string())
            }
        }
    }

    fn ensure_watcher(self: &Arc<Self>) {
        if self
            .watcher_running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return;
        }
        let this = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(WATCH_EVERY).await;
                if this.unload_if_idle() {
                    break;
                }
            }
        });
    }

    /// Drops the model after `IDLE_UNLOAD` unused. Returns true when nothing is
    /// loaded any more, so the watcher can end. The flag is cleared under the
    /// same lock `transcribe` takes to start a watcher, so no new load can
    /// slip between the check and the watcher ending.
    fn unload_if_idle(&self) -> bool {
        let mut slot = self.loaded.lock().unwrap_or_else(|e| e.into_inner());
        let done = match slot.as_ref() {
            None => true,
            Some(loaded) if loaded.last_used.elapsed() >= IDLE_UNLOAD => {
                *slot = None;
                true
            }
            Some(_) => false,
        };
        if done {
            self.watcher_running.store(false, Ordering::SeqCst);
        }
        done
    }
}

static LOGGING: Once = Once::new();

fn install_logging() {
    LOGGING.call_once(whisper_rs::install_logging_hooks);
}

/// Whether a clip is too short (under 0.3 s) or too quiet (peak under 0.01)
/// to be worth running through the model.
pub fn is_too_quiet(samples: &[f32]) -> bool {
    if samples.len() < MIN_SAMPLES {
        return true;
    }
    let peak = samples.iter().fold(0.0_f32, |peak, s| peak.max(s.abs()));
    peak < SILENCE_PEAK
}

/// Whether a segment with this no-speech probability is kept.
pub fn is_speech(no_speech_probability: f32) -> bool {
    no_speech_probability <= NO_SPEECH_MAX
}

/// Joins the segments into one line, dropping Whisper's bracketed
/// placeholders (`[BLANK_AUDIO]`, `(silence)`, `[Music]`) and extra spaces.
pub fn clean_text(segments: &[String]) -> String {
    let kept: Vec<&str> = segments
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && !is_bracketed(s))
        .collect();
    kept.join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_bracketed(s: &str) -> bool {
    (s.starts_with('[') && s.ends_with(']')) || (s.starts_with('(') && s.ends_with(')'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_and_silent_clips_are_too_quiet() {
        assert!(is_too_quiet(&[]));
        // 0.2 s even when loud: under 0.3 s.
        assert!(is_too_quiet(&vec![0.5; 3200]));
        // 1 s of silence.
        assert!(is_too_quiet(&vec![0.0; 16_000]));
        // 1 s of quiet noise.
        assert!(is_too_quiet(&vec![0.005; 16_000]));
        // 1 s with a loud part.
        assert!(!is_too_quiet(&vec![0.5; 16_000]));
    }

    #[test]
    fn likely_silence_segments_are_dropped() {
        assert!(is_speech(0.05));
        assert!(is_speech(0.6));
        assert!(!is_speech(0.61));
        assert!(!is_speech(0.95));
    }

    #[test]
    fn clean_text_drops_bracketed_placeholders_and_normalises_spaces() {
        let segments = [
            " Hello there.".to_string(),
            " [BLANK_AUDIO]".to_string(),
            "(wind)".to_string(),
            "  How   are you? ".to_string(),
        ];
        assert_eq!(clean_text(&segments), "Hello there. How are you?");
        assert_eq!(
            clean_text(&["[BLANK_AUDIO]".into(), "(silence)".into()]),
            ""
        );
        assert_eq!(clean_text(&[]), "");
    }

    #[tokio::test]
    #[ignore = "needs the downloaded speech model in NART_SPEECH_MODEL"]
    async fn transcribes_a_wav() {
        let model = PathBuf::from(
            std::env::var("NART_SPEECH_MODEL").expect("set NART_SPEECH_MODEL to the model path"),
        );
        let wav_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fox.wav");
        let bytes = std::fs::read(&wav_path).unwrap();
        let at = bytes
            .windows(4)
            .position(|w| w == b"data")
            .expect("a data chunk");
        let len = u32::from_le_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
        let (pairs, _) = bytes[at + 8..at + 8 + len].as_chunks::<2>();
        let samples: Vec<f32> = pairs
            .iter()
            .map(|b| f32::from(i16::from_le_bytes(*b)) / 32768.0)
            .collect();

        let transcriber = Arc::new(Transcriber::default());
        let text = transcriber
            .transcribe(model, samples)
            .await
            .expect("transcription works");
        assert!(
            text.to_lowercase().contains("quick brown fox"),
            "unexpected text: {text:?}"
        );
    }
}
