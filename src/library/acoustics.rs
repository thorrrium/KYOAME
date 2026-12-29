use std::{
    fs::File,
    path::Path,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};

use realfft::{RealFftPlanner, RealToComplex, num_complex::Complex32};
use symphonia::core::{
    codecs::audio::AudioDecoderOptions,
    formats::{FormatOptions, TrackType, probe::Hint},
    io::MediaSourceStream,
    meta::MetadataOptions,
};

use super::Result;
use crate::persist::WaveMood;

pub const ACOUSTIC_VERSION: i64 = 1;
pub const FEATURE_COUNT: usize = 12;
pub type AcousticVector = [f32; FEATURE_COUNT];

const FFT_SIZE: usize = 2048;
const HOP_SIZE: usize = 1024;
const MAX_SECONDS: f64 = 45.0;
const INTRO_SKIP_AFTER_SECONDS: f64 = 24.0;
const INTRO_SKIP_SECONDS: f64 = 8.0;

pub(super) struct AcousticCollector {
    sample_rate: u32,
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    ring: Vec<f32>,
    buf: Vec<f32>,
    spectrum: Vec<Complex32>,
    prev_mag: Vec<f32>,
    samples_fed: u64,
    max_samples: u64,
    frames: Vec<FrameStats>,
    frame_flux: Vec<f32>,
    scratch: Vec<Complex32>,
}

#[derive(Clone, Copy)]
struct FrameStats {
    energy_db: f32,
    centroid_log: f32,
    rolloff_log: f32,
    flatness: f32,
    zcr: f32,
    sub_ratio: f32,
    low_ratio: f32,
    mid_ratio: f32,
    high_ratio: f32,
}

