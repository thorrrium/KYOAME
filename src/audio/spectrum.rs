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

const N: usize = 2048;
const BANDS: usize = 40;
const PERIOD: Duration = Duration::from_nanos(1_000_000_000 / 30);

fn vu_level(rms: f32) -> f32 {
    ((20.0 * (rms + 1e-4).log10() + 60.0) / 60.0).clamp(0.0, 1.0)
}

struct Analyzer {
    fft: Arc<dyn RealToComplex<f32>>,
    input: Vec<f32>,
    output: Vec<Complex32>,
    scratch: Vec<Complex32>,
    window: [f32; N],
    history: [Frame; N],
    cursor: usize,
    last: Option<(u64, u64, bool)>,
    ranges: [(usize, usize); BANDS],
    bands: [f32; BANDS],
    peaks: [f32; BANDS],
    held_until: [f64; BANDS],
}

impl Analyzer {
    fn new(rate: u32) -> Self {
        let fft = RealFftPlanner::new().plan_fft_forward(N);
        let bw = rate as f32 / N as f32;
        let lo = (50.0 / bw).round().max(1.0);
        let hi = (10_000.0 / bw).round().min((N / 2 - 2) as f32).max(lo);
        Self {
            input: fft.make_input_vec(),
            output: fft.make_output_vec(),
            scratch: fft.make_scratch_vec(),
            fft,
            window: std::array::from_fn(|i| 0.5 - 0.5 * (TAU * i as f32 / N as f32).cos()),
            history: [[0.0; 2]; N],
            cursor: 0,
            last: None,
            ranges: std::array::from_fn(|i| {
                let a = lo + (hi - lo) * (i as f32 / BANDS as f32).powf(1.8);
                let b = lo + (hi - lo) * ((i + 1) as f32 / BANDS as f32).powf(1.8);
                let start = (a.floor() as usize).clamp(1, N / 2 - 1);
                (start, (b.ceil() as usize).max(start + 1).min(N / 2 - 1))
            }),
            bands: [0.0; BANDS],
            peaks: [0.0; BANDS],
            held_until: [0.0; BANDS],
        }
    }

    fn push(&mut self, sample: Sample) {
        if self.last.is_some_and(|(seq, epoch, live)| {
            seq.wrapping_add(1) != sample.sequence || epoch != sample.epoch || live != sample.live
        }) {
            // Neither seek boundaries nor observation gaps may mix unrelated windows.
            self.history.fill([0.0; 2]);
            self.bands.fill(0.0);
            self.peaks.fill(0.0);
            self.held_until.fill(0.0);
        }
        self.history[self.cursor] = sample.frame;
        self.cursor = (self.cursor + 1) % N;
        self.last = Some((sample.sequence, sample.epoch, sample.live));
    }

    fn targets(&mut self, sensitivity: f32, monstercat: f32) -> Result<([f32; BANDS], [f32; 2])> {
        let mut power = [0.0_f32; N / 2 + 1];
        let mut mean_squares = [0.0; 2];
        // Analyze channels separately: opposite-phase stereo must not disappear.
        for (channel, mean_square) in mean_squares.iter_mut().enumerate() {
            for i in 0..N {
                let value = self.history[(self.cursor + i) % N][channel];
                *mean_square += value * value;
                self.input[i] = value * self.window[i];
            }
            *mean_square /= N as f32;
            self.fft
                .process_with_scratch(&mut self.input, &mut self.output, &mut self.scratch)
                .map_err(|e| format!("ошибка FFT: {e}"))?;
            for (sum, bin) in power.iter_mut().zip(&self.output) {
                *sum += bin.norm_sqr() * 0.5;
            }
        }
        let mut targets = std::array::from_fn(|i| {
            let (a, b) = self.ranges[i];
            let max_power = power[a..=b].iter().copied().fold(0.0, f32::max);
            // Hann coherent gain is 1/2. Reference Analyser defaults: -100..-30 dB.
            let amplitude = max_power.sqrt() * 4.0 / N as f32;
            let db = 20.0 * amplitude.max(1e-10).log10();
            (((db + 100.0) / 70.0).clamp(0.0, 1.0) * sensitivity).clamp(0.0, 1.0)
        });
        if monstercat > 0.0 {
            let spread = 0.3 + monstercat / 100.0 * 0.4;
            for i in 0..BANDS {
                let height = targets[i];
                for j in (0..i).rev() {
                    let value = height * spread.powi((i - j) as i32);
                    if value <= targets[j] {
                        break;
                    }
                    targets[j] = value;
                }
                for (j, target) in targets.iter_mut().enumerate().skip(i + 1) {
                    let value = height * spread.powi((j - i) as i32);
                    if value <= *target {
                        break;
                    }
                    *target = value;
                }
            }
        }
        Ok((targets, mean_squares))
    }

