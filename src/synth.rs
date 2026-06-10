use rand::Rng;
use serde::{Deserialize, Serialize};
use std::f32::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Waveform {
    Sine,
    Square,
    Saw,
    Triangle,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum InstrumentType {
    Subtractive,
    Fm,
    Plucked,
    Drum,
    Additive,
    Supersaw,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct AdsrConfig {
    pub attack: f32,  // seconds
    pub decay: f32,   // seconds
    pub sustain: f32, // level (0.0 - 1.0)
    pub release: f32, // seconds
}

impl Default for AdsrConfig {
    fn default() -> Self {
        Self {
            attack: 0.01,
            decay: 0.15,
            sustain: 0.7,
            release: 0.3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EnvelopeState {
    Idle,
    Attack,
    Decay,
    Sustain,
    Release,
}

#[derive(Debug, Clone)]
pub struct AdsrEnvelope {
    pub config: AdsrConfig,
    pub state: EnvelopeState,
    pub current_value: f32,
    pub sample_rate: f32,
    pub time_in_state: f32,
    pub release_start_value: f32,
}

impl AdsrEnvelope {
    pub fn new(config: AdsrConfig, sample_rate: f32) -> Self {
        Self {
            config,
            state: EnvelopeState::Idle,
            current_value: 0.0,
            sample_rate,
            time_in_state: 0.0,
            release_start_value: 0.0,
        }
    }

    pub fn trigger_on(&mut self) {
        self.state = EnvelopeState::Attack;
        self.time_in_state = 0.0;
    }

    pub fn trigger_off(&mut self) {
        self.state = EnvelopeState::Release;
        self.time_in_state = 0.0;
        self.release_start_value = self.current_value;
    }

    pub fn is_idle(&self) -> bool {
        self.state == EnvelopeState::Idle
    }

    pub fn tick(&mut self) -> f32 {
        let dt = 1.0 / self.sample_rate;
        self.time_in_state += dt;

        match self.state {
            EnvelopeState::Idle => {
                self.current_value = 0.0;
            }
            EnvelopeState::Attack => {
                if self.config.attack <= 0.0 {
                    self.current_value = 1.0;
                    self.state = EnvelopeState::Decay;
                    self.time_in_state = 0.0;
                } else {
                    let progress = self.time_in_state / self.config.attack;
                    if progress >= 1.0 {
                        self.current_value = 1.0;
                        self.state = EnvelopeState::Decay;
                        self.time_in_state = 0.0;
                    } else {
                        self.current_value = progress;
                    }
                }
            }
            EnvelopeState::Decay => {
                if self.config.decay <= 0.0 {
                    self.current_value = self.config.sustain;
                    if self.config.sustain <= 1e-4 {
                        self.state = EnvelopeState::Idle;
                    } else {
                        self.state = EnvelopeState::Sustain;
                    }
                    self.time_in_state = 0.0;
                } else {
                    let progress = self.time_in_state / self.config.decay;
                    if progress >= 1.0 {
                        self.current_value = self.config.sustain;
                        if self.config.sustain <= 1e-4 {
                            self.state = EnvelopeState::Idle;
                        } else {
                            self.state = EnvelopeState::Sustain;
                        }
                        self.time_in_state = 0.0;
                    } else {
                        self.current_value = 1.0 - (1.0 - self.config.sustain) * progress;
                    }
                }
            }
            EnvelopeState::Sustain => {
                self.current_value = self.config.sustain;
            }
            EnvelopeState::Release => {
                if self.config.release <= 0.0 {
                    self.current_value = 0.0;
                    self.state = EnvelopeState::Idle;
                    self.time_in_state = 0.0;
                } else {
                    let progress = self.time_in_state / self.config.release;
                    if progress >= 1.0 {
                        self.current_value = 0.0;
                        self.state = EnvelopeState::Idle;
                        self.time_in_state = 0.0;
                    } else {
                        self.current_value = self.release_start_value * (1.0 - progress);
                    }
                }
            }
        }

        self.current_value
    }
}

// Biquad Lowpass filter state
#[derive(Debug, Clone, Default)]
pub struct LowPassFilter {
    pub cutoff: f32,
    pub resonance: f32,
    pub sample_rate: f32,
    pub target_cutoff: f32,
    pub target_resonance: f32,
    pub smooth_counter: usize,
    // Coefficients
    a1: f32,
    a2: f32,
    b0: f32,
    b1: f32,
    b2: f32,
    // History
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl LowPassFilter {
    pub fn new(cutoff: f32, resonance: f32, sample_rate: f32) -> Self {
        let mut filter = Self {
            cutoff: cutoff.clamp(20.0, sample_rate / 2.1),
            resonance: resonance.clamp(0.01, 10.0),
            target_cutoff: cutoff.clamp(20.0, sample_rate / 2.1),
            target_resonance: resonance.clamp(0.01, 10.0),
            sample_rate,
            smooth_counter: 0,
            ..Default::default()
        };
        filter.calculate_coefficients();
        filter
    }

    pub fn update(&mut self, cutoff: f32, resonance: f32) {
        self.target_cutoff = cutoff.clamp(20.0, self.sample_rate / 2.1);
        self.target_resonance = resonance.clamp(0.01, 10.0);
    }

    fn calculate_coefficients(&mut self) {
        // Standard biquad lowpass filter calculations
        let w0 = 2.0 * PI * self.cutoff / self.sample_rate;
        let alpha = w0.sin() / (2.0 * self.resonance);
        let cos_w0 = w0.cos();

        let a0 = 1.0 + alpha;
        self.b0 = ((1.0 - cos_w0) / 2.0) / a0;
        self.b1 = (1.0 - cos_w0) / a0;
        self.b2 = ((1.0 - cos_w0) / 2.0) / a0;
        self.a1 = (-2.0 * cos_w0) / a0;
        self.a2 = (1.0 - alpha) / a0;
    }

    pub fn process(&mut self, x: f32) -> f32 {
        self.smooth_counter += 1;
        if self.smooth_counter >= 32 {
            self.smooth_counter = 0;
            if (self.cutoff - self.target_cutoff).abs() > 0.01
                || (self.resonance - self.target_resonance).abs() > 0.01
            {
                self.cutoff = self.cutoff * 0.9 + self.target_cutoff * 0.1;
                self.resonance = self.resonance * 0.9 + self.target_resonance * 0.1;
                self.calculate_coefficients();
            }
        }

        let mut y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2
            - self.a1 * self.y1
            - self.a2 * self.y2;

        // Flush denormals to zero to prevent CPU spikes in decay tails
        if y.abs() < 1e-15 {
            y = 0.0;
        }
        if self.x1.abs() < 1e-15 {
            self.x1 = 0.0;
        }
        if self.x2.abs() < 1e-15 {
            self.x2 = 0.0;
        }
        if self.y1.abs() < 1e-15 {
            self.y1 = 0.0;
        }
        if self.y2.abs() < 1e-15 {
            self.y2 = 0.0;
        }

        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;

        y
    }
}

#[derive(Debug, Clone)]
pub struct Voice {
    pub track_idx: usize,
    pub note: u8,
    pub velocity: f32,
    pub phase: f32,
    pub phase_step: f32,
    pub multi_phases: [f32; 8],
    pub noise_state: u32,

    // FM synth modulator properties
    pub fm_phase: f32,
    pub fm_phase_step: f32,
    pub fm_index: f32,
    pub fm_ratio: f32,

    // Plucked string (Karplus-Strong) properties
    pub plucked_buffer: Vec<f32>,
    pub plucked_ptr: usize,
    pub plucked_last_value: f32,

    // Drum synthesizer properties
    pub drum_type: Option<DrumType>,
    pub drum_pitch_decay: f32,
    pub drum_click_env: f32,
    pub drum_amp_env: f32,
    pub drum_noise_env: f32,

    pub envelope: AdsrEnvelope,
    pub instrument_type: InstrumentType,
    pub subtractive_waveform: Waveform,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DrumType {
    Kick,
    Snare,
    HiHat,
}

impl Voice {
    pub fn new(
        track_idx: usize,
        note: u8,
        velocity: f32,
        instrument_type: InstrumentType,
        subtractive_waveform: Waveform,
        adsr_config: AdsrConfig,
        fm_ratio: f32,
        fm_index: f32,
        sample_rate: f32,
    ) -> Self {
        let freq = 440.0 * 2.0f32.powf((note as f32 - 69.0) / 12.0);
        let phase_step = freq * 2.0 * PI / sample_rate;

        // FM Modulator step
        let fm_mod_freq = freq * fm_ratio;
        let fm_phase_step = fm_mod_freq * 2.0 * PI / sample_rate;

        // Karplus-Strong string pluck initialization
        let plucked_buffer = if instrument_type == InstrumentType::Plucked {
            let buffer_size = ((sample_rate / freq) - 0.5).round().max(2.0) as usize;
            let mut rng = rand::thread_rng();
            let mut buf = vec![0.0; buffer_size];
            for val in buf.iter_mut() {
                *val = rng.gen_range(-1.0..1.0);
            }
            buf
        } else {
            Vec::new()
        };

        // Drum trigger logic mapped to standard MIDI notes:
        // C2 (36) = Kick, D2 (38) = Snare, F#2 (42) = Hi-Hat
        let drum_type = if instrument_type == InstrumentType::Drum {
            match note {
                36 => Some(DrumType::Kick),
                38 => Some(DrumType::Snare),
                42 => Some(DrumType::HiHat),
                _ => {
                    // Fall back based on octave mapping
                    let rem = note % 12;
                    if rem == 0 || rem == 1 || rem == 2 || rem == 3 || rem == 4 {
                        Some(DrumType::Kick)
                    } else if rem == 5 || rem == 6 || rem == 7 || rem == 8 || rem == 9 {
                        Some(DrumType::Snare)
                    } else {
                        Some(DrumType::HiHat)
                    }
                }
            }
        } else {
            None
        };

        let mut envelope = AdsrEnvelope::new(adsr_config, sample_rate);
        envelope.trigger_on();

        let noise_state: u32 = rand::random();

        Self {
            track_idx,
            note,
            velocity,
            phase: 0.0,
            phase_step,
            multi_phases: [0.0; 8],
            noise_state,
            fm_phase: 0.0,
            fm_phase_step,
            fm_index,
            fm_ratio,
            plucked_buffer,
            plucked_ptr: 0,
            plucked_last_value: 0.0,
            drum_type,
            drum_pitch_decay: 1.0,
            drum_click_env: 1.0,
            drum_amp_env: 1.0,
            drum_noise_env: 1.0,
            envelope,
            instrument_type,
            subtractive_waveform,
        }
    }

    pub fn trigger_off(&mut self) {
        self.envelope.trigger_off();
    }

    fn next_noise(&mut self) -> f32 {
        let mut x = self.noise_state;
        if x == 0 {
            x = 1;
        }
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.noise_state = x;
        (x as f32 / u32::MAX as f32) * 2.0 - 1.0
    }

    pub fn tick(&mut self) -> f32 {
        let env_amp = self.envelope.tick();
        if self.envelope.is_idle() {
            return 0.0;
        }

        let raw_sample = match self.instrument_type {
            InstrumentType::Subtractive => self.tick_subtractive(),
            InstrumentType::Fm => self.tick_fm(),
            InstrumentType::Plucked => self.tick_plucked(),
            InstrumentType::Drum => self.tick_drum(),
            InstrumentType::Additive => self.tick_additive(),
            InstrumentType::Supersaw => self.tick_supersaw(),
        };

        raw_sample * env_amp * self.velocity
    }

    fn poly_blep(t: f32, dt: f32) -> f32 {
        if t < dt {
            let t = t / dt;
            t + t - t * t - 1.0
        } else if t > 1.0 - dt {
            let t = (t - 1.0) / dt;
            t + t + t * t + 1.0
        } else {
            0.0
        }
    }

    fn tick_subtractive(&mut self) -> f32 {
        let sample = match self.subtractive_waveform {
            Waveform::Sine => self.phase.sin(),
            Waveform::Square => {
                let p = self.phase / (2.0 * PI);
                let dt = self.phase_step / (2.0 * PI);
                let mut val = if self.phase < PI { 1.0 } else { -1.0 };
                val -= Self::poly_blep(p, dt);
                val += Self::poly_blep((p + 0.5) % 1.0, dt);
                val
            }
            Waveform::Saw => {
                let p = self.phase / (2.0 * PI);
                let dt = self.phase_step / (2.0 * PI);
                let mut val = 2.0 * p - 1.0;
                val -= Self::poly_blep(p, dt);
                val
            }
            Waveform::Triangle => {
                let norm = self.phase / (2.0 * PI);
                2.0 * (2.0 * norm - 1.0).abs() - 1.0
            }
        };

        self.phase = (self.phase + self.phase_step) % (2.0 * PI);
        sample
    }

    fn tick_fm(&mut self) -> f32 {
        // Modulator modulates carrier phase
        let mod_sample = self.fm_phase.sin() * self.fm_index;
        let carrier_phase = (self.phase + mod_sample) % (2.0 * PI);
        let sample = carrier_phase.sin();

        self.phase = (self.phase + self.phase_step) % (2.0 * PI);
        self.fm_phase = (self.fm_phase + self.fm_phase_step) % (2.0 * PI);

        sample
    }

    fn tick_plucked(&mut self) -> f32 {
        if self.plucked_buffer.is_empty() {
            return 0.0;
        }

        let ptr = self.plucked_ptr;
        let val = self.plucked_buffer[ptr];

        // Lowpass feedback filter (averaged with last sample)
        let decay = 0.995; // feedback decay coefficient
        let mut next_val = 0.5 * (val + self.plucked_last_value) * decay;
        if next_val.abs() < 1e-15 {
            next_val = 0.0;
        }

        self.plucked_buffer[ptr] = next_val;
        self.plucked_last_value = val;
        self.plucked_ptr = (ptr + 1) % self.plucked_buffer.len();

        val
    }

    fn tick_drum(&mut self) -> f32 {
        let sample_rate = self.envelope.sample_rate;
        let drum_type = match self.drum_type {
            Some(t) => t,
            None => return 0.0,
        };

        match drum_type {
            DrumType::Kick => {
                // Rapid pitch sweep: starts at 180Hz and sweeps down to 48Hz very fast
                let kick_freq = 48.0 + (180.0 - 48.0) * self.drum_pitch_decay;
                self.drum_pitch_decay *= (-45.0 / sample_rate).exp();

                let step = kick_freq * 2.0 * PI / sample_rate;
                self.phase = (self.phase + step) % (2.0 * PI);

                // Fundamental sine wave body
                let body = self.phase.sin();

                // Attack click: short transient burst of noise
                let click = if self.drum_click_env > 0.01 {
                    self.next_noise() * self.drum_click_env * 0.25
                } else {
                    0.0
                };
                self.drum_click_env *= (-120.0 / sample_rate).exp();

                let raw_kick = (body + click) * self.drum_amp_env;
                self.drum_amp_env *= (-8.0 / sample_rate).exp();

                // Apply warm saturation (soft-clipping) for a thick, premium analog thump!
                raw_kick.tanh() * 1.2
            }
            DrumType::Snare => {
                // Head tone: sweeps from 180Hz to 120Hz
                let snare_freq = 120.0 + (180.0 - 120.0) * self.drum_pitch_decay;
                self.drum_pitch_decay *= (-35.0 / sample_rate).exp();

                let step = snare_freq * 2.0 * PI / sample_rate;
                self.phase = (self.phase + step) % (2.0 * PI);

                let tone = self.phase.sin() * self.drum_amp_env * 0.35;
                self.drum_amp_env *= (-15.0 / sample_rate).exp();

                // Snare wires
                if self.drum_noise_env > 0.001 {
                    let raw_noise = self.next_noise();
                    let hp_noise = raw_noise - self.plucked_last_value;
                    self.plucked_last_value = raw_noise;

                    let noise = hp_noise * self.drum_noise_env * 0.45;
                    self.drum_noise_env *= (-7.0 / sample_rate).exp();
                    (tone + noise).tanh() * 1.0
                } else {
                    self.drum_noise_env *= (-7.0 / sample_rate).exp();
                    tone.tanh() * 1.0
                }
            }
            DrumType::HiHat => {
                // Short, snappy envelope for a clean closed hat
                if self.drum_amp_env < 0.001 {
                    return 0.0;
                }

                let raw_noise = self.next_noise();
                let hp_noise = raw_noise - self.plucked_last_value;
                self.plucked_last_value = raw_noise;

                // Emulate metallic resonance by mixing a high-frequency component
                let step = 8000.0 * 2.0 * PI / sample_rate;
                self.phase = (self.phase + step) % (2.0 * PI);
                let metallic_component = self.phase.sin() * 0.2;

                let sample = ((hp_noise + metallic_component) * self.drum_amp_env * 0.65).tanh();
                self.drum_amp_env *= (-65.0 / sample_rate).exp();
                sample
            }
        }
    }

    fn tick_additive(&mut self) -> f32 {
        // Accumulate up to 6 harmonics: 1st (fundamental), 2nd, 3rd, 4th, 5th, 6th
        let mut sample = 0.0;
        let amp = 0.4;

        // fm_ratio will act as custom harmonic spacing (default scale)
        // fm_index will act as richness decay morphing (between 0.0 and 20.0)
        // High index: slow harmonic roll-off (bright organ/bell)
        // Low index: steep harmonic roll-off (warm organ/sine)
        let decay_exponent = 1.8 - (self.fm_index * 0.06).clamp(0.0, 1.5);
        let harmonic_count = 6;
        for i in 1..=harmonic_count {
            let osc_step = self.phase_step * (i as f32) * self.fm_ratio;
            if osc_step >= PI {
                continue;
            }
            self.multi_phases[i - 1] = (self.multi_phases[i - 1] + osc_step) % (2.0 * PI);
            let h_phase = self.multi_phases[i - 1];
            let harmonic_amp = amp / (i as f32).powf(decay_exponent);
            sample += h_phase.sin() * harmonic_amp;
        }

        self.phase = (self.phase + self.phase_step) % (2.0 * PI);
        sample * 0.5
    }

    fn tick_supersaw(&mut self) -> f32 {
        // Synthesizes detuned stacked sawtooth oscillators
        // fm_ratio acts as detuning spread (0.0 to 1.0)
        // fm_index acts as side-oscillator count (2 to 6, indicating total 3 to 7 stacked waves)
        let detune = self.fm_ratio * 0.08; // scale spread to reasonable musical range
        let num_oscillators = 1 + (self.fm_index.round() as usize).clamp(2, 6);
        let mut sample = 0.0;

        for i in 0..num_oscillators {
            if i >= 8 {
                break;
            }
            let coeff = if num_oscillators > 1 {
                (i as f32 / (num_oscillators - 1) as f32) - 0.5
            } else {
                0.0
            };

            // Calculate individual phase step scale
            let osc_step = self.phase_step * (1.0 + coeff * detune);
            self.multi_phases[i] = (self.multi_phases[i] + osc_step) % (2.0 * PI);
            let osc_phase = self.multi_phases[i];
            let osc_saw = 2.0 * (osc_phase / (2.0 * PI)) - 1.0;
            sample += osc_saw;
        }

        self.phase = (self.phase + self.phase_step) % (2.0 * PI);
        sample / (num_oscillators as f32).sqrt() * 0.35 // normalize and adjust level
    }
}

// Struct to store synthesis settings for each of the 4 tracks
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstrumentConfig {
    pub name: String,
    pub inst_type: InstrumentType,
    pub waveform: Waveform,
    pub adsr: AdsrConfig,
    pub fm_ratio: f32,
    pub fm_index: f32,
    pub volume: f32, // 0.0 - 1.0
    pub pan: f32,    // -1.0 (L) to 1.0 (R)
    pub mute: bool,
    pub solo: bool,
}

impl InstrumentConfig {
    pub fn new(name: &str, inst_type: InstrumentType) -> Self {
        let adsr = match inst_type {
            InstrumentType::Subtractive => AdsrConfig::default(),
            InstrumentType::Fm => AdsrConfig {
                attack: 0.005,
                decay: 0.25,
                sustain: 0.4,
                release: 0.4,
            },
            InstrumentType::Plucked => AdsrConfig {
                attack: 0.001,
                decay: 0.8,
                sustain: 0.0,
                release: 0.5,
            },
            InstrumentType::Drum => AdsrConfig {
                attack: 0.001,
                decay: 0.3,
                sustain: 0.0,
                release: 0.1,
            },
            InstrumentType::Additive => AdsrConfig {
                attack: 0.05,
                decay: 0.2,
                sustain: 0.8,
                release: 0.4,
            },
            InstrumentType::Supersaw => AdsrConfig {
                attack: 0.01,
                decay: 0.20,
                sustain: 0.6,
                release: 0.4,
            },
        };

        let (fm_ratio, fm_index) = match inst_type {
            InstrumentType::Supersaw => (0.15, 4.0), // Detuning spread (15%) and 4 side-oscillators (5 stacked waves)
            InstrumentType::Additive => (1.0, 5.0),  // Default spacing and richness
            _ => (2.0, 3.5),
        };

        Self {
            name: name.to_string(),
            inst_type,
            waveform: Waveform::Saw,
            adsr,
            fm_ratio,
            fm_index,
            volume: 0.8,
            pan: 0.0,
            mute: false,
            solo: false,
        }
    }
}

pub struct SynthEngine {
    pub voices: Vec<Voice>,
    pub sample_rate: f32,

    // Stereo Feedback Delay
    pub delay_enabled: bool,
    pub delay_time: f32,     // seconds
    pub delay_feedback: f32, // 0.0 - 0.95
    pub delay_buffer_l: Vec<f32>,
    pub delay_buffer_r: Vec<f32>,
    pub delay_ptr: usize,

    // Resonant Lowpass Filter
    pub filter_enabled: bool,
    pub filter_cutoff: f32,
    pub filter_resonance: f32,
    pub filter_l: LowPassFilter,
    pub filter_r: LowPassFilter,

    // Instrument configurations for the 4 tracks
    pub instruments: Vec<InstrumentConfig>,

    // Audio metadata for UI device manager
    pub host_name: String,
    pub device_name: String,
    pub buffer_size: String,

    // Defer voice drop to avoid heap deallocation inside callback
    pub dead_voices: Vec<Voice>,

    // Delay parameter smoothing
    pub current_delay_samples: usize,
    pub prev_delay_samples: usize,
    pub delay_crossfade_counter: usize,
}

impl SynthEngine {
    pub fn new(sample_rate: f32) -> Self {
        // Initializing stereo delay buffers (max 2 seconds of delay)
        let max_delay_samples = (sample_rate * 2.0) as usize;

        // Tracks: Track 1 (Lead), Track 2 (Bass), Track 3 (Pads), Track 4 (Drums)
        let lead_inst = InstrumentConfig::new("Lead Synth", InstrumentType::Subtractive);
        let bass_inst = InstrumentConfig::new("FM Pluck", InstrumentType::Fm);
        let pads_inst = InstrumentConfig::new("Harp/Guitar", InstrumentType::Plucked);
        let drums_inst = InstrumentConfig::new("Drum Synth", InstrumentType::Drum);
        let instruments = vec![lead_inst, bass_inst, pads_inst, drums_inst];

        let default_delay_samples = (0.35 * sample_rate).round() as usize;

        Self {
            voices: Vec::new(),
            sample_rate,
            delay_enabled: true,
            delay_time: 0.35,
            delay_feedback: 0.45,
            delay_buffer_l: vec![0.0; max_delay_samples],
            delay_buffer_r: vec![0.0; max_delay_samples],
            delay_ptr: 0,
            filter_enabled: true,
            filter_cutoff: 4000.0,
            filter_resonance: 1.0,
            filter_l: LowPassFilter::new(4000.0, 1.0, sample_rate),
            filter_r: LowPassFilter::new(4000.0, 1.0, sample_rate),
            instruments,
            host_name: "Unknown".to_string(),
            device_name: "Unknown".to_string(),
            buffer_size: "Unknown".to_string(),
            dead_voices: Vec::with_capacity(64),
            current_delay_samples: default_delay_samples,
            prev_delay_samples: default_delay_samples,
            delay_crossfade_counter: 0,
        }
    }

    pub fn note_on(&mut self, track_idx: usize, note: u8, velocity: f32) {
        if track_idx >= self.instruments.len() {
            return;
        }

        // Clean any existing voice playing the exact same note on this track
        self.note_off(track_idx, note);

        // H5: Polyphony cap & voice stealing (max 32 voices)
        if self.voices.len() >= 32 {
            let mut steal_idx = None;
            let mut min_val = f32::MAX;
            let mut found_release = false;

            for (idx, voice) in self.voices.iter().enumerate() {
                let is_release = match voice.envelope.state {
                    EnvelopeState::Release => true,
                    _ => false,
                };
                let val = voice.envelope.current_value;

                if is_release {
                    if !found_release || val < min_val {
                        found_release = true;
                        min_val = val;
                        steal_idx = Some(idx);
                    }
                } else if !found_release && val < min_val {
                    min_val = val;
                    steal_idx = Some(idx);
                }
            }

            if let Some(idx) = steal_idx {
                self.voices.remove(idx);
            }
        }

        let inst = &self.instruments[track_idx];
        let voice = Voice::new(
            track_idx,
            note,
            velocity, // L6: Do not bake track volume here; mix it dynamically per sample
            inst.inst_type,
            inst.waveform,
            inst.adsr,
            inst.fm_ratio,
            inst.fm_index,
            self.sample_rate,
        );

        self.voices.push(voice);
    }

    pub fn note_off(&mut self, track_idx: usize, note: u8) {
        // Set all matching note voices to release state
        for voice in self.voices.iter_mut() {
            if voice.track_idx == track_idx && voice.note == note {
                voice.trigger_off();
            }
        }
    }

    pub fn all_notes_off(&mut self) {
        for voice in self.voices.iter_mut() {
            voice.trigger_off();
        }
    }

    pub fn set_waveform(&mut self, track_idx: usize, waveform: Waveform) {
        if track_idx < self.instruments.len() {
            self.instruments[track_idx].waveform = waveform;
        }
    }

    pub fn update_adsr(&mut self, track_idx: usize, adsr: AdsrConfig) {
        if track_idx < self.instruments.len() {
            self.instruments[track_idx].adsr = adsr;
        }
    }

    pub fn update_filter(&mut self, cutoff: f32, resonance: f32) {
        self.filter_cutoff = cutoff;
        self.filter_resonance = resonance;
        self.filter_l.update(cutoff, resonance);
        self.filter_r.update(cutoff, resonance);
    }

    pub fn process_next_sample(&mut self) -> (f32, f32) {
        let mut mix_l = 0.0;
        let mut mix_r = 0.0;

        // Is there any solo track?
        let has_solo = self.instruments.iter().any(|inst| inst.solo);

        // Mix all active voices using swap_remove and push to dead_voices to avoid heap deallocations in the audio callback [C2]
        // L6: Multiply by inst.volume dynamically here so changes are real-time responsive
        let mut i = 0;
        while i < self.voices.len() {
            let mut is_idle = false;
            {
                let voice = &mut self.voices[i];
                let track_idx = voice.track_idx;
                if track_idx < self.instruments.len() {
                    let inst = &self.instruments[track_idx];
                    let sample = voice.tick() * inst.volume;
                    let should_play = if has_solo {
                        inst.solo && !inst.mute
                    } else {
                        !inst.mute
                    };

                    if should_play {
                        let p = ((inst.pan + 1.0) / 2.0).clamp(0.0, 1.0);
                        let pan_l = (1.0 - p).sqrt();
                        let pan_r = p.sqrt();
                        mix_l += sample * pan_l;
                        mix_r += sample * pan_r;
                    }
                }
                if voice.envelope.is_idle() {
                    is_idle = true;
                }
            }

            if is_idle {
                let dead_voice = self.voices.swap_remove(i);
                if self.dead_voices.len() < self.dead_voices.capacity() {
                    self.dead_voices.push(dead_voice);
                }
            } else {
                i += 1;
            }
        }

        // 1. Resonant Lowpass Filter Effect
        if self.filter_enabled {
            mix_l = self.filter_l.process(mix_l);
            mix_r = self.filter_r.process(mix_r);
        }

        // H4: Check for finiteness and soft-clip values before feeding into the delay buffer
        if !mix_l.is_finite() {
            mix_l = 0.0;
        }
        if !mix_r.is_finite() {
            mix_r = 0.0;
        }

        // Soft-clipping to prevent hard digital clipping
        mix_l = mix_l.clamp(-1.5, 1.5).tanh();
        mix_r = mix_r.clamp(-1.5, 1.5).tanh();

        // 2. Stereo Feedback Delay Effect with Parameter Crossfading (M5)
        if self.delay_enabled {
            let target_delay_samples = (self.delay_time * self.sample_rate).round() as usize;
            let delay_size = self.delay_buffer_l.len();

            if self.current_delay_samples != target_delay_samples {
                if self.delay_crossfade_counter == 0 {
                    self.prev_delay_samples = self.current_delay_samples;
                    self.delay_crossfade_counter = 256; // 256 sample window
                }
                self.current_delay_samples = target_delay_samples;
            }

            if self.current_delay_samples > 0 || self.prev_delay_samples > 0 {
                let (mut delayed_l, mut delayed_r) = if self.delay_crossfade_counter > 0 {
                    let weight = (256 - self.delay_crossfade_counter) as f32 / 256.0;
                    self.delay_crossfade_counter -= 1;

                    let read_idx_curr =
                        (self.delay_ptr + delay_size - self.current_delay_samples) % delay_size;
                    let read_idx_prev =
                        (self.delay_ptr + delay_size - self.prev_delay_samples) % delay_size;

                    let curr_l = self.delay_buffer_l[read_idx_curr];
                    let curr_r = self.delay_buffer_r[read_idx_curr];
                    let prev_l = self.delay_buffer_l[read_idx_prev];
                    let prev_r = self.delay_buffer_r[read_idx_prev];

                    (
                        prev_l * (1.0 - weight) + curr_l * weight,
                        prev_r * (1.0 - weight) + curr_r * weight,
                    )
                } else {
                    let read_idx =
                        (self.delay_ptr + delay_size - self.current_delay_samples) % delay_size;
                    (self.delay_buffer_l[read_idx], self.delay_buffer_r[read_idx])
                };

                // Flush denormals
                if delayed_l.abs() < 1e-15 {
                    delayed_l = 0.0;
                }
                if delayed_r.abs() < 1e-15 {
                    delayed_r = 0.0;
                }

                // Write feedback to delay buffer (mix dry input and feedback) and clamp to stabilize feedback
                let input_l = mix_l + (delayed_r * self.delay_feedback).clamp(-1.0, 1.0);
                let input_r = mix_r + (delayed_l * self.delay_feedback).clamp(-1.0, 1.0);

                self.delay_buffer_l[self.delay_ptr] =
                    if input_l.abs() < 1e-15 { 0.0 } else { input_l };
                self.delay_buffer_r[self.delay_ptr] =
                    if input_r.abs() < 1e-15 { 0.0 } else { input_r };

                self.delay_ptr = (self.delay_ptr + 1) % delay_size;

                // Mix dry signals with wet delay signals
                mix_l += delayed_l * 0.4;
                mix_r += delayed_r * 0.4;
            }
        }

        // Final output hard clamp & finite check
        mix_l = mix_l.clamp(-1.0, 1.0);
        mix_r = mix_r.clamp(-1.0, 1.0);
        if !mix_l.is_finite() {
            mix_l = 0.0;
        }
        if !mix_r.is_finite() {
            mix_r = 0.0;
        }

        (mix_l, mix_r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_frequency_conversion() {
        // Test standard middle C (note 60) -> ~261.63 Hz
        let freq_c4 = 440.0 * 2.0f32.powf((60.0 - 69.0) / 12.0);
        assert!((freq_c4 - 261.63).abs() < 0.1);

        // Test standard concert pitch A4 (note 69) -> 440.0 Hz
        let freq_a4 = 440.0 * 2.0f32.powf((69.0 - 69.0) / 12.0);
        assert_eq!(freq_a4, 440.0);
    }

    #[test]
    fn test_adsr_envelope() {
        let config = AdsrConfig {
            attack: 0.1,
            decay: 0.1,
            sustain: 0.5,
            release: 0.2,
        };
        let mut env = AdsrEnvelope::new(config, 44100.0);

        // Initially in idle state
        assert_eq!(env.state, EnvelopeState::Idle);
        assert_eq!(env.current_value, 0.0);

        // Trigger note_on
        env.trigger_on();
        assert_eq!(env.state, EnvelopeState::Attack);

        // Process some ticks to transition
        env.tick(); // should increment value
        assert!(env.current_value > 0.0);
    }

    #[test]
    fn test_synth_engine_new() {
        let engine = SynthEngine::new(44100.0);
        assert_eq!(engine.sample_rate, 44100.0);
        assert!(engine.delay_enabled);
        assert!(engine.filter_enabled);
        assert_eq!(engine.instruments.len(), 4);
        assert_eq!(engine.instruments[0].name, "Lead Synth");
    }

    #[test]
    fn test_voice_allocator() {
        let mut engine = SynthEngine::new(44100.0);

        // Ensure no active voices initially
        assert_eq!(engine.voices.len(), 0);

        // Trigger note-on on Track 0
        engine.note_on(0, 60, 0.8);
        assert_eq!(engine.voices.len(), 1);
        assert_eq!(engine.voices[0].note, 60);
        assert_eq!(engine.voices[0].track_idx, 0);

        // Trigger note-off on Track 0
        engine.note_off(0, 60);
        // Note: the voice will transition to Release phase, so it is still active until released!
        assert_eq!(engine.voices.len(), 1);
        assert!(env_state_eq(
            engine.voices[0].envelope.state,
            EnvelopeState::Release
        ));
    }

    // Helper to compare EnvelopeState as it doesn't derive PartialEq
    fn env_state_eq(a: EnvelopeState, b: EnvelopeState) -> bool {
        match (a, b) {
            (EnvelopeState::Idle, EnvelopeState::Idle) => true,
            (EnvelopeState::Attack, EnvelopeState::Attack) => true,
            (EnvelopeState::Decay, EnvelopeState::Decay) => true,
            (EnvelopeState::Sustain, EnvelopeState::Sustain) => true,
            (EnvelopeState::Release, EnvelopeState::Release) => true,
            _ => false,
        }
    }

    #[test]
    fn test_note_off_track_scoping() {
        let mut engine = SynthEngine::new(44100.0);

        // Trigger note 60 on Track 0 and Track 1
        engine.note_on(0, 60, 0.8);
        engine.note_on(1, 60, 0.8);
        assert_eq!(engine.voices.len(), 2);

        // Turn off note 60 on Track 0
        engine.note_off(0, 60);

        // Verify that voice for Track 0 is in Release, but Track 1 voice is still in Attack/Decay/Sustain
        let v0 = engine.voices.iter().find(|v| v.track_idx == 0).unwrap();
        let v1 = engine.voices.iter().find(|v| v.track_idx == 1).unwrap();
        assert!(env_state_eq(v0.envelope.state, EnvelopeState::Release));
        assert!(!env_state_eq(v1.envelope.state, EnvelopeState::Release));
    }

    #[test]
    fn test_constant_power_panning() {
        // Center pan
        {
            let mut engine = SynthEngine::new(44100.0);
            engine.instruments[0].pan = 0.0;
            engine.note_on(0, 60, 1.0);
            let mut l_center = 0.0;
            let mut r_center = 0.0;
            for _ in 0..10 {
                let (l, r) = engine.process_next_sample();
                l_center += l;
                r_center += r;
            }
            assert!(l_center.abs() > 1e-5);
            assert!((l_center - r_center).abs() < 1e-5);
        }

        // Left pan
        {
            let mut engine = SynthEngine::new(44100.0);
            engine.instruments[0].pan = -1.0;
            engine.note_on(0, 60, 1.0);
            let mut l_left = 0.0;
            let mut r_left = 0.0;
            for _ in 0..10 {
                let (l, r) = engine.process_next_sample();
                l_left += l;
                r_left += r;
            }
            assert!(l_left.abs() > 1e-5);
            assert_eq!(r_left, 0.0);
        }

        // Right pan
        {
            let mut engine = SynthEngine::new(44100.0);
            engine.instruments[0].pan = 1.0;
            engine.note_on(0, 60, 1.0);
            let mut l_right = 0.0;
            let mut r_right = 0.0;
            for _ in 0..10 {
                let (l, r) = engine.process_next_sample();
                l_right += l;
                r_right += r;
            }
            assert_eq!(l_right, 0.0);
            assert!(r_right.abs() > 1e-5);
        }
    }

    #[test]
    fn test_polyblep_oscillators() {
        let mut voice_saw = Voice::new(
            0,
            60,
            1.0,
            InstrumentType::Subtractive,
            Waveform::Saw,
            AdsrConfig {
                attack: 0.0,
                decay: 0.0,
                sustain: 1.0,
                release: 0.0,
            },
            1.0,
            1.0,
            44100.0,
        );

        for _ in 0..100 {
            let sample = voice_saw.tick();
            assert!((-1.01..=1.01).contains(&sample));
        }
    }
}