impl AcousticCollector {
    pub(super) fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8_000);
        let mut planner = RealFftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(FFT_SIZE);
        let spectrum = fft.make_output_vec();
        let scratch = fft.make_scratch_vec();
        let window: Vec<f32> = (0..FFT_SIZE)
            .map(|i| {
                let phase = std::f32::consts::TAU * i as f32 / (FFT_SIZE - 1) as f32;
                0.5 * (1.0 - phase.cos())
            })
            .collect();
        Self {
            sample_rate: sr,
            fft,
            window,
            ring: Vec::with_capacity(FFT_SIZE * 2),
            buf: vec![0.0; FFT_SIZE],
            prev_mag: vec![0.0; spectrum.len()],
            spectrum,
            scratch,
            samples_fed: 0,
            max_samples: (f64::from(sr) * MAX_SECONDS) as u64,
            frames: Vec::with_capacity(1400),
            frame_flux: Vec::with_capacity(1400),
        }
    }

    pub(super) fn is_complete(&self) -> bool {
        self.samples_fed >= self.max_samples
    }

    pub(super) fn push_interleaved(&mut self, samples: &[f32], channels: usize) {
        if channels == 0 || self.is_complete() {
            return;
        }
        let inv_ch = 1.0 / channels as f32;
        for frame in samples.chunks_exact(channels) {
            if self.samples_fed >= self.max_samples {
                break;
            }
            let mut mono = 0.0f32;
            for &s in frame {
                if s.is_finite() {
                    mono += s;
                }
            }
            self.ring.push(mono * inv_ch);
            self.samples_fed += 1;
            if self.ring.len() >= FFT_SIZE {
                self.process_frame();
                self.ring.drain(..HOP_SIZE);
            }
        }
    }

    fn process_frame(&mut self) {
        let mut energy_sum = 0.0f32;
        let mut zc = 0usize;
        let mut prev_s = self.ring[0];
        for i in 0..FFT_SIZE {
            let s = self.ring[i];
            energy_sum += s * s;
            if (s >= 0.0) != (prev_s >= 0.0) {
                zc += 1;
            }
            prev_s = s;
            self.buf[i] = s * self.window[i];
        }
        let rms = (energy_sum / FFT_SIZE as f32).sqrt().max(1e-6);
        let energy_db = 20.0 * rms.log10();
        let zcr = zc as f32 / FFT_SIZE as f32;

        if self
            .fft
            .process_with_scratch(&mut self.buf, &mut self.spectrum, &mut self.scratch)
            .is_err()
        {
            return;
        }

        let bin_hz = self.sample_rate as f32 / FFT_SIZE as f32;
        let mut total_pow = 0.0f32;
        let mut weighted_hz = 0.0f32;
        let mut log_pow_sum = 0.0f32;
        let mut active_bins = 0usize;
        let mut sub_pow = 0.0f32;
        let mut low_pow = 0.0f32;
        let mut mid_pow = 0.0f32;
        let mut high_pow = 0.0f32;
        let mut flux = 0.0f32;

        for (i, c) in self.spectrum.iter().enumerate().skip(1) {
            let hz = i as f32 * bin_hz;
            let mag = (c.re * c.re + c.im * c.im).sqrt();
            let pow = mag * mag;
            total_pow += pow;
            weighted_hz += pow * hz;
            if hz <= 12_000.0 {
                log_pow_sum += (pow + 1e-12).ln();
                active_bins += 1;
            }
            if (20.0..150.0).contains(&hz) {
                sub_pow += pow;
            } else if (150.0..500.0).contains(&hz) {
                low_pow += pow;
            } else if (500.0..2_500.0).contains(&hz) {
                mid_pow += pow;
            } else if (2_500.0..=12_000.0).contains(&hz) {
                high_pow += pow;
            }
            let diff = mag - self.prev_mag[i];
            if diff > 0.0 {
                flux += diff;
            }
            self.prev_mag[i] = mag;
        }

        let denom = total_pow.max(1e-12);
        let centroid_hz = (weighted_hz / denom).clamp(200.0, 9_000.0);
        let centroid_log = ((centroid_hz / 200.0).ln() / (9_000.0f32 / 200.0).ln()).clamp(0.0, 1.0);

        let target_roll = total_pow * 0.85;
        let mut acc_pow = 0.0f32;
        let mut roll_hz = 200.0f32;
        for (i, c) in self.spectrum.iter().enumerate().skip(1) {
            acc_pow += c.re * c.re + c.im * c.im;
            if acc_pow >= target_roll {
                roll_hz = (i as f32 * bin_hz).clamp(200.0, 14_000.0);
                break;
            }
        }
        let rolloff_log = ((roll_hz / 200.0).ln() / (14_000.0f32 / 200.0).ln()).clamp(0.0, 1.0);

        let flatness = if active_bins > 0 && total_pow > 1e-10 {
            let geom = (log_pow_sum / active_bins as f32).exp();
            let arith = denom / active_bins as f32;
            (geom / arith.max(1e-12)).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let band_total = (sub_pow + low_pow + mid_pow + high_pow).max(1e-12);
        self.frames.push(FrameStats {
            energy_db,
            centroid_log,
            rolloff_log,
            flatness,
            zcr,
            sub_ratio: (sub_pow / band_total).clamp(0.0, 1.0),
            low_ratio: (low_pow / band_total).clamp(0.0, 1.0),
            mid_ratio: (mid_pow / band_total).clamp(0.0, 1.0),
            high_ratio: (high_pow / band_total).clamp(0.0, 1.0),
        });
        self.frame_flux.push(flux);
    }

    pub(super) fn finish(self) -> Option<AcousticVector> {
        let total_sec = self.samples_fed as f64 / f64::from(self.sample_rate);
        let skip_frames = if total_sec >= INTRO_SKIP_AFTER_SECONDS {
            ((INTRO_SKIP_SECONDS * f64::from(self.sample_rate)) / HOP_SIZE as f64) as usize
        } else {
            0
        };
        let slice_start = skip_frames.min(self.frames.len().saturating_sub(4));
        let frames = &self.frames[slice_start..];
        let flux = &self.frame_flux[slice_start..];
        if frames.len() < 4 {
            return None;
        }

        let n = frames.len() as f32;
        let mean_db = frames.iter().map(|f| f.energy_db).sum::<f32>() / n;
        let var_db = frames
            .iter()
            .map(|f| {
                let d = f.energy_db - mean_db;
                d * d
            })
            .sum::<f32>()
            / n;
        let std_db = var_db.sqrt();

        let energy = ((mean_db + 40.0) / 40.0).clamp(0.0, 1.0);
        let dynamics = (std_db / 16.0).clamp(0.0, 1.0);
        let brightness = (frames.iter().map(|f| f.centroid_log).sum::<f32>() / n).clamp(0.0, 1.0);
        let rolloff = (frames.iter().map(|f| f.rolloff_log).sum::<f32>() / n).clamp(0.0, 1.0);
        let flatness = (frames.iter().map(|f| f.flatness).sum::<f32>() / n).clamp(0.0, 1.0);
        let zcr = ((frames.iter().map(|f| f.zcr).sum::<f32>() / n) / 0.25).clamp(0.0, 1.0);
        let sub_bass = (frames.iter().map(|f| f.sub_ratio).sum::<f32>() / n).clamp(0.0, 1.0);
        let bass_low_mid = (frames.iter().map(|f| f.low_ratio).sum::<f32>() / n).clamp(0.0, 1.0);
        let mid_vocal = (frames.iter().map(|f| f.mid_ratio).sum::<f32>() / n).clamp(0.0, 1.0);
        let high_presence = (frames.iter().map(|f| f.high_ratio).sum::<f32>() / n).clamp(0.0, 1.0);

        let (tempo, pulse) = estimate_tempo(flux, self.sample_rate);

        let out = [
            energy,
            dynamics,
            brightness,
            rolloff,
            flatness,
            zcr,
            sub_bass,
            bass_low_mid,
            mid_vocal,
            high_presence,
            tempo,
            pulse,
        ];
        if out.iter().any(|v| !v.is_finite()) {
            None
        } else {
            Some(out)
        }
    }
}

