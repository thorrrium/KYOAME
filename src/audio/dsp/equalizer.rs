use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

use super::biquad::{Biquad, Coefficients};
use crate::audio::Result;

pub const FREQUENCIES: [f64; 10] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EqPreset {
    Flat,
    Rock,
    Pop,
    Jazz,
    Classical,
    Bass,
    Poslesvet,
}

impl EqPreset {
    pub fn parse(name: &str) -> Option<Self> {
        match name.to_lowercase().as_str() {
            "flat" | "флэт" => Some(Self::Flat),
            "rock" | "рок" => Some(Self::Rock),
            "pop" | "поп" => Some(Self::Pop),
            "jazz" | "джаз" => Some(Self::Jazz),
            "classical" | "classic" | "класс" => Some(Self::Classical),
            "bass" | "басс" => Some(Self::Bass),
            "poslesvet" | "послесвет" => Some(Self::Poslesvet),
            _ => None,
        }
    }
    pub fn gains(self) -> [f32; 10] {
        match self {
            Self::Flat => [0.0; 10],
            Self::Rock => [5.0, 4.0, 3.0, 1.0, -1.0, -1.0, 1.0, 3.0, 4.0, 5.0],
            Self::Pop => [-1.0, 2.0, 4.0, 4.0, 2.0, 0.0, -1.0, -1.0, 2.0, 2.0],
            Self::Jazz => [3.0, 2.0, 1.0, 2.0, -1.0, -1.0, 0.0, 1.0, 2.0, 3.0],
            Self::Classical => [4.0, 3.0, 2.0, 0.0, -1.0, -1.0, 0.0, 2.0, 3.0, 4.0],
            Self::Bass => [8.0, 7.0, 5.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            Self::Poslesvet => [-2.0, 0.0, 2.0, 4.0, 5.0, 4.0, 2.0, 3.0, 5.0, 6.0],
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct EqState {
    pub gains_db: [f32; 10],
    pub enabled: bool,
    pub preamp_db: f64,
}

impl Default for EqState {
    fn default() -> Self {
        Self {
            gains_db: [0.0; 10],
            enabled: true,
            preamp_db: 0.0,
        }
    }
}

pub(in crate::audio) struct EqParameters {
    version: AtomicU64,
    gains: [AtomicU32; 10],
    enabled: AtomicBool,
    preamp: AtomicU64,
    rate: u32,
}

impl EqParameters {
    pub fn new(rate: u32) -> Self {
        Self {
            version: AtomicU64::new(0),
            gains: std::array::from_fn(|_| AtomicU32::new(0.0_f32.to_bits())),
            enabled: AtomicBool::new(true),
            preamp: AtomicU64::new(0.0_f64.to_bits()),
            rate,
        }
    }

    pub fn snapshot(&self) -> Option<EqState> {
        // One attempt only in the callback: never spin or wait for the control thread.
        let before = self.version.load(Ordering::SeqCst);
        if !before.is_multiple_of(2) {
            return None;
        }
        let gains_db =
            std::array::from_fn(|i| f32::from_bits(self.gains[i].load(Ordering::SeqCst)));
        let enabled = self.enabled.load(Ordering::SeqCst);
        let preamp_db = f64::from_bits(self.preamp.load(Ordering::SeqCst));
        if self.version.load(Ordering::SeqCst) == before {
            Some(EqState {
                gains_db,
                enabled,
                preamp_db,
            })
        } else {
            None
        }
    }

    fn update(&self, change: impl FnOnce(&mut EqState)) {
        // Only non-realtime callers acquire the writer flag; all fields remain atomic.
        let version = loop {
            let version = self.version.load(Ordering::SeqCst);
            if version.is_multiple_of(2)
                && self
                    .version
                    .compare_exchange(
                        version,
                        version.wrapping_add(1),
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    )
                    .is_ok()
            {
                break version;
            }
            std::thread::yield_now();
        };
        let mut state = EqState {
            gains_db: std::array::from_fn(|i| f32::from_bits(self.gains[i].load(Ordering::SeqCst))),
            enabled: self.enabled.load(Ordering::SeqCst),
            preamp_db: f64::from_bits(self.preamp.load(Ordering::SeqCst)),
        };
        let old_gains = state.gains_db;
        change(&mut state);
        if state.gains_db != old_gains {
            state.preamp_db = headroom_db(state.gains_db, self.rate);
        }
        for (slot, value) in self.gains.iter().zip(state.gains_db) {
            slot.store(value.to_bits(), Ordering::SeqCst);
        }
        self.enabled.store(state.enabled, Ordering::SeqCst);
        self.preamp
            .store(state.preamp_db.to_bits(), Ordering::SeqCst);
        self.version
            .store(version.wrapping_add(2), Ordering::SeqCst);
    }

    pub fn set_band(&self, index: usize, db: f32) -> Result<()> {
        if index >= 10 || !db.is_finite() || !(-12.0..=12.0).contains(&db) {
            return Err("полоса должна быть 1–10, усиление — от −12 до +12 дБ".into());
        }
        self.update(|state| state.gains_db[index] = db);
        Ok(())
    }
    pub fn preset(&self, preset: EqPreset) {
        self.update(|state| state.gains_db = preset.gains());
    }
    pub fn enable(&self, enabled: bool) {
        self.update(|state| state.enabled = enabled);
    }
}

pub(super) fn headroom_db(gains: [f32; 10], rate: u32) -> f64 {
    if !gains
        .iter()
        .zip(FREQUENCIES)
        .any(|(g, f)| *g != 0.0 && f < rate as f64 * 0.5)
    {
        return 0.0;
    }
    // Numerical L1 norm of the complete impulse response, not the largest single EQ band.
    // This expensive calculation belongs exclusively to the control thread, never the callback.
    let mut filters = std::array::from_fn::<_, 10, _>(|i| {
        Biquad::new(Coefficients::peaking(
            rate as f64,
            FREQUENCIES[i],
            gains[i] as f64,
        ))
    });
    let mut norm = 0.0;
    for frame in 0..rate {
        let mut sample = if frame == 0 { 1.0 } else { 0.0 };
        for filter in &mut filters {
            sample = filter.sample(0, sample);
        }
        norm += sample.abs();
    }
    let max_band = gains.iter().copied().fold(0.0_f32, f32::max) as f64;
    // 3 dB additional margin for coefficient changes and finite impulse-response truncation.
    -(20.0 * norm.max(1.0).log10()).max(max_band) - 3.0
}

pub(in crate::audio) struct Equalizer {
    filters: [Biquad; 10],
    pub(super) current_db: [f64; 10],
    settings: EqState,
    preamp_db: f64,
    preamp_gain: f64,
    preamp_target: f64,
    preamp_step: f64,
    until_update: u8,
    alpha: f64,
    release_alpha: f64,
    rate: f64,
    #[cfg(test)]
    pub(super) updates: u64,
}

impl Equalizer {
    pub fn new(rate: u32) -> Self {
        Self {
            filters: [Biquad::new(Coefficients::IDENTITY); 10],
            current_db: [0.0; 10],
            settings: EqState::default(),
            preamp_db: 0.0,
            preamp_gain: 1.0,
            preamp_target: 1.0,
            preamp_step: 0.0,
            until_update: 0,
            alpha: 1.0 - (-32.0 / (0.01 * rate as f64)).exp(),
            release_alpha: 1.0 - (-32.0 / (0.1 * rate as f64)).exp(),
            rate: rate as f64,
            #[cfg(test)]
            updates: 0,
        }
    }

    pub fn advance(&mut self, parameters: &EqParameters) {
        if self.until_update == 0 {
            self.until_update = 32;
            if let Some(settings) = parameters.snapshot() {
                self.settings = settings;
            }
            for (index, filter) in self.filters.iter_mut().enumerate() {
                let target = if self.settings.enabled {
                    self.settings.gains_db[index] as f64
                } else {
                    0.0
                };
                let current = self.current_db[index];
                if current != target {
                    let mut next = current + self.alpha * (target - current);
                    if (next - target).abs() < 1e-6 {
                        next = target;
                    }
                    self.current_db[index] = next;
                    filter.target(Coefficients::peaking(self.rate, FREQUENCIES[index], next));
                    #[cfg(test)]
                    {
                        self.updates += 1;
                    }
                }
            }
            let target = if self.settings.enabled {
                self.settings.preamp_db
            } else {
                0.0
            };
            if self.preamp_db != target {
                // Keep headroom while low-frequency IIR state decays after a gain reduction.
                let alpha = if target < self.preamp_db {
                    self.alpha
                } else {
                    self.release_alpha
                };
                self.preamp_db += alpha * (target - self.preamp_db);
                if (target - self.preamp_db).abs() < 1e-6 {
                    self.preamp_db = target;
                }
                self.preamp_target = 10.0_f64.powf(self.preamp_db / 20.0);
                self.preamp_step = (self.preamp_target - self.preamp_gain) / 32.0;
            } else {
                self.preamp_step = 0.0;
                self.preamp_gain = self.preamp_target;
            }
        }
        for filter in &mut self.filters {
            filter.advance();
        }
        self.until_update -= 1;
        if self.until_update == 0 {
            self.preamp_gain = self.preamp_target;
        } else {
            self.preamp_gain += self.preamp_step;
        }
    }

    pub fn process(&mut self, frame: [f32; 2]) -> [f64; 2] {
        let mut signal = [frame[0] as f64, frame[1] as f64];
        for filter in &mut self.filters {
            signal[0] = filter.sample(0, signal[0]);
            signal[1] = filter.sample(1, signal[1]);
        }
        [signal[0] * self.preamp_gain, signal[1] * self.preamp_gain]
    }
    pub fn clear(&mut self) {
        for filter in &mut self.filters {
            filter.clear();
        }
    }
}

#[cfg(test)]
mod publication_tests {
    use super::*;

    #[test]
    fn busy_control_thread_never_makes_callback_wait() {
        let parameters = EqParameters::new(48_000);
        parameters.version.store(1, Ordering::SeqCst);
        let mut eq = Equalizer::new(48_000);
        assert_no_alloc::assert_no_alloc(|| {
            for _ in 0..1024 {
                eq.advance(&parameters);
                assert_eq!(eq.process([0.25, -0.25]), [0.25, -0.25]);
            }
        });
        parameters.version.store(2, Ordering::SeqCst);
        assert!(parameters.snapshot().is_some());
    }
}
