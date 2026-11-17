use super::{
    callback::{Output, Shared},
    tap::{CAPACITY, Tap},
};
use std::sync::{Arc, atomic::Ordering};

#[test]
fn full_disconnected_and_recovered_tap_leave_audio_bit_identical_without_allocations() {
    let state = Arc::new(Shared::new(48_000));
    let other_state = Arc::new(Shared::new(48_000));
    for shared in [&state, &other_state] {
        shared.ready.store(true, Ordering::Release);
        shared.paused.store(false, Ordering::Release);
        shared.eq.set_band(2, 12.0).unwrap();
    }
    let (mut input, consumer) = rtrb::RingBuffer::new(512);
    let (mut other_input, other_consumer) = rtrb::RingBuffer::new(512);
    let mut observed = Output::new(consumer, Arc::clone(&state), 48_000, 2);
    let mut plain = Output::new(other_consumer, other_state, 48_000, 2);
    let (tap, mut reader) = Tap::new();
    let dropped = Arc::clone(&tap.dropped);
    observed.attach_tap(tap);
    let mut actual = [0.0_f32; 1024];
    let mut expected = actual;
    // Leave the FFT consumer idle for several complete ring capacities.
    for block in 0..48 {
        if block == 32 {
            while reader.pop().is_ok() {}
        }
        for i in 0..512 {
            let x = ((block * 512 + i) as f32 * 0.13).sin() * 0.9;
            input.push([x, -x]).unwrap();
            other_input.push([x, -x]).unwrap();
        }
        assert_no_alloc::assert_no_alloc(|| {
            observed.fill(&mut actual);
            plain.fill(&mut expected);
        });
        assert_eq!(actual, expected);
    }
    assert!(dropped.load(Ordering::Relaxed) > CAPACITY as u64);
    // Disconnect the FFT entirely; even destruction of its consumer cannot block audio.
    drop(reader);
    assert_no_alloc::assert_no_alloc(|| observed.fill(&mut actual));
    assert!(actual.iter().all(|x| *x == 0.0));
    state.paused.store(true, Ordering::Release);
    assert_no_alloc::assert_no_alloc(|| observed.fill(&mut actual));
    assert!(actual.iter().all(|x| *x == 0.0));
}

#[test]
fn tap_is_before_volume_and_marks_pause_seek_and_underrun() {
    let shared = Arc::new(Shared::new(48_000));
    shared.ready.store(true, Ordering::Release);
    shared.paused.store(false, Ordering::Release);
    shared.volume.store(0.0_f32.to_bits(), Ordering::Relaxed);
    let (mut producer, consumer) = rtrb::RingBuffer::new(8);
    let mut output = Output::new(consumer, Arc::clone(&shared), 48_000, 2);
    let (tap, mut reader) = Tap::new();
    output.attach_tap(tap);
    producer.push([0.25, -0.5]).unwrap();
    let mut audio = [1.0_f32; 4];
    output.fill(&mut audio);
    assert_eq!(audio, [0.0; 4]);
    let sample = reader.pop().unwrap();
    assert_eq!(sample.frame, [0.25, -0.5]);
    assert!(sample.live);
    let empty = reader.pop().unwrap();
    assert_eq!(empty.frame, [0.0; 2]);
    assert!(empty.live);
    shared.paused.store(true, Ordering::Release);
    shared.epoch.store(7, Ordering::Release);
    output.fill(&mut audio);
    let paused = reader.pop().unwrap();
    assert!(!paused.live);
    assert_eq!(paused.epoch, 7);
    assert_eq!(paused.frame, [0.0; 2]);
}
