use std::{
    fs::{self, File},
    io::Write,
    path::PathBuf,
    sync::{Arc, atomic::Ordering, mpsc},
    time::{Duration, Instant},
};

use super::{
    Frame, Result,
    callback::{CAPACITY, Output, Shared},
    decoder::Source,
    engine::{PlayerCommand, PlayerEvent},
    resample::FileStream,
    worker::{Message, Worker},
};

fn fixture(rate: u32, channels: u16, seconds: f64, frequency: f64) -> Result<PathBuf> {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/test-audio");
    fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    static ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let path = directory.join(format!(
        "{}-{}.wav",
        std::process::id(),
        ID.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = File::create(&path).map_err(|e| e.to_string())?;
    let frames = (rate as f64 * seconds).round() as u32;
    let bytes = frames * channels as u32 * 4;
    for data in [
        b"RIFF".to_vec(),
        (bytes + 36).to_le_bytes().to_vec(),
        b"WAVEfmt ".to_vec(),
        16_u32.to_le_bytes().to_vec(),
        3_u16.to_le_bytes().to_vec(),
        channels.to_le_bytes().to_vec(),
        rate.to_le_bytes().to_vec(),
        (rate * channels as u32 * 4).to_le_bytes().to_vec(),
        (channels * 4).to_le_bytes().to_vec(),
        32_u16.to_le_bytes().to_vec(),
        b"data".to_vec(),
        bytes.to_le_bytes().to_vec(),
    ] {
        file.write_all(&data).map_err(|e| e.to_string())?;
    }
    for frame in 0..frames {
        for channel in 0..channels {
            let gain = (channel + 1) as f64 * 0.1;
            let sample = (gain
                * (std::f64::consts::TAU * frequency * frame as f64 / rate as f64).sin())
                as f32;
            file.write_all(&sample.to_le_bytes())
                .map_err(|e| e.to_string())?;
        }
    }
    Ok(path)
}

fn rendered(rate: u32, frequency: f64, length: f64) -> Result<Vec<f32>> {
    let path = fixture(rate, 2, length, frequency)?;
    let mut stream = FileStream::open(&path, 48_000)?;
    let mut samples = Vec::new();
    while let Some(chunk) = stream.next()? {
        samples.extend(chunk);
    }
    Ok(samples)
}

fn assert_tone(samples: &[f32], start: f64) {
    let end = samples.len() / 2 - 1000;
    let crossings: Vec<f64> = (1001..end)
        .filter_map(|i| {
            let previous = samples[(i - 1) * 2] as f64;
            let current = samples[i * 2] as f64;
            if previous < 0.0 && current >= 0.0 {
                Some((i - 1) as f64 - previous / (current - previous))
            } else {
                None
            }
        })
        .collect();
    let frequency =
        (crossings.len() - 1) as f64 * 48_000.0 / (crossings[crossings.len() - 1] - crossings[0]);
    assert!((frequency - 440.0).abs() < 0.01, "frequency {frequency}");
    // output_delay is an integer: allow a bounded sub-millisecond constant phase offset,
    // while still comparing every sample across the whole signal (pitch drift fails).
    let best = (-80..=80)
        .map(|step| {
            let shift = step as f64 / 20.0;
            let error = (1000..end)
                .map(|i| {
                    let reference = 0.1
                        * (std::f64::consts::TAU * 440.0 * (start + (i as f64 + shift) / 48_000.0))
                            .sin();
                    (samples[i * 2] as f64 - reference).powi(2)
                })
                .sum::<f64>();
            (error / (end - 1000) as f64).sqrt()
        })
        .fold(f64::INFINITY, f64::min);
    assert!(best < 0.0002, "waveform error {best}");
}

#[test]
fn resampling_preserves_duration_pitch_and_channel_levels() -> Result<()> {
    for rate in [44_100, 48_000, 96_000] {
        let samples = rendered(rate, 440.0, 1.137)?;
        let expected =
            (((rate as f64 * 1.137).round() as u64 * 48_000).div_ceil(rate as u64)) as usize;
        assert_eq!(samples.len() / 2, expected, "rate {rate}");
        for index in 1000..expected - 1000 {
            assert!((samples[index * 2 + 1] - samples[index * 2] * 2.0).abs() < 1e-5);
        }
        assert_tone(&samples, 0.0);
    }
    Ok(())
}

#[test]
fn downsampling_filters_frequencies_above_output_nyquist() -> Result<()> {
    let samples = rendered(96_000, 30_000.0, 0.5)?;
    let peak = samples[2000..samples.len() - 2000]
        .iter()
        .fold(0.0_f32, |peak, s| peak.max(s.abs()));
    assert!(peak < 0.001, "alias peak {peak}");
    Ok(())
}

#[test]
fn short_and_partial_chunks_have_exact_length() -> Result<()> {
    for length in [0.0001, 0.001, 0.007, 0.1] {
        for rate in [44_100, 96_000] {
            let samples = rendered(rate, 440.0, length)?;
            let expected =
                (((rate as f64 * length).round() as u64 * 48_000).div_ceil(rate as u64)) as usize;
            assert_eq!(samples.len() / 2, expected);
            assert!(samples.iter().all(|s| s.is_finite()));
        }
    }
    Ok(())
}

#[test]
fn mono_is_duplicated_and_multichannel_uses_first_pair() -> Result<()> {
    for channels in [1, 6] {
        let path = fixture(48_000, channels, 0.1, 440.0)?;
        let mut source = Source::open(&path)?;
        let packet = source.packet()?.ok_or("нет пакета")?;
        for frame in packet.as_chunks::<2>().0 {
            let ratio = if channels == 1 { 1.0 } else { 2.0 };
            assert!((frame[1] - frame[0] * ratio).abs() < 1e-6);
        }
    }
    Ok(())
}

#[test]
fn seek_resets_filter_history_and_trims_to_requested_sample() -> Result<()> {
    for rate in [44_100, 96_000] {
        let path = fixture(rate, 2, 2.0, 440.0)?;
        let mut stream = FileStream::open(&path, 48_000)?;
        for _ in 0..7 {
            stream.next()?;
        }
        stream.seek(0.75)?;
        let mut result = Vec::new();
        while let Some(chunk) = stream.next()? {
            result.extend(chunk);
        }
        assert_eq!(result.len() / 2, 60_000);
        assert_tone(&result, 0.75);
        let mut fresh = FileStream::open(&path, 48_000)?;
        fresh.seek(0.75)?;
        let mut reference = Vec::new();
        while let Some(chunk) = fresh.next()? {
            reference.extend(chunk);
        }
        assert_eq!(result, reference, "seek must reset all filter history");
    }
    Ok(())
}

fn ring() -> (rtrb::Producer<Frame>, Arc<Shared>, Output) {
    let (producer, consumer) = rtrb::RingBuffer::new(CAPACITY);
    let shared = Arc::new(Shared::default());
    shared.paused.store(false, Ordering::Release);
    shared.ready.store(true, Ordering::Release);
    let output = Output::new(consumer, Arc::clone(&shared), 48_000, 2);
    (producer, shared, output)
}

#[test]
fn underrun_and_pause_are_silence_without_advancing_position() -> Result<()> {
    let (mut producer, shared, mut output) = ring();
    let mut samples = [99.0_f32; 512];
    output.fill(&mut samples);
    assert!(samples.iter().all(|s| *s == 0.0));
    assert_eq!(shared.read.load(Ordering::Acquire), 0);
    producer.push([0.5, 0.5]).map_err(|e| e.to_string())?;
    shared.paused.store(true, Ordering::Release);
    output.fill(&mut samples);
    assert!(samples.iter().all(|s| *s == 0.0));
    assert_eq!(shared.read.load(Ordering::Acquire), 0);
    Ok(())
}

#[test]
fn full_ring_discard_on_seek_or_stop_even_while_paused() -> Result<()> {
    let (mut producer, shared, mut output) = ring();
    for _ in 0..CAPACITY {
        producer.push([-0.5, -0.5]).map_err(|e| e.to_string())?;
    }
    shared
        .discard_until
        .store(CAPACITY as u64, Ordering::Release);
    shared.paused.store(true, Ordering::Release);
    let mut samples = [99.0_f32; 512];
    output.fill(&mut samples);
    assert_eq!(shared.read.load(Ordering::Acquire), CAPACITY as u64);
    assert_eq!(shared.discarded.load(Ordering::Relaxed), CAPACITY as u64);
    assert!(samples.iter().all(|s| *s == 0.0));
    producer.push([0.5, 0.5]).map_err(|e| e.to_string())?;
    shared.paused.store(false, Ordering::Release);
    output.fill(&mut samples);
    assert!(samples[0] > 0.0 && samples[1] > 0.0);
    assert!(samples.iter().all(|s| *s >= 0.0));
    Ok(())
}

#[test]
fn moving_discard_marker_never_reads_an_old_frame() -> Result<()> {
    let (mut producer, shared, mut output) = ring();
    for _ in 0..1000 {
        producer.push([-0.5, -0.5]).map_err(|e| e.to_string())?;
    }
    shared.discard_until.store(500, Ordering::Release);
    let mut samples = [0.0_f32; 128];
    output.fill(&mut samples);
    shared.discard_until.store(1000, Ordering::Release);
    producer.push([0.5, 0.5]).map_err(|e| e.to_string())?;
    output.fill(&mut samples);
    assert!(samples.iter().all(|s| *s == 0.0));
    output.fill(&mut samples);
    assert!(samples[0] > 0.0);
    assert_eq!(shared.read.load(Ordering::Acquire), 1001);
    Ok(())
}

#[test]
fn volume_is_squared_smoothed_and_clamped_without_allocation() -> Result<()> {
    let (mut producer, shared, mut output) = ring();
    shared.volume.store(0.5_f32.to_bits(), Ordering::Relaxed);
    for _ in 0..10_000 {
        producer.push([1.0, -1.0]).map_err(|e| e.to_string())?;
    }
    let mut samples = vec![0.0_f32; 20_000];
    output.fill(&mut samples);
    assert!((samples[19_998] - 0.25).abs() < 1e-5);
    assert!(
        samples
            .windows(4)
            .step_by(2)
            .all(|s| (s[0] - s[2]).abs() < 0.001)
    );
    shared.volume.store(1.0_f32.to_bits(), Ordering::Relaxed);
    for _ in 0..10_000 {
        producer.push([10.0, -10.0]).map_err(|e| e.to_string())?;
    }
    output.fill(&mut samples);
    assert!(samples.iter().all(|s| (-1.0..=1.0).contains(s)));
    assert_eq!(samples[19_998], 1.0);
    assert_eq!(samples[19_999], -1.0);
    Ok(())
}

#[test]
fn zero_volume_is_silent_from_the_first_output_frame() -> Result<()> {
    let (mut producer, shared, mut output) = ring();
    shared.volume.store(0.0_f32.to_bits(), Ordering::Relaxed);
    for _ in 0..256 {
        producer.push([0.75, -0.75]).map_err(|e| e.to_string())?;
    }
    let mut samples = [1.0_f32; 512];
    output.fill(&mut samples);
    assert!(samples.iter().all(|sample| *sample == 0.0));
    assert_eq!(shared.read.load(Ordering::Acquire), 256);
    Ok(())
}

#[test]
fn seek_clears_eq_tail_even_when_the_ring_was_already_empty() -> Result<()> {
    let (mut producer, shared, mut output) = ring();
    shared.eq.preset(super::EqPreset::Bass);
    let mut samples = [0.0_f32; 512];
    for _ in 0..100 {
        output.fill(&mut samples);
    }
    producer.push([1.0, -1.0]).map_err(|e| e.to_string())?;
    output.fill(&mut samples);
    let read = shared.read.load(Ordering::Acquire);
    shared.discard_until.store(read, Ordering::Release);
    shared.epoch.fetch_add(1, Ordering::AcqRel);
    for _ in 0..256 {
        producer.push([0.0; 2]).map_err(|e| e.to_string())?;
    }
    output.fill(&mut samples);
    assert!(samples.iter().all(|s| *s == 0.0));
    Ok(())
}

#[test]
fn device_integer_silence_and_extra_channels_are_correct() {
    let (_, shared, _) = ring();
    let (_, consumer) = rtrb::RingBuffer::new(16);
    let mut output = Output::new(consumer, shared, 48_000, 6);
    let mut samples = [0_u16; 96];
    output.fill(&mut samples);
    assert!(samples.iter().all(|s| *s == 32_768));
}

#[test]
fn worker_seeks_and_stops_while_ring_is_full_and_paused() -> Result<()> {
    let path = fixture(48_000, 2, 4.0, 440.0)?;
    let (producer, consumer) = rtrb::RingBuffer::new(CAPACITY);
    let shared = Arc::new(Shared::default());
    let (tx, rx) = mpsc::channel();
    let (event_tx, event_rx) = mpsc::channel();
    let worker = Worker::new(producer, Arc::clone(&shared), rx, event_tx, 48_000);
    let thread = std::thread::spawn(move || worker.run());
    let mut output = Output::new(consumer, Arc::clone(&shared), 48_000, 2);
    tx.send(PlayerCommand::LoadPlaylist(vec![super::TrackSource {
        path,
    }]))
    .map_err(|e| e.to_string())?;
    tx.send(PlayerCommand::Play(0)).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while shared.written.load(Ordering::Acquire) < CAPACITY as u64 {
        if Instant::now() > deadline {
            return Err("кольцо не заполнилось".into());
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    tx.send(PlayerCommand::Pause).map_err(|e| e.to_string())?;
    tx.send(PlayerCommand::Seek(2.0))
        .map_err(|e| e.to_string())?;
    let mut boundary = None;
    while boundary.is_none() {
        match event_rx
            .recv_timeout(Duration::from_secs(2))
            .map_err(|e| e.to_string())?
        {
            Message::Boundary {
                event:
                    PlayerEvent::SegmentStart {
                        start_sec: 2.0,
                        at_frame,
                        ..
                    },
                ..
            } => boundary = Some(at_frame),
            Message::Immediate(PlayerEvent::TrackError(error)) => return Err(error),
            _ => {}
        }
    }
    let mut samples = [0.0_f32; 512];
    output.fill(&mut samples);
    assert_eq!(boundary, Some(shared.read.load(Ordering::Acquire)));
    assert!(samples.iter().all(|s| *s == 0.0));
    tx.send(PlayerCommand::Stop).map_err(|e| e.to_string())?;
    tx.send(PlayerCommand::Shutdown)
        .map_err(|e| e.to_string())?;
    thread.join().map_err(|_| "сбой потока")?;
    Ok(())
}
