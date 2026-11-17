use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
};

use rtrb::Consumer;

use super::Frame;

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
    pub underruns: AtomicU64,
    pub discarded: AtomicU64,
    pub callbacks: AtomicU64,
    pub max_callback_frames: AtomicU64,
    pub max_device_latency_us: AtomicU64,
    pub stream_error: AtomicBool,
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
            underruns: AtomicU64::new(0),
            discarded: AtomicU64::new(0),
            callbacks: AtomicU64::new(0),
            max_callback_frames: AtomicU64::new(0),
            max_device_latency_us: AtomicU64::new(0),
            stream_error: AtomicBool::new(false),
        }
    }
}

pub(super) struct Output {
    consumer: Consumer<Frame>,
    shared: Arc<Shared>,
    read: u64,
    gain: f64,
    smoothing: f64,
    channels: usize,
}

impl Output {
    pub fn new(consumer: Consumer<Frame>, shared: Arc<Shared>, rate: u32, channels: usize) -> Self {
        Self {
            consumer,
            shared,
            read: 0,
            gain: 0.0,
            smoothing: 1.0 - (-1.0 / (0.01 * rate as f64)).exp(),
            channels,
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
        let target = f32::from_bits(self.shared.volume.load(Ordering::Relaxed)) as f64;
        let target_gain = target * target;
        let mut missing = 0;
        for out in data.chunks_exact_mut(self.channels) {
            self.gain += self.smoothing * (target_gain - self.gain);
            if (target_gain - self.gain).abs() < 1e-12 {
                self.gain = target_gain;
            }
            // Recheck each frame: a seek arriving during this callback cannot leak a full block.
            if self.read < self.shared.discard_until.load(Ordering::Acquire) {
                discarding |= self.discard();
            }
            if discarding
                || self.shared.paused.load(Ordering::Acquire)
                || !self.shared.ready.load(Ordering::Acquire)
            {
                continue;
            }
            match self.consumer.pop() {
                Ok(frame) => {
                    self.read += 1;
                    let left = (frame[0] as f64 * self.gain).clamp(-1.0, 1.0) as f32;
                    let right = (frame[1] as f64 * self.gain).clamp(-1.0, 1.0) as f32;
                    if self.channels == 1 {
                        out[0] = T::from_sample((left + right) * 0.5);
                    } else {
                        out[0] = T::from_sample(left);
                        out[1] = T::from_sample(right);
                    }
                    // Extra device channels retain digital silence.
                }
                Err(_) => {
                    if !self.shared.finished.load(Ordering::Acquire) {
                        missing += 1;
                    }
                }
            }
        }
        self.shared.read.store(self.read, Ordering::Release);
        self.shared.underruns.fetch_add(missing, Ordering::Relaxed);
        self.shared.callbacks.fetch_add(1, Ordering::Relaxed);
        self.shared
            .max_callback_frames
            .fetch_max((data.len() / self.channels) as u64, Ordering::Relaxed);
    }
}
