//! Recording from a microphone with cpal. The audio lives in memory only,
//! is averaged to mono and resampled to 16 kHz for the speech model.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const MAX_SECONDS: u32 = 120;
pub const NO_DEVICE: &str =
    "Nart can't find a microphone. Plug one in or pick one in Settings > Voice.";
pub const BUSY: &str = "Nart couldn't use the microphone. Another app may be holding it, or Windows may be blocking it (Settings > Privacy & security > Microphone).";

/// How often a level reading is sent while recording.
const TICK: Duration = Duration::from_millis(100);
/// How long `start` waits for the device thread to open the microphone.
const OPEN_TIMEOUT: Duration = Duration::from_secs(5);

/// Names of the host's input devices, in order, without duplicates.
pub fn list_devices() -> Vec<String> {
    let host = cpal::default_host();
    let Ok(devices) = host.input_devices() else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for device in devices {
        let Ok(desc) = device.description() else {
            continue;
        };
        let name = desc.name().to_string();
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

fn device_name(device: &cpal::Device) -> Option<String> {
    device.description().ok().map(|d| d.name().to_string())
}

fn pick_device(host: &cpal::Host, wanted: &str) -> Option<cpal::Device> {
    if !wanted.is_empty()
        && let Ok(devices) = host.input_devices()
    {
        for device in devices {
            if device_name(&device).as_deref() == Some(wanted) {
                return Some(device);
            }
        }
    }
    host.default_input_device()
}

enum Signal {
    Stop(Sender<(Vec<f32>, bool)>),
    Cancel,
}

struct Active {
    tx: Arc<Sender<Signal>>,
    running: Arc<AtomicBool>,
}

#[derive(Default)]
pub struct Recorder {
    inner: Mutex<Option<Active>>,
}

impl Recorder {
    /// Starts recording from `device_name`, or the host default when it is
    /// empty or not found. `on_level` gets the RMS since the last tick (0..1)
    /// about every 100 ms; `on_limit` runs once when `MAX_SECONDS` is reached.
    pub fn start(
        &self,
        device_name: &str,
        on_level: Box<dyn Fn(f32) + Send>,
        on_limit: Box<dyn Fn() + Send>,
    ) -> Result<(), String> {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let cmd_tx = Arc::new(cmd_tx);
        let running = Arc::new(AtomicBool::new(true));
        {
            let mut slot = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if slot.is_some() {
                return Err("Nart is already listening.".to_string());
            }
            *slot = Some(Active {
                tx: Arc::clone(&cmd_tx),
                running: Arc::clone(&running),
            });
        }

        let (open_tx, open_rx) = mpsc::channel::<Result<(), String>>();
        let wanted = device_name.to_string();
        let running_thread = Arc::clone(&running);
        std::thread::spawn(move || {
            run(wanted, cmd_rx, open_tx, running_thread, on_level, on_limit);
        });

        let opened = match open_rx.recv_timeout(OPEN_TIMEOUT) {
            Ok(res) => res,
            Err(_) => {
                let _ = cmd_tx.send(Signal::Cancel);
                let mut slot = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                if slot.as_ref().is_some_and(|a| Arc::ptr_eq(&a.tx, &cmd_tx)) {
                    *slot = None;
                }
                return Err(BUSY.to_string());
            }
        };
        match opened {
            Ok(()) => Ok(()),
            Err(msg) => {
                let mut slot = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                if slot.as_ref().is_some_and(|a| Arc::ptr_eq(&a.tx, &cmd_tx)) {
                    *slot = None;
                }
                Err(msg)
            }
        }
    }

    /// Stops recording and returns 16 kHz mono samples and whether the limit
    /// was reached. The samples are gone from here.
    pub fn stop(&self) -> Result<(Vec<f32>, bool), String> {
        let active = {
            let mut slot = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            slot.take()
        };
        let Some(active) = active else {
            return Err("Nothing is being recorded.".to_string());
        };
        let (reply_tx, reply_rx) = mpsc::channel();
        if active.tx.send(Signal::Stop(reply_tx)).is_err() {
            return Err("Nothing is being recorded.".to_string());
        }
        reply_rx
            .recv()
            .map_err(|_| "Nothing is being recorded.".to_string())
    }

    /// Stops recording and drops the audio. Does nothing when idle.
    pub fn cancel(&self) {
        let active = {
            let mut slot = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            slot.take()
        };
        if let Some(active) = active {
            let _ = active.tx.send(Signal::Cancel);
        }
    }

    pub fn is_recording(&self) -> bool {
        let slot = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        slot.as_ref()
            .is_some_and(|a| a.running.load(Ordering::SeqCst))
    }
}

fn run(
    wanted: String,
    cmd_rx: Receiver<Signal>,
    open_tx: Sender<Result<(), String>>,
    running: Arc<AtomicBool>,
    on_level: Box<dyn Fn(f32) + Send>,
    on_limit: Box<dyn Fn() + Send>,
) {
    let buffer = Arc::new(Mutex::new(Vec::<f32>::new()));
    let (stream, rate) = match open_stream(&wanted, Arc::clone(&buffer)) {
        Ok(opened) => opened,
        Err(msg) => {
            let _ = open_tx.send(Err(msg));
            return;
        }
    };
    if open_tx.send(Ok(())).is_err() {
        // `start` gave up waiting: drop the stream and buffer.
        return;
    }

    let limit_samples = u64::from(rate) * u64::from(MAX_SECONDS);
    let mut stream = Some(stream);
    let mut limit_reached = false;
    let mut level_start = 0usize;

    loop {
        if !limit_reached {
            match cmd_rx.recv_timeout(TICK) {
                Ok(Signal::Stop(reply)) => {
                    drop(stream.take());
                    let hit = buffer.lock().unwrap_or_else(|e| e.into_inner()).len() as u64
                        >= limit_samples;
                    send_result(&buffer, rate, hit, reply);
                    return;
                }
                Ok(Signal::Cancel) => return,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }

            let guard = buffer.lock().unwrap_or_else(|e| e.into_inner());
            let len = guard.len();
            let start = level_start.min(len);
            let level = rms(&guard[start..]).clamp(0.0, 1.0);
            level_start = len;
            drop(guard);
            on_level(level);

            if len as u64 >= limit_samples {
                drop(stream.take());
                limit_reached = true;
                running.store(false, Ordering::SeqCst);
                on_limit();
            }
        } else {
            match cmd_rx.recv() {
                Ok(Signal::Stop(reply)) => {
                    send_result(&buffer, rate, true, reply);
                    return;
                }
                Ok(Signal::Cancel) | Err(_) => return,
            }
        }
    }
}

fn send_result(
    buffer: &Arc<Mutex<Vec<f32>>>,
    rate: u32,
    limit_reached: bool,
    reply: Sender<(Vec<f32>, bool)>,
) {
    let samples = std::mem::take(&mut *buffer.lock().unwrap_or_else(|e| e.into_inner()));
    let out = resample_linear(&samples, rate, crate::voice::transcribe::SAMPLE_RATE);
    let _ = reply.send((out, limit_reached));
}

fn open_stream(wanted: &str, buffer: Arc<Mutex<Vec<f32>>>) -> Result<(cpal::Stream, u32), String> {
    let host = cpal::default_host();
    let device = pick_device(&host, wanted).ok_or_else(|| NO_DEVICE.to_string())?;
    let supported = device.default_input_config().map_err(|e| {
        crate::log_error!("microphone config failed: {e}");
        BUSY.to_string()
    })?;
    let format = supported.sample_format();
    let config = supported.config();
    let rate = config.sample_rate;
    let channels = config.channels as usize;

    let stream = match format {
        cpal::SampleFormat::F32 => {
            let buf = Arc::clone(&buffer);
            device.build_input_stream::<f32, _, _>(
                config,
                move |data, _| append(&buf, data, channels),
                |e| crate::log_error!("microphone stream error: {e}"),
                None,
            )
        }
        cpal::SampleFormat::I16 => {
            let buf = Arc::clone(&buffer);
            device.build_input_stream::<i16, _, _>(
                config,
                move |data, _| {
                    let converted: Vec<f32> =
                        data.iter().map(|&s| f32::from(s) / 32768.0).collect();
                    append(&buf, &converted, channels);
                },
                |e| crate::log_error!("microphone stream error: {e}"),
                None,
            )
        }
        cpal::SampleFormat::U16 => {
            let buf = Arc::clone(&buffer);
            device.build_input_stream::<u16, _, _>(
                config,
                move |data, _| {
                    let converted: Vec<f32> = data
                        .iter()
                        .map(|&s| (f32::from(s) - 32768.0) / 32768.0)
                        .collect();
                    append(&buf, &converted, channels);
                },
                |e| crate::log_error!("microphone stream error: {e}"),
                None,
            )
        }
        other => {
            crate::log_error!("microphone sample format not supported: {other:?}");
            return Err(BUSY.to_string());
        }
    }
    .map_err(|e| {
        crate::log_error!("microphone stream could not be opened: {e}");
        BUSY.to_string()
    })?;
    stream.play().map_err(|e| {
        crate::log_error!("microphone stream could not start: {e}");
        BUSY.to_string()
    })?;
    Ok((stream, rate))
}

fn append(buffer: &Mutex<Vec<f32>>, samples: &[f32], channels: usize) {
    let mono = to_mono(samples, channels);
    buffer
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .extend_from_slice(&mono);
}

/// Averages interleaved channels into one mono signal.
pub fn to_mono(interleaved: &[f32], channels: usize) -> Vec<f32> {
    if channels <= 1 {
        return interleaved.to_vec();
    }
    interleaved
        .chunks_exact(channels)
        .map(|frame| frame.iter().sum::<f32>() / channels as f32)
        .collect()
}

/// Linear interpolation from `from_hz` to `to_hz`, keeping the signal
/// constant when the rates are equal.
pub fn resample_linear(input: &[f32], from_hz: u32, to_hz: u32) -> Vec<f32> {
    if from_hz == to_hz {
        return input.to_vec();
    }
    if input.is_empty() || from_hz == 0 || to_hz == 0 {
        return Vec::new();
    }
    let out_len = ((input.len() as f64) * f64::from(to_hz) / f64::from(from_hz)).round() as usize;
    if out_len == 0 {
        return Vec::new();
    }
    let step = f64::from(from_hz) / f64::from(to_hz);
    let last = input.len() - 1;
    let mut out = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src = i as f64 * step;
        let idx = src.floor() as usize;
        let frac = (src - idx as f64) as f32;
        let a = input[idx.min(last)];
        let b = input[(idx + 1).min(last)];
        out.push(a + (b - a) * frac);
    }
    out
}

/// Root mean square of the samples, 0 for an empty slice.
pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f32 = samples.iter().map(|s| s * s).sum();
    (sum / samples.len() as f32).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_averages_stereo_pairs() {
        assert_eq!(
            to_mono(&[1.0, 0.0, 0.5, 0.5, -1.0, -1.0], 2),
            vec![0.5, 0.5, -1.0]
        );
        assert_eq!(to_mono(&[0.25, -0.25], 1), vec![0.25, -0.25]);
        assert_eq!(to_mono(&[1.0, 2.0, 3.0, 5.0, 6.0, 7.0], 3), vec![2.0, 6.0]);
    }

    #[test]
    fn resample_changes_length_and_keeps_constants() {
        let input = vec![0.5; 4_800];
        let out = resample_linear(&input, 48_000, 16_000);
        assert_eq!(out.len(), 1_600);
        assert!(out.iter().all(|&s| (s - 0.5).abs() < 1e-6));
        // Equal rates are an exact copy.
        assert_eq!(resample_linear(&input, 16_000, 16_000), input);
        assert!(resample_linear(&[], 48_000, 16_000).is_empty());
    }

    #[test]
    fn rms_measures_level() {
        assert_eq!(rms(&[]), 0.0);
        assert_eq!(rms(&[0.0, 0.0]), 0.0);
        assert!((rms(&[1.0, -1.0]) - 1.0).abs() < 1e-6);
        assert!((rms(&[3.0, 4.0]) - 12.5_f32.sqrt()).abs() < 1e-6);
    }

    #[test]
    fn stop_without_start_is_an_error_and_idle_cancel_is_fine() {
        let recorder = Recorder::default();
        assert_eq!(
            recorder.stop(),
            Err("Nothing is being recorded.".to_string())
        );
        recorder.cancel();
        assert!(!recorder.is_recording());
    }
}
