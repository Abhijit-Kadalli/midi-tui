use crate::synth::SynthEngine;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug)]
struct Complex {
    re: f32,
    im: f32,
}

impl std::ops::Add for Complex {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Complex {
            re: self.re + other.re,
            im: self.im + other.im,
        }
    }
}

impl std::ops::Sub for Complex {
    type Output = Self;
    fn sub(self, other: Self) -> Self {
        Complex {
            re: self.re - other.re,
            im: self.im - other.im,
        }
    }
}

impl std::ops::Mul for Complex {
    type Output = Self;
    fn mul(self, other: Self) -> Self {
        Complex {
            re: self.re * other.re - self.im * other.im,
            im: self.re * other.im + self.im * other.re,
        }
    }
}

fn cooley_tukey_fft(input: &[f32]) -> Vec<f32> {
    let n = input.len();
    if !n.is_power_of_two() {
        return vec![0.0; n / 2];
    }

    let mut a = vec![Complex { re: 0.0, im: 0.0 }; n];
    let mut j = 0;
    for i in 0..n {
        a[j] = Complex { re: input[i], im: 0.0 };
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
    }

    let mut len = 2;
    while len <= n {
        let angle = -2.0 * std::f32::consts::PI / (len as f32);
        let wlen = Complex {
            re: angle.cos(),
            im: angle.sin(),
        };
        for i in (0..n).step_by(len) {
            let mut w = Complex { re: 1.0, im: 0.0 };
            for k in 0..len / 2 {
                let u = a[i + k];
                let t = a[i + k + len / 2] * w;
                a[i + k] = u + t;
                a[i + k + len / 2] = u - t;
                w = w * wlen;
            }
        }
        len <<= 1;
    }

    let mut magnitudes = vec![0.0; n / 2];
    let norm = n as f32 / 2.0;
    for i in 0..n / 2 {
        let mag = (a[i].re * a[i].re + a[i].im * a[i].im).sqrt();
        magnitudes[i] = mag / norm;
    }
    magnitudes
}

pub struct VisualizerBuffer {
    pub samples: Vec<f32>,
    pub write_ptr: usize,
    pub fft_history: Vec<Vec<f32>>,
}

impl VisualizerBuffer {
    pub fn new(size: usize) -> Self {
        Self {
            samples: vec![0.0; size],
            write_ptr: 0,
            fft_history: Vec::new(),
        }
    }

    pub fn push(&mut self, sample: f32) {
        if self.samples.is_empty() {
            return;
        }
        self.samples[self.write_ptr] = sample;
        self.write_ptr = (self.write_ptr + 1) % self.samples.len();
    }

    pub fn get_samples(&self) -> Vec<f32> {
        // Return samples in correct chronological order
        let mut ordered = vec![0.0; self.samples.len()];
        let len = self.samples.len();
        for (i, item) in ordered.iter_mut().enumerate().take(len) {
            *item = self.samples[(self.write_ptr + i) % len];
        }
        ordered
    }

    pub fn get_fft_history(&mut self, history_len: usize) -> Vec<Vec<f32>> {
        let samples = self.get_samples();
        let n = samples.len(); // should be 512

        // 1. Apply Hann window
        let mut windowed = vec![0.0; n];
        for i in 0..n {
            let w = 0.5 * (1.0 - (2.0 * std::f32::consts::PI * (i as f32) / (n as f32 - 1.0)).cos());
            windowed[i] = samples[i] * w;
        }

        // 2. Compute FFT
        let current_fft = cooley_tukey_fft(&windowed);

        // 3. Smooth with previous FFT (if available) using decay-only smoothing
        let mut smoothed_fft = current_fft.clone();
        if let Some(prev) = self.fft_history.first() {
            for i in 0..smoothed_fft.len() {
                smoothed_fft[i] = smoothed_fft[i].max(prev[i] * 0.75);
            }
        }

        // 4. Insert at the front (newest)
        self.fft_history.insert(0, smoothed_fft);

        // 5. Manage history length
        if self.fft_history.len() > history_len {
            self.fft_history.truncate(history_len);
        } else {
            while self.fft_history.len() < history_len {
                self.fft_history.push(vec![0.0; n / 2]);
            }
        }

        self.fft_history.clone()
    }
}

pub struct AudioEngine {
    _stream: cpal::Stream,
    pub synth: Arc<Mutex<SynthEngine>>,
    pub visualizer_buf: Arc<Mutex<VisualizerBuffer>>,
}