    fn animate(&mut self, targets: [f32; BANDS], now: f64, dt: f32) {
        for (i, target) in targets.into_iter().enumerate() {
            self.bands[i] = if target > self.bands[i] {
                self.bands[i] + (target - self.bands[i]) * 0.65
            } else {
                target.max(self.bands[i] - 0.25 * 2.2 * dt)
            };
            if self.bands[i] > self.peaks[i] {
                self.peaks[i] = self.bands[i];
                self.held_until[i] = now + 0.9;
            } else {
                // Charge only the portion of this interval after the hold expires.
                let falling = (now - self.held_until[i]).clamp(0.0, dt as f64) as f32;
                self.peaks[i] = (self.peaks[i] - 0.24 * falling).max(0.0);
            }
        }
    }
}

pub(super) struct Spectrum {
    latest: Arc<Mutex<SpectrumFrame>>,
    stop: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    worker: Option<JoinHandle<()>>,
}

impl Spectrum {
    pub fn new(rate: u32) -> Result<(Tap, Self)> {
        let (tap, mut consumer) = Tap::new();
        let latest = Arc::new(Mutex::new(SpectrumFrame::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let worker_latest = Arc::clone(&latest);
        let worker_stop = Arc::clone(&stop);
        let dropped = Arc::clone(&tap.dropped);
        let worker = thread::Builder::new()
            .name("audio-spectrum".into())
            .spawn(move || {
                let mut analyzer = Analyzer::new(rate);
                let start = Instant::now();
                let mut previous = start;
                let mut next = start + PERIOD;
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
                    if available > 0 {
                        last_data = now;
                    }
                    if now >= next {
                        let live = analyzer.last.is_some_and(|(_, _, live)| live);
                        // An empty/stalled tap cannot keep displaying stale RMS forever.
                        if now.duration_since(last_data)
                            > Duration::from_secs_f64(N as f64 / rate as f64)
                        {
                            analyzer.history.fill([0.0; 2]);
                        }
                        let result = analyzer.targets(1.0, 0.0);
                        let (mut targets, mean_squares, error) = match result {
                            Ok((targets, mean_squares)) => (targets, mean_squares, None),
                            Err(error) => ([0.0; BANDS], [0.0; 2], Some(error)),
                        };
                        let elapsed = now.duration_since(start).as_secs_f64();
                        if !live {
                            // Visual-only demo: never enters the tap or the device output.
                            targets = std::array::from_fn(|i| {
                                let phase = i as f32 * 2.399_963;
                                let t = elapsed as f32;
                                ((1.0 - i as f32 / BANDS as f32 * 0.75)
                                    * (0.42
                                        + 0.42 * (t * 1.1 * (0.7 + i as f32 * 0.03) + phase).sin()
                                        + 0.18 * (t * 3.7 + phase * 3.0).sin())
                                    + 0.06)
                                    .clamp(0.0, 1.0)
                            });
                        }
                        analyzer.animate(
                            targets,
                            elapsed,
                            now.duration_since(previous).as_secs_f32(),
                        );
                        sequence += 1;
                        let rms = ((mean_squares[0] + mean_squares[1]) * 0.5).sqrt();
                        let frame = SpectrumFrame {
                            bands: analyzer.bands.to_vec(),
                            peaks: analyzer.peaks.to_vec(),
                            rms,
                            vu: vu_level(rms),
                            vu_stereo: mean_squares.map(|power| vu_level(power.sqrt())),
                            live,
                            sequence,
                            error,
                        };
                        match worker_latest.lock() {
                            Ok(mut latest) => *latest = frame,
                            Err(_) => break,
                        }
                        previous = now;
                        next += PERIOD;
                        if next <= now {
                            next = now + PERIOD;
                        }
                    }
                    thread::sleep(Duration::from_millis(1));
                }
            })
            .map_err(|e| format!("не удалось запустить поток FFT: {e}"))?;
        Ok((
            tap,
            Self {
                latest,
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

    fn tone(analyzer: &mut Analyzer, bin: usize, amplitude: f32, right: f32) {
        for i in 0..N {
            let x = amplitude * (TAU * bin as f32 * i as f32 / N as f32).sin();
            analyzer.push(Sample {
                frame: [x, x * right],
                sequence: i as u64,
                epoch: 0,
                live: true,
            });
        }
    }

    #[test]
    fn hann_fft_sine_grid_matches_bins_and_stereo_rms() {
        for rate in [44_100, 48_000, 96_000] {
            for bin in [4, 11, 43, 97, 180] {
                let mut analyzer = Analyzer::new(rate);
                tone(&mut analyzer, bin, 0.01, -1.0);
                let (targets, mean_squares) = analyzer.targets(1.0, 0.0).unwrap();
                for power in mean_squares {
                    assert!((power.sqrt() - 0.01 / 2.0_f32.sqrt()).abs() < 1e-6);
                }
                let expected = 60.0 / 70.0; // -40 dB amplitude in the -100..-30 dB display range.
                for (i, &(a, b)) in analyzer.ranges.iter().enumerate() {
                    if (a..=b).contains(&bin) {
                        assert!(
                            (targets[i] - expected).abs() < 1e-4,
                            "{rate} Hz bin {bin} band {i}"
                        );
                    }
                }
                let maximum = targets.into_iter().fold(0.0, f32::max);
                assert!((maximum - expected).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn silence_sensitivity_monstercat_and_one_channel_rms() {
        let mut analyzer = Analyzer::new(48_000);
        let (silent, mean_squares) = analyzer.targets(1.0, 0.0).unwrap();
        assert_eq!(silent, [0.0; BANDS]);
        assert_eq!(mean_squares, [0.0; 2]);
        tone(&mut analyzer, 43, 0.01, 0.0);
        let (base, mean_squares) = analyzer.targets(1.0, 0.0).unwrap();
        assert!((mean_squares[0].sqrt() - 0.01 / 2.0_f32.sqrt()).abs() < 1e-6);
        assert_eq!(mean_squares[1], 0.0);
        let (half, _) = analyzer.targets(0.5, 0.0).unwrap();
        let (spread, _) = analyzer.targets(1.0, 100.0).unwrap();
        for i in 0..BANDS {
            assert!((half[i] - base[i] * 0.5).abs() < 1e-6);
            assert!(spread[i] >= base[i]);
        }
        assert!(spread.iter().zip(base).any(|(x, y)| *x > y + 0.01));
    }

    #[test]
    fn reference_band_boundaries_attack_gravity_and_peak_hold() {
        let mut analyzer = Analyzer::new(48_000);
        assert_eq!(analyzer.ranges[0], (2, 3));
        assert_eq!(analyzer.ranges[39].1, 427);
        analyzer.animate([1.0; BANDS], 0.0, 1.0 / 30.0);
        assert_eq!(analyzer.bands, [0.65; BANDS]);
        analyzer.animate([0.0; BANDS], 0.5, 0.5);
        assert!((analyzer.bands[0] - 0.375).abs() < 1e-6);
        assert_eq!(analyzer.peaks[0], 0.65);
        analyzer.animate([0.0; BANDS], 1.0, 0.5);
        assert!((analyzer.peaks[0] - (0.65 - 0.24 * 0.1)).abs() < 1e-6);
        analyzer.animate([0.0; BANDS], 2.0, 1.0);
        assert_eq!(analyzer.bands[0], 0.0);
        assert!((analyzer.peaks[0] - 0.386).abs() < 1e-6);
    }

    #[test]
    fn observation_gap_epoch_and_pause_clear_old_window() {
        for (sequence, epoch, live) in [
            (N as u64 + 10, 0, true),
            (N as u64, 1, true),
            (N as u64, 0, false),
        ] {
            let mut analyzer = Analyzer::new(48_000);
            tone(&mut analyzer, 43, 0.8, 1.0);
            analyzer.push(Sample {
                frame: [0.0; 2],
                sequence,
                epoch,
                live,
            });
            let (targets, mean_squares) = analyzer.targets(1.0, 0.0).unwrap();
            assert_eq!(targets, [0.0; BANDS]);
            assert_eq!(mean_squares, [0.0; 2]);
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
        assert_eq!(frame.bands.len(), BANDS);
        assert_eq!(frame.peaks.len(), BANDS);
        assert!(!frame.live);
        assert_eq!(frame.rms, 0.0);
        assert_eq!(frame.vu, 0.0);
        assert!(frame.error.is_none());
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
        for _ in 0..N {
            tap.push([0.5, -0.5], 0, true);
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while spectrum.frame().sequence < 5 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        let frame = spectrum.frame();
        assert!(frame.sequence >= 5);
        assert!(frame.live);
        assert_eq!(frame.rms, 0.0);
        assert!(frame.error.is_none());
        spectrum.shutdown().unwrap();
    }
}