fn estimate_tempo(flux: &[f32], sample_rate: u32) -> (f32, f32) {
    if flux.len() < 16 {
        return (0.5, 0.0);
    }
    let fps = sample_rate as f32 / HOP_SIZE as f32;
    let mean = flux.iter().sum::<f32>() / flux.len() as f32;
    let raw: Vec<f32> = flux.iter().map(|&x| (x - mean).max(0.0)).collect();
    // Smooth onset spikes slightly so sub-frame quantization at 1024-sample hops
    // does not favor exact double-period (half-BPM) lags.
    let mut centered = Vec::with_capacity(raw.len());
    for i in 0..raw.len() {
        let prev = if i > 0 { raw[i - 1] } else { raw[i] };
        let next = if i + 1 < raw.len() { raw[i + 1] } else { raw[i] };
        centered.push(0.25 * prev + 0.5 * raw[i] + 0.25 * next);
    }
    let zero_lag: f32 = centered.iter().map(|&x| x * x).sum();
    if zero_lag <= 1e-8 {
        return (0.5, 0.0);
    }

    let min_lag = (fps * 60.0 / 180.0).floor().max(1.0) as usize;
    let max_lag = (fps * 60.0 / 60.0).ceil() as usize;
    let max_lag = max_lag.min(centered.len().saturating_sub(2));
    if min_lag >= max_lag {
        return (0.5, 0.0);
    }

    let mut best_lag = min_lag;
    let mut best_score = 0.0f32;
    let mut best_corr = 0.0f32;
    let mean_sq = zero_lag / centered.len() as f32;
    for lag in min_lag..=max_lag {
        let count = centered.len() - lag;
        let mut acc = 0.0f32;
        for i in 0..count {
            acc += centered[i] * centered[i + lag];
        }
        let norm = (acc / count as f32) / mean_sq.max(1e-12);
        let bpm = fps * 60.0 / lag as f32;
        // Mild perceptual octave preference around 120 BPM to break exact 2:1 ties.
        let oct_dist = (bpm / 120.0).log2();
        let prior = (-0.5 * (oct_dist / 0.75).powi(2)).exp();
        let score = norm * (0.75 + 0.25 * prior);
        if score > best_score {
            best_score = score;
            best_corr = norm;
            best_lag = lag;
        }
    }
    let bpm = (fps * 60.0 / best_lag as f32).clamp(60.0, 180.0);
    let tempo = ((bpm - 60.0) / 120.0).clamp(0.0, 1.0);
    let pulse = (best_corr * 2.5).clamp(0.0, 1.0);
    (tempo, pulse)
}

