//! FFT and display physics live exclusively on a non-real-time worker.
use super::{
    Frame, Result, SpectrumFrame,
    tap::{Sample, Tap},
};
use realfft::{RealFftPlanner, RealToComplex, num_complex::Complex32};
use std::{
    f32::consts::TAU,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const MIN_FREQUENCY: f32 = 50.0;
const MAX_FREQUENCY: f32 = 10_000.0;
const BASS_CUTOFF: f32 = 100.0;
const REST_LEVEL: f32 = 0.85;

#[derive(Clone, Copy, PartialEq)]
pub struct SpectrumSettings {
    pub bands: u8,
    pub fps: u8,
    pub gravity: f32,
    pub smoothing_ms: u16,
    pub spread: u8,
    pub sensitivity: u16,
}

impl Default for SpectrumSettings {
    fn default() -> Self {
        Self {
            bands: 40,
            fps: 60,
            gravity: 25.0,
            smoothing_ms: 45,
            spread: 0,
            sensitivity: 100,
        }
    }
}

impl SpectrumSettings {
    fn clamped(self) -> Self {
        Self {
            bands: self.bands.clamp(16, 64),
            fps: self.fps.clamp(10, 120),
            gravity: if self.gravity.is_finite() {
                self.gravity.clamp(0.0, 200.0)
            } else {
                Self::default().gravity
            },
            smoothing_ms: self.smoothing_ms.min(500),
            spread: self.spread.min(100),
            sensitivity: self.sensitivity.clamp(50, 200),
        }
    }

    fn period(self) -> Duration {
        Duration::from_secs_f64(1.0 / f64::from(self.fps))
    }
}

fn vu_level(rms: f32) -> f32 {
    ((20.0 * (rms + 1e-4).log10() + 60.0) / 60.0).clamp(0.0, 1.0)
}

struct FftWindow {
    fft: Arc<dyn RealToComplex<f32>>,
    input: Vec<f32>,
    output: Vec<Complex32>,
    scratch: Vec<Complex32>,
    hann: Vec<f32>,
    power: Vec<f32>,
    bin_width: f32,
}

impl FftWindow {
    fn new(size: usize, rate: u32) -> Self {
        let fft = RealFftPlanner::new().plan_fft_forward(size);
        Self {
            input: fft.make_input_vec(),
            output: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            fft,
            hann: (0..size)
                .map(|i| 0.5 - 0.5 * (TAU * i as f32 / size as f32).cos())
                .collect(),
            power: vec![0.0; size / 2 + 1],
            bin_width: rate as f32 / size as f32,
        }
    }

    fn measure(&mut self, history: &[Frame], cursor: usize) -> Result<[f32; 2]> {
        self.power.fill(0.0);
        let size = self.input.len();
        let start = (cursor + history.len() - size) % history.len();
        let mut mean_squares = [0.0; 2];
        // Analyze both channels independently so opposite-phase stereo stays visible.
        for (channel, mean_square) in mean_squares.iter_mut().enumerate() {
            for (i, input) in self.input.iter_mut().enumerate() {
                let value = history[(start + i) & (history.len() - 1)][channel];
                *mean_square += value * value;
                *input = value * self.hann[i];
            }
            *mean_square /= size as f32;
            self.fft
                .process_with_scratch(&mut self.input, &mut self.output, &mut self.scratch)
                .map_err(|e| format!("ошибка FFT: {e}"))?;
            for (sum, bin) in self.power.iter_mut().zip(&self.output) {
                *sum += bin.norm_sqr() * 0.5;
            }
        }
        Ok(mean_squares)
    }
}

struct Band {
    bass: bool,
    bins: std::ops::Range<usize>,
    center_hz: f32,
    weight: f32,
}

impl Band {
    fn measure(&self, bass: &FftWindow, main: &FftWindow) -> f32 {
        let window = if self.bass { bass } else { main };
        let magnitude: f32 = window.power[self.bins.clone()]
            .iter()
            .map(|power| power.sqrt())
            .sum();
        magnitude * self.weight
    }
}

fn append_bands(
    bands: &mut Vec<Band>,
    window: &FftWindow,
    bass: bool,
    count: usize,
    low: f32,
    high: f32,
) {
    let width = window.bin_width;
    let mut first = (low / width).ceil().max(1.0) as usize;
    let last = (high / width).ceil().min(window.power.len() as f32) as usize;
    for index in 1..=count {
        let edge = low * (high / low).powf(index as f32 / count as f32);
        // Reserve one distinct bin for each remaining bar when rounding the boundaries.
        let end = ((edge / width).ceil() as usize).clamp(first + 1, last - (count - index));
        let center_hz = ((first + end - 1) as f32 * 0.5) * width;
        let frequency_weight = (center_hz / 1_000.0).powf(0.85);
        bands.push(Band {
            bass,
            bins: first..end,
            center_hz,
            weight: 4.0 * frequency_weight / (window.input.len() * (end - first)) as f32,
        });
        first = end;
    }
}

#[derive(Clone, Default)]
struct Motion {
    height: f32,
    fall_from: f32,
    fall_elapsed: f32,
    peak: f32,
    peak_hold: f32,
}

impl Motion {
    fn advance(&mut self, target: f32, settings: SpectrumSettings, dt: f32) {
        self.fall_elapsed += dt;
        let progress = self.fall_elapsed / 0.16;
        let falling =
            self.fall_from * (1.0 - settings.gravity / 100.0 * progress * progress).max(0.0);
        if target >= falling || settings.gravity == 0.0 {
            self.fall_from = target;
            self.fall_elapsed = 0.0;
        }
        let target = if self.fall_elapsed == 0.0 {
            target
        } else {
            falling
        };
        let smoothing = f32::from(settings.smoothing_ms) / 1_000.0;
        let time_constant = if target > self.height {
            smoothing * 0.25
        } else {
            smoothing
        };
        let response = if time_constant == 0.0 {
            1.0
        } else {
            1.0 - (-dt / time_constant).exp()
        };
        self.height += (target - self.height) * response;
        if self.height >= self.peak {
            self.peak = self.height;
            self.peak_hold = 0.18;
        } else {
            let falling = (dt - self.peak_hold).max(0.0);
            self.peak_hold = (self.peak_hold - dt).max(0.0);
            self.peak = (self.peak - 1.6 * falling).max(self.height);
        }
    }
}

struct Analyzer {
    main: FftWindow,
    bass: FftWindow,
    history: Vec<Frame>,
    cursor: usize,
    last: Option<(u64, u64, bool)>,
    bands: Vec<Band>,
    motion: Vec<Motion>,
    targets: Vec<f32>,
    auto_gain: Option<f32>,
}

impl Analyzer {
    fn new(rate: u32, count: u8) -> Self {
        let size = 2048 * rate.div_ceil(48_000).next_power_of_two().clamp(1, 8) as usize;
        let mut analyzer = Self {
            main: FftWindow::new(size, rate),
            bass: FftWindow::new(2 * size, rate),
            history: vec![[0.0; 2]; 2 * size],
            cursor: 0,
            last: None,
            bands: Vec::new(),
            motion: Vec::new(),
            targets: Vec::new(),
            auto_gain: None,
        };
        analyzer.set_bands(count);
        analyzer
    }

    fn set_bands(&mut self, count: u8) {
        let count = usize::from(count);
        let high = MAX_FREQUENCY.min(self.main.bin_width * (self.main.power.len() - 1) as f32);
        let low = MIN_FREQUENCY.min(high * 0.1);
        let split = BASS_CUTOFF.min(high * 0.25);
        let bass_width = self.bass.bin_width;
        let bass_bins = (split / bass_width).ceil() as usize - (low / bass_width).ceil() as usize;
        let bass_share = ((split / low).ln() / (high / low).ln() * count as f32).round();
        let bass_count = (bass_share as usize).min(bass_bins).min(count - 1);
        self.bands.clear();
        append_bands(&mut self.bands, &self.bass, true, bass_count, low, split);
        let main_low = if bass_count > 0 { split } else { low };
        append_bands(
            &mut self.bands,
            &self.main,
            false,
            count - bass_count,
            main_low,
            high,
        );
        self.motion = vec![Motion::default(); count];
        self.targets = vec![0.0; count];
    }

    fn push(&mut self, sample: Sample) {
        if self.last.is_some_and(|(seq, epoch, live)| {
            seq.wrapping_add(1) != sample.sequence || epoch != sample.epoch || live != sample.live
        }) {
            // Neither seek boundaries nor observation gaps may mix unrelated windows.
            self.history.fill([0.0; 2]);
            self.motion.fill(Motion::default());
            self.auto_gain = None;
        }
        self.history[self.cursor] = sample.frame;
        self.cursor = (self.cursor + 1) % self.history.len();
        self.last = Some((sample.sequence, sample.epoch, sample.live));
    }

    fn measure(&mut self) -> Result<[f32; 2]> {
        let mean_squares = self.main.measure(&self.history, self.cursor)?;
        self.bass.measure(&self.history, self.cursor)?;
        for (target, band) in self.targets.iter_mut().zip(&self.bands) {
            *target = band.measure(&self.bass, &self.main);
        }
        Ok(mean_squares)
    }

    fn scale(&mut self, dt: f32, sensitivity: u16) {
        let max = self.targets.iter().copied().fold(0.0, f32::max);
        if max >= 1e-5 {
            let desired = (REST_LEVEL / max).clamp(0.25, 2_000.0);
            let gain = self.auto_gain.get_or_insert(desired);
            // Keep successive beats distinct. Reduce gain quickly and restore it slowly.
            let seconds = if desired < *gain { 0.12 } else { 3.0 };
            *gain += (desired - *gain) * (1.0 - (-dt / seconds).exp());
        }
        let gain = self.auto_gain.unwrap_or(1.0) * f32::from(sensitivity) / 100.0;
        for target in &mut self.targets {
            *target = (*target * gain).clamp(0.0, 1.0);
        }
    }

    fn animate(&mut self, settings: SpectrumSettings, dt: f32) {
        if settings.spread > 0 {
            let spread = 0.3 + f32::from(settings.spread) / 100.0 * 0.4;
            for i in 1..self.targets.len() {
                self.targets[i] = self.targets[i].max(self.targets[i - 1] * spread);
            }
            for i in (1..self.targets.len()).rev() {
                self.targets[i - 1] = self.targets[i - 1].max(self.targets[i] * spread);
            }
        }
        for (motion, &target) in self.motion.iter_mut().zip(&self.targets) {
            motion.advance(target, settings, dt);
        }
    }
}

pub(super) struct Spectrum {
    latest: Arc<Mutex<SpectrumFrame>>,
    settings: Arc<Mutex<SpectrumSettings>>,
    stop: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    worker: Option<JoinHandle<()>>,
}

impl Spectrum {
    pub fn new(rate: u32) -> Result<(Tap, Self)> {
        let (tap, mut consumer) = Tap::new();
        let latest = Arc::new(Mutex::new(SpectrumFrame::default()));
        let settings = Arc::new(Mutex::new(SpectrumSettings::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let worker_latest = Arc::clone(&latest);
        let worker_settings = Arc::clone(&settings);
        let worker_stop = Arc::clone(&stop);
        let dropped = Arc::clone(&tap.dropped);
        let worker = thread::Builder::new()
            .name("audio-spectrum".into())
            .spawn(move || {
                let mut active = SpectrumSettings::default();
                let mut analyzer = Analyzer::new(rate, active.bands);
                let start = Instant::now();
                let mut previous = start;
                let mut period = active.period();
                let mut next = start + period;
                let mut last_data = start;
                let mut sequence = 0;
                while !worker_stop.load(Ordering::Acquire) {
                    // Bound each drain even if the producer continuously supplies frames.
                    let available = consumer.slots();
                    for _ in 0..available {
                        if let Ok(sample) = consumer.pop() {
                            analyzer.push(sample);
                        }
                    }
                    let now = Instant::now();
                    let settings = *worker_settings
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if settings != active {
                        if settings.bands != active.bands {
                            analyzer.set_bands(settings.bands);
                        }
                        if settings.fps != active.fps {
                            period = settings.period();
                            next = previous + period;
                        }
                        active = settings;
                    }
                    if available > 0 {
                        last_data = now;
                    }
                    if now >= next {
                        let live = analyzer.last.is_some_and(|(_, _, live)| live);
                        // An empty/stalled tap cannot keep displaying stale RMS forever.
                        if now.duration_since(last_data)
                            > Duration::from_secs_f64(analyzer.history.len() as f64 / rate as f64)
                        {
                            analyzer.history.fill([0.0; 2]);
                        }
                        let dt = now.duration_since(previous).as_secs_f32();
                        let elapsed = now.duration_since(start).as_secs_f64();
                        let mut error = None;
                        let mean_squares = if live {
                            match analyzer.measure() {
                                Ok(mean_squares) => {
                                    analyzer.scale(dt, active.sensitivity);
                                    mean_squares
                                }
                                Err(details) => {
                                    analyzer.targets.fill(0.0);
                                    error = Some(details);
                                    [0.0; 2]
                                }
                            }
                        } else {
                            // Visual-only demo: never enters the tap or the device output.
                            let count = analyzer.targets.len() as f32;
                            let sensitivity = f32::from(active.sensitivity) / 100.0;
                            for (i, target) in analyzer.targets.iter_mut().enumerate() {
                                let phase = i as f32 * 2.399_963;
                                let t = elapsed as f32;
                                let level = (1.0 - i as f32 / count * 0.75)
                                    * (0.42
                                        + 0.42 * (t * 1.1 * (0.7 + i as f32 * 0.03) + phase).sin()
                                        + 0.18 * (t * 3.7 + phase * 3.0).sin())
                                    + 0.06;
                                *target = (level * sensitivity).clamp(0.0, 1.0);
                            }
                            [0.0; 2]
                        };
                        analyzer.animate(active, dt);
                        sequence += 1;
                        let rms = ((mean_squares[0] + mean_squares[1]) * 0.5).sqrt();
                        match worker_latest.lock() {
                            Ok(mut latest) => {
                                latest.bands.clear();
                                latest
                                    .bands
                                    .extend(analyzer.motion.iter().map(|band| band.height));
                                latest.peaks.clear();
                                latest
                                    .peaks
                                    .extend(analyzer.motion.iter().map(|band| band.peak));
                                latest.frequencies.clear();
                                latest
                                    .frequencies
                                    .extend(analyzer.bands.iter().map(|band| band.center_hz));
                                latest.rms = rms;
                                latest.vu = vu_level(rms);
                                latest.vu_stereo = mean_squares.map(|power| vu_level(power.sqrt()));
                                latest.live = live;
                                latest.sequence = sequence;
                                latest.error = error;
                            }
                            Err(_) => break,
                        }
                        previous = now;
                        next = (next + period).max(now + period / 2);
                    }
                    thread::sleep(Duration::from_millis(1));
                }
            })
            .map_err(|e| format!("не удалось запустить поток FFT: {e}"))?;
        Ok((
            tap,
            Self {
                latest,
                settings,
                stop,
                dropped,
                worker: Some(worker),
            },
        ))
    }

    pub fn frame(&self) -> SpectrumFrame {
        match self.latest.lock() {
            Ok(frame) => frame.clone(),
            Err(_) => SpectrumFrame {
                error: Some("поток FFT завершился аварийно".into()),
                ..Default::default()
            },
        }
    }

    pub fn settings(&self) -> SpectrumSettings {
        *self
            .settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn configure(&self, settings: SpectrumSettings) {
        *self
            .settings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = settings.clamped();
    }

    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    pub fn shutdown(&mut self) -> Result<()> {
        self.stop.store(true, Ordering::Release);
        if self
            .worker
            .take()
            .is_some_and(|worker| worker.join().is_err())
        {
            return Err("поток FFT завершился аварийно".into());
        }
        Ok(())
    }
}

impl Drop for Spectrum {
    fn drop(&mut self) {
        if let Err(error) = self.shutdown() {
            eprintln!("Ошибка завершения FFT: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(analyzer: &mut Analyzer, frequency: f32, rate: u32, amplitude: f32) {
        for i in 0..analyzer.history.len() {
            let x = amplitude * (TAU * frequency * i as f32 / rate as f32).sin();
            analyzer.push(Sample {
                frame: [x, -x],
                sequence: i as u64,
                epoch: 0,
                live: true,
            });
        }
    }

    #[test]
    fn logarithmic_bands_are_distinct_and_bass_tones_land_in_different_bars() {
        for rate in [8_000, 44_100, 48_000, 96_000, 192_000] {
            for count in [16, 40, 64] {
                let analyzer = Analyzer::new(rate, count);
                assert_eq!(analyzer.bands.len(), usize::from(count));
                assert!(analyzer.bands.windows(2).all(|pair| {
                    pair[0].center_hz < pair[1].center_hz
                        && (pair[0].bass != pair[1].bass || pair[0].bins.end == pair[1].bins.start)
                }));
            }
        }
        let mut analyzer = Analyzer::new(48_000, 64);
        for frequency in [58.59375, 93.75] {
            tone(&mut analyzer, frequency, 48_000, 0.1);
            let [left, right] = analyzer.measure().unwrap();
            assert_eq!(left, right);
            assert!(left > 0.004);
            let peak = analyzer
                .targets
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| a.total_cmp(b))
                .unwrap()
                .0;
            assert_eq!(analyzer.bands[peak].center_hz, frequency);
        }
    }

    #[test]
    fn auto_gain_preserves_quieter_beats_and_ignores_silence() {
        let mut analyzer = Analyzer::new(48_000, 40);
        analyzer.targets[10] = 0.01;
        analyzer.scale(0.016, 100);
        assert!((analyzer.targets[10] - REST_LEVEL).abs() < 1e-6);
        let initial_gain = analyzer.auto_gain;
        analyzer.targets.fill(0.0);
        analyzer.scale(0.1, 100);
        assert_eq!(analyzer.auto_gain, initial_gain);
        analyzer.targets[10] = 0.005;
        analyzer.scale(0.016, 100);
        assert!((0.4..0.45).contains(&analyzer.targets[10]));
        for _ in 0..120 {
            analyzer.targets[10] = 0.1;
            analyzer.scale(1.0 / 120.0, 100);
        }
        assert!((0.84..0.86).contains(&analyzer.targets[10]));
    }

    #[test]
    fn smoothing_and_gravity_are_time_based() {
        let settings = SpectrumSettings {
            smoothing_ms: 0,
            gravity: 125.5,
            ..Default::default()
        };
        let mut slow = Motion::default();
        let mut fast = Motion::default();
        slow.advance(1.0, settings, 1.0 / 30.0);
        fast.advance(1.0, settings, 1.0 / 120.0);
        slow.advance(0.0, settings, 1.0 / 30.0);
        for _ in 0..4 {
            fast.advance(0.0, settings, 1.0 / 120.0);
        }
        assert!((slow.height - fast.height).abs() < 1e-6);
        let early_drop = 1.0 - slow.height;
        let first_height = slow.height;
        slow.advance(0.0, settings, 1.0 / 30.0);
        assert!(first_height - slow.height > early_drop);
        let mut smooth = Motion::default();
        let settings = SpectrumSettings {
            smoothing_ms: 500,
            gravity: 0.0,
            ..settings
        };
        smooth.advance(1.0, settings, 1.0 / 30.0);
        assert!((0.1..0.4).contains(&smooth.height));
        let previous = smooth.height;
        smooth.advance(0.0, settings, 1.0 / 30.0);
        assert!((0.9 * previous..previous).contains(&smooth.height));
    }

    #[test]
    fn observation_gap_epoch_and_pause_clear_old_window() {
        for (gap, epoch, live) in [(10, 0, true), (0, 1, true), (0, 0, false)] {
            let mut analyzer = Analyzer::new(48_000, 40);
            tone(&mut analyzer, 1250.0, 48_000, 0.8);
            analyzer.push(Sample {
                frame: [0.0; 2],
                sequence: analyzer.history.len() as u64 + gap,
                epoch,
                live,
            });
            assert_eq!(analyzer.measure().unwrap(), [0.0; 2]);
            assert!(analyzer.targets.iter().all(|&target| target == 0.0));
        }
    }

    #[test]
    fn empty_worker_publishes_demo_with_zero_rms_and_shuts_down() {
        let (_tap, mut spectrum) = Spectrum::new(48_000).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while spectrum.frame().sequence < 3 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        let frame = spectrum.frame();
        assert!(frame.sequence >= 3);
        assert_eq!(frame.bands.len(), 40);
        assert_eq!(frame.peaks.len(), 40);
        assert!(!frame.live);
        assert_eq!(frame.rms, 0.0);
        assert_eq!(frame.vu, 0.0);
        assert!(frame.error.is_none());

        let settings = SpectrumSettings {
            bands: 64,
            fps: 120,
            gravity: 150.5,
            ..Default::default()
        };
        spectrum.configure(settings);
        assert_eq!(
            spectrum.settings().period(),
            Duration::from_nanos(8_333_333)
        );
        let deadline = Instant::now() + Duration::from_secs(3);
        while spectrum.frame().bands.len() != 64 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        let frame = spectrum.frame();
        assert_eq!(frame.bands.len(), 64);
        assert_eq!(frame.peaks.len(), 64);
        assert_eq!(frame.frequencies.len(), 64);
        spectrum.shutdown().unwrap();
        spectrum.shutdown().unwrap();
    }

    #[test]
    fn vu_matches_reference_including_red_threshold() {
        assert_eq!(vu_level(0.0), 0.0);
        assert_eq!(vu_level(1.0), 1.0);
        for db in [-60.0_f32, -45.0, -30.0, -15.0, -6.0] {
            let rms = 10.0_f32.powf(db / 20.0) - 1e-4;
            assert!((vu_level(rms) - (db + 60.0) / 60.0).abs() < 1e-6);
        }
        assert!(vu_level(0.18) >= 0.75);
        assert!(vu_level(0.17) < 0.75);
    }

    #[test]
    fn stalled_live_tap_clears_rms_without_switching_to_fake_data() {
        let (mut tap, mut spectrum) = Spectrum::new(48_000).unwrap();
        for _ in 0..2048 {
            tap.push([0.5, -0.5], 0, true);
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while spectrum.frame().sequence < 10 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        let frame = spectrum.frame();
        assert!(frame.sequence >= 10);
        assert!(frame.live);
        assert_eq!(frame.rms, 0.0);
        assert!(frame.error.is_none());
        spectrum.shutdown().unwrap();
    }
}
