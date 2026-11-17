//! A lossy, bounded observation path. It never controls audio delivery.
use super::Frame;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

pub(super) const CAPACITY: usize = 4096;

#[derive(Clone, Copy)]
pub(super) struct Sample {
    pub frame: Frame,
    pub sequence: u64,
    pub epoch: u64,
    pub live: bool,
}

pub(super) struct Tap {
    producer: rtrb::Producer<Sample>,
    sequence: u64,
    pub dropped: Arc<AtomicU64>,
}

impl Tap {
    pub fn new() -> (Self, rtrb::Consumer<Sample>) {
        let (producer, consumer) = rtrb::RingBuffer::new(CAPACITY);
        (
            Self {
                producer,
                sequence: 0,
                dropped: Arc::new(AtomicU64::new(0)),
            },
            consumer,
        )
    }

    pub fn push(&mut self, frame: Frame, epoch: u64, live: bool) {
        let sample = Sample {
            frame,
            sequence: self.sequence,
            epoch,
            live,
        };
        self.sequence = self.sequence.wrapping_add(1);
        // A full tap drops only this Copy observation: no wait, retry, or ring clearing.
        if self.producer.push(sample).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}
