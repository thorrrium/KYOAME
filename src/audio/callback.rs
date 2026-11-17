use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
};

use rtrb::Consumer;

use super::{
    Frame,
    dsp::equalizer::{EqParameters, Equalizer},
};

pub(super) const CAPACITY: usize = 64_000;

pub(super) struct Shared {
    pub written: AtomicU64,
    pub read: AtomicU64,
    pub discard_until: AtomicU64,
    pub epoch: AtomicU64,
    pub paused: AtomicBool,
    pub ready: AtomicBool,
    pub finished: AtomicBool,
    pub shutdown: AtomicBool,
    pub volume: AtomicU32,
    pub track_gain: AtomicU32,
    pub eq: EqParameters,
    pub clipped_samples: AtomicU64,
    pub underruns: AtomicU64,
    pub discarded: AtomicU64,
    pub callbacks: AtomicU64,
    pub max_callback_frames: AtomicU64,
    pub max_device_latency_us: AtomicU64,
    pub stream_error: AtomicU32,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            written: AtomicU64::new(0),
            read: AtomicU64::new(0),
            discard_until: AtomicU64::new(0),
            epoch: AtomicU64::new(0),
            paused: AtomicBool::new(true),
            ready: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            volume: AtomicU32::new(0.62_f32.to_bits()),
            track_gain: AtomicU32::new(1.0_f32.to_bits()),
            eq: EqParameters::new(48_000),
            clipped_samples: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            discarded: AtomicU64::new(0),
            callbacks: AtomicU64::new(0),
            max_callback_frames: AtomicU64::new(0),
            max_device_latency_us: AtomicU64::new(0),
            stream_error: AtomicU32::new(0),
        }
    }
}

impl Shared {
    pub fn new(rate: u32) -> Self {
        Self {
            eq: EqParameters::new(rate),
            ..Self::default()
        }
    }
}

pub(super) struct Output {
    consumer: Consumer<Frame>,
    shared: Arc<Shared>,
    read: u64,
    gain: f64,
    track_gain: f64,
    smoothing: f64,
    channels: usize,
    equalizer: Equalizer,
    epoch: u64,
    tap: Option<super::tap::Tap>,
}

impl Output {
    pub fn new(consumer: Consumer<Frame>, shared: Arc<Shared>, rate: u32, channels: usize) -> Self {
        Self {
            consumer,
            shared,
            read: 0,
            gain: 0.0,
            track_gain: 1.0,
            smoothing: 1.0 - (-1.0 / (0.01 * rate as f64)).exp(),
            channels,
            equalizer: Equalizer::new(rate),
            epoch: 0,
            tap: None,
        }
    }

    pub fn attach_tap(&mut self, tap: super::tap::Tap) {
        self.tap = Some(tap);
    }

    fn observe(&mut self, frame: Frame, live: bool) {
        if let Some(tap) = &mut self.tap {
            tap.push(frame, self.epoch, live);
        }
    }

    fn discard(&mut self) -> bool {
        let marker = self.shared.discard_until.load(Ordering::Acquire);
        if self.read >= marker {
            return false;
        }
        let count = (marker - self.read).min(self.consumer.slots() as u64) as usize;
        if count > 0 {
            // Only the consumer drains the ring; frames are Copy and have no destructors.
            if let Ok(chunk) = self.consumer.read_chunk(count) {
                chunk.commit_all();
                self.read += count as u64;
                self.shared
                    .discarded
                    .fetch_add(count as u64, Ordering::Relaxed);
                self.shared.read.store(self.read, Ordering::Release);
            }
        }
        true
    }

    pub fn fill<T: cpal::Sample + cpal::FromSample<f32>>(&mut self, data: &mut [T]) {
        assert_no_alloc::assert_no_alloc(|| self.fill_inner(data));
    }

    fn fill_inner<T: cpal::Sample + cpal::FromSample<f32>>(&mut self, data: &mut [T]) {
        data.fill(T::EQUILIBRIUM);
        let mut discarding = self.discard();
        let epoch = self.shared.epoch.load(Ordering::Acquire);
        if epoch != self.epoch || discarding {
            self.equalizer.clear();
            self.epoch = epoch;
        }
        let target = f32::from_bits(self.shared.volume.load(Ordering::Relaxed)) as f64;
        let target_gain = target * target;
        let target_track_gain =
            f32::from_bits(self.shared.track_gain.load(Ordering::Relaxed)) as f64;
        let mut missing = 0;
        let mut clipped = 0;
        for out in data.chunks_exact_mut(self.channels) {
            self.equalizer.advance(&self.shared.eq);
            self.gain += self.smoothing * (target_gain - self.gain);
            self.track_gain += self.smoothing * (target_track_gain - self.track_gain);
            if (target_gain - self.gain).abs() < 1e-12 {
                self.gain = target_gain;
            }
            // Recheck each frame: a seek arriving during this callback cannot leak a full block.
            if self.read < self.shared.discard_until.load(Ordering::Acquire) {
                discarding |= self.discard();
                self.equalizer.clear();
            }
            if discarding
                || self.shared.paused.load(Ordering::Acquire)
                || !self.shared.ready.load(Ordering::Acquire)
            {
                self.observe([0.0; 2], false);
                continue;
            }
            match self.consumer.pop() {
                Ok(frame) => {
                    self.read += 1;
                    let signal = self.equalizer.process(frame);
                    self.observe([signal[0] as f32, signal[1] as f32], true);
                    let left = signal[0] * self.track_gain * self.gain;
                    let right = signal[1] * self.track_gain * self.gain;
                    clipped += u64::from(left.abs() > 1.0) + u64::from(right.abs() > 1.0);
                    let left = left.clamp(-1.0, 1.0) as f32;
                    let right = right.clamp(-1.0, 1.0) as f32;
                    if self.channels == 1 {
                        out[0] = T::from_sample((left + right) * 0.5);
                    } else {
                        out[0] = T::from_sample(left);
                        out[1] = T::from_sample(right);
                    }
                    // Extra device channels retain digital silence.
                }
                Err(_) => {
                    self.observe([0.0; 2], !self.shared.finished.load(Ordering::Acquire));
                    if !self.shared.finished.load(Ordering::Acquire) {
                        missing += 1;
                    }
                }
            }
        }
        self.shared.read.store(self.read, Ordering::Release);
        self.shared.underruns.fetch_add(missing, Ordering::Relaxed);
        self.shared
            .clipped_samples
            .fetch_add(clipped, Ordering::Relaxed);
        self.shared.callbacks.fetch_add(1, Ordering::Relaxed);
        self.shared
            .max_callback_frames
            .fetch_max((data.len() / self.channels) as u64, Ordering::Relaxed);
    }
}
