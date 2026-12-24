//! Audio devices behind a trait: tests use [`FakeBackend`], the app uses [`CpalBackend`] (WASAPI).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

pub trait Capture {
    fn sample_rate(&self) -> u32;
    fn stop(self: Box<Self>) -> Vec<f32>;
}

/// Dropping a playback stops it.
pub trait Playback {
    fn finished(&self) -> bool;
}

pub trait AudioBackend {
    fn input_devices(&self) -> Vec<String>;
    fn output_devices(&self) -> Vec<String>;
    /// Mono capture at the device's default rate; `device` indexes `input_devices()`.
    fn start_capture(&self, device: usize) -> Result<Box<dyn Capture>, String>;
    /// Plays `samples` from `start`; `device` indexes `output_devices()`.
    fn play(&self, device: usize, samples: &[f32], sample_rate: u32, volume: f32) -> Result<Box<dyn Playback>, String>;
}

pub fn resample(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    if from == to || samples.len() < 2 {
        return samples.to_vec();
    }
    let len = (samples.len() as u64 * u64::from(to) / u64::from(from)).max(1) as usize;
    let step = f64::from(from) / f64::from(to);
    (0..len)
        .map(|i| {
            let x = i as f64 * step;
            let j = x as usize;
            let t = x.fract() as f32;
            let a = samples[j.min(samples.len() - 1)];
            let b = samples[(j + 1).min(samples.len() - 1)];
            a + (b - a) * t
        })
        .collect()
}

pub struct CpalBackend {
    devices: OnceLock<(Vec<cpal::Device>, Vec<cpal::Device>)>,
}

impl CpalBackend {
    /// Opens no audio host: devices are enumerated on first use.
    pub fn new() -> Self {
        Self { devices: OnceLock::new() }
    }

    fn inputs(&self) -> &[cpal::Device] {
        &self.devices.get_or_init(Self::enumerate).0
    }

    fn outputs(&self) -> &[cpal::Device] {
        &self.devices.get_or_init(Self::enumerate).1
    }

    fn enumerate() -> (Vec<cpal::Device>, Vec<cpal::Device>) {
        let host = cpal::default_host();
        let list = |r: Result<_, cpal::Error>| -> Vec<cpal::Device> {
            match r {
                Ok(devices) => devices,
                Err(err) => {
                    log::error!(target: "toolkit.voice_changer.recorder", "Could not enumerate audio devices: {err}");
                    Vec::new()
                }
            }
        };
        (list(host.input_devices().map(Iterator::collect)), list(host.output_devices().map(Iterator::collect)))
    }

    fn pick(list: &[cpal::Device], idx: usize, input: bool) -> Result<cpal::Device, String> {
        match list.get(idx) {
            Some(d) => Ok(d.clone()),
            None => {
                let host = cpal::default_host();
                let d = if input { host.default_input_device() } else { host.default_output_device() };
                d.ok_or_else(|| "no audio device".into())
            }
        }
    }
}

impl Default for CpalBackend {
    fn default() -> Self {
        Self::new()
    }
}

fn names(list: &[cpal::Device]) -> Vec<String> {
    if list.is_empty() { vec!["Default".into()] } else { list.iter().map(|d| d.to_string()).collect() }
}

struct CpalCapture {
    stream: cpal::Stream,
    rate: u32,
    data: Arc<Mutex<Vec<f32>>>,
}

impl Capture for CpalCapture {
    fn sample_rate(&self) -> u32 {
        self.rate
    }