pub fn extract_file(path: &Path, cancelled: impl Fn() -> bool) -> Result<Option<AcousticVector>> {
    let stream = MediaSourceStream::new(Box::new(File::open(path)?), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|part| part.to_str()) {
        hint.with_extension(ext);
    }
    let mut format = symphonia::default::get_probe().probe(
        &hint,
        stream,
        FormatOptions::default(),
        MetadataOptions::default(),
    )?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or("нет звуковой дорожки")?;
    let id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or("нет параметров аудио")?;
    let mut decoder = pslsvt_snd::audio_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default().gapless(true))?;
    let mut collector: Option<AcousticCollector> = None;
    let mut samples: Vec<f32> = Vec::new();
    let mut throttle = Instant::now();
    while let Some(packet) = format.next_packet()? {
        if cancelled() {
            return Err("анализ остановлен".into());
        }
        if packet.track_id != id {
            continue;
        }
        let audio = decoder.decode(&packet)?;
        let rate = audio.spec().rate();
        let channels = audio.spec().channels().count();
        if channels == 0 {
            continue;
        }
        let col = collector.get_or_insert_with(|| AcousticCollector::new(rate));
        if col.is_complete() {
            break;
        }
        samples.resize(audio.samples_interleaved(), 0.0);
        audio.copy_to_slice_interleaved(&mut samples);
        col.push_interleaved(&samples, channels);
        if col.is_complete() {
            break;
        }
        if throttle.elapsed() >= Duration::from_millis(8) {
            thread::sleep(Duration::from_millis(2));
            throttle = Instant::now();
        }
    }
    Ok(collector.and_then(AcousticCollector::finish))
}

pub(super) fn encode_blob(v: &AcousticVector) -> [u8; FEATURE_COUNT * 4] {
    let mut out = [0u8; FEATURE_COUNT * 4];
    for (i, &val) in v.iter().enumerate() {
        out[i * 4..(i + 1) * 4].copy_from_slice(&val.to_le_bytes());
    }
    out
}

pub(super) fn decode_blob(bytes: &[u8]) -> Option<AcousticVector> {
    if bytes.len() != FEATURE_COUNT * 4 {
        return None;
    }
    let mut out = [0.0f32; FEATURE_COUNT];
    for (i, slot) in out.iter_mut().enumerate() {
        let arr: [u8; 4] = bytes[i * 4..(i + 1) * 4].try_into().ok()?;
        let val = f32::from_le_bytes(arr);
        if !val.is_finite() {
            return None;
        }
        *slot = val.clamp(0.0, 1.0);
    }
    Some(out)
}

pub fn acoustic_similarity(a: &AcousticVector, b: &AcousticVector) -> f32 {
    const WEIGHTS: [f32; FEATURE_COUNT] = [
        1.4, // energy
        0.9, // dynamics
        1.2, // brightness
        1.0, // rolloff
        0.8, // flatness
        0.7, // zcr
        1.1, // sub_bass
        0.9, // bass_low_mid
        0.9, // mid_vocal
        0.9, // high_presence
        1.2, // tempo
        1.0, // pulse
    ];
    let mut weighted_sq = 0.0f32;
    let mut weight_sum = 0.0f32;
    for i in 0..FEATURE_COUNT {
        let diff = a[i] - b[i];
        weighted_sq += WEIGHTS[i] * diff * diff;
        weight_sum += WEIGHTS[i];
    }
    let dist = (weighted_sq / weight_sum).sqrt();
    (1.0 - dist * 1.45).clamp(0.0, 1.0)
}

pub fn mood_fit(v: &AcousticVector, mood: WaveMood) -> f32 {
    let energy = v[0];
    let brightness = v[2];
    let rolloff = v[3];
    let flatness = v[4];
    let sub_bass = v[6];
    let tempo = v[10];
    let pulse = v[11];

    match mood {
        WaveMood::Any => 1.0,
        WaveMood::Calm => {
            let mut score = 0.34 * (1.0 - energy)
                + 0.22 * (1.0 - tempo)
                + 0.20 * (1.0 - pulse)
                + 0.14 * (1.0 - flatness)
                + 0.10 * (1.0 - brightness);
            if energy > 0.68 {
                score *= (1.0 - (energy - 0.68) * 2.2).clamp(0.15, 1.0);
            }
            score.clamp(0.0, 1.0)
        }
        WaveMood::Energetic => {
            let mut score = 0.32 * energy
                + 0.24 * tempo
                + 0.22 * pulse
                + 0.12 * sub_bass
                + 0.10 * brightness;
            if energy < 0.30 {
                score *= (0.35 + energy * 2.0).clamp(0.20, 1.0);
            }
            score.clamp(0.0, 1.0)
        }
        WaveMood::Nocturnal => {
            let mut score = 0.30 * (1.0 - brightness)
                + 0.26 * (1.0 - energy)
                + 0.20 * (1.0 - rolloff)
                + 0.14 * (1.0 - tempo)
                + 0.10 * (1.0 - pulse);
            if energy > 0.70 {
                score *= (1.0 - (energy - 0.70) * 2.4).clamp(0.12, 1.0);
            }
            score.clamp(0.0, 1.0)
        }
        WaveMood::Bright => {
            let score = 0.30 * brightness
                + 0.24 * rolloff
                + 0.18 * energy
                + 0.16 * (1.0 - flatness)
                + 0.12 * pulse;
            score.clamp(0.0, 1.0)
        }
    }
}