impl AudioEngine {
    pub fn new() -> Result<Self, anyhow::Error> {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or_else(|| anyhow::anyhow!("No default audio output device found"))?;

        let config = device.default_output_config()?;
        let sample_rate = config.sample_rate().0 as f32;

        let host_name = host.id().name().to_string();
        let device_name = device.name().unwrap_or_else(|_| "Unknown".to_string());
        let buffer_size_str = match config.config().buffer_size {
            cpal::BufferSize::Default => "Default".to_string(),
            cpal::BufferSize::Fixed(frames) => format!("{} frames", frames),
        };

        let synth = Arc::new(Mutex::new(SynthEngine::new(sample_rate)));
        if let Ok(mut synth_locked) = synth.lock() {
            synth_locked.host_name = host_name;
            synth_locked.device_name = device_name;
            synth_locked.buffer_size = buffer_size_str;
        }

        let visualizer_buf = Arc::new(Mutex::new(VisualizerBuffer::new(512)));

        let synth_clone = Arc::clone(&synth);
        let vis_buf_clone = Arc::clone(&visualizer_buf);

        let channels = config.channels() as usize;

        // Callback to process audio frames
        let stream = match config.sample_format() {
            cpal::SampleFormat::F32 => device.build_output_stream(
                &config.into(),
                move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    write_audio(data, channels, &synth_clone, &vis_buf_clone);
                },
                |err| eprintln!("Audio stream error: {:?}", err),
                None,
            )?,
            cpal::SampleFormat::I16 => device.build_output_stream(
                &config.into(),
                move |data: &mut [i16], _: &cpal::OutputCallbackInfo| {
                    write_audio_i16(data, channels, &synth_clone, &vis_buf_clone);
                },
                |err| eprintln!("Audio stream error: {:?}", err),
                None,
            )?,
            cpal::SampleFormat::U16 => device.build_output_stream(
                &config.into(),
                move |data: &mut [u16], _: &cpal::OutputCallbackInfo| {
                    write_audio_u16(data, channels, &synth_clone, &vis_buf_clone);
                },
                |err| eprintln!("Audio stream error: {:?}", err),
                None,
            )?,
            _ => return Err(anyhow::anyhow!("Unsupported sample format")),
        };

        stream.play()?;

        Ok(Self {
            _stream: stream,
            synth,
            visualizer_buf,
        })
    }
}

fn write_audio(
    data: &mut [f32],
    channels: usize,
    synth: &Arc<Mutex<SynthEngine>>,
    vis_buf: &Arc<Mutex<VisualizerBuffer>>,
) {
    let mut synth_locked = match synth.try_lock() {
        Ok(guard) => guard,
        Err(std::sync::TryLockError::Poisoned(err)) => err.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            for val in data.iter_mut() {
                *val = 0.0;
            }
            return;
        }
    };
    let mut vis_locked = vis_buf.try_lock().ok();

    for frame in data.chunks_mut(channels) {
        let (sample_l, sample_r) = synth_locked.process_next_sample();

        if channels >= 2 {
            frame[0] = sample_l;
            frame[1] = sample_r;
            // Pad remaining channels if multi-channel system (5.1, 7.1, etc.)
            for extra in frame.iter_mut().skip(2) {
                *extra = 0.0;
            }
        } else if channels == 1 {
            frame[0] = (sample_l + sample_r) * 0.5;
        }

        // Push mono mix of synthesized audio to visualizer if available
        if let Some(ref mut vis) = vis_locked {
            vis.push((sample_l + sample_r) * 0.5);
        }
    }
}

fn write_audio_i16(
    data: &mut [i16],
    channels: usize,
    synth: &Arc<Mutex<SynthEngine>>,
    vis_buf: &Arc<Mutex<VisualizerBuffer>>,
) {
    let mut synth_locked = match synth.try_lock() {
        Ok(guard) => guard,
        Err(std::sync::TryLockError::Poisoned(err)) => err.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            for val in data.iter_mut() {
                *val = 0;
            }
            return;
        }
    };
    let mut vis_locked = vis_buf.try_lock().ok();

    for frame in data.chunks_mut(channels) {
        let (sample_l, sample_r) = synth_locked.process_next_sample();

        let out_l = (sample_l * i16::MAX as f32) as i16;
        let out_r = (sample_r * i16::MAX as f32) as i16;

        if channels >= 2 {
            frame[0] = out_l;
            frame[1] = out_r;
            for extra in frame.iter_mut().skip(2) {
                *extra = 0;
            }
        } else if channels == 1 {
            frame[0] = (((sample_l + sample_r) * 0.5) * i16::MAX as f32) as i16;
        }

        if let Some(ref mut vis) = vis_locked {
            vis.push((sample_l + sample_r) * 0.5);
        }
    }
}

fn write_audio_u16(
    data: &mut [u16],
    channels: usize,
    synth: &Arc<Mutex<SynthEngine>>,
    vis_buf: &Arc<Mutex<VisualizerBuffer>>,
) {
    let mut synth_locked = match synth.try_lock() {
        Ok(guard) => guard,
        Err(std::sync::TryLockError::Poisoned(err)) => err.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            for val in data.iter_mut() {
                *val = u16::MAX / 2;
            }
            return;
        }
    };
    let mut vis_locked = vis_buf.try_lock().ok();

    for frame in data.chunks_mut(channels) {
        let (sample_l, sample_r) = synth_locked.process_next_sample();

        // Scale f32 [-1.0, 1.0] to u16 [0, u16::MAX]
        let out_l = (((sample_l + 1.0) * 0.5) * u16::MAX as f32) as u16;
        let out_r = (((sample_r + 1.0) * 0.5) * u16::MAX as f32) as u16;

        if channels >= 2 {
            frame[0] = out_l;
            frame[1] = out_r;
            for extra in frame.iter_mut().skip(2) {
                *extra = u16::MAX / 2;
            }
        } else if channels == 1 {
            let mono = (sample_l + sample_r) * 0.5;
            frame[0] = (((mono + 1.0) * 0.5) * u16::MAX as f32) as u16;
        }

        if let Some(ref mut vis) = vis_locked {
            vis.push((sample_l + sample_r) * 0.5);
        }
    }
}