    fn stop(self: Box<Self>) -> Vec<f32> {
        let _ = self.stream.pause();
        drop(self.stream);
        std::mem::take(&mut *self.data.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

struct CpalPlayback {
    _stream: cpal::Stream,
    done: Arc<AtomicBool>,
}

impl Playback for CpalPlayback {
    fn finished(&self) -> bool {
        self.done.load(Ordering::Relaxed)
    }
}

impl AudioBackend for CpalBackend {
    fn input_devices(&self) -> Vec<String> {
        names(self.inputs())
    }

    fn output_devices(&self) -> Vec<String> {
        names(self.outputs())
    }

    fn start_capture(&self, device: usize) -> Result<Box<dyn Capture>, String> {
        let device = Self::pick(self.inputs(), device, true)?;
        let supported = device.default_input_config().map_err(|e| e.to_string())?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let (rate, channels) = (config.sample_rate, usize::from(config.channels));
        let data = Arc::new(Mutex::new(Vec::new()));
        let sink = data.clone();
        let stream = match format {
            cpal::SampleFormat::F32 => build_capture(&device, config, channels, sink, |s: f32| s),
            cpal::SampleFormat::I16 => build_capture(&device, config, channels, sink, i16_to_f32),
            cpal::SampleFormat::I32 => build_capture(&device, config, channels, sink, i32_to_f32),
            other => return Err(format!("unsupported input sample format {other}")),
        }?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(Box::new(CpalCapture { stream, rate, data }))
    }

    fn play(&self, device: usize, samples: &[f32], sample_rate: u32, volume: f32) -> Result<Box<dyn Playback>, String> {
        let device = Self::pick(self.outputs(), device, false)?;
        let supported = device.default_output_config().map_err(|e| e.to_string())?;
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();
        let data: Vec<f32> = resample(samples, sample_rate, config.sample_rate).into_iter().map(|s| s * volume.min(1.0)).collect();
        let channels = usize::from(config.channels);
        let done = Arc::new(AtomicBool::new(data.is_empty()));
        let stream = match format {
            cpal::SampleFormat::F32 => build_playback(&device, config, channels, data, done.clone(), |s: f32| s),
            cpal::SampleFormat::I16 => build_playback(&device, config, channels, data, done.clone(), f32_to_i16),
            cpal::SampleFormat::I32 => build_playback(&device, config, channels, data, done.clone(), f32_to_i32),
            other => return Err(format!("unsupported output sample format {other}")),
        }?;
        stream.play().map_err(|e| e.to_string())?;
        Ok(Box::new(CpalPlayback { _stream: stream, done }))
    }
}

fn build_capture<T: cpal::SizedSample + Send + 'static>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    channels: usize,
    sink: Arc<Mutex<Vec<f32>>>,
    to_f32: fn(T) -> f32,
) -> Result<cpal::Stream, String> {
    device
        .build_input_stream(
            config,
            move |input: &[T], _| {
                let mut buf = sink.lock().unwrap_or_else(|e| e.into_inner());
                buf.extend(input.chunks(channels).map(|frame| to_f32(frame[0])));
            },
            |err| log::error!(target: "toolkit.voice_changer.recorder", "Recording error: {err}"),
            None,
        )
        .map_err(|e| e.to_string())
}

fn build_playback<T: cpal::SizedSample + Send + 'static>(
    device: &cpal::Device,
    config: cpal::StreamConfig,
    channels: usize,
    data: Vec<f32>,
    flag: Arc<AtomicBool>,
    from_f32: fn(f32) -> T,
) -> Result<cpal::Stream, String> {
    let cursor = AtomicUsize::new(0);
    device
        .build_output_stream(
            config,
            move |out: &mut [T], _| {
                let mut i = cursor.load(Ordering::Relaxed);
                for frame in out.chunks_mut(channels) {
                    frame.fill(from_f32(data.get(i).copied().unwrap_or(0.0)));
                    i = (i + 1).min(data.len());
                }
                cursor.store(i, Ordering::Relaxed);
                if i >= data.len() {
                    flag.store(true, Ordering::Relaxed);
                }
            },
            |err| log::error!(target: "toolkit.voice_changer.recorder", "Playback error: {err}"),
            None,
        )
        .map_err(|e| e.to_string())
}

pub fn i16_to_f32(s: i16) -> f32 {
    f32::from(s) / 32768.0
}

pub fn i32_to_f32(s: i32) -> f32 {
    (f64::from(s) / 2_147_483_648.0) as f32
}

pub fn f32_to_i16(s: f32) -> i16 {
    (s.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

pub fn f32_to_i32(s: f32) -> i32 {
    (f64::from(s.clamp(-1.0, 1.0)) * 2_147_483_647.0).round() as i32
}

/// `(device, sample count, sample rate, volume)` of one `play` call.
pub type PlayCall = (usize, usize, u32, f32);

#[derive(Default)]
pub struct FakeBackend {
    pub recorded: Vec<f32>,
    pub capture_rate: u32,
    pub played: Arc<Mutex<Vec<PlayCall>>>,
}

struct FakeCapture(Vec<f32>, u32);

impl Capture for FakeCapture {
    fn sample_rate(&self) -> u32 {
        self.1
    }
    fn stop(self: Box<Self>) -> Vec<f32> {
        self.0
    }
}

struct FakePlayback;

impl Playback for FakePlayback {
    fn finished(&self) -> bool {
        false
    }
}

impl AudioBackend for FakeBackend {
    fn input_devices(&self) -> Vec<String> {
        vec!["Fake Mic".into(), "Fake Line In".into()]
    }
    fn output_devices(&self) -> Vec<String> {
        vec!["Fake Speakers".into()]
    }
    fn start_capture(&self, _device: usize) -> Result<Box<dyn Capture>, String> {
        Ok(Box::new(FakeCapture(self.recorded.clone(), self.capture_rate.max(1))))
    }
    fn play(&self, device: usize, samples: &[f32], sample_rate: u32, volume: f32) -> Result<Box<dyn Playback>, String> {
        self.played.lock().unwrap().push((device, samples.len(), sample_rate, volume));
        Ok(Box::new(FakePlayback))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integer_sample_conversions() {
        assert_eq!((i16_to_f32(i16::MIN), i16_to_f32(0), i16_to_f32(16384)), (-1.0, 0.0, 0.5));
        assert_eq!((i32_to_f32(i32::MIN), i32_to_f32(0), i32_to_f32(1 << 30)), (-1.0, 0.0, 0.5));
        assert_eq!((f32_to_i16(1.0), f32_to_i16(-2.0), f32_to_i16(0.0)), (i16::MAX, -i16::MAX, 0));
        assert_eq!((f32_to_i32(1.0), f32_to_i32(-2.0), f32_to_i32(0.0)), (i32::MAX, -i32::MAX, 0));
        assert!((i16_to_f32(f32_to_i16(0.3)) - 0.3).abs() < 1e-4);
    }
}