pub fn lufs_mood_fit(lufs: f64, mood: WaveMood) -> f32 {
    let e = ((lufs + 24.0) / 19.0).clamp(0.0, 1.0) as f32;
    match mood {
        WaveMood::Any => 1.0,
        WaveMood::Calm => (1.0 - e * 0.90).clamp(0.05, 1.0),
        WaveMood::Nocturnal => (1.0 - e * 0.85).clamp(0.08, 1.0),
        WaveMood::Energetic => (0.20 + e * 0.80).clamp(0.05, 1.0),
        WaveMood::Bright => (0.35 + e * 0.55).clamp(0.05, 1.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_wave(freq: f32, amp: f32, sr: u32, secs: f32) -> Vec<f32> {
        let len = (sr as f32 * secs) as usize;
        (0..len)
            .map(|i| amp * (std::f32::consts::TAU * freq * i as f32 / sr as f32).sin())
            .collect()
    }

    fn noise_wave(amp: f32, sr: u32, secs: f32) -> Vec<f32> {
        let len = (sr as f32 * secs) as usize;
        let mut x = 0x1234_5678_u32;
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                amp * ((x as f32 / u32::MAX as f32) * 2.0 - 1.0)
            })
            .collect()
    }

    fn pulsed_wave(bpm: f32, sr: u32, secs: f32) -> Vec<f32> {
        let len = (sr as f32 * secs) as usize;
        let period = sr as f32 * 60.0 / bpm;
        (0..len)
            .map(|i| {
                let phase = (i as f32 % period) / sr as f32;
                let env = (-phase * 14.0).exp();
                0.7 * env * (std::f32::consts::TAU * 110.0 * i as f32 / sr as f32).sin()
            })
            .collect()
    }

    fn collect_mono(samples: &[f32], sr: u32) -> AcousticVector {
        let mut c = AcousticCollector::new(sr);
        c.push_interleaved(samples, 1);
        c.finish().expect("should produce acoustic vector")
    }

    #[test]
    fn acoustics_distinguishes_tone_noise_loudness_and_rhythm() {
        let sr = 44_100;
        let loud_sine = collect_mono(&sine_wave(440.0, 0.8, sr, 4.0), sr);
        let quiet_sine = collect_mono(&sine_wave(440.0, 0.05, sr, 4.0), sr);
        let noise = collect_mono(&noise_wave(0.3, sr, 4.0), sr);
        let rhythm = collect_mono(&pulsed_wave(120.0, sr, 8.0), sr);

        assert!(loud_sine[0] > quiet_sine[0], "loud sine energy > quiet sine");
        assert!(noise[4] > loud_sine[4], "white noise flatness > pure sine");
        assert!(rhythm[11] > loud_sine[11], "pulsed beat has stronger pulse");
        let bpm_est = 60.0 + rhythm[10] * 120.0;
        assert!(
            (bpm_est - 120.0).abs() < 12.0,
            "expected ~120 BPM, got {bpm_est}"
        );
        assert!(
            acoustic_similarity(&loud_sine, &loud_sine) > 0.99,
            "self-similarity should be ~1.0"
        );
        assert!(
            mood_fit(&rhythm, WaveMood::Energetic) > mood_fit(&quiet_sine, WaveMood::Energetic),
            "rhythm fits Energetic better than quiet sine"
        );
    }

    #[test]
    fn acoustic_blob_roundtrip() {
        let v = [
            0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0, 0.25, 0.75,
        ];
        let blob = encode_blob(&v);
        let decoded = decode_blob(&blob).expect("valid blob");
        assert_eq!(decoded, v);
        assert!(decode_blob(&[0u8; 4]).is_none());
    }
}
